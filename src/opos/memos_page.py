# SPDX-License-Identifier: GPL-3.0-or-later
"""Voice memos kept on this phone. Recording uses the page's microphone, not a new package.

The app is on only when OPOS_APPS names memos. Music does not turn it on.
The helper is not given a way to write a memo.
"""

import base64
import binascii
import os
import re
import threading
import time
import uuid
from datetime import UTC, datetime
from pathlib import Path

from opos import appdoc, apps
from opos.store import default_root

_MAX = 50
_MAX_BYTES = 256 * 1024
_CHUNK = 1200
_MAX_PART = 400
_CLOCK = time.monotonic
_SLOT_TTL = 300
_MIMES = {"audio/webm": ".webm", "audio/wav": ".wav", "audio/ogg": ".ogg"}
_TYPES = {ext: mime for mime, ext in _MIMES.items()}
_MIME_WORD = r"[!#$%&'*+.^_`|~0-9A-Za-z-]+"
_MIME_PARAM = re.compile(rf'[ \t]*;[ \t]*({_MIME_WORD})[ \t]*=[ \t]*(?:{_MIME_WORD}|"(?:[\t !#-\[\]-~]|\\[\t -~])+")')
_OPEN = {}
_UPLOAD_LOCK = threading.Lock()
_POWER = {"level": 100.0, "charging": False, "temp_c": 25.0}

_CSS = """
#rows button{text-align:left}
audio{display:none}
"""

_LIST = """
<h1>Memos</h1>
<p id="why" class="note" role="status" hidden></p>
<ul id="rows"></ul>
"""

_THUMB = """
<h2>Voice memos</h2>
<p>A recording stays on this phone.</p>
<button id="record" type="button">Record</button>
<button id="stop" type="button" hidden>Stop</button>
<button id="retry" type="button" hidden>Retry save</button>
<button id="discard" type="button" hidden>Discard recording</button>
<audio id="player" preload="none"></audio>
<p id="line" role="status"></p>
"""

_SCRIPT = r"""
function G(i){return document.getElementById(i)}
function el(t,c,x){var e=document.createElement(t);if(c)e.className=c;if(x!=null)e.textContent=x;return e}
var T=document.querySelector('meta[name=opos-token]').content;
var rec=null, parts=[], stream=null, last=null, leaving=false;
var pending=null, saving=false;
function api(b){return fetch('/api/memos',{method:b?'POST':'GET',headers:Object.assign({'X-OPOS-Token':T},b?{'Content-Type':'application/json'}:{}),body:b?JSON.stringify(b):undefined}).then(function(r){return r.json().then(function(j){j._status=r.status;return j})})}
function b64(bytes){var s='';for(var i=0;i<bytes.length;i++)s+=String.fromCharCode(bytes[i]);return btoa(s)}
function say(text){var line=G('why');line.hidden=!text;line.textContent=text||''}
function paint(s){
  if(!s||s.error){if(s&&s.reason)say(s.reason);return}
  last=s;say(s.reason||'');
  G('record').disabled=!!s.paused;
  var rows=G('rows');rows.textContent='';
  if(!(s.memos||[]).length)rows.appendChild(el('li',null,'No memos.'));
  (s.memos||[]).forEach(function(memo){
    var li=document.createElement('li');
    var play=el('button',null,memo.title);play.type='button';
    play.onclick=function(){var audio=G('player');audio.src='/media/memos/'+memo.id;audio.play().catch(function(){})};
    var del=el('button',null,'Delete');del.type='button';
    del.onclick=function(){if(del.dataset.sure!=='1'){del.dataset.sure='1';del.textContent='Delete this memo?';return}api({action:'delete',id:memo.id}).then(paint)};
    li.appendChild(play);li.appendChild(del);rows.appendChild(li);
  });
}
async function uploadRequest(data){
  for(var attempt=0;;attempt++){
    var reply=await api(data);
    if(reply._status!==429||attempt===5){
      if(!reply.ok)throw reply;
      return reply;
    }
    await new Promise(function(resolve){setTimeout(resolve,100*2**attempt)});
  }
}
function clearPending(){
  pending=null;
  G('retry').hidden=true;G('discard').hidden=true;G('record').hidden=false;
}
async function save(){
  if(!pending||saving)return;
  saving=true;
  G('retry').hidden=true;G('discard').hidden=true;
  say('Saving recording…');
  try{
    if(pending.blob.size>262144)throw {reason:'Recording exceeds 256 KiB.'};
    var bytes=new Uint8Array(await pending.blob.arrayBuffer());
    if(!pending.id){
      var opened=await uploadRequest({action:'begin',mime:pending.blob.type||'audio/webm'});
      pending.id=opened.id;
    }
    for(var offset=pending.n*1200;offset<bytes.length;offset+=1200){
      var slice=bytes.subarray(offset,offset+1200);
      await uploadRequest({action:'chunk',id:pending.id,n:pending.n,data:b64(slice)});
      pending.n++;
    }
    var saved=await uploadRequest({action:'finish',id:pending.id,count:pending.n});
    clearPending();
    paint(saved);
  }catch(error){
    if(error.error==='id'){pending.id=null;pending.n=0}
    G('retry').hidden=false;G('discard').hidden=false;
    say(error.reason||'Could not save. Retry save or discard the recording.');
  }finally{
    saving=false;
  }
}
G('retry').onclick=save;
G('discard').onclick=function(){if(!saving){clearPending();say('')}};
function stopTracks(){if(stream){stream.getTracks().forEach(function(t){t.stop()});stream=null}}
window.addEventListener('pagehide',function(){
  leaving=true;
  if(rec&&rec.state==='recording'){
    rec.ondataavailable=null;rec.onstop=null;rec.stop();
  }
  stopTracks();
});
window.addEventListener('pageshow',function(){leaving=false});
G('record').onclick=function(){
  if(pending||(last&&last.paused))return;
  if(!navigator.mediaDevices||!window.MediaRecorder){say('Microphone unavailable: this page cannot record.');G('record').disabled=true;return}
  navigator.mediaDevices.getUserMedia({audio:true}).then(function(live){
    if(leaving){live.getTracks().forEach(function(t){t.stop()});return}
    stream=live;parts=[];
    var mime=MediaRecorder.isTypeSupported&&MediaRecorder.isTypeSupported('audio/webm')?'audio/webm':'';
    rec=mime?new MediaRecorder(live,{mimeType:mime}):new MediaRecorder(live);
    rec.ondataavailable=function(e){if(e.data&&e.data.size)parts.push(e.data)};
    rec.onstop=function(){
      pending={blob:new Blob(parts,{type:rec.mimeType||'audio/webm'}),id:null,n:0};
      parts=[];stopTracks();G('stop').hidden=true;save();
    };
    rec.start();G('record').hidden=true;G('stop').hidden=false;say('');
  }).catch(function(){say('Microphone unavailable: permission was not given.');G('record').disabled=true});
};
G('stop').onclick=function(){if(rec&&rec.state==='recording')rec.stop()};
api().then(paint);
window.oposMemos={refresh:function(){return api().then(paint)}};
"""


