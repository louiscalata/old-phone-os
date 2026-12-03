# SPDX-License-Identifier: GPL-3.0-or-later
"""Calendar file: ICS round trip, weekly and daily repeat across a clock change, and reminder hand-off."""

import tempfile
import unittest
from datetime import UTC, datetime, timedelta
from pathlib import Path
from zoneinfo import ZoneInfo

from opos import alarms, calendar_ics
from opos.home import is_quiet

NY = ZoneInfo("America/New_York")
UTC = UTC

ROUND = """BEGIN:VCALENDAR\r
VERSION:2.0\r
BEGIN:VEVENT\r
UID:kitchen1\r
SUMMARY:Tea\\, cake and a fol\r
 ded line\r
DTSTART:20261110T150000Z\r
DTEND:20261110T160000Z\r
RRULE:FREQ=WEEKLY;BYDAY=MO,WE\r
BEGIN:VALARM\r
ACTION:DISPLAY\r
TRIGGER:-PT10M\r
END:VALARM\r
END:VEVENT\r
BEGIN:VEVENT\r
UID:cafe1\r
SUMMARY:Café\r
DTSTART;VALUE=DATE:20261112\r
DTEND;VALUE=DATE:20261113\r
RRULE:FREQ=DAILY\r
END:VEVENT\r
END:VCALENDAR\r
"""


