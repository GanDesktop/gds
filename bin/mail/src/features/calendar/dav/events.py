"""Expand a rolling display window and modify only the selected RFC 5545 occurrence."""

import copy
import datetime as dt

from icalendar import Alarm, Calendar
import recurring_ical_events


class CalendarError(ValueError):
    """A fixed, public diagnostic safe to display outside the worker."""


def iso(value):
    return value.isoformat()


def instant(value):
    if not isinstance(value, dt.datetime):
        value = dt.datetime.combine(value, dt.time())
    return int(value.timestamp())


def occurrences(calendar, now=None):
    now = now or dt.datetime.now(dt.UTC)
    for event in calendar.walk("VEVENT"):
        rules = event.get("RRULE", {})
        freq = rules.get("FREQ", [""])[0]
        seconds = {"SECONDLY": 1, "MINUTELY": 60}.get(str(freq).upper())
        if seconds and int(rules.get("COUNT", [5001])[0]) > 5000:
            spacing = seconds * int(rules.get("INTERVAL", [1])[0])
            if spacing < 1 or 91 * 86400 // spacing > 5000:
                raise CalendarError(
                    "This calendar has an unsupported high-frequency series"
                )
    found = recurring_ical_events.of(calendar).between(
        now - dt.timedelta(days=1), now + dt.timedelta(days=90)
    )
    if len(found) > 5000:
        raise CalendarError("Too many calendar occurrences in the next 90 days")
    return [e for e in found if str(e.get("STATUS", "")).upper() != "CANCELLED"]


def display_alarms(event):
    alarms = []
    for alarm in event.walk("VALARM"):
        if str(alarm.get("ACTION", "")).upper() != "DISPLAY" or "TRIGGER" not in alarm:
            continue
        value = alarm.decoded("TRIGGER")
        if isinstance(value, dt.timedelta):
            end = str(alarm["TRIGGER"].params.get("RELATED", "START")).upper() == "END"
            base = event.end if end else event.start
            if not isinstance(base, dt.datetime):
                base = dt.datetime.combine(base, dt.time())
            value = base + value
        if isinstance(value, dt.datetime):
            alarms.append(instant(value))
    return sorted(set(alarms))


def key(event):
    value = event.decoded("RECURRENCE-ID") if "RECURRENCE-ID" in event else event.start
    if isinstance(value, dt.datetime) and value.tzinfo is not None:
        value = value.astimezone(dt.UTC)
    return iso(value)


def sort_key(row):
    return (instant(dt.datetime.fromisoformat(row["start"])), row["title"], row["uid"])


def protected(cal):
    # A shared invitation or a THISANDFUTURE exception can change other people's
    # schedules. Only personal, independently editable occurrence sets are writable here.
    return {
        str(e["UID"])
        for e in cal.walk("VEVENT")
        if "ATTENDEE" in e
        or "ORGANIZER" in e
        or ("RECURRENCE-ID" in e and e["RECURRENCE-ID"].params.get("RANGE"))
    }


def items(raw, href, etag):
    cal = Calendar.from_ical(raw)
    readonly = protected(cal)
    return [
        dict(
            uid=str(e["UID"]),
            rid=key(e),
            title=str(e.get("SUMMARY", "")),
            href=href,
            etag=etag,
            start=iso(e.start),
            end=iso(e.end),
            alarms=display_alarms(e),
            editable=str(e["UID"]) not in readonly,
        )
        for e in occurrences(cal)
    ]


def replace(obj, name, value):
    obj.pop(name, None)
    obj.add(name, value)


def edit(raw, req):
    cal = Calendar.from_ical(raw)
    uid, rid = req["uid"], req["rid"]
    match = next(
        (e for e in occurrences(cal) if str(e["UID"]) == uid and key(e) == rid), None
    )
    if match is None:
        raise CalendarError("Occurrence changed; refresh the calendar")
    series = [e for e in cal.walk("VEVENT") if str(e.get("UID")) == uid]
    if uid in protected(cal):
        raise CalendarError("This series must be edited in the organizer calendar")
    master = next((e for e in series if "RECURRENCE-ID" not in e), None)
    if not master:
        raise CalendarError("Calendar has no series master")
    old = next((e for e in series if "RECURRENCE-ID" in e and key(e) == rid), None)
    recurrent = any(k in master for k in ("RRULE", "RDATE")) or old is not None
    if old is not None:
        target = old
    elif recurrent:
        target = copy.deepcopy(match)
        for name in ("RRULE", "RDATE", "EXDATE", "EXRULE"):
            target.pop(name, None)
        cal.add_component(target)
    else:
        target = master
    action = req["action"]
    if action == "cancel":
        replace(target, "STATUS", "CANCELLED")
        target.subcomponents = [c for c in target.subcomponents if c.name != "VALARM"]
    elif action == "move":
        timed = isinstance(match.start, dt.datetime)
        try:
            moved = (dt.datetime if timed else dt.date).fromisoformat(req["value"])
        except ValueError:
            raise CalendarError("Enter a date or time in the format shown") from None
        if timed and (moved.tzinfo is None) != (match.start.tzinfo is None):
            raise CalendarError(
                "Preserve the time type. Zoned events require an explicit UTC offset"
            )
        if timed and match.start.tzinfo:
            moved = moved.astimezone(match.start.tzinfo)
        replace(target, "DTSTART", moved)
        target.pop("DURATION", None)
        replace(target, "DTEND", moved + (match.end - match.start))
    elif action == "alarm":
        try:
            minutes = int(req["value"])
        except ValueError:
            raise CalendarError("Enter 0–10080 minutes before the event") from None
        if not 0 <= minutes <= 10080:
            raise CalendarError("Enter 0–10080 minutes before the event")
        target.subcomponents = [
            c
            for c in target.subcomponents
            if c.name != "VALARM" or str(c.get("ACTION", "")).upper() != "DISPLAY"
        ]
        alarm = Alarm()
        alarm.add("action", "DISPLAY")
        alarm.add("description", str(target.get("SUMMARY", "Calendar")))
        alarm.add("trigger", -dt.timedelta(minutes=minutes))
        target.add_component(alarm)
    else:
        raise CalendarError("Unknown calendar edit")
    replace(target, "SEQUENCE", max(int(e.get("SEQUENCE", 0)) for e in series) + 1)
    replace(target, "DTSTAMP", dt.datetime.now(dt.UTC))
    return cal.to_ical()
