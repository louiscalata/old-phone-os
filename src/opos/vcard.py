# SPDX-License-Identifier: GPL-3.0-or-later
"""A small vCard 3.0 reader and writer. FN, N, TEL and NOTE are kept. Other fields are counted and skipped."""

import re

from opos.essentials import normalize_number

MAX_NUMBERS = 4

_UNFOLD = re.compile(r"\r?\n[ \t]")
_LABELS = {"cell": "Mobile", "mobile": "Mobile", "home": "Home", "work": "Work"}


def _unfold(text):
    return _UNFOLD.sub("", text.replace("\r\n", "\n").replace("\r", "\n"))


def _split_unescaped(value):
    parts, buf, i = [], [], 0
    while i < len(value):
        if value[i] == "\\" and i + 1 < len(value):
            buf.append(value[i : i + 2])
            i += 2
        elif value[i] == ";":
            parts.append("".join(buf))
            buf = []
            i += 1
        else:
            buf.append(value[i])
            i += 1
    parts.append("".join(buf))
    return parts


def _n_name(value):
    # Semicolons delimit N components only when unescaped.
    bits = [_unescape_text(part).strip().replace("\n", " ") for part in _split_unescaped(value)]
    return " ".join(reversed([bit for bit in bits if bit][:2]))[:80]


def _label(params):
    for part in params:
        key, _, value = part.partition("=")
        if key.upper() in ("TYPE", "TEL"):
            for word in value.replace(",", ";").split(";"):
                found = _LABELS.get(word.strip().lower())
                if found:
                    return found
        found = _LABELS.get(part.strip().lower())
        if found:
            return found
    return "Mobile"


def _escape_text(value):
    """Escape an RFC 6350 text value for a vCard property."""
    return str(value).replace("\\", "\\\\").replace(";", "\\;").replace(",", "\\,").replace("\n", "\\n")


def _unescape_text(value):
    """Decode supported RFC 6350 text escapes in one left-to-right pass."""
    result = []
    index = 0
    while index < len(value):
        char = value[index]
        if char == "\\" and index + 1 < len(value):
            following = value[index + 1]
            decoded = {"\\": "\\", ";": ";", ",": ",", "n": "\n", "N": "\n"}.get(following)
            if decoded is not None:
                result.append(decoded)
            else:
                result.extend((char, following))
            index += 2
        else:
            result.append(char)
            index += 1
    return "".join(result)


def parse(text):
    """(people, skipped). people is a list of {name, numbers, note}. skipped counts ignored fields."""
    people = []
    skipped = 0
    current = None

    def finish():
        nonlocal current
        if current and current.get("name") and current.get("numbers"):
            people.append(current)
        current = None

    for raw in _unfold(text).split("\n"):
        line = raw.strip()
        if not line:
            continue
        if line.upper() == "BEGIN:VCARD":
            finish()
            current = {"name": "", "numbers": [], "note": ""}
            continue
        if line.upper() == "END:VCARD":
            finish()
            continue
        if current is None or ":" not in line:
            continue
        left, _, value = line.partition(":")
        name, *params = left.split(";")
        key = name.upper()
        value = value.strip()
        if key == "N":
            current["name"] = current["name"] or _n_name(value)
            continue
        value = _unescape_text(value).strip()
        if key == "FN" and value:
            current["name"] = value.replace("\n", " ")[:80]
        elif key == "TEL":
            try:
                number = normalize_number(value)
            except ValueError:
                skipped += 1
                continue
            if len(current["numbers"]) < MAX_NUMBERS:
                current["numbers"].append({"number": number, "label": _label(params)})
            else:
                skipped += 1
        elif key == "NOTE":
            current["note"] = value[:200]
        elif key not in ("BEGIN", "END", "VERSION"):
            skipped += 1
    finish()
    return people, skipped


def emit(people):
    """vCard 3.0 text for people with name and numbers."""
    lines = []
    for person in people:
        numbers = person.get("numbers") or []
        if not person.get("name") or not numbers:
            continue
        lines.append("BEGIN:VCARD")
        lines.append("VERSION:3.0")
        lines.append("FN:" + _escape_text(str(person["name"])[:80]))
        for item in numbers:
            kind = {"Mobile": "CELL", "Home": "HOME", "Work": "WORK"}.get(item.get("label") or "Mobile", "CELL")
            lines.append("TEL;TYPE=%s:%s" % (kind, item["number"]))
        if person.get("note"):
            lines.append("NOTE:" + _escape_text(str(person["note"])[:200]))
        lines.append("END:VCARD")
    return "\n".join(lines) + ("\n" if lines else "")
