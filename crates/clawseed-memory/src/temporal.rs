//! Time expression parsing and memory date matching for time-aware recall.

use chrono::{Datelike, Duration, Months, NaiveDate, Utc};
use regex::Regex;
use std::sync::LazyLock;

static ISO_DATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\d{4})[-/年](\d{1,2})[-/月](\d{1,2})").expect("valid date regex")
});
static DAYS_AGO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([0-9零一二两三四五六七八九十百]+)\s*(?:days?|天)\s*ago|([0-9零一二两三四五六七八九十百]+)\s*天前")
        .expect("valid days-ago regex")
});
static RELATIVE_UNITS_ZH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([0-9零一二两三四五六七八九十百]+)\s*(周|个?月|年)\s*前")
        .expect("valid relative regex")
});
static RELATIVE_UNITS_EN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"([a-z]+|[0-9]+)\s+(days?|weeks?|months?|years?)\s+ago")
        .expect("valid relative regex")
});

static MONTH_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"\b(january|february|march|april|may|june|july|august|september|october|november|december)\b",
    )
    .expect("valid month regex")
});
static PAST_PERIOD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"past\s+(?:the\s+)?(?:([a-z]+|[0-9]+)\s+)?(days?|weeks?|months?|years?)")
        .expect("valid past-period regex")
});

/// Parse a small English/Chinese count word or Arabic number.
fn number_value(raw: &str) -> Option<i64> {
    let lower = raw.trim().to_ascii_lowercase();
    if let Ok(value) = lower.parse::<i64>() {
        return (value > 0).then_some(value);
    }
    let value = match lower.as_str() {
        "a" | "an" | "one" | "一" => 1,
        "two" | "二" | "两" => 2,
        "three" | "三" => 3,
        "four" | "四" => 4,
        "five" | "五" => 5,
        "six" | "六" => 6,
        "seven" | "七" => 7,
        "eight" | "八" => 8,
        "nine" | "九" => 9,
        "ten" | "十" => 10,
        "eleven" => 11,
        "twelve" => 12,
        "thirteen" => 13,
        "fourteen" => 14,
        "fifteen" => 15,
        "sixteen" => 16,
        "seventeen" => 17,
        "eighteen" => 18,
        "nineteen" => 19,
        "twenty" | "二十" => 20,
        "thirty" | "三十" => 30,
        _ => return None,
    };
    Some(value)
}

/// Resolve a reference date string (RFC3339 or `YYYY-MM-DD` / `YYYY/MM/DD`)
/// or fall back to today's UTC date.
pub fn reference_date(raw: Option<&str>) -> NaiveDate {
    raw.and_then(parse_date)
        .unwrap_or_else(|| Utc::now().date_naive())
}

/// Parse the first calendar date in a string.
///
/// Accepts `YYYY-MM-DD`, `YYYY/MM/DD`, `YYYY年M月D日`, and RFC3339 prefixes
/// such as `2023/05/20 (Sat) 02:21`.
pub fn parse_date(raw: &str) -> Option<NaiveDate> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(caps) = ISO_DATE.captures(raw) {
        let year: i32 = caps.get(1)?.as_str().parse().ok()?;
        let month: u32 = caps.get(2)?.as_str().parse().ok()?;
        let day: u32 = caps.get(3)?.as_str().parse().ok()?;
        if let Some(date) = NaiveDate::from_ymd_opt(year, month, day) {
            return Some(date);
        }
    }
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.date_naive())
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
                .ok()
                .map(|dt| dt.date())
        })
}

/// Normalize an extracted event date to `YYYY-MM-DD`, rejecting invalid ones.
pub fn normalize_event_date(raw: &str) -> Option<String> {
    parse_date(raw).map(|date| date.format("%Y-%m-%d").to_string())
}

fn day_range(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    (date, date)
}

fn month_range(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = date.with_day(1).unwrap_or(date);
    let next_month = first
        .checked_add_months(Months::new(1))
        .unwrap_or(first + Duration::days(31));
    (first, next_month - Duration::days(1))
}