def reset():
    """Tests drop an unfinished recording and a pretended battery."""
    _OPEN.clear()
    _POWER.update(level=100.0, charging=False, temp_c=25.0)


def folder():
    raw = os.environ.get("OPOS_MEMOS_DIR")
    if raw:
        return Path(raw)
    return Path(os.environ.get("OPOS_STATE_DIR") or default_root()) / "memos"


def set_power(level, charging=False, temp_c=25.0):
    _POWER["level"] = float(level)
    _POWER["charging"] = bool(charging)
    _POWER["temp_c"] = float(temp_c)


def observe(handler):
    phone = getattr(handler, "phone", None)
    sim = getattr(phone, "sim", None)
    if sim is None:
        return
    set_power(getattr(sim, "level", 100.0), getattr(phone, "charging", False), getattr(sim, "temp_c", 25.0))


def _reason():
    return apps.pause_reason(
        "memos",
        _POWER["level"],
        charging=_POWER["charging"],
        temp_c=_POWER["temp_c"],
        in_use=True,
    )


def _write(path, raw):
    path.parent.mkdir(parents=True, exist_ok=True)
    try:
        os.chmod(path.parent, 0o700)
    except OSError:
        pass
    tmp = path.with_name("." + path.name + ".tmp")
    fd = os.open(tmp, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.write(fd, raw)
        os.fsync(fd)
    finally:
        os.close(fd)
    os.chmod(tmp, 0o600)
    os.replace(tmp, path)
    os.chmod(path, 0o600)


def _rows():
    base = folder()
    if not base.is_dir():
        return []
    found = []
    for path in base.iterdir():
        if not path.is_file() or path.is_symlink() or path.suffix.lower() not in _TYPES:
            continue
        ident = path.stem[5:] if path.stem.startswith("memo-") else ""
        if len(ident) != 8 or any(c not in "0123456789abcdef" for c in ident):
            continue
        try:
            when = datetime.fromtimestamp(path.stat().st_mtime, UTC)
        except OSError:
            continue
        found.append({"id": ident, "title": "Memo " + when.strftime("%H:%M"), "path": path, "when": when})
    found.sort(key=lambda row: row["when"], reverse=True)
    return found[:_MAX]


def snapshot():
    reason = _reason() or ""
    memos = [{"id": row["id"], "title": row["title"]} for row in _rows()]
    return {"ok": True, "paused": bool(reason), "reason": reason, "memos": memos}


def open_file(ident):
    if not isinstance(ident, str):
        return None
    for row in _rows():
        if row["id"] != ident:
            continue
        try:
            body = row["path"].read_bytes()
        except OSError:
            return None
        return body, _TYPES[row["path"].suffix.lower()]
    return None


def headers(received):
    policy = received.get("Content-Security-Policy", "")
    if "media-src" not in policy:
        received["Content-Security-Policy"] = policy + "; media-src 'self'"
    received["Permissions-Policy"] = "camera=(), microphone=(self), geolocation=()"
    return received


def _paused():
    reason = _reason()
    if not reason:
        return None
    return 403, {"error": "paused", "reason": reason}


def post(data):
    action = data.get("action") if isinstance(data, dict) else None
    refused = _paused()
    if refused is not None and action in {"begin", "chunk", "finish"}:
        return refused
    try:
        with _UPLOAD_LOCK:
            if action == "begin":
                return _begin(data.get("mime"))
            if action == "chunk":
                return _chunk(data.get("id"), data.get("n"), data.get("data"))
            if action == "finish":
                return _finish(data.get("id"), data.get("count"))
            if action == "delete":
                return _delete(data.get("id"))
    except ValueError as exc:
        code = str(exc)
        return 400, {"error": code if code in {"mime", "id", "full", "data", "count"} else "bad request"}
    return 400, {"error": "bad request"}


def _base_mime(mime):
    if not isinstance(mime, str):
        raise ValueError("mime")
    mime = mime.strip(" \t")
    base = mime.partition(";")[0]
    normalized = base.strip(" \t").lower()
    if normalized not in _MIMES:
        raise ValueError("mime")
    seen = set()
    pos = len(base.rstrip(" \t"))
    while pos < len(mime):
        param = _MIME_PARAM.match(mime, pos)
        if param is None or param[1].lower() in seen:
            raise ValueError("mime")
        seen.add(param[1].lower())
        pos = param.end()
    return normalized


def _begin(mime):
    now = _CLOCK()
    for ident, slot in list(_OPEN.items()):
        if now - slot["at"] > _SLOT_TTL:
            _OPEN.pop(ident, None)
    mime = _base_mime(mime)
    if len(_rows()) >= _MAX or len(_OPEN) >= 4:
        raise ValueError("full")
    ident = uuid.uuid4().hex[:8]
    _OPEN[ident] = {"mime": mime, "chunks": {}, "at": now}
    return 200, dict(snapshot(), id=ident)


def _chunk(ident, number, data):
    slot = _OPEN.get(ident)
    if slot is None:
        raise ValueError("id")
    if isinstance(number, bool) or not isinstance(number, int) or number < 0 or number > _MAX_PART:
        raise ValueError("data")
    if not isinstance(data, str) or len(data) > 2000:
        raise ValueError("data")
    try:
        raw = base64.b64decode(data, validate=True)
    except (binascii.Error, ValueError):
        raise ValueError("data") from None
    if not raw or len(raw) > _CHUNK:
        raise ValueError("data")
    # A retry can replace a chunk whose acknowledgement was lost.
    held = sum(len(item) for index, item in slot["chunks"].items() if index != number) + len(raw)
    if held > _MAX_BYTES:
        _OPEN.pop(ident, None)
        raise ValueError("full")
    slot["chunks"][number] = raw
    slot["at"] = _CLOCK()
    return 200, {"ok": True}


def _finish(ident, count):
    if isinstance(count, bool) or not isinstance(count, int) or count < 1 or count > _MAX_PART + 1:
        raise ValueError("count")
    slot = _OPEN.get(ident)
    if slot is None:
        saved = snapshot()
        if any(row["id"] == ident for row in saved["memos"]):
            return 200, saved  # The finish response may have been lost after the write.
        raise ValueError("id")
    if set(slot["chunks"]) != set(range(count)):
        raise ValueError("count")
    raw = b"".join(slot["chunks"][index] for index in range(count))
    if len(raw) > _MAX_BYTES:
        _OPEN.pop(ident, None)
        raise ValueError("full")
    path = folder() / ("memo-" + ident + _MIMES[slot["mime"]])
    _write(path, raw)
    _OPEN.pop(ident, None)
    return 200, snapshot()


def _delete(ident):
    if not isinstance(ident, str):
        raise ValueError("id")
    for row in _rows():
        if row["id"] == ident:
            try:
                row["path"].unlink()
            except OSError:
                raise ValueError("id") from None
            return 200, snapshot()
    raise ValueError("id")


def render(token, nonce):
    return appdoc.render("Memos", token, nonce, _LIST, _THUMB, _SCRIPT, _CSS)


_APP = apps.register(
    apps.App(
        "memos",
        "Memos",
        "/memos",
        "Voice memos kept on this phone.",
        "yes",
        "no",
        "microphone, speaker",
        "real",
        "memos",
        "OPTIONAL",
        1,
        render,
        snapshot,
        post,
    )
)
_APP.open_file = open_file
_APP.observe = observe
_APP.headers = headers
