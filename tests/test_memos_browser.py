# SPDX-License-Identifier: GPL-3.0-or-later
"""Headless voice-memo controls. The microphone itself is not used."""

import json
import os
import shutil
import subprocess
import tempfile
import threading
import unittest
from pathlib import Path

from opos import memos_page, web
from tests import test_uxr_acceptance as acceptance

DRIVER = Path(__file__).resolve().parent / "apps_cdp.js"

FLOW = r"""
const out=[];
const rec=document.getElementById('record');
const stop=document.getElementById('stop');
if(!rec||(rec.textContent||'').trim()!=='Record')return ['no Record'];
if(!stop||(stop.textContent||'').trim()!=='Stop')out.push('no Stop');
var rs=rec.getBoundingClientRect();
if(rs.height<48)out.push('Record '+Math.round(rs.height));
if(window.innerWidth>=1200){
  var mid=rs.left+rs.width/2;
  if(mid>=675&&mid<=717)out.push('Record on hinge');
  if(document.documentElement.getAttribute('data-hand')==='left'&&mid>717)out.push('Record stayed on the right');
}
if(document.documentElement.scrollWidth>window.innerWidth+2)out.push('hscroll');
return out;
"""

CLEANUP = r"""
return (async function(){
  const out=[];
  let recorderStopped=false, trackStopped=false;
  Object.defineProperty(navigator,'mediaDevices',{configurable:true,value:{
    getUserMedia:function(){return Promise.resolve({getTracks:function(){return [{stop:function(){trackStopped=true}}]}})}
  }});
  window.MediaRecorder=function(){
    this.state='inactive';this.mimeType='audio/wav';window.__memoRecorder=this;
    this.start=function(){this.state='recording'};
    this.stop=function(){this.state='inactive';recorderStopped=true};
  };
  window.MediaRecorder.isTypeSupported=function(){return false};
  document.getElementById('record').click();
  await new Promise(function(resolve){setTimeout(resolve,0)});
  if(!window.__memoRecorder||window.__memoRecorder.state!=='recording')out.push('recording did not start');
  window.dispatchEvent(new Event('pagehide'));
  if(!recorderStopped)out.push('recorder kept running after pagehide');
  if(!trackStopped)out.push('microphone track stayed live after pagehide');
  if(window.__memoRecorder&&window.__memoRecorder.onstop!==null)out.push('pagehide can save an incomplete recording');
  return out;
})()
"""

LATE_CLEANUP = r"""
return (async function(){
  const out=[];
  let resolveCapture=null, stoppedTracks=0, recorderCreated=false;
  Object.defineProperty(navigator,'mediaDevices',{configurable:true,value:{
    getUserMedia:function(){return new Promise(function(resolve){resolveCapture=resolve})}
  }});
  window.MediaRecorder=function(){recorderCreated=true};
  document.getElementById('record').click();
  await new Promise(function(resolve){setTimeout(resolve,0)});
  if(!resolveCapture)out.push('microphone request did not start');
  window.dispatchEvent(new Event('pagehide'));
  resolveCapture({getTracks:function(){return [{stop:function(){stoppedTracks++}},{stop:function(){stoppedTracks++}}]}});
  await new Promise(function(resolve){setTimeout(resolve,0)});
  if(stoppedTracks!==2)out.push('not every late microphone track was stopped');
  if(recorderCreated)out.push('recorder started after pagehide');
  return out;
})()
"""

CASES = (
    (1392, 900, "light", 1, "right"),
    (1392, 900, "dark", 1, "right"),
    (1392, 900, "light", 1, "left"),
    (675, 900, "light", 1, "right"),
    (360, 640, "light", 2, "right"),
    (360, 640, "dark", 2, "right"),
)


class MemosBrowser(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.chrome = acceptance.find_chrome()
        cls.node = shutil.which("node")
        cls.skip_reason = None
        if not cls.chrome or not cls.node:
            cls.skip_reason = "no headless chromium or node"
            return
        cls.tmp = tempfile.mkdtemp(prefix="memos-browser-")
        cls._old = {key: os.environ.get(key) for key in ("OPOS_APPS", "OPOS_STATE_DIR", "OPOS_MEMOS_DIR")}
        os.environ.update(
            {
                "OPOS_APPS": "memos",
                "OPOS_STATE_DIR": cls.tmp,
                "OPOS_MEMOS_DIR": os.path.join(cls.tmp, "memos"),
            }
        )
        memos_page.reset()
        cls.server = web.make_server(0, web.Phone())
        cls.thread = threading.Thread(target=cls.server.serve_forever, daemon=True)
        cls.thread.start()
        cls.origin = f"http://127.0.0.1:{cls.server.server_address[1]}"

    @classmethod
    def tearDownClass(cls):
        memos_page.reset()
        for key, value in getattr(cls, "_old", {}).items():
            if value is None:
                os.environ.pop(key, None)
            else:
                os.environ[key] = value
        server = getattr(cls, "server", None)
        if server is not None:
            server.shutdown()
            server.server_close()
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

    def test_record_and_stop_are_text_buttons(self):
        cases = [
            {
                "url": self.origin + "/memos",
                "width": w,
                "height": h,
                "theme": theme,
                "scale": scale,
                "hand": hand,
                "script": FLOW,
            }
            for w, h, theme, scale, hand in CASES
        ]
        plan = os.path.join(self.run, "plan.json")
        Path(plan).write_text(json.dumps({"cases": cases}), encoding="utf-8")
        result = subprocess.run(
            [self.node, str(DRIVER), str(self.port), plan], capture_output=True, text=True, timeout=180
        )
        self.assertEqual(result.returncode, 0, result.stderr[-1500:])
        self.assertEqual(json.loads(result.stdout.strip().splitlines()[-1])["violations"], [])

    def test_leaving_while_recording_stops_recorder_and_microphone(self):
        case = {
            "url": self.origin + "/memos",
            "width": 360,
            "height": 640,
            "theme": "light",
            "scale": 1,
            "hand": "right",
            "script": CLEANUP,
        }
        plan = os.path.join(self.run, "cleanup-plan.json")
        Path(plan).write_text(json.dumps({"cases": [case]}), encoding="utf-8")
        result = subprocess.run(
            [self.node, str(DRIVER), str(self.port), plan], capture_output=True, text=True, timeout=180
        )
        self.assertEqual(result.returncode, 0, result.stderr[-1500:])
        self.assertEqual(json.loads(result.stdout.strip().splitlines()[-1])["violations"], [])

    def test_late_microphone_permission_after_page_exit_stops_its_tracks(self):
        case = {
            "url": self.origin + "/memos",
            "width": 360,
            "height": 640,
            "theme": "light",
            "scale": 1,
            "hand": "right",
            "script": LATE_CLEANUP,
        }
        plan = os.path.join(self.run, "late-cleanup-plan.json")
        Path(plan).write_text(json.dumps({"cases": [case]}), encoding="utf-8")
        result = subprocess.run(
            [self.node, str(DRIVER), str(self.port), plan], capture_output=True, text=True, timeout=180
        )
        self.assertEqual(result.returncode, 0, result.stderr[-1500:])
        self.assertEqual(json.loads(result.stdout.strip().splitlines()[-1])["violations"], [])


if __name__ == "__main__":
    unittest.main()