fn week_range(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    let offset = i64::from(date.weekday().num_days_from_monday());
    let monday = date - Duration::days(offset);
    (monday, monday + Duration::days(6))
}

fn previous_week(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    let (start, end) = week_range(date);
    (start - Duration::days(7), end - Duration::days(7))
}

fn next_week(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    let (start, end) = week_range(date);
    (start + Duration::days(7), end + Duration::days(7))
}

fn year_range(date: NaiveDate) -> (NaiveDate, NaiveDate) {
    (
        NaiveDate::from_ymd_opt(date.year(), 1, 1).unwrap_or(date),
        NaiveDate::from_ymd_opt(date.year(), 12, 31).unwrap_or(date),
    )
}

fn contains_phrase(haystack: &str, phrase: &str) -> bool {
    if phrase.is_ascii() {
        haystack
            .split(|c: char| !c.is_ascii_alphanumeric())
            .collect::<Vec<_>>()
            .windows(phrase.split_whitespace().count())
            .any(|window| window.join(" ") == phrase)
    } else {
        haystack.contains(phrase)
    }
}

fn month_number(name: &str) -> Option<u32> {
    match name {
        "january" => Some(1),
        "february" => Some(2),
        "march" => Some(3),
        "april" => Some(4),
        "may" => Some(5),
        "june" => Some(6),
        "july" => Some(7),
        "august" => Some(8),
        "september" => Some(9),
        "october" => Some(10),
        "november" => Some(11),
        "december" => Some(12),
        _ => None,
    }
}

fn month_span(year: i32, month: u32) -> Option<(NaiveDate, NaiveDate)> {
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    month_range(first).into()
}

fn explicit_year_after(query: &str, match_end: usize) -> Option<i32> {
    let tail = query.get(match_end..)?;
    let digits: String = tail
        .chars()
        .skip_while(|c| c.is_whitespace())
        .take_while(|c| c.is_ascii_digit())
        .take(4)
        .collect();
    (digits.len() == 4).then(|| digits.parse().ok()).flatten()
}

fn month_based_range(query_lower: &str, reference: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    let matches: Vec<(String, usize)> = MONTH_NAME
        .find_iter(query_lower)
        .filter_map(|m| {
            let name = m.as_str();
            // "may" is overwhelmingly a modal verb; require a time preposition.
            if name == "may" {
                let prefix = query_lower.get(..m.start()).unwrap_or("");
                if !(prefix.ends_with("in ")
                    || prefix.ends_with("during ")
                    || prefix.ends_with("since ")
                    || prefix.ends_with("by ")
                    || prefix.ends_with("last "))
                {
                    return None;
                }
            }
            Some((name.to_string(), m.end()))
        })
        .collect();
    if matches.is_empty() {
        return None;
    }
    if matches.len() >= 2 {
        let (start_name, _) = &matches[0];
        let (end_name, _) = &matches[matches.len() - 1];
        let start_month = month_number(start_name)?;
        let end_month = month_number(end_name)?;
        let start_year = explicit_year_after(query_lower, matches[0].1).unwrap_or_else(|| {
            if start_month <= reference.month() {
                reference.year()
            } else {
                reference.year() - 1
            }
        });
        let end_year = explicit_year_after(query_lower, matches[matches.len() - 1].1)
            .unwrap_or_else(|| {
                if end_month < start_month {
                    start_year + 1
                } else {
                    start_year
                }
            });
        let (start, _) = month_span(start_year, start_month)?;
        let (_, end) = month_span(end_year, end_month)?;
        return (start <= end).then_some((start, end));
    }
    let (name, end) = &matches[0];
    let month = month_number(name)?;
    let year = explicit_year_after(query_lower, *end).unwrap_or_else(|| {
        if month <= reference.month() {
            reference.year()
        } else {
            reference.year() - 1
        }
    });
    month_span(year, month)
}

