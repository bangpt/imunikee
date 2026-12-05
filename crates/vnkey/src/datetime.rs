//! Date and time for dynamic placeholders: `{Now:yyyy-MM-dd HH:mm}` with
//! .NET-style custom format codes, which many users already know from Excel.
//!
//! The crate does not read the OS clock zone itself: the caller supplies the
//! local time (see `Engine::set_clock`); `utc_now` is the portable fallback.

use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    /// 1..=31
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
    /// 0 = Sunday .. 6 = Saturday
    pub weekday: u32,
}

/// The current time in UTC (no time zone database needed).
pub fn utc_now() -> LocalTime {
    let d = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = d.as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    LocalTime {
        year,
        month,
        day,
        hour: rem / 3600,
        minute: rem / 60 % 60,
        second: rem % 60,
        millis: d.subsec_millis(),
        weekday: (days + 4).rem_euclid(7) as u32, // 1970-01-01 was a Thursday
    }
}

/// Days since 1970-01-01 to (year, month, day) (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m, d)
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
// Vietnamese names as Windows' vi-VN culture writes them.
const MONTHS_VI: [&str; 12] = [
    "Tháng Một", "Tháng Hai", "Tháng Ba", "Tháng Tư", "Tháng Năm", "Tháng Sáu", "Tháng Bảy", "Tháng Tám",
    "Tháng Chín", "Tháng Mười", "Tháng Mười Một", "Tháng Mười Hai",
];
const DAYS_VI: [&str; 7] = ["Chủ Nhật", "Thứ Hai", "Thứ Ba", "Thứ Tư", "Thứ Năm", "Thứ Sáu", "Thứ Bảy"];
const DAYS_VI_SHORT: [&str; 7] = ["CN", "T2", "T3", "T4", "T5", "T6", "T7"];

/// Language of day and month names and of AM/PM.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Vi,
}

impl Lang {
    /// `en` or `vi` (as written after `|` in `{Now:format|vi}`).
    pub fn parse(s: &str) -> Option<Lang> {
        match s.trim().to_ascii_lowercase().as_str() {
            "en" => Some(Lang::En),
            "vi" => Some(Lang::Vi),
            _ => None,
        }
    }
}

/// Days since 1970-01-01 of a calendar date (Howard Hinnant's algorithm).
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        4 | 6 | 9 | 11 => 30,
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

impl LocalTime {
    /// This time moved by `n` units: `y` years, `M` months, `w` weeks, `d`
    /// days, `h` hours, `m` minutes, `s` seconds. Moving by months keeps
    /// the day where it can (Jan 31 + 1M = Feb 28/29), as .NET does.
    pub fn shifted(&self, n: i64, unit: char) -> Option<LocalTime> {
        let mut t = *self;
        match unit {
            'y' | 'M' => {
                let months = if unit == 'y' { n * 12 } else { n };
                let total = i64::from(t.year) * 12 + i64::from(t.month) - 1 + months;
                t.year = i32::try_from(total.div_euclid(12)).ok()?;
                t.month = total.rem_euclid(12) as u32 + 1;
                t.day = t.day.min(days_in_month(t.year, t.month));
            }
            'w' | 'd' | 'h' | 'm' | 's' => {
                let secs = n.checked_mul(match unit {
                    'w' => 604_800,
                    'd' => 86_400,
                    'h' => 3600,
                    'm' => 60,
                    _ => 1,
                })?;
                let day_secs = i64::from(t.hour * 3600 + t.minute * 60 + t.second);
                let total = days_from_civil(t.year, t.month, t.day).checked_mul(86_400)? + day_secs + secs;
                let (days, rem) = (total.div_euclid(86_400), total.rem_euclid(86_400) as u32);
                (t.year, t.month, t.day) = civil_from_days(days);
                (t.hour, t.minute, t.second) = (rem / 3600, rem / 60 % 60, rem % 60);
            }
            _ => return None,
        }
        t.weekday = (days_from_civil(t.year, t.month, t.day) + 4).rem_euclid(7) as u32;
        Some(t)
    }

    /// Apply shifts written like `+1d`, `-2h`, `+1M-1d` (empty: unchanged).
    pub fn shifted_by(&self, shifts: &str) -> Option<LocalTime> {
        let mut t = *self;
        let mut rest = shifts.trim();
        while !rest.is_empty() {
            let sign = match rest.chars().next()? {
                '+' => 1,
                '-' => -1,
                _ => return None,
            };
            let digits = rest[1..].chars().take_while(char::is_ascii_digit).count();
            let n: i64 = rest[1..1 + digits].parse().ok()?;
            let unit = rest[1 + digits..].chars().next()?;
            t = t.shifted(sign * n, unit)?;
            rest = rest[1 + digits + unit.len_utf8()..].trim_start();
        }
        Some(t)
    }
}

/// Format with .NET custom date codes: `yyyy yy M MM MMM MMMM d dd ddd dddd
/// H HH h hh m mm s ss f ff fff t tt`. Text in quotes, or after a
/// backslash, is copied as is; any other character too. Names are English.
pub fn format(fmt: &str, t: &LocalTime) -> String {
    format_in(fmt, t, Lang::En)
}

