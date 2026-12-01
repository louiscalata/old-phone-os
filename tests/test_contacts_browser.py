# SPDX-License-Identifier: GPL-3.0-or-later
"""Headless contacts flow: add Ana, mark her a favorite, and read the practice call line."""

import json
import os
import shutil
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path

from opos import contacts_page, web
from tests import test_uxr_acceptance as acceptance

DRIVER = Path(__file__).resolve().parent / "apps_cdp.js"
FLOW = r"""
const out=[];
document.getElementById('fresh').click();
document.getElementById('cname').value='Ana';
document.getElementById('cnum').value='+1 555 0101';
document.getElementById('fav').click();
document.getElementById('save').click();
return new Promise(function(resolve){
var deadline=Date.now()+8000,t=setInterval(function(){
var row=[].filter.call(document.querySelectorAll('#rows button'),function(b){return b.textContent.indexOf('Ana')>=0})[0];
if(!row&&Date.now()<deadline)return;
clearInterval(t);
if(!row){resolve(['Ana missing']);return;}
if(row.textContent.indexOf('Favorite')<0)out.push('not favorite');
row.click();
var call=document.getElementById('call');
var text=document.getElementById('text');
var letters=[].map.call(document.querySelectorAll('#letters button'),function(b){return (b.textContent||'').trim()});
if(letters.indexOf('A')<0)out.push('no letter A');
if(!call||(call.href||'').indexOf('practice=phone')<0||(call.href||'').indexOf('lock=0')>=0)out.push('call href '+(call&&call.getAttribute('href')));
if(!text||(text.href||'').indexOf('practice=messages')<0)out.push('text href '+(text&&text.getAttribute('href')));
if((call.getAttribute('href')||'').indexOf('5550101')<0)out.push('call number');
if(window.innerWidth>=1200){
  var box=call.getBoundingClientRect();
  var mid=box.left+box.width/2;
  if(mid>=675&&mid<=717)out.push('Call on hinge');
}
if(document.documentElement.scrollWidth>window.innerWidth+2)out.push('hscroll');
resolve({problems:out,next:call?call.href:''});
},80);
});
"""
AFTER = r"""
return new Promise(function(resolve){
var deadline=Date.now()+8000,opened=false,t=setInterval(function(){
var lock=document.getElementById('lock');
var phone=document.getElementById('phone');
var app=phone&&phone.getAttribute('data-app');
if(app==='phone')opened=true;
if(lock&&!lock.hidden){
clearInterval(t);
var out=[];
if(opened)out.push('opened before unlock');
var btn=document.getElementById('unlock');
if(!btn){out.push('no unlock');resolve(out);return;}
btn.click();
var end=Date.now()+8000,check=setInterval(function(){
var phone2=document.getElementById('phone');
var app2=phone2&&phone2.getAttribute('data-app');
var notice=(document.getElementById('notice')||{}).textContent||'';
var num=document.getElementById('number');
var lock2=document.getElementById('lock');
var ready=app2==='phone'&&num&&num.value.indexOf('5550101')>=0&&notice.indexOf('Practice call')>=0&&(!lock2||lock2.hidden);
if(!ready&&Date.now()<end)return;
clearInterval(check);
if(app2!=='phone')out.push('not phone '+(app2||''));
if(!num||num.value.indexOf('5550101')<0)out.push('number '+(num&&num.value));
if(notice.indexOf('Practice call')<0)out.push('notice '+notice);
if(lock2&&!lock2.hidden)out.push('still locked');
resolve(out);
},80);
return;
}
if(Date.now()>deadline){clearInterval(t);resolve(['lock never covered']);}
},80);
});
"""
HOME = r"""
return new Promise(function(resolve){
var deadline=Date.now()+8000,t=setInterval(function(){
var fav=[].filter.call(document.querySelectorAll('#home [data-fav]'),function(b){return (b.textContent||'').indexOf('Ana')>=0})[0];
if(!fav&&Date.now()<deadline)return;
clearInterval(t);
var out=[];
if(!fav){resolve(['Ana not on home']);return;}
fav.click();
var end=Date.now()+8000,check=setInterval(function(){
var phone=document.getElementById('phone');
var num=document.getElementById('number');
var notice=(document.getElementById('notice')||{}).textContent||'';
var ready=phone&&phone.getAttribute('data-app')==='phone'&&num&&num.value.indexOf('5550101')>=0&&notice.indexOf('Practice call')>=0;
if(!ready&&Date.now()<end)return;
clearInterval(check);
if(!phone||phone.getAttribute('data-app')!=='phone')out.push('favourite did not open phone');
if(!num||num.value.indexOf('5550101')<0)out.push('favourite number '+(num&&num.value));
if(notice.indexOf('Practice call')<0)out.push('favourite notice '+notice);
resolve(out);
},80);
},80);
});
"""
MESSAGES = r"""
return new Promise(function(resolve){
var end=Date.now()+8000,opened=false,t=setInterval(function(){
var lock=document.getElementById('lock');
var phone=document.getElementById('phone');
var app=phone&&phone.getAttribute('data-app');
if(app==='messages')opened=true;
if(lock&&!lock.hidden){
clearInterval(t);
var out=[];
if(opened)out.push('opened before unlock');
var btn=document.getElementById('unlock');
if(!btn){out.push('no unlock');resolve(out);return;}
btn.click();
var checkEnd=Date.now()+8000,check=setInterval(function(){
var phone2=document.getElementById('phone');
var app2=phone2&&phone2.getAttribute('data-app');
var notice=(document.getElementById('notice')||{}).textContent||'';
var num=document.getElementById('number');
var lock2=document.getElementById('lock');
var ready=app2==='messages'&&num&&num.value.indexOf('5550101')>=0&&notice.indexOf('Practice message')>=0&&(!lock2||lock2.hidden);
if(!ready&&Date.now()<checkEnd)return;
clearInterval(check);
if(app2!=='messages')out.push('not messages '+(app2||''));
if(!num||num.value.indexOf('5550101')<0)out.push('text number '+(num&&num.value));
if(notice.indexOf('Practice message')<0)out.push('text notice '+notice);
if(lock2&&!lock2.hidden)out.push('still locked');
resolve(out);
},80);
return;
}
if(Date.now()>end){clearInterval(t);resolve(['lock never covered']);}
},80);
});
"""
CASES = (
    (1392, 900, "light", 1),
    (1392, 900, "dark", 1),
    (675, 900, "light", 1),
    (675, 900, "dark", 1),
    (360, 640, "light", 2),
    (360, 640, "dark", 2),
)