fn past_period_range(query_lower: &str, reference: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    if query_lower.contains("this weekend") {
        let offset = i64::from(reference.weekday().num_days_from_monday());
        let saturday = if offset == 6 {
            reference - Duration::days(1)
        } else {
            reference + Duration::days(5 - offset.min(5))
        };
        return Some((saturday, saturday + Duration::days(1)));
    }
    let caps = PAST_PERIOD.captures(query_lower)?;
    let raw_count = caps.get(1).map(|m| m.as_str()).unwrap_or("1");
    let count = match raw_count {
        "few" => 3,
        "couple" | "couple of" => 2,
        other => number_value(other)?,
    };
    let unit = caps.get(2)?.as_str();
    match unit {
        "day" | "days" => Some((reference - Duration::days(count), reference)),
        "week" | "weeks" => Some((reference - Duration::days(7 * count), reference)),
        "month" | "months" => reference
            .checked_sub_months(Months::new(u32::try_from(count).ok()?))
            .map(|start| (start, reference)),
        "year" | "years" => {
            let months = u32::try_from(count.checked_mul(12)?).ok()?;
            reference
                .checked_sub_months(Months::new(months))
                .map(|start| (start, reference))
        }
        _ => None,
    }
}

/// Detect a time range referenced by a query relative to `reference`.
///
/// Supports explicit dates plus common English/Chinese relative expressions.
/// Returns `None` when the query has no recognized time expression.
pub fn query_date_range(query: &str, reference: NaiveDate) -> Option<(NaiveDate, NaiveDate)> {
    if query.trim().is_empty() {
        return None;
    }
    if let Some(date) = parse_date(query) {
        return Some(day_range(date));
    }

    // Numeric relative offsets: "3 days ago", "3天前", "2个月前", "2 weeks ago".
    if let Some(caps) = DAYS_AGO.captures(query) {
        let value = caps
            .get(1)
            .or_else(|| caps.get(2))
            .and_then(|m| number_value(m.as_str()))?;
        return Some(day_range(reference - Duration::days(value)));
    }
    if let Some(caps) = RELATIVE_UNITS_ZH.captures(query) {
        let value = number_value(caps.get(1)?.as_str())?;
        let unit = caps.get(2)?.as_str();
        return relative_range(reference, value, unit);
    }
    if let Some(caps) = RELATIVE_UNITS_EN.captures(&query.to_lowercase()) {
        let value = number_value(caps.get(1)?.as_str())?;
        let unit = caps.get(2)?.as_str();
        return relative_range(reference, value, unit);
    }

    let lower = query.to_lowercase();
    if let Some(range) = month_based_range(&lower, reference) {
        return Some(range);
    }
    if let Some(range) = past_period_range(&lower, reference) {
        return Some(range);
    }
    // Chinese phrases.
    for (phrases, range) in [
        (&["今天", "今日"][..], day_range(reference)),
        (
            &["昨天", "昨日"][..],
            day_range(reference - Duration::days(1)),
        ),
        (&["前天"][..], day_range(reference - Duration::days(2))),
        (&["明天"][..], day_range(reference + Duration::days(1))),
        (&["后天"][..], day_range(reference + Duration::days(2))),
        (
            &["上周", "上星期", "上个星期"][..],
            previous_week(reference),
        ),
        (
            &["本周", "这周", "这个星期", "这星期"][..],
            week_range(reference),
        ),
        (&["下周", "下星期", "下个星期"][..], next_week(reference)),
        (
            &["上个月", "上月"][..],
            reference
                .checked_sub_months(Months::new(1))
                .map(month_range)
                .unwrap_or_else(|| month_range(reference)),
        ),
        (&["这个月", "本月", "这月"][..], month_range(reference)),
        (
            &["下个月", "下月"][..],
            reference
                .checked_add_months(Months::new(1))
                .map(month_range)
                .unwrap_or_else(|| month_range(reference)),
        ),
        (
            &["去年"][..],
            NaiveDate::from_ymd_opt(reference.year() - 1, 1, 1)
                .and_then(|start| {
                    NaiveDate::from_ymd_opt(reference.year() - 1, 12, 31).map(|end| (start, end))
                })
                .unwrap_or_else(|| year_range(reference)),
        ),
        (&["今年"][..], year_range(reference)),
        (
            &["明年"][..],
            NaiveDate::from_ymd_opt(reference.year() + 1, 1, 1)
                .and_then(|start| {
                    NaiveDate::from_ymd_opt(reference.year() + 1, 12, 31).map(|end| (start, end))
                })
                .unwrap_or_else(|| year_range(reference)),
        ),
    ] {
        if phrases.iter().any(|phrase| contains_phrase(&lower, phrase)) {
            return Some(range);
        }
    }

    // English phrases.
    for (phrases, range) in [
        (&["today"][..], day_range(reference)),
        (&["yesterday"][..], day_range(reference - Duration::days(1))),
        (&["tomorrow"][..], day_range(reference + Duration::days(1))),
        (&["last week"][..], previous_week(reference)),
        (&["this week"][..], week_range(reference)),
        (&["next week"][..], next_week(reference)),
        (
            &["last month"][..],
            reference
                .checked_sub_months(Months::new(1))
                .map(month_range)
                .unwrap_or_else(|| month_range(reference)),
        ),
        (&["this month"][..], month_range(reference)),
        (
            &["next month"][..],
            reference
                .checked_add_months(Months::new(1))
                .map(month_range)
                .unwrap_or_else(|| month_range(reference)),
        ),
        (
            &["last year"][..],
            NaiveDate::from_ymd_opt(reference.year() - 1, 1, 1)
                .and_then(|start| {
                    NaiveDate::from_ymd_opt(reference.year() - 1, 12, 31).map(|end| (start, end))
                })
                .unwrap_or_else(|| year_range(reference)),
        ),
        (&["this year"][..], year_range(reference)),
        (
            &["next year"][..],
            NaiveDate::from_ymd_opt(reference.year() + 1, 1, 1)
                .and_then(|start| {
                    NaiveDate::from_ymd_opt(reference.year() + 1, 12, 31).map(|end| (start, end))
                })
                .unwrap_or_else(|| year_range(reference)),
        ),
    ] {
        if phrases.iter().any(|phrase| contains_phrase(&lower, phrase)) {
            return Some(range);
        }
    }
    None
}

