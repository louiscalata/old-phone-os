# SPDX-License-Identifier: GPL-3.0-or-later
import random
import unittest

from opos.vcard import emit, parse


class TestVCard(unittest.TestCase):
    def test_note_backslash_and_semicolon_round_trip(self):
        note = r"C:\new;x"
        people, skipped = parse(emit([{"name": "A", "numbers": [{"number": "+15550100"}], "note": note}]))
        self.assertEqual(skipped, 0)
        self.assertEqual(people[0]["note"], note)

    def test_fn_escaped_semicolon_import(self):
        people, _ = parse("BEGIN:VCARD\nFN:Smith\\; Jo\nTEL:+15550100\nEND:VCARD\n")
        self.assertEqual(people[0]["name"], "Smith; Jo")

    def test_note_escape_import(self):
        people, _ = parse("BEGIN:VCARD\nFN:A\nTEL:+15550100\nNOTE:a\\\\b\\Nc\nEND:VCARD\n")
        self.assertEqual(people[0]["note"], "a\\b\nc")

    def test_n_split_before_unescape(self):
        people, _ = parse("BEGIN:VCARD\nN:Smith\\;Jr;Jo\nTEL:+15550100\nEND:VCARD\n")
        self.assertEqual(people[0]["name"], "Jo Smith;Jr")

    def test_deterministic_emit_parse_round_trips(self):
        rng = random.Random(6350)
        alphabet = "\\; ,nN\n abcXYZ"
        for _ in range(500):
            name = rng.choice(" abcXYZ") + "".join(rng.choice(alphabet) for _ in range(rng.randrange(1, 50))) + "X"
            note = "".join(rng.choice(alphabet) for _ in range(rng.randrange(0, 100)))
            people, skipped = parse(emit([{"name": name, "numbers": [{"number": "+15550100"}], "note": note}]))
            self.assertEqual(skipped, 0)
            self.assertEqual(people[0]["name"], name.replace("\n", " ").strip())
            self.assertEqual(people[0]["note"], note.strip())


class TestVcardNField(unittest.TestCase):
    def test_family_given_order_and_escaped_backslash_before_separator(self):
        people, _ = parse("BEGIN:VCARD\nN:Doe;Jane;;;\nTEL:5551234\nEND:VCARD\n")
        self.assertEqual(people[0]["name"], "Jane Doe")
        people, _ = parse("BEGIN:VCARD\nN:A\\\\;Bo\nTEL:5551234\nEND:VCARD\n")
        self.assertEqual(people[0]["name"], "Bo A\\")


if __name__ == "__main__":
    unittest.main()
