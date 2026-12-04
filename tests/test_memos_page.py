# SPDX-License-Identifier: GPL-3.0-or-later
"""Voice memos: a separate switch, local files, and no new package."""

import base64
import http.client
import json
import os
import shutil
import socket
import stat
import subprocess
import tempfile
import unittest
import wave
from pathlib import Path
from unittest import mock

from opos import apps, memos_page
from opos.home import is_quiet
from opos.secure import RateLimiter
from tests.test_apps_shell import get, post, running, visible
from tests.test_panes_pages import TOKENS, css_hexes, style_of
from tests.test_uxp30_budget import WAVE_GATE, page, served_home_page

ROOT = Path(__file__).resolve().parents[1]


def wav_bytes():
    tmp = tempfile.NamedTemporaryFile(suffix=".wav", delete=False)
    tmp.close()
    with wave.open(tmp.name, "w") as handle:
        handle.setnchannels(1)
        handle.setsampwidth(2)
        handle.setframerate(8000)
        handle.writeframes(b"\x00\x00" * 800)
    data = Path(tmp.name).read_bytes()
    os.unlink(tmp.name)
    return data


class MemosPage(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        memos_page.reset()
        self.env = {
            "OPOS_APPS": "memos",
            "OPOS_STATE_DIR": self.tmp.name,
            "OPOS_MEMOS_DIR": str(Path(self.tmp.name) / "memos"),
        }

    def tearDown(self):
        memos_page.reset()

    def test_abandoned_upload_slots_expire(self):
        now = [0]
        with mock.patch.object(memos_page, "_CLOCK", lambda: now[0], create=True):
            for _ in range(4):
                memos_page._begin("audio/wav")
            with self.assertRaisesRegex(ValueError, "full"):
                memos_page._begin("audio/wav")
            now[0] += memos_page._SLOT_TTL + 1
            memos_page._begin("audio/wav")

    def test_oversize_uploads_free_their_slots(self):
        _, opened = memos_page._begin("audio/wav")
        ident = opened["id"]
        memos_page._OPEN[ident]["chunks"] = {0: b"x" * (memos_page._MAX_BYTES + 1)}
        with self.assertRaisesRegex(ValueError, "full"):
            memos_page._finish(ident, 1)
        self.assertNotIn(ident, memos_page._OPEN)

        _, opened = memos_page._begin("audio/wav")
        ident = opened["id"]
        data = base64.b64encode(b"x" * memos_page._CHUNK).decode("ascii")
        for number in range(memos_page._MAX_BYTES // memos_page._CHUNK):
            memos_page._chunk(ident, number, data)
        last = base64.b64encode(b"x" * (memos_page._MAX_BYTES % memos_page._CHUNK + 1)).decode("ascii")
        self.assertEqual(memos_page._chunk(ident, number, data), (200, {"ok": True}))
        with self.assertRaisesRegex(ValueError, "full"):
            memos_page._chunk(ident, number + 1, last)
        self.assertNotIn(ident, memos_page._OPEN)

    def test_the_page_is_its_own_switch_and_asks_for_the_microphone_only_there(self):
        html = memos_page.render("tok", "nonce")
        self.assertIn(">Record<", html)
        self.assertIn(">Stop<", html)
        self.assertNotIn("controls", html)
        self.assertEqual(set(), css_hexes(style_of(html)) - TOKENS)
        self.assertTrue(is_quiet(visible(html)))
        card = apps.by_id("memos").card()
        self.assertIn("Uses: microphone, speaker.", card)
        self.assertNotEqual(apps.MODULES["memos"], apps.MODULES.get("music"))
        self.assertNotIn("memos_page", (ROOT / "src/opos/music_page.py").read_text(encoding="utf-8"))
        with running(self.env) as server:
            conn = http.client.HTTPConnection("127.0.0.1", server.server_address[1], timeout=10)
            conn.request("GET", "/memos")
            response = conn.getresponse()
            policy = response.getheader("Permissions-Policy") or ""
            csp = response.getheader("Content-Security-Policy") or ""
            response.read()
            conn.close()
            conn = http.client.HTTPConnection("127.0.0.1", server.server_address[1], timeout=10)
            conn.request("GET", "/")
            home = conn.getresponse()
            home_policy = home.getheader("Permissions-Policy") or ""
            home.read()
            conn.close()
        self.assertIn("microphone=(self)", policy)
        self.assertIn("media-src 'self'", csp)
        self.assertNotIn("blob:", csp)
        self.assertIn("microphone=()", home_policy)
        self.assertNotIn("microphone=(self)", home_policy)

    def test_chunks_round_trip_and_a_hard_floor_refuses_a_new_memo(self):
        raw = wav_bytes()
        pieces = [raw[index : index + 1200] for index in range(0, len(raw), 1200)]
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, body = post(server, "/api/memos", {"action": "begin", "mime": "audio/wav"}, token)
            self.assertEqual(code, 200, body)
            ident = json.loads(body)["id"]
            for number, piece in enumerate(pieces):
                code, body = post(
                    server,
                    "/api/memos",
                    {
                        "action": "chunk",
                        "id": ident,
                        "n": number,
                        "data": base64.b64encode(piece).decode("ascii"),
                    },
                    token,
                )
                self.assertEqual(code, 200, body)
            code, body = post(server, "/api/memos", {"action": "finish", "id": ident, "count": len(pieces)}, token)
            snap = json.loads(body)
            self.assertEqual(code, 200, body)
            self.assertEqual(len(snap["memos"]), 1)
            self.assertTrue(snap["memos"][0]["title"].startswith("Memo "))
            leaked, _ = get(server, "/media/memos/" + ident + "?t=" + token, token)
            self.assertEqual(leaked, 403)
            status, audio = get(server, "/media/memos/" + ident, token)
            self.assertEqual(status, 200)
            self.assertEqual(audio, raw)
            saved = next((Path(self.env["OPOS_MEMOS_DIR"])).glob("memo-*.wav"))
            self.assertEqual(stat.S_IMODE(saved.stat().st_mode) & 0o777, 0o600)
            code, body = post(server, "/api/memos", {"action": "delete", "id": ident}, token)
            self.assertEqual(json.loads(body)["memos"], [])
            server.RequestHandlerClass.phone.sim.level = 10
            server.RequestHandlerClass.phone.sim.health = 1
            code, body = post(server, "/api/memos", {"action": "begin", "mime": "audio/wav"}, token)
            self.assertEqual(code, 403)
            self.assertEqual(json.loads(body)["reason"], "Paused: the battery is very low.")
        self.assertFalse((Path(self.tmp.name) / "calendar.ics").exists())
        self.assertFalse((Path(self.tmp.name) / "alarms.json").exists())
        html = memos_page.render("tok", "nonce")
        self.assertIn("audio.src='/media/memos/'+memo.id;", html)
        self.assertNotIn("?t=", html)

    def save_over_http(self, server, raw, mime):
        token = server.RequestHandlerClass.token
        code, body = post(server, "/api/memos", {"action": "begin", "mime": mime}, token)
        self.assertEqual(code, 200, body)
        ident = json.loads(body)["id"]
        pieces = [raw[index : index + 1200] for index in range(0, len(raw), 1200)]
        for number, piece in enumerate(pieces):
            payload = {"action": "chunk", "id": ident, "n": number, "data": base64.b64encode(piece).decode("ascii")}
            code, body = post(server, "/api/memos", payload, token)
            self.assertEqual(code, 200, f"chunk {number}: {body!r}")
        finish = {"action": "finish", "id": ident, "count": len(pieces)}
        code, body = post(server, "/api/memos", finish, token)
        self.assertEqual(code, 200, body)
        self.assertEqual([row["id"] for row in json.loads(body)["memos"]], [ident])
        self.assertEqual(get(server, "/media/memos/" + ident, token), (200, raw))
        return ident

    def test_maximum_recording_saves_through_http_with_no_refill(self):
        raw = bytes(range(256)) * 1024
        # Keep the configured rates and burst sizes but freeze the clock so machine speed cannot affect the result.
        with (
            mock.patch(
                "opos.apps_page.secure.RateLimiter", side_effect=lambda rate, burst: RateLimiter(rate, burst, lambda: 0)
            ),
            running(self.env) as server,
        ):
            ident = self.save_over_http(server, raw, "audio/webm")
            token = server.RequestHandlerClass.token
            extra = {"action": "chunk", "id": ident, "n": 0, "data": "YQ=="}
            self.assertEqual(post(server, "/api/memos", extra, token)[0], 429)

    def test_codec_qualified_recorder_output_saves_through_http(self):
        cases = (("audio/WebM; codecs=opus", "webm"), ('audio/ogg; CODECS="opus"', "ogg"))
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            for mime, extension in cases:
                with self.subTest(mime=mime):
                    ident = self.save_over_http(server, b"synthetic recording", mime)
                    saved = Path(self.env["OPOS_MEMOS_DIR"]) / f"memo-{ident}.{extension}"
                    self.assertTrue(saved.is_file())
                    self.assertEqual(post(server, "/api/memos", {"action": "delete", "id": ident}, token)[0], 200)

    def test_malformed_mime_parameters_are_refused(self):
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            for mime in ("audio/webm;codecs", "audio/webm;codecs=", "audio/webm;codecs=opus;CODECS=opus", []):
                with self.subTest(mime=mime):
                    status, body = post(server, "/api/memos", {"action": "begin", "mime": mime}, token)
                    self.assertEqual((status, json.loads(body)), (400, {"error": "mime"}))

    def test_recorder_retries_429_and_keeps_the_recording_for_retry(self):
        node = shutil.which("node")
        if node is None:
            self.skipTest("needs Node with Blob and fetch")
        driver = """
const assert = require('node:assert/strict');
const elements = new Map();
global.document = {
  getElementById(id) {
    if (!elements.has(id)) elements.set(id, {appendChild() {}});
    return elements.get(id);
  },
  querySelector() {return {content: process.argv[2]};},
  createElement() {return {appendChild() {}};}
};
global.window = {addEventListener() {}};
global.FileReader = class {
  async readAsArrayBuffer(blob) {
    this.result = await blob.arrayBuffer();
    this.onload();
  }
};
Object.defineProperty(global.navigator, 'mediaDevices', {value: {
  async getUserMedia() {return {getTracks() {return [{stop() {}}];}};}
}});
global.MediaRecorder = window.MediaRecorder = class {
  start() {this.state = 'recording';}
  stop() {
    this.mimeType = 'audio/webm;codecs=opus';
    this.ondataavailable({data: new Blob(['memo '.repeat(520)])});
    this.onstop();
  }
};
const realFetch = fetch;
const attempts = [];
global.fetch = async (url, options) => {
  const body = options.body && JSON.parse(options.body);
  if (body) {
    attempts.push([body.action, body.n]);
    if (attempts.length === 2) return Response.json({error: 'too many requests'}, {status: 429});
    if (attempts.length === 6) {
      const response = await realFetch(process.argv[1] + url, options);
      assert.equal(response.status, 200);
      throw new Error('finish response lost');
    }
  }
  return realFetch(process.argv[1] + url, options);
};
eval(require('node:fs').readFileSync(0, 'utf8'));
const {setTimeout: wait} = require('node:timers/promises');
async function until(test) {
  for (let i = 0; i < 150; i++) {
    if (test()) return;
    await wait(20);
  }
  assert.fail('timed out waiting for recorder');
}
(async () => {
  G('record').onclick();
  await until(() => rec && rec.state === 'recording');
  G('stop').onclick();
  await until(() => /Could not save/.test(G('why').textContent));
  assert.equal(G('retry').hidden, false);
  assert.equal(G('record').hidden, true);
  G('retry').onclick();
  await until(() => G('record').hidden === false);
  assert.deepEqual(attempts, [
    ['begin', undefined], ['chunk', 0], ['chunk', 0], ['chunk', 1], ['chunk', 2],
    ['finish', undefined], ['finish', undefined]
  ]);
})().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
"""
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            origin = f"http://127.0.0.1:{server.server_address[1]}"
            proc = subprocess.run(
                [node, "-e", driver, origin, token],
                input=memos_page._SCRIPT,
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertEqual(proc.returncode, 0, proc.stdout + proc.stderr)
            status, body = get(server, "/api/memos", token)
            self.assertEqual(status, 200)
            rows = json.loads(body)["memos"]
            self.assertEqual(len(rows), 1)
            self.assertEqual(get(server, "/media/memos/" + rows[0]["id"], token), (200, b"memo " * 520))

    def test_finish_rejects_a_count_above_the_chunk_cap(self):
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, body = post(server, "/api/memos", {"action": "begin", "mime": "audio/wav"}, token)
            ident = json.loads(body)["id"]
            piece = base64.b64encode(b"abcd").decode("ascii")
            code, body = post(
                server,
                "/api/memos",
                {
                    "action": "chunk",
                    "id": ident,
                    "n": 0,
                    "data": piece,
                },
                token,
            )
            self.assertEqual(code, 200, body)
            code, body = post(
                server,
                "/api/memos",
                {
                    "action": "finish",
                    "id": ident,
                    "count": 2000000000,
                },
                token,
            )
            self.assertEqual(code, 400, body)
            self.assertEqual(json.loads(body)["error"], "count")
            slot = memos_page._OPEN[ident]
            slot["chunks"] = {index: b"x" for index in range(memos_page._MAX_PART + 1)}
            code, saved = memos_page.post({"action": "finish", "id": ident, "count": memos_page._MAX_PART + 1})
            self.assertEqual(code, 200, saved)
            self.assertEqual(len(saved["memos"]), 1)

    def test_the_main_page_does_not_grow_and_a_broken_memo_leaves_phone(self):
        before = page()
        with mock.patch.dict(os.environ, {"OPOS_APPS": "memos"}):
            self.assertEqual(page(), before)
        served = served_home_page({"OPOS_APPS": "memos"})
        self.assertLessEqual(len(served), WAVE_GATE)
        self.assertNotIn(b">Record<", served)
        app = apps.by_id("memos")
        original = app.render

        def boom(*_a, **_k):
            raise RuntimeError("broken memos")

        app.render = boom
        try:
            with running(self.env) as server:
                status, body = get(server, "/memos")
                front, home = get(server, "/")
        finally:
            app.render = original
        self.assertEqual(status, 500)
        self.assertIn(b'id="home"', body)
        self.assertNotIn(b"broken memos", body)
        self.assertEqual(front, 200)
        self.assertIn(b">Phone<", home)

    def test_the_helper_cannot_write_a_memo_and_the_page_opens_no_socket(self):
        for name in ("assist.py", "advisor.py", "muse.py", "home.py"):
            text = (ROOT / "src/opos" / name).read_text(encoding="utf-8")
            self.assertNotIn("memos_page", text)
            self.assertNotIn("OPOS_MEMOS_DIR", text)
        with mock.patch.dict(os.environ, self.env):

            def refuse(*_a, **_k):
                raise AssertionError("connect")

            with mock.patch.object(socket.socket, "connect", refuse), mock.patch("socket.create_connection", refuse):
                memos_page.render("tok", "nonce")
                memos_page.snapshot()


if __name__ == "__main__":
    unittest.main()