fn relative_range(reference: NaiveDate, value: i64, unit: &str) -> Option<(NaiveDate, NaiveDate)> {
    if value <= 0 {
        return None;
    }
    let lowered = unit.to_ascii_lowercase();
    match lowered.as_str() {
        "day" | "days" | "天" => Some(day_range(reference - Duration::days(value))),
        "week" | "weeks" | "周" => Some(week_range(reference - Duration::days(7 * value))),
        "month" | "months" | "月" | "个月" => reference
            .checked_sub_months(Months::new(u32::try_from(value).ok()?))
            .map(month_range),
        "year" | "years" | "年" => {
            let year = reference.year() - i32::try_from(value).ok()?;
            Some((
                NaiveDate::from_ymd_opt(year, 1, 1)?,
                NaiveDate::from_ymd_opt(year, 12, 31)?,
            ))
        }
        _ => None,
    }
}

/// Determine the calendar date a memory describes.
///
/// Priority: stored absolute `event_date`, a date embedded in the content
/// (e.g. a transcript prefix), then the row's `created_at` date.
pub fn memory_date(event_date: Option<&str>, created_at: &str, content: &str) -> Option<NaiveDate> {
    event_date
        .and_then(parse_date)
        .or_else(|| parse_date(content))
        .or_else(|| parse_date(created_at))
}

