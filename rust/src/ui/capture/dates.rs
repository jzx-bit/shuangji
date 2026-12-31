//! Local quick-entry grammar. Preserve the original title around a single
//! date/time span and leave ambiguous or invalid input for manual editing.
use chrono::{Datelike, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, Timelike};
use regex::{Captures, Regex};
use std::sync::LazyLock;

static WHEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?x)",
        r"(?P<relative>大前天|大后天|前天|昨天|今天|明天|后天|今早|今晚|明早|明晚)",
        r"|(?P<count>[0-9零一二两三四五六七八九十]{1,3})(?P<unit>天|周|个月|月)(?P<dir>前|后)",
        r"|(?P<delay>半小时|[0-9一二两三四五六七八九十]{1,4}(?:个?小时|分钟))后",
        r"|(?P<week>上上|下下|上|本|这|下)?(?:周|星期|礼拜)(?P<weekday>[一二三四五六日天末1-7])",
        r"|(?P<week_only>上|下)周",
        r"|(?P<month>上上|下下|上|下|本|这)个?月(?P<which>初|底|末|[0-9一二三四五六七八九十]{1,3}[日号])?",
        r"|(?P<edge>月初|月末|月底)",
        r"|(?:(?P<year>[0-9零〇一二三四五六七八九]{4}|去|今|明)年)?",
        r"(?P<mon>[0-9一二三四五六七八九十]{1,2})月(?P<day>[0-9一二三四五六七八九十]{1,3})[日号]?",
        r"|(?P<numeric>[0-9]{4}[-./][0-9]{1,2}[-./][0-9]{1,2}|[0-9]{8}|[0-9]{1,2}/[0-9]{1,2})",
    )).unwrap()
});

static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?x)(?:(?P<period>凌晨|清晨|早上|上午|中午|下午|傍晚|晚上)\x20*)?",
        r"(?P<hour>[0-9]{1,2}|[零一二两三四五六七八九十]{1,3})",
        r"(?:[:：](?P<minute>[0-9]{2})(?::(?P<second>[0-9]{2}))?",
        r"|[点时](?P<part>钟|半|一刻|三刻|[0-9]{1,2}分?|[零一二三四五六七八九十]{1,3}分)?)",
    ))
    .unwrap()
});

fn number(s: &str) -> Option<u32> {
    let digit = |c| match c {
        '〇' | '零' => Some(0),
        '两' => Some(2),
        c => "一二三四五六七八九"
            .chars()
            .position(|d| c == d)
            .map(|n| n as u32 + 1),
    };
    if s.is_ascii() {
        return s.parse().ok();
    }
    if let Some((tens, units)) = s.split_once('十') {
        let tens = if tens.is_empty() {
            1
        } else {
            digit(tens.parse().ok()?)?
        };
        let units = if units.is_empty() {
            0
        } else {
            digit(units.parse().ok()?)?
        };
        return Some(tens * 10 + units);
    }
    s.chars().try_fold(0, |n, c| Some(n * 10 + digit(c)?))
}

fn date(year: Option<i32>, month: u32, day: u32, today: NaiveDate) -> Option<NaiveDate> {
    if let Some(year) = year {
        return NaiveDate::from_ymd_opt(year, month, day);
    }
    // A missing year means the next occurrence, including the next leap day.
    (today.year()..=today.year() + 8)
        .filter_map(|y| NaiveDate::from_ymd_opt(y, month, day))
        .find(|&d| d >= today)
}

fn resolve(m: &Captures<'_>, today: NaiveDate) -> Option<NaiveDate> {
    let shift = |offset| today.checked_add_signed(TimeDelta::days(offset));
    if let Some(word) = m.name("relative") {
        return shift(match word.as_str() {
            "大前天" => -3,
            "前天" => -2,
            "昨天" => -1,
            "今天" | "今早" | "今晚" => 0,
            "明天" | "明早" | "明晚" => 1,
            "后天" => 2,
            "大后天" => 3,
            _ => unreachable!(),
        });
    }
    if let Some(n) = m.name("count") {
        let n = number(n.as_str())?;
        let past = &m["dir"] == "前";
        return match &m["unit"] {
            "月" | "个月" if past => today.checked_sub_months(Months::new(n)),
            "月" | "个月" => today.checked_add_months(Months::new(n)),
            unit => {
                let days = i64::from(n) * if unit == "周" { 7 } else { 1 };
                shift(if past { -days } else { days })
            }
        };
    }
    if let Some(week) = m.name("week_only") {
        let monday = -i64::from(today.weekday().num_days_from_monday());
        return shift(monday + if week.as_str() == "下" { 7 } else { -7 });
    }
    if let Some(day) = m.name("weekday") {
        let index = match day.as_str() {
            "天" | "日" => 6,
            "末" => 5,
            s => number(s)? as i64 - 1,
        };
        let offset = index - i64::from(today.weekday().num_days_from_monday());
        return shift(match m.name("week").map(|w| w.as_str()) {
            None => offset.rem_euclid(7),
            Some("上上") => offset - 14,
            Some("上") => offset - 7,
            Some("下下") => offset + 14,
            Some("下") => offset + 7,
            Some(_) => offset,
        });
    }
    if m.name("month").is_some() || m.name("edge").is_some() {
        let target = match m.name("month").map(|w| w.as_str()) {
            Some("上上") => today.checked_sub_months(Months::new(2))?,
            Some("上") => today.checked_sub_months(Months::new(1))?,
            Some("下下") => today.checked_add_months(Months::new(2))?,
            Some("下") => today.checked_add_months(Months::new(1))?,
            _ => today,
        };
        return match m
            .name("which")
            .or_else(|| m.name("edge"))
            .map(|v| v.as_str())
        {
            None => Some(target),
            Some("初" | "月初") => target.with_day(1),
            Some("底" | "末" | "月底" | "月末") => target
                .with_day(1)?
                .checked_add_months(Months::new(1))?
                .pred_opt(),
            Some(s) => target.with_day(number(s.trim_end_matches(['日', '号']))?),
        };
    }
    if let Some(n) = m.name("numeric") {
        let value = n.as_str();
        if value.len() == 8 && value.bytes().all(|c| c.is_ascii_digit()) {
            return NaiveDate::parse_from_str(value, "%Y%m%d").ok();
        }
        let (first, tail) = value.split_once(['-', '/', '.'])?;
        let (year, month, day) = if first.len() == 4 {
            let (month, day) = tail.split_once(value.as_bytes()[4] as char)?;
            (Some(first.parse().ok()?), month, day)
        } else {
            (None, first, tail)
        };
        return date(year, number(month)?, number(day)?, today);
    }
    let year = match m.name("year").map(|s| s.as_str()) {
        Some("去") => Some(today.year() - 1),
        Some("今") => Some(today.year()),
        Some("明") => Some(today.year() + 1),
        Some(s) => Some(number(s)? as i32),
        None => None,
    };
    date(year, number(&m["mon"])?, number(&m["day"])?, today)
}

