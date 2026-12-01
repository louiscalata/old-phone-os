# SPDX-License-Identifier: GPL-3.0-or-later
"""Calendar page: save an event, remind from a test clock, and keep the title off the lock line."""

import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from datetime import date
from pathlib import Path
from unittest import mock

from opos import apps, calendar_page, web
from opos.home import is_quiet
from tests.test_apps_shell import get, post, running, visible
from tests.test_panes_pages import TOKENS, css_hexes, style_of
from tests.test_uxp30_budget import WAVE_GATE, page, served_home_page

ROOT = Path(__file__).resolve().parents[1]
WHEN = "2026-11-10T14:50:30+00:00"
LATE = "2026-11-10T15:01:00+00:00"
ICS = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:cafe1\nSUMMARY:Café\nDTSTART:20261110T180000Z\nDTEND:20261110T190000Z\nEND:VEVENT\nEND:VCALENDAR\n"


class CalendarPage(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        calendar_page.reset()
        self.env = {
            "OPOS_APPS": "calendar",
            "OPOS_STATE_DIR": self.tmp.name,
            "OPOS_CLOCK_ZONE": "UTC",
            "OPOS_CLOCK_OK": "1",
            "OPOS_CALENDAR_TEST": "1",
            "OPOS_CALENDAR_DIR": str(Path(self.tmp.name) / "ics"),
        }

    def tearDown(self):
        calendar_page.reset()

    def test_clock_checker_failures_are_treated_as_unknown(self):
        with mock.patch.dict(os.environ, {"OPOS_CLOCK_OK": ""}):
            with mock.patch.dict(sys.modules, {"opos.web": None}):
                self.assertFalse(calendar_page.clock_known())
            with mock.patch.object(web, "clock_ok", side_effect=RuntimeError("clock unavailable")):
                self.assertFalse(calendar_page.clock_known())
        with mock.patch.dict(os.environ, {"OPOS_CLOCK_ZONE": "NoSuch/Zone", "OPOS_CLOCK_OK": "1"}):
            self.assertFalse(calendar_page.clock_known())

    def test_the_page_is_text_only_and_names_what_it_uses(self):
        html = calendar_page.render("tok", "nonce")
        self.assertIn("Clock not set: reminders will not show until the time is known", html)
        self.assertIn(">Save<", html)
        self.assertIn(">Add event<", html)
        self.assertIn('type="date"', html)
        self.assertEqual(set(), css_hexes(style_of(html)) - TOKENS)
        self.assertTrue(is_quiet(visible(html)))
        self.assertIn(
            "Works offline: yes. Sends data: no. Uses: none. Real or practice: real.", apps.by_id("calendar").card()
        )
        self.assertEqual(apps.by_id("calendar").priority, "USEFUL")

    def test_concurrent_first_reads_share_one_book(self):
        real_book = calendar_page.calendar_ics.Book
        constructor_started = threading.Event()
        release_constructor = threading.Event()
        count = 0
        count_lock = threading.Lock()
        results = []
        errors = []

        def slow_book(root, selected_zone):
            nonlocal count
            with count_lock:
                count += 1
            constructor_started.set()
            if not release_constructor.wait(2):
                raise AssertionError("constructor was not released")
            return real_book(root, selected_zone)

        def first_read(barrier):
            try:
                barrier.wait(timeout=2)
                results.append(calendar_page.book())
            except Exception as exc:
                errors.append(exc)

        barrier = threading.Barrier(8)
        with (
            mock.patch.dict(os.environ, self.env),
            mock.patch.object(calendar_page.calendar_ics, "Book", side_effect=slow_book),
        ):
            workers = [threading.Thread(target=first_read, args=(barrier,)) for _ in range(8)]
            for worker in workers:
                worker.start()
            try:
                self.assertTrue(constructor_started.wait(1))
                time.sleep(0.05)
            finally:
                release_constructor.set()
            for worker in workers:
                worker.join(2)

        self.assertFalse(any(worker.is_alive() for worker in workers))
        self.assertEqual(errors, [])
        self.assertEqual(count, 1)
        self.assertEqual(len({id(result) for result in results}), 1)

    def test_home_lock_line_is_cleared_after_a_calendar_fetch_failure(self):
        home_js = (ROOT / "src/opos/apps_static/home.js").read_text(encoding="utf-8")
        node = shutil.which("node")
        if not node:
            self.skipTest("Node unavailable")
        result = subprocess.run(
            [node, str(ROOT / "tests/home_next_lock_test.js")],
            input=home_js,
            text=True,
            capture_output=True,
            check=False,
            timeout=10,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_reminder_hands_off_without_writing_an_alarm_or_putting_the_title_on_the_lock_line(self):
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            status, body = get(server, "/calendar")
            self.assertEqual(status, 200)
            self.assertIn(b"Add event", body)
            post(server, "/api/calendar", {"action": "tick", "now": WHEN}, token)
            code, raw = post(
                server,
                "/api/calendar",
                {
                    "action": "add",
                    "title": "Secret Lunch",
                    "date": "2026-11-10",
                    "time": "15:00",
                    "all_day": False,
                    "rule": "once",
                    "reminder": "10min",
                },
                token,
            )
            self.assertEqual(code, 200, raw)
            snap = json.loads(raw)
            self.assertEqual(snap["agenda"]["today"][0]["title"], "Secret Lunch")
            self.assertEqual(snap["next_lock"], "Next: 15:00")
            self.assertNotIn("Secret", snap["next_lock"])
            self.assertEqual(snap["reminder"]["text"], "Reminder: 15:00")
            self.assertNotIn("Secret", snap["reminder"]["text"])
            key = snap["reminder"]["key"]
            forged = key.split("@", 1)[0] + "@20990101T000000Z"
            code, raw = post(server, "/api/calendar", {"action": "dismiss", "key": forged}, token)
            self.assertEqual(code, 400, raw)
            self.assertNotIn("X-OPOS-ACK", (Path(self.tmp.name) / "calendar.ics").read_text(encoding="utf-8"))
            code, raw = post(server, "/api/calendar", {"action": "dismiss", "key": key}, token)
            self.assertEqual(code, 200, raw)
            self.assertIsNone(json.loads(raw)["reminder"])
        self.assertFalse((Path(self.tmp.name) / "alarms.json").exists())
        calendar_page.reset()
        unknown = dict(self.env, OPOS_CLOCK_OK="0", OPOS_STATE_DIR=self.tmp.name + "-off")
        os.makedirs(unknown["OPOS_STATE_DIR"], exist_ok=True)
        with running(unknown) as server:
            token = server.RequestHandlerClass.token
            post(
                server,
                "/api/calendar",
                {
                    "action": "add",
                    "title": "Secret Lunch",
                    "date": "2026-11-10",
                    "time": "15:00",
                    "reminder": "10min",
                },
                token,
            )
            code, raw = post(server, "/api/calendar", {"action": "tick", "now": LATE}, token)
            snap = json.loads(raw)
            self.assertIsNone(snap["reminder"])
            self.assertEqual(snap["next_lock"], "")
            self.assertFalse(snap["clock_ok"])
            self.assertEqual(len(snap["events"]), 1)
            self.assertEqual(snap["notices"], [])

    def test_import_and_export_round_trip_a_file(self):
        folder = Path(self.env["OPOS_CALENDAR_DIR"])
        folder.mkdir()
        (folder / "in.ics").write_text(ICS, encoding="utf-8")
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, raw = post(server, "/api/calendar", {"action": "import"}, token)
            snap = json.loads(raw)
            self.assertEqual(code, 200, raw)
            self.assertEqual(snap["events"][0]["title"], "Café")
            self.assertIn("Imported 1.", snap["file_line"])
            code, raw = post(server, "/api/calendar", {"action": "export"}, token)
            self.assertEqual(code, 200, raw)
        exported = (folder / "calendar-export.ics").read_text(encoding="utf-8")
        self.assertIn("Café", exported)
        self.assertNotRegex(exported, r"IMEI|IMSI|ICCID|MAC")

    def test_export_to_state_directory_preserves_authoritative_calendar(self):
        with mock.patch.dict(os.environ, self.env | {"OPOS_CALENDAR_DIR": self.tmp.name}):
            calendar_page.book().add("Private event", date(2026, 11, 10), 15, 0, False, "", (), "none")
            saved_path = Path(self.tmp.name) / "calendar.ics"
            before = saved_path.read_bytes()
            status, _snapshot = calendar_page._export()
            self.assertEqual(status, 200)
            self.assertEqual(saved_path.read_bytes(), before)
            self.assertTrue((Path(self.tmp.name) / "calendar-export.ics").is_file())

    def test_export_replaces_symlink_without_truncating_its_target(self):
        folder = Path(self.tmp.name) / "export"
        folder.mkdir()
        target = Path(self.tmp.name) / "keep.txt"
        target.write_text("keep this", encoding="utf-8")
        link = folder / "calendar-export.ics"
        link.symlink_to(target)
        with mock.patch.dict(os.environ, self.env | {"OPOS_CALENDAR_DIR": str(folder)}):
            calendar_page.book().add("Private event", date(2026, 11, 10), 15, 0, False, "", (), "none")
            status, _snapshot = calendar_page._export()
            self.assertEqual(status, 200)
        self.assertFalse(link.is_symlink())
        self.assertIn("Private event", link.read_text(encoding="utf-8"))
        self.assertEqual(target.read_text(encoding="utf-8"), "keep this")

    def test_import_reports_when_an_existing_uid_is_updated(self):
        state = Path(self.env["OPOS_STATE_DIR"])
        (state / "calendar.ics").write_text(ICS.replace("Café", "Local edit"), encoding="utf-8")
        folder = Path(self.env["OPOS_CALENDAR_DIR"])
        folder.mkdir()
        updated = ICS.replace("Café", "Imported update").replace("180000Z", "150000Z").replace("190000Z", "160000Z")
        conflicting = ICS.replace("Café", "Later conflict").replace("180000Z", "170000Z").replace("190000Z", "180000Z")
        (folder / "a.ics").write_text(updated, encoding="utf-8")
        (folder / "b.ics").write_text(conflicting, encoding="utf-8")
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, raw = post(server, "/api/calendar", {"action": "import"}, token)
        snap = json.loads(raw)
        self.assertEqual(code, 200, raw)
        self.assertEqual(snap["events"][0]["title"], "Imported update")
        self.assertEqual(snap["events"][0]["time"], "15:00")
        self.assertIn("Imported 0, updated 1.", snap["file_line"])
        self.assertIn("1 UID conflicts; first valid file kept.", snap["file_line"])

    def test_import_uses_first_valid_file_when_an_earlier_file_is_malformed(self):
        folder = Path(self.env["OPOS_CALENDAR_DIR"])
        folder.mkdir()
        first_valid = ICS.replace("Café", "First valid")
        second_valid = ICS.replace("Café", "Second valid")
        (folder / "a.ics").write_text(ICS.rsplit("END:VCALENDAR", 1)[0], encoding="utf-8")
        (folder / "b.ics").write_text(first_valid, encoding="utf-8")
        (folder / "c.ics").write_text(second_valid, encoding="utf-8")
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, raw = post(server, "/api/calendar", {"action": "import"}, token)
        snap = json.loads(raw)
        self.assertEqual(code, 200, raw)
        self.assertEqual(snap["events"][0]["title"], "First valid")
        self.assertIn("1 UID conflicts; first valid file kept.", snap["file_line"])
        self.assertIn("1 fields skipped.", snap["file_line"])

    def test_import_skips_files_over_the_saved_calendar_size_limit(self):
        folder = Path(self.env["OPOS_CALENDAR_DIR"])
        folder.mkdir()
        (folder / "oversized.ics").write_bytes(b"X" * (calendar_page.MAX_JSON + 1))
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, raw = post(server, "/api/calendar", {"action": "import"}, token)
        snap = json.loads(raw)
        self.assertEqual(code, 200, raw)
        self.assertEqual(snap["events"], [])
        self.assertIn("1 fields skipped.", snap["file_line"])

    def test_import_at_capacity_continues_updates_and_does_not_reserve_rejected_uids(self):
        zone = calendar_page.calendar_ics.ZoneInfo("UTC")
        start = calendar_page.calendar_ics.datetime(2026, 11, 10, 18, tzinfo=zone)
        items = [
            calendar_page.calendar_ics.Item(
                f"uid-{n}",
                f"Event {n}",
                start,
                start + calendar_page.calendar_ics.timedelta(hours=1),
                False,
                "",
                (),
                "none",
                (),
            )
            for n in range(calendar_page.calendar_ics.MAX_EVENTS)
        ]
        state = Path(self.env["OPOS_STATE_DIR"])
        state.mkdir(parents=True, exist_ok=True)
        (state / "calendar.ics").write_text(calendar_page.calendar_ics.emit(items), encoding="utf-8")

        def event(uid, title):
            return (
                "BEGIN:VEVENT\n"
                f"UID:{uid}\nSUMMARY:{title}\nDTSTART:20261110T180000Z\n"
                "DTEND:20261110T190000Z\nEND:VEVENT\n"
            )

        folder = Path(self.env["OPOS_CALENDAR_DIR"])
        folder.mkdir()
        (folder / "a.ics").write_text(
            "BEGIN:VCALENDAR\n"
            + event("rejected", "Rejected")
            + event("uid-0", "Updated existing")
            + "END:VCALENDAR\n",
            encoding="utf-8",
        )
        (folder / "b.ics").write_text(
            "BEGIN:VCALENDAR\n" + event("rejected", "Second rejected copy") + "END:VCALENDAR\n",
            encoding="utf-8",
        )
        with running(self.env) as server:
            token = server.RequestHandlerClass.token
            code, raw = post(server, "/api/calendar", {"action": "import"}, token)
        snap = json.loads(raw)
        self.assertEqual(code, 200, raw)
        self.assertEqual(len(snap["events"]), calendar_page.calendar_ics.MAX_EVENTS)
        self.assertEqual(snap["events"][0]["title"], "Updated existing")
        self.assertNotIn("UID conflicts", snap["file_line"])
        self.assertIn("2 events skipped because the calendar is full.", snap["file_line"])

    def test_tick_is_refused_without_the_test_hook_and_the_main_page_does_not_grow(self):
        before = page()
        env = dict(self.env, OPOS_CALENDAR_TEST="0")
        with running(env) as server:
            token = server.RequestHandlerClass.token
            code, _raw = post(server, "/api/calendar", {"action": "tick", "now": WHEN}, token)
        self.assertEqual(code, 403)
        with mock.patch.dict(os.environ, {"OPOS_APPS": "calendar"}):
            self.assertEqual(page(), before)
        served = served_home_page({"OPOS_APPS": "calendar"})
        self.assertLessEqual(len(served), WAVE_GATE)
        self.assertIn(b"/apps-home.js", served)
        self.assertNotIn(b"Add event", served)

    def test_a_broken_calendar_leaves_the_front_page(self):
        app = apps.by_id("calendar")
        original = app.render

        def boom(*_a, **_k):
            raise RuntimeError("broken calendar")

        app.render = boom
        try:
            with running(self.env) as server:
                status, body = get(server, "/calendar")
                front, home = get(server, "/")
        finally:
            app.render = original
        self.assertEqual(status, 500)
        self.assertIn(b"This app could not open", body)
        self.assertIn(b'id="home"', body)
        self.assertNotIn(b"broken calendar", body)
        self.assertEqual(front, 200)
        self.assertIn(b">Phone<", home)

    def test_the_helper_cannot_write_events_and_the_page_opens_no_socket(self):
        for name in ("assist.py", "advisor.py", "muse.py", "home.py"):
            text = (ROOT / "src/opos" / name).read_text(encoding="utf-8")
            self.assertNotIn("calendar_page", text)
            self.assertNotIn("calendar.ics", text)
        before = set(web.Phone().state())
        with mock.patch.dict(os.environ, {"OPOS_APPS": "calendar", "OPOS_STATE_DIR": self.tmp.name}):
            after = set(web.Phone().state())
            self.assertEqual(before, after)

            def refuse(*_a, **_k):
                raise AssertionError("connect")

            with mock.patch.object(socket.socket, "connect", refuse), mock.patch("socket.create_connection", refuse):
                calendar_page.render("tok", "nonce")
                calendar_page.snapshot()


if __name__ == "__main__":
    unittest.main()