/// Soft recency score in `[0, 1]` decaying with age in days.
pub fn recency_score(created_at: &str, now: NaiveDate) -> f64 {
    let Some(date) = parse_date(created_at) else {
        return 0.0;
    };
    let age_days = (now - date).num_days().max(0) as f64;
    (-age_days / 30.0).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn parses_common_date_formats() {
        assert_eq!(parse_date("2023-05-20"), Some(d(2023, 5, 20)));
        assert_eq!(parse_date("2023/05/20 (Sat) 02:21"), Some(d(2023, 5, 20)));
        assert_eq!(parse_date("2023年5月20日"), Some(d(2023, 5, 20)));
        assert_eq!(parse_date("not a date"), None);
        assert_eq!(normalize_event_date("2023/5/2"), Some("2023-05-02".into()));
    }

    #[test]
    fn english_relative_ranges() {
        let refd = d(2023, 5, 30); // Tuesday
        assert_eq!(
            query_date_range("yesterday", refd),
            Some((d(2023, 5, 29), d(2023, 5, 29)))
        );
        assert_eq!(
            query_date_range("what happened last week?", refd),
            Some((d(2023, 5, 22), d(2023, 5, 28)))
        );
        assert_eq!(
            query_date_range("3 days ago", refd),
            Some((d(2023, 5, 27), d(2023, 5, 27)))
        );
        assert_eq!(
            query_date_range("in 2023-05-20", refd),
            Some((d(2023, 5, 20), d(2023, 5, 20)))
        );
        assert_eq!(
            query_date_range("what happened four weeks ago?", refd),
            Some((d(2023, 5, 1), d(2023, 5, 7)))
        );
        assert_eq!(
            query_date_range("a week ago", refd),
            Some((d(2023, 5, 22), d(2023, 5, 28)))
        );
        assert_eq!(
            query_date_range("What did I do in December?", refd),
            Some((d(2022, 12, 1), d(2022, 12, 31)))
        );
        assert_eq!(
            query_date_range("events from July to October", refd),
            Some((d(2022, 7, 1), d(2022, 10, 31)))
        );
        assert_eq!(
            query_date_range("how much did I spend in the past two months?", refd),
            Some((d(2023, 3, 30), d(2023, 5, 30)))
        );
        assert_eq!(
            query_date_range("plans for this weekend", refd),
            Some((d(2023, 6, 3), d(2023, 6, 4)))
        );
    }

    #[test]
    fn chinese_relative_ranges() {
        let refd = d(2023, 5, 30);
        assert_eq!(
            query_date_range("昨天发生了什么", refd),
            Some((d(2023, 5, 29), d(2023, 5, 29)))
        );
        assert_eq!(
            query_date_range("上周的安排", refd),
            Some((d(2023, 5, 22), d(2023, 5, 28)))
        );
        assert_eq!(
            query_date_range("2天前", refd),
            Some((d(2023, 5, 28), d(2023, 5, 28)))
        );
        assert_eq!(
            query_date_range("去年去了哪里", refd),
            Some((d(2022, 1, 1), d(2022, 12, 31)))
        );
        assert_eq!(
            query_date_range("两周前", refd),
            Some((d(2023, 5, 15), d(2023, 5, 21)))
        );
    }

    #[test]
    fn no_time_expression_returns_none() {
        assert_eq!(
            query_date_range("What is my favorite color?", d(2023, 5, 30)),
            None
        );
        assert_eq!(query_date_range("咖啡偏好", d(2023, 5, 30)), None);
    }

    #[test]
    fn memory_date_prefers_event_date_then_content_then_created() {
        assert_eq!(
            memory_date(
                Some("2023-05-01"),
                "2026-01-01T00:00:00Z",
                "2023/05/20 note"
            ),
            Some(d(2023, 5, 1))
        );
        assert_eq!(
            memory_date(None, "2026-01-01T00:00:00Z", "2023/05/20 note"),
            Some(d(2023, 5, 20))
        );
        assert_eq!(
            memory_date(None, "2026-01-01T00:00:00Z", "no date"),
            Some(d(2026, 1, 1))
        );
    }

    #[test]
    fn recency_score_decays() {
        let now = d(2026, 1, 31);
        assert!((recency_score("2026-01-31T00:00:00Z", now) - 1.0).abs() < 1e-9);
        assert!(recency_score("2025-12-31T00:00:00Z", now) < 0.5);
        assert_eq!(recency_score("garbage", now), 0.0);
    }
}