class ContactsBrowser(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.chrome = acceptance.find_chrome()
        cls.node = shutil.which("node")
        cls.skip_reason = None if cls.chrome and cls.node else "no headless chromium or node"
        if cls.skip_reason:
            return
        cls.tmp = tempfile.mkdtemp(prefix="contacts-browser-")
        cls._old = {k: os.environ.get(k) for k in ("OPOS_APPS", "OPOS_STATE_DIR")}
        os.environ["OPOS_APPS"] = "contacts"
        os.environ["OPOS_STATE_DIR"] = cls.tmp
        contacts_page.reset()
        cls.phone = web.Phone()
        cls.server = web.make_server(0, cls.phone)
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.origin = "http://127.0.0.1:%d" % cls.server.server_address[1]

    @classmethod
    def tearDownClass(cls):
        contacts_page.reset()
        for key, value in getattr(cls, "_old", {}).items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value
        if getattr(cls, "server", None):
            cls.server.shutdown()
            cls.server.server_close()
            cls.thread.join(10)
        if getattr(cls, "tmp", None):
            shutil.rmtree(cls.tmp, ignore_errors=True)

    def setUp(self):
        if self.skip_reason:
            self.skipTest(self.skip_reason)
        self.run = tempfile.mkdtemp(dir=self.tmp)
        try:
            self.proc, self.port = acceptance._launch(self.chrome, self.run)
        except (OSError, RuntimeError) as exc:
            self.skipTest(str(exc)[-200:])

    def tearDown(self):
        acceptance._kill(getattr(self, "proc", None))

    def test_add_ana_and_practice_call(self):
        cases = [
            {
                "url": self.origin + "/contacts",
                "width": w,
                "height": h,
                "theme": t,
                "scale": s,
                "hand": "right",
                "script": FLOW,
                "after": AFTER,
                "ready": "window.oposContacts&&typeof window.oposContacts.refresh==='function'",
            }
            for w, h, t, s in CASES
        ]
        cases.append(
            {
                "url": self.origin + "/?lock=0",
                "width": 1392,
                "height": 900,
                "theme": "light",
                "scale": 1,
                "hand": "right",
                "script": HOME,
            }
        )
        cases.append(
            {
                "url": self.origin + "/?lock=0&practice=messages&n=%2B15550101",
                "width": 360,
                "height": 640,
                "theme": "dark",
                "scale": 1,
                "hand": "right",
                "script": MESSAGES,
            }
        )
        plan = os.path.join(self.run, "plan.json")
        Path(plan).write_text(json.dumps({"cases": cases}), encoding="utf-8")
        result = subprocess.run(
            [self.node, str(DRIVER), str(self.port), plan], capture_output=True, text=True, timeout=120
        )
        self.assertEqual(result.returncode, 0, result.stderr[-1200:])
        self.assertEqual(json.loads(result.stdout.strip().splitlines()[-1])["violations"], [])
        self.assertEqual(list(self.phone.modem.events), [])


if __name__ == "__main__":
    unittest.main()