class CalendarFile(unittest.TestCase):
    def test_truncated_calendar_is_rejected(self):
        for suffix in (
            "END:VEVENT\n",
            "",
        ):
            with self.subTest(suffix=suffix):
                text = (
                    "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:truncated\nSUMMARY:Truncated\n"
                    "DTSTART:20261110T150000Z\n" + suffix
                )
                with self.assertRaises(ValueError):
                    calendar_ics.parse(text, UTC)

    def test_malformed_component_nesting_is_rejected(self):
        malformed = (
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:nested\nSUMMARY:First\n"
            "DTSTART:20261110T150000Z\nBEGIN:VEVENT\nEND:VEVENT\nEND:VEVENT\nEND:VCALENDAR\n",
            "BEGIN:VCALENDAR\nBEGIN:VALARM\nEND:VALARM\nEND:VCALENDAR\n",
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:alarm\nSUMMARY:Alarm\n"
            "DTSTART:20261110T150000Z\nBEGIN:VALARM\nACTION:DISPLAY\n"
            "TRIGGER:-PT10M\nEND:VEVENT\nEND:VALARM\nEND:VCALENDAR\n",
        )
        for text in malformed:
            with self.subTest(text=text):
                with self.assertRaises(ValueError):
                    calendar_ics.parse(text, UTC)

    def test_export_folds_utf8_lines_and_drops_unsafe_acknowledgements(self):
        start = datetime(2026, 11, 10, 15, 0, tzinfo=UTC)
        escaped_title = "x" * 66 + ";tail"
        item = calendar_ics.Item(
            "safe-id",
            "é" * 80,
            start,
            start + timedelta(hours=1),
            False,
            "",
            (),
            "none",
            ("safe-id@20261110T150000Z", "unsafe\r\nBEGIN:VEVENT"),
        )
        escaped = calendar_ics.Item(
            "escaped-id", escaped_title, start, start + timedelta(hours=1), False, "", (), "none", ()
        )
        text = calendar_ics.emit([item, escaped], ["é" * 80])
        self.assertNotIn("unsafe\r\nBEGIN:VEVENT", text)
        self.assertIn("X-OPOS-ACK:safe-id@20261110T150000Z", text)
        self.assertTrue(all(len(line.encode("utf-8")) <= 75 for line in text.splitlines()))
        imported, _notices, skipped = calendar_ics.parse(text, UTC)
        self.assertEqual(skipped, 0)
        self.assertEqual(imported[1].title, escaped_title)

    def test_round_trip_keeps_the_fields_and_joins_a_folded_line(self):
        items, notices, skipped = calendar_ics.parse(ROUND, UTC)
        self.assertEqual(skipped, 0)
        self.assertEqual(notices, [])
        self.assertEqual(items[0].title, "Tea, cake and a folded line")
        self.assertEqual(items[0].rule, "weekly")
        self.assertEqual(items[0].days, (0, 2))
        self.assertEqual(items[0].reminder, "10min")
        self.assertEqual(items[0].start, datetime(2026, 11, 10, 15, 0, tzinfo=UTC))
        self.assertEqual(items[1].title, "Café")
        self.assertTrue(items[1].all_day)
        self.assertEqual(items[1].rule, "daily")
        again, _notes, extra = calendar_ics.parse(calendar_ics.emit(items), UTC)
        self.assertEqual(extra, 0)
        self.assertEqual(
            [(row.uid, row.title, row.start, row.rule, row.days, row.reminder, row.all_day) for row in again],
            [(row.uid, row.title, row.start, row.rule, row.days, row.reminder, row.all_day) for row in items],
        )

    def test_a_monthly_rule_is_skipped_and_the_event_happens_once(self):
        text = "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:once1\nSUMMARY:Once\nDTSTART:20261110T150000Z\nRRULE:FREQ=MONTHLY\nEND:VEVENT\nEND:VCALENDAR\n"
        items, _notes, skipped = calendar_ics.parse(text, UTC)
        self.assertEqual(skipped, 1)
        self.assertEqual(items[0].rule, "")

    def test_unsupported_rrule_parts_are_skipped_instead_of_partly_applied(self):
        text = (
            "BEGIN:VCALENDAR\n"
            "BEGIN:VEVENT\nUID:count\nSUMMARY:Count\nDTSTART:20261110T150000Z\n"
            "RRULE:FREQ=DAILY;COUNT=3\nEND:VEVENT\n"
            "BEGIN:VEVENT\nUID:until\nSUMMARY:Until\nDTSTART:20261110T160000Z\n"
            "RRULE:FREQ=WEEKLY;BYDAY=MO;UNTIL=20261201T000000Z\nEND:VEVENT\n"
            "END:VCALENDAR\n"
        )
        items, _notices, skipped = calendar_ics.parse(text, UTC)
        self.assertEqual(skipped, 2)
        self.assertEqual([item.rule for item in items], ["", ""])
        future = datetime(2026, 11, 13, tzinfo=UTC)
        self.assertEqual(calendar_ics.occurrences(items[0], future, future + timedelta(days=3)), [])

    def test_generated_uids_use_the_full_uuid(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        item = calendar_ics.Book(tmp.name, UTC).add(
            "Unique", datetime(2026, 11, 10, tzinfo=UTC).date(), 15, 0, False, "", (), "none"
        )
        self.assertEqual(len(item.uid), 32)

    def test_unknown_timezone_is_skipped_during_import(self):
        text = (
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:bad-zone\nSUMMARY:Bad zone\n"
            "DTSTART;TZID=NoSuch/Zone:20261110T150000\n"
            "DTEND;TZID=NoSuch/Zone:20261110T160000\nEND:VEVENT\nEND:VCALENDAR\n"
        )
        items, _notices, skipped = calendar_ics.parse(text, UTC)
        self.assertEqual(items, [])
        self.assertEqual(skipped, 1)

    def test_duplicate_uids_are_skipped_during_import(self):
        text = (
            "BEGIN:VCALENDAR\n"
            "BEGIN:VEVENT\nUID:shared\nSUMMARY:First\nDTSTART:20261110T150000Z\nEND:VEVENT\n"
            "BEGIN:VEVENT\nUID:shared\nSUMMARY:Second\nDTSTART:20261111T150000Z\nEND:VEVENT\n"
            "END:VCALENDAR\n"
        )
        items, _notices, skipped = calendar_ics.parse(text, UTC)
        self.assertEqual(skipped, 1)
        self.assertEqual([item.title for item in items], ["First"])

    def test_daily_skips_the_spring_gap_and_rings_the_fall_back_hour_once(self):
        start = datetime(2026, 3, 6, 2, 30, tzinfo=NY)
        item = calendar_ics.Item("gap", "Gap", start, start + timedelta(hours=1), False, "daily", (), "none", ())
        window_start = datetime(2026, 3, 6, 0, 0, tzinfo=NY)
        window_end = datetime(2026, 3, 10, 12, 0, tzinfo=NY)
        days = [when.date().isoformat() for when in calendar_ics.occurrences(item, window_start, window_end)]
        self.assertEqual(days, ["2026-03-06", "2026-03-07", "2026-03-09", "2026-03-10"])
        fall = calendar_ics.Item(
            "fall",
            "Fall",
            datetime(2026, 10, 31, 1, 30, tzinfo=NY),
            datetime(2026, 10, 31, 2, 30, tzinfo=NY),
            False,
            "daily",
            (),
            "none",
            (),
        )
        found = calendar_ics.occurrences(
            fall, datetime(2026, 10, 31, 0, 0, tzinfo=NY), datetime(2026, 11, 2, 12, 0, tzinfo=NY)
        )
        november = [when for when in found if when.date().isoformat() == "2026-11-01"]
        self.assertEqual(len(november), 1)
        self.assertEqual(november[0].fold, 0)
        self.assertEqual(november[0].hour, 1)

    def test_daily_recurrence_preserves_dtstart_seconds(self):
        text = (
            "BEGIN:VCALENDAR\nBEGIN:VEVENT\nUID:seconds\nSUMMARY:Seconds\n"
            "DTSTART:20261110T150030Z\nDTEND:20261110T160030Z\n"
            "RRULE:FREQ=DAILY\nEND:VEVENT\nEND:VCALENDAR\n"
        )
        items, _notices, skipped = calendar_ics.parse(text, UTC)
        self.assertEqual(skipped, 0)
        item = items[0]
        start = datetime(2026, 11, 10, 15, 0, 20, tzinfo=UTC)
        found = calendar_ics.occurrences(item, start, start + timedelta(days=2, minutes=1))
        self.assertEqual(
            found,
            [
                datetime(2026, 11, 10, 15, 0, 30, tzinfo=UTC),
                datetime(2026, 11, 11, 15, 0, 30, tzinfo=UTC),
                datetime(2026, 11, 12, 15, 0, 30, tzinfo=UTC),
            ],
        )
        after = datetime(2026, 11, 10, 15, 0, 40, tzinfo=UTC)
        later = calendar_ics.occurrences(item, after, after + timedelta(days=1))
        self.assertEqual(later, [datetime(2026, 11, 11, 15, 0, 30, tzinfo=UTC)])
        before_seconds = datetime(2026, 11, 10, 15, 0, 29, tzinfo=UTC)
        self.assertEqual(
            calendar_ics.occurrences(item, before_seconds, before_seconds + timedelta(minutes=1)),
            [datetime(2026, 11, 10, 15, 0, 30, tzinfo=UTC)],
        )
        self.assertEqual(calendar_ics.next_lock([item], before_seconds, True), "Next: 15:00")

    def test_handoff_uses_elapsed_time_across_fall_back(self):
        start = datetime(2026, 11, 1, 1, 40, tzinfo=NY, fold=0)
        item = calendar_ics.Item("dst", "DST", start, start + timedelta(hours=1), False, "", (), "10min", ())
        now = datetime(2026, 11, 1, 1, 31, tzinfo=NY, fold=1)
        event = calendar_ics.handoff(item, start, now, True)
        self.assertIsNotNone(event)
        self.assertEqual(event.kind, "missed")

    def test_handoff_uses_the_alarm_grace_and_writes_nothing(self):
        start = datetime(2026, 11, 10, 15, 0, tzinfo=UTC)
        item = calendar_ics.Item("kitchen", "Kitchen", start, start + timedelta(hours=1), False, "", (), "10min", ())
        fire = start - timedelta(minutes=10)
        ring = calendar_ics.handoff(item, start, fire + timedelta(seconds=30), True)
        self.assertIsInstance(ring, alarms.Event)
        self.assertEqual(ring.kind, "ring")
        self.assertEqual(ring.text, "Reminder: 15:00")
        self.assertNotIn("Kitchen", ring.text)
        self.assertIsNone(calendar_ics.handoff(item, start, fire - timedelta(minutes=1), True))
        self.assertIsNone(calendar_ics.handoff(item, start, fire + timedelta(seconds=30), False))
        missed = calendar_ics.handoff(item, start, fire + timedelta(minutes=11), True)
        self.assertEqual(missed.kind, "missed")
        self.assertEqual(missed.text, "Missed 15:00")
        self.assertLessEqual(alarms.GRACE, timedelta(minutes=10))
        self.assertFalse(Path("alarms.json").exists())

    def test_a_bad_file_is_moved_aside_and_a_missed_reminder_is_kept_once(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        (root / "calendar.ics").write_text("this is not a calendar", encoding="utf-8")
        book = calendar_ics.Book(root, UTC)
        self.assertEqual(book.events, [])
        self.assertIn("could not be read", book.recovered)
        self.assertFalse((root / "calendar.ics").exists())
        self.assertTrue(any(name.startswith("calendar.ics.bad-") for name in (path.name for path in root.iterdir())))
        day = datetime(2026, 11, 10, tzinfo=UTC).date()
        book.add("Kitchen", day, 15, 0, False, "", (), "10min")
        now = datetime(2026, 11, 10, 15, 1, tzinfo=UTC)
        missed = book.tick(now, True)
        self.assertEqual([event.text for event in missed], ["Missed 15:00"])
        self.assertEqual(book.tick(now, True), [])
        self.assertTrue(is_quiet([event.text for event in missed]))
        self.assertFalse((root / "alarms.json").exists())
        text = (root / "calendar.ics").read_text(encoding="utf-8")
        self.assertNotIn("Kitchen", "\n".join(line for line in text.splitlines() if line.startswith("X-OPOS-NOTICE")))

    def test_tick_records_all_missed_reminders_found_in_one_scan(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        book = calendar_ics.Book(tmp.name, UTC)
        day = datetime(2026, 11, 10, tzinfo=UTC).date()
        for title in ("First", "Second", "Third"):
            book.add(title, day, 15, 0, False, "", (), "10min")
        now = datetime(2026, 11, 10, 15, 11, tzinfo=UTC)

        missed = book.tick(now)

        self.assertEqual(len(missed), 3)
        self.assertEqual([event.kind for event in missed], ["missed"] * 3)
        self.assertEqual(len(book.notices), 3)
        self.assertEqual(book.tick(now), [])

    def test_recurring_dismissals_keep_only_the_latest_acknowledgement(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        book = calendar_ics.Book(tmp.name, UTC)
        first_day = datetime(2026, 11, 10, tzinfo=UTC).date()
        book.add("Daily", first_day, 15, 0, False, "daily", (), "10min")
        for offset in range(10):
            now = datetime(2026, 11, 10 + offset, 14, 51, tzinfo=UTC)
            due = book.due(now)
            self.assertIsNotNone(due)
            book.dismiss(calendar_ics.ack_key(due.id, due.at), now)
            self.assertIsNone(book.due(now), "a dismissed occurrence does not ring twice")
        self.assertEqual(len(book.events[0].ack), calendar_ics.MAX_ACKS)
        rollback = datetime(2026, 11, 15, 14, 51, tzinfo=UTC)
        self.assertIsNone(book.due(rollback), "recent acknowledgements survive a clock rollback")
        saved = (Path(tmp.name) / "calendar.ics").read_text(encoding="utf-8")
        self.assertEqual(saved.count("X-OPOS-ACK:"), calendar_ics.MAX_ACKS)

        imported = "".join(f"X-OPOS-ACK:imported-{n}@20261119T144000Z\r\n" for n in range(10))
        many = saved.replace(
            "END:VEVENT",
            imported + "END:VEVENT",
        )
        items, _notices, skipped = calendar_ics.parse(many, UTC)
        self.assertEqual(skipped, 0)
        self.assertEqual(len(items[0].ack), calendar_ics.MAX_ACKS)
        self.assertEqual(items[0].ack[-1], "imported-9@20261119T144000Z")

    def test_the_lock_line_has_the_time_and_not_the_title(self):
        start = datetime(2026, 11, 10, 15, 0, tzinfo=UTC)
        item = calendar_ics.Item("secret", "Secret Lunch", start, start + timedelta(hours=1), False, "", (), "none", ())
        now = datetime(2026, 11, 10, 12, 0, tzinfo=UTC)
        self.assertEqual(calendar_ics.next_lock([item], now, True), "Next: 15:00")
        self.assertNotIn("Secret", calendar_ics.next_lock([item], now, True))
        self.assertEqual(calendar_ics.next_lock([item], now, False), "")
        groups = calendar_ics.agenda([item], now)
        self.assertEqual(groups["today"][0]["title"], "Secret Lunch")
        self.assertEqual(groups["tomorrow"], [])

    def test_add_refuses_a_full_book_and_a_minute_that_does_not_exist(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        book = calendar_ics.Book(tmp.name, NY)
        day = datetime(2026, 3, 8, tzinfo=NY).date()
        with self.assertRaises(ValueError):
            book.add("Gap", day, 2, 30, False, "", (), "none")
        plain = datetime(2026, 11, 10, tzinfo=NY).date()
        for number in range(calendar_ics.MAX_EVENTS):
            book.add(f"Item {number}", plain, 9, 0, False, "", (), "none")
        with self.assertRaises(ValueError):
            book.add("One more", plain, 9, 0, False, "", (), "none")


if __name__ == "__main__":
    unittest.main()
