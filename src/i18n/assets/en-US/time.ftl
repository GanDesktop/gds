## Timestamp presentation shared by every GDS application.

time-placeholder = —
time-epoch = Unix epoch
time-just-now = Just now
time-minutes-ago = { $count ->
    [one] { $count } minute ago
   *[other] { $count } minutes ago
    }
time-today = Today { $time }
time-yesterday = Yesterday { $time }
time-days-ago = { $count ->
    [one] { $count } day ago
   *[other] { $count } days ago
    }
time-weeks-ago = { $count ->
    [one] { $count } week ago
   *[other] { $count } weeks ago
    }
time-months-ago = { $count ->
    [one] { $count } month ago
   *[other] { $count } months ago
    }
time-years-ago = { $count ->
    [one] { $count } year ago
   *[other] { $count } years ago
    }

## Calendar & datetime picker labels shared by DatePickerField, TimePickerField, and MiniCalendar.

datetime-month-full-1 = January
datetime-month-full-2 = February
datetime-month-full-3 = March
datetime-month-full-4 = April
datetime-month-full-5 = May
datetime-month-full-6 = June
datetime-month-full-7 = July
datetime-month-full-8 = August
datetime-month-full-9 = September
datetime-month-full-10 = October
datetime-month-full-11 = November
datetime-month-full-12 = December

datetime-month-short-1 = Jan
datetime-month-short-2 = Feb
datetime-month-short-3 = Mar
datetime-month-short-4 = Apr
datetime-month-short-5 = May
datetime-month-short-6 = Jun
datetime-month-short-7 = Jul
datetime-month-short-8 = Aug
datetime-month-short-9 = Sep
datetime-month-short-10 = Oct
datetime-month-short-11 = Nov
datetime-month-short-12 = Dec

datetime-weekday-short-mon = Mon
datetime-weekday-short-tue = Tue
datetime-weekday-short-wed = Wed
datetime-weekday-short-thu = Thu
datetime-weekday-short-fri = Fri
datetime-weekday-short-sat = Sat
datetime-weekday-short-sun = Sun

datetime-weekday-initial-mon = Mo
datetime-weekday-initial-tue = Tu
datetime-weekday-initial-wed = We
datetime-weekday-initial-thu = Th
datetime-weekday-initial-fri = Fr
datetime-weekday-initial-sat = Sa
datetime-weekday-initial-sun = Su

datetime-date-display = { $weekday }, { $month } { $day }, { $year }
datetime-month-year = { $month } { $year }
datetime-year-label = { $year }
datetime-duration-minutes = { $minutes } min
datetime-duration-hours = { $hours ->
    [one] { $hours } hr
   *[other] { $hours } hrs
    }
datetime-duration-half-hours = { $hours }.5 hrs
datetime-duration-hours-minutes = { $hours }h { $minutes }m