fn clock(m: &Captures<'_>, alias: &str) -> Option<NaiveTime> {
    let mut hour = number(&m["hour"])?;
    let period = m.name("period").map_or(alias, |p| p.as_str());
    match period {
        "晚上" | "下午" | "傍晚" | "明晚" | "今晚" if hour < 12 => hour += 12,
        "中午" if hour < 6 => hour += 12,
        "凌晨" if hour == 12 => hour = 0,
        _ => {}
    }
    let minute = match m
        .name("part")
        .or_else(|| m.name("minute"))
        .map(|s| s.as_str())
    {
        None | Some("钟") => 0,
        Some("半") => 30,
        Some("一刻") => 15,
        Some("三刻") => 45,
        Some(v) => number(v.trim_end_matches('分'))?,
    };
    let second = m.name("second").map_or(Some(0), |s| number(s.as_str()))?;
    NaiveTime::from_hms_opt(hour, minute, second)
}

// File names, URLs, issue numbers and version strings often contain valid-looking dates.
fn attached(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '.' | '#' | '：' | ':')
}

fn without(text: &str, start: usize, end: usize) -> String {
    let before = &text[..start];
    let after = &text[end..];
    if before.is_empty() {
        let title = after.trim_start_matches(['，', ',', '：', ':', ' ']);
        return title.strip_prefix('的').unwrap_or(title).to_owned();
    }
    if after.is_empty() {
        return before
            .trim_end_matches(['，', ',', '：', ':', ' '])
            .to_owned();
    }
    if before.ends_with(' ') && after.starts_with(' ') {
        return format!("{}{}", before, after.trim_start());
    }
    format!("{before}{after}")
}

fn delay(value: &str) -> Option<TimeDelta> {
    let minutes = if value == "半小时" {
        30
    } else if let Some(n) = value.strip_suffix("分钟") {
        number(n)?
    } else {
        number(value.strip_suffix("小时")?.trim_end_matches('个'))? * 60
    };
    Some(TimeDelta::minutes(minutes.into()))
}

// A separate clock can come before the date or after the task. Require a
// numeric hour or an explicit part of day to protect phrases like “三点建议”.
fn separate_clock(text: &str) -> Option<(String, NaiveTime)> {
    let m = CLOCK.captures(text)?;
    let span = m.get(0).unwrap();
    let before = &text[..span.start()];
    let after = &text[span.end()..];
    if before.ends_with(attached) || after.starts_with(attached) || m.name("second").is_some() {
        return None;
    }
    if m.name("period").is_none()
        && (!m["hour"].is_ascii()
            || !before.is_empty() && !after.is_empty() && !before.ends_with(' '))
    {
        return None;
    }
    Some((without(text, span.start(), span.end()), clock(&m, "")?))
}

pub(super) fn extract(
    text: &str,
    now: NaiveDateTime,
) -> Option<(String, NaiveDate, Option<NaiveTime>)> {
    let Some(m) = WHEN.captures(text) else {
        let (title, time) = separate_clock(text)?;
        return Some((title, now.date(), Some(time)));
    };
    let span = m.get(0).unwrap();
    let word = span.as_str();
    let (start, end) = (span.start(), span.end());
    if word.starts_with(|c: char| c.is_ascii_digit()) && text[..start].ends_with(attached) {
        return None;
    }
    if let Some(relative) = m.name("delay") {
        let target = now.checked_add_signed(delay(relative.as_str())?)?;
        let time = NaiveTime::from_hms_opt(target.hour(), target.minute(), 0)?;
        return Some((without(text, start, end), target.date(), Some(time)));
    }
    let date = resolve(&m, now.date())?;
    let tail = &text[end..];
    let rest = tail.trim_start_matches([' ', '，', ',']);
    let rest = if m.name("numeric").is_some() {
        rest.strip_prefix('T').unwrap_or(rest)
    } else {
        rest
    };
    if let Some(t) = CLOCK.captures(rest)
        && t.get(0).unwrap().start() == 0
    {
        let time = clock(&t, word)?;
        let end = text.len() - rest.len() + t.get(0).unwrap().end();
        if text[end..].starts_with(attached) {
            return None;
        }
        return Some((without(text, start, end), date, Some(time)));
    }
    if m.name("numeric").is_some() && tail.starts_with(attached) {
        return None;
    }
    let title = without(text, start, end);
    if !WHEN.is_match(&title)
        && let Some((title, time)) = separate_clock(&title)
    {
        return Some((title, date, Some(time)));
    }
    Some((title, date, None))
}
