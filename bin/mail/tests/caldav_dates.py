"""Standard calendar dates, recurrence exceptions and uneditable range updates."""

import datetime as dt
import importlib.util
from pathlib import Path

from icalendar import Calendar

path = Path(__file__).resolve().parents[1] / "src/features/calendar/dav/events.py"
spec = importlib.util.spec_from_file_location("gds_calendar_events", path)
events = importlib.util.module_from_spec(spec)
spec.loader.exec_module(events)
expand = events.occurrences
events.occurrences = lambda cal: expand(cal, dt.datetime(2026, 3, 1, tzinfo=dt.UTC))
raw = """BEGIN:VCALENDAR
VERSION:2.0
PRODID:-//peer//EN
BEGIN:VEVENT
UID:new-york
DTSTAMP:20260301T120000Z
DTSTART;TZID=America/New_York:20260307T090000
DTEND;TZID=America/New_York:20260307T100000
RRULE:FREQ=DAILY;COUNT=3
SUMMARY:Studio
END:VEVENT
END:VCALENDAR
""".replace("\n", "\r\n")
rows = events.items(raw, "/x.ics", '"v1"')
a, b, c = rows
assert a["start"].endswith("-05:00") and b["start"].endswith("-04:00")
assert a["rid"].endswith("14:00:00+00:00") and b["rid"].endswith("13:00:00+00:00")
move = dict(b, action="move", value="2026-03-08T15:00:00-04:00")
changed = events.edit(raw, move)
override = Calendar.from_ical(changed).walk("VEVENT")[1]
assert override["RECURRENCE-ID"].params["TZID"] == "America/New_York"
assert override.decoded("RECURRENCE-ID").hour == 9 and override.start.hour == 15
assert [r["start"] for r in events.items(changed, "/x.ics", '"v2"')] == [
    a["start"],
    move["value"],
    c["start"],
]
ranged = changed.replace(b"RECURRENCE-ID;", b"RECURRENCE-ID;RANGE=THISANDFUTURE;")
assert not any(r["editable"] for r in events.items(ranged, "/x.ics", '"v3"'))
invited = raw.replace(
    "SUMMARY:Studio", "ATTENDEE:mailto:guest@example.test\r\nSUMMARY:Studio"
)
assert not any(r["editable"] for r in events.items(invited, "/x.ics", '"v4"'))
dates = (
    raw.replace(
        "DTSTART;TZID=America/New_York:20260307T090000", "DTSTART;VALUE=DATE:20260307"
    )
    .replace("DTEND;TZID=America/New_York:20260307T100000", "DTEND;VALUE=DATE:20260308")
    .replace(
        "SUMMARY:Studio",
        "EXDATE;VALUE=DATE:20260308\r\nRDATE;VALUE=DATE:20260312\r\nSUMMARY:Studio",
    )
)
items = sorted(events.items(dates, "/y.ics", '"v1"'), key=events.sort_key)
assert [r["rid"] for r in items] == ["2026-03-07", "2026-03-09", "2026-03-12"]
edited = events.edit(dates, dict(items[-1], action="move", value="2026-03-13"))
assert (
    sorted(events.items(edited, "/y.ics", '"v2"'), key=events.sort_key)[-1]["end"]
    == "2026-03-14"
)
print(
    "Zoned daily series across DST, all-day RDATE and EXDATE, protected attendee and range exceptions passed."
)