/// `format` with day and month names (and AM/PM) in `lang`.
pub fn format_in(fmt: &str, t: &LocalTime, lang: Lang) -> String {
    let month = (t.month as usize + 11) % 12;
    let weekday = t.weekday as usize % 7;
    let chars: Vec<char> = fmt.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' || c == '"' {
            let end = chars[i + 1..].iter().position(|&x| x == c).map_or(chars.len(), |p| i + 1 + p);
            out.extend(&chars[i + 1..end]);
            i = end + 1;
            continue;
        }
        if c == '\\' {
            if let Some(&n) = chars.get(i + 1) {
                out.push(n);
            }
            i += 2;
            continue;
        }
        let run = chars[i..].iter().take_while(|&&x| x == c).count();
        let pad = |v: u32, w: usize| format!("{v:0w$}");
        let hour12 = if t.hour.is_multiple_of(12) { 12 } else { t.hour % 12 };
        match c {
            'y' => out += &match run {
                1 => (t.year.rem_euclid(100)).to_string(),
                2 => pad(t.year.rem_euclid(100) as u32, 2),
                n => format!("{:0n$}", t.year),
            },
            'M' => out += &match (run, lang) {
                (1, _) => t.month.to_string(),
                (2, _) => pad(t.month, 2),
                (3, Lang::En) => MONTHS[month][..3].to_string(),
                (3, Lang::Vi) => format!("Thg {}", t.month),
                (_, Lang::En) => MONTHS[month].to_string(),
                (_, Lang::Vi) => MONTHS_VI[month].to_string(),
            },
            'd' => out += &match (run, lang) {
                (1, _) => t.day.to_string(),
                (2, _) => pad(t.day, 2),
                (3, Lang::En) => DAYS[weekday][..3].to_string(),
                (3, Lang::Vi) => DAYS_VI_SHORT[weekday].to_string(),
                (_, Lang::En) => DAYS[weekday].to_string(),
                (_, Lang::Vi) => DAYS_VI[weekday].to_string(),
            },
            'H' => out += &if run == 1 { t.hour.to_string() } else { pad(t.hour, 2) },
            'h' => out += &if run == 1 { hour12.to_string() } else { pad(hour12, 2) },
            'm' => out += &if run == 1 { t.minute.to_string() } else { pad(t.minute, 2) },
            's' => out += &if run == 1 { t.second.to_string() } else { pad(t.second, 2) },
            'f' => {
                let ms = pad(t.millis, 3);
                out += &ms[..run.min(3)];
                out.extend(std::iter::repeat_n('0', run.saturating_sub(3)));
            }
            't' => {
                let ampm = match (lang, t.hour < 12) {
                    (Lang::En, true) => "AM",
                    (Lang::En, false) => "PM",
                    (Lang::Vi, true) => "SA",
                    (Lang::Vi, false) => "CH",
                };
                out += &ampm[..run.min(2)];
            }
            _ => out.extend(std::iter::repeat_n(c, run)),
        }
        i += run;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: LocalTime = LocalTime { year: 2026, month: 12, day: 5, hour: 21, minute: 7, second: 3, millis: 45, weekday: 6 };

    #[test]
    fn dotnet_codes() {
        assert_eq!(format("HH:mm", &T), "21:07");
        assert_eq!(format("yyyy-MM-dd", &T), "2026-12-05");
        assert_eq!(format("yyyy-MM-dd HH:mm:ss", &T), "2026-12-05 21:07:03");
        assert_eq!(format("d/M/yy h:mm tt", &T), "5/12/26 9:07 PM");
        assert_eq!(format("dddd, MMMM d", &T), "Saturday, December 5");
        assert_eq!(format("ddd MMM", &T), "Sat Dec");
        assert_eq!(format("ss.fff", &T), "03.045");
        assert_eq!(format("'Ngày' dd \\t\\háng MM", &T), "Ngày 05 tháng 12");
        assert_eq!(format("yyyy", &T), "2026");
    }

    #[test]
    fn vietnamese_names() {
        let vi = |f| format_in(f, &T, Lang::Vi);
        assert_eq!(vi("dddd, dd/MM/yyyy"), "Thứ Bảy, 05/12/2026");
        assert_eq!(vi("ddd"), "T7");
        assert_eq!(vi("MMMM"), "Tháng Mười Hai");
        assert_eq!(vi("MMM"), "Thg 12");
        assert_eq!(vi("h:mm tt"), "9:07 CH");
        assert_eq!(vi("dddd, 'ngày' d 'tháng' M 'năm' yyyy"), "Thứ Bảy, ngày 5 tháng 12 năm 2026");
        assert_eq!(Lang::parse(" VI "), Some(Lang::Vi));
        assert_eq!(Lang::parse("fr"), None);
    }

    #[test]
    fn shifts() {
        let f = |s: &str| format("yyyy-MM-dd HH:mm ddd", &T.shifted_by(s).unwrap());
        assert_eq!(f(""), "2026-12-05 21:07 Sat");
        assert_eq!(f("+1d"), "2026-12-06 21:07 Sun");
        assert_eq!(f("+1w"), "2026-12-12 21:07 Sat");
        assert_eq!(f("+3h"), "2026-12-06 00:07 Sun");
        assert_eq!(f("-90m"), "2026-12-05 19:37 Sat");
        assert_eq!(f("+1M"), "2027-01-05 21:07 Tue");
        assert_eq!(f("-1y"), "2025-12-05 21:07 Fri");
        assert_eq!(f("+1M-5d"), "2026-12-31 21:07 Thu");
        let jan31 = LocalTime { month: 1, day: 31, ..T };
        assert_eq!(format("yyyy-MM-dd", &jan31.shifted_by("+1M").unwrap()), "2026-02-28");
        assert!(T.shifted_by("+1x").is_none());
        assert!(T.shifted_by("1d").is_none());
        assert!(T.shifted_by("+d").is_none());
    }

    #[test]
    fn utc_calendar() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_427), (2025, 12, 5));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        let now = utc_now();
        assert!(now.year >= 2025 && (1..=12).contains(&now.month) && now.weekday < 7);
    }
}
