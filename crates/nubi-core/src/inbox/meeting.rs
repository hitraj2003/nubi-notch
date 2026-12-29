//! Finds a meeting in the words of a mail or message: "4pm" and a Join link. No calendar is read.
use chrono::{DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc, Weekday};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub title: String,
    pub start: DateTime<Local>,
    pub end: DateTime<Local>,
    /// Empty: a time was named, but no link.
    pub join: String,
    /// The invitation's own id. Empty for a meeting found in words.
    pub uid: String,
}

/// The host of an https address, or nothing for an address that hides where it goes ("https://zoom.us@evil.com").
pub fn host(url: &str) -> Option<&str> {
    let host = url.strip_prefix("https://")?.split(['/', '?', '#']).next()?;
    (!host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')).then_some(host)
}

/// Only addresses of known meeting services. A look-alike such as "zoom.us.evil.com" is not one.
pub fn is_join(url: &str) -> bool {
    let Some(host) = host(url).map(str::to_ascii_lowercase) else { return false };
    let path = url["https://".len() + host.len()..].split(['?', '#']).next().unwrap_or("");
    let part = |suffix: &str| host == suffix || host.strip_suffix(suffix).is_some_and(|rest| rest.ends_with('.'));
    if part("zoom.us") {
        ["/j/", "/my/", "/w/", "/s/"].iter().any(|start| path.starts_with(start))
    } else if host == "meet.google.com" {
        // "abc-defg-hij"
        path.len() == 13 && path[1..].bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
    } else if host == "teams.microsoft.com" || host == "teams.live.com" {
        path.starts_with("/l/meetup-join/") || path.starts_with("/meet/")
    } else {
        (part("webex.com") || host == "whereby.com") && path.len() > 1 || host == "app.slack.com" && path.starts_with("/huddle/")
    }
}

pub fn join_link(text: &str) -> Option<String> {
    text.match_indices("https://").find_map(|(at, _)| {
        let rest = &text[at..];
        let end = rest.find(|c: char| c.is_whitespace() || c.is_control() || "<>\"'()[]|\\".contains(c)).unwrap_or(rest.len());
        let url = rest[..end].trim_end_matches(['.', ',', ';', '!']).replace("&amp;", "&");
        is_join(&url).then_some(url)
    })
}

fn zone(word: &str) -> Option<FixedOffset> {
    let minutes = match word {
        "utc" | "gmt" => 0,
        "bst" | "cet" => 60,
        "cest" => 120,
        "ist" => 330,
        "jst" => 540,
        "edt" => -240,
        "est" | "cdt" => -300,
        "cst" | "mdt" => -360,
        "mst" | "pdt" => -420,
        "pst" => -480,
        _ => return None,
    };
    FixedOffset::east_opt(minutes * 60)
}

/// "4pm", "4:30", "16.30". The flag: am or pm is part of the word.
fn clock(word: &str) -> Option<(u32, u32, bool)> {
    let (digits, half) = match word.strip_suffix("am").map(|w| (w, 0)).or(word.strip_suffix("pm").map(|w| (w, 12))) {
        Some((digits, half)) => (digits, Some(half)),
        None => (word, None),
    };
    let (hour, minute) = digits.split_once([':', '.']).unwrap_or((digits, ""));
    let number = |text: &str| (text.len() <= 2 && text.bytes().all(|b| b.is_ascii_digit())).then(|| text.parse::<u32>().ok()).flatten();
    let (hour, minutes) = (number(hour)?, if minute.is_empty() { 0 } else { (minute.len() == 2).then(|| number(minute)).flatten()? });
    match half {
        Some(half) => ((1..=12).contains(&hour) && minutes < 60).then_some((hour % 12 + half, minutes, true)),
        None => (hour < 24 && minutes < 60 && !minute.is_empty()).then_some((hour, minutes, false)),
    }
}

fn month(word: &str) -> Option<u32> {
    const NAMES: [&str; 12] = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    NAMES.iter().position(|name| word == *name || (word.len() == 3 && name.starts_with(word)) || (word == "sept" && *name == "september")).map(|at| at as u32 + 1)
}

fn day_number(word: &str) -> Option<u32> {
    let digits = ["st", "nd", "rd", "th"].iter().find_map(|end| word.strip_suffix(end)).unwrap_or(word);
    (digits.len() <= 2).then(|| digits.parse().ok()).flatten().filter(|day| (1..=31).contains(day))
}

/// The day a text names, seen from the day it was sent.
fn day(words: &[&str], sent: NaiveDate) -> Option<NaiveDate> {
    words.iter().enumerate().find_map(|(at, word)| {
        if let Ok(date) = NaiveDate::parse_from_str(word, "%Y-%m-%d") {
            return Some(date);
        }
        match *word {
            "today" | "tonight" => return Some(sent),
            "tomorrow" => return sent.succ_opt(),
            _ => {}
        }
        if let Some(month) = month(word) {
            let near = |at: Option<usize>| at.and_then(|at| words.get(at)).and_then(|word| day_number(word));
            if let Some(number) = near(at.checked_add(1)).or_else(|| near(at.checked_sub(1))) {
                let date = NaiveDate::from_ymd_opt(sent.year(), month, number)?;
                // "4 January" in a mail of December is next year.
                return if (sent - date).num_days() > 180 { date.with_year(sent.year() + 1) } else { Some(date) };
            }
        }
        // "wed", "wednesday"; words such as "sun" or "sat" alone are too often something else.
        let weekday: Weekday = (word.len() > 3 || ["mon", "tue", "wed", "thu", "fri"].contains(word)).then(|| word.parse().ok()).flatten()?;
        Some(sent + Duration::days((7 + weekday.num_days_from_monday() as i64 - sent.weekday().num_days_from_monday() as i64) % 7))
    })
}

/// The first time a text names, with its day.
pub fn time_in(text: &str, sent: DateTime<Local>) -> Option<DateTime<Local>> {
    // An address is full of numbers.
    let lower = text.split_whitespace().filter(|word| !word.contains("://")).collect::<Vec<_>>().join(" ").to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| c.is_whitespace() || ",;()[]<>|\u{2013}\u{2014}\u{22c5}*!?@".contains(c))
        .map(|word| word.trim_matches(['.', ':', '"', '\'']))
        .filter(|word| !word.is_empty() && *word != "-")
        .collect();
    let (at, (hour, minute), after) = words.iter().enumerate().find_map(|(at, word)| {
        let next = words.get(at + 1).copied().unwrap_or("");
        // "4 pm" and "4:30 pm"
        if ["am", "pm", "a.m", "p.m"].contains(&next) {
            if let Some((hour, minute, _)) = clock(&format!("{word}{}", next.replace('.', ""))) {
                return Some((at, (hour, minute), at + 2));
            }
        }
        // "4-5pm", "4pm-5pm", "16:00-17:00": the start counts, with the half of the day of the end when it has none.
        if let Some((from, to)) = word.split_once('-') {
            let half = |word: &str| ["am", "pm"].into_iter().find(|half| word.ends_with(half));
            let from = match (half(from), half(to)) {
                (None, Some(half)) => format!("{from}{half}"),
                _ => from.into(),
            };
            if let (Some((hour, minute, _)), Some(_)) = (clock(&from), clock(to)) {
                return Some((at, (hour, minute), at + 1));
            }
        }
        clock(word).filter(|(.., half)| *half || word.contains(':')).map(|(hour, minute, _)| (at, (hour, minute), at + 1))
    })?;
    // The day beside the time counts first; a mail can name other days further down.
    let near = &words[at.saturating_sub(8)..(after + 6).min(words.len())];
    let date = day(near, sent.date_naive()).or_else(|| day(&words, sent.date_naive())).unwrap_or(sent.date_naive());
    let naive = date.and_time(NaiveTime::from_hms_opt(hour, minute, 0)?);
    // The zone can follow the end: "4pm - 5pm UTC".
    match words[after.min(words.len())..].iter().take(3).find_map(|word| zone(word)) {
        Some(zone) => zone.from_local_datetime(&naive).single().map(|time| time.with_timezone(&Local)),
        None => Local.from_local_datetime(&naive).earliest(),
    }
}

/// "Invitation: Weekly sync @ Tue Dec 29, 2026 4pm" is "Weekly sync".
fn title(subject: &str) -> String {
    let mut rest = subject.trim();
    while let Some(short) = ["Invitation:", "Updated invitation:", "Re:", "RE:", "Fwd:", "FW:"].iter().find_map(|start| rest.strip_prefix(start)) {
        rest = short.trim_start();
    }
    rest.split(" @ ").next().unwrap_or(rest).trim().into()
}

/// A meeting in plain words. A link without a time counts as "join now".
pub fn in_text(subject: &str, body: &str, sent: DateTime<Local>) -> Option<Found> {
    let join = join_link(subject).or_else(|| join_link(body)).unwrap_or_default();
    let start = time_in(subject, sent).or_else(|| time_in(body, sent));
    if join.is_empty() {
        // Without a link the words must speak of a meeting, close to the time and in a short text: a newsletter names times too.
        let short = body.len() < 600;
        let says = format!("{subject} {body}").to_lowercase();
        let meets = says.split(|c: char| !c.is_alphanumeric()).any(|word| ["meeting", "meet", "call", "standup", "sync", "huddle", "catchup"].contains(&word));
        if !short || !meets {
            return None;
        }
    }
    let (start, lasts) = match start {
        Some(start) => (start, 60),
        None if !join.is_empty() => (sent, 30),
        None => return None,
    };
    Some(Found { title: title(subject), start, end: start + Duration::minutes(lasts), join, uid: String::new() })
}

/// The date on which a time zone changes, from "FREQ=YEARLY;BYMONTH=3;BYDAY=2SU".
fn change_day(rule: &str, year: i32) -> Option<NaiveDate> {
    let part = |name: &str| rule.split(';').find_map(|part| part.strip_prefix(name)?.strip_prefix('='));
    let (month, by) = (part("BYMONTH")?.parse().ok()?, part("BYDAY")?);
    let (count, weekday) = by.split_at_checked(by.len().checked_sub(2)?)?;
    let weekday = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"].iter().position(|name| *name == weekday)? as i64;
    let count: i64 = count.parse().ok()?;
    let first = NaiveDate::from_ymd_opt(year, month, 1)?;
    if count > 0 {
        Some(first + Duration::days((7 + weekday - first.weekday().num_days_from_monday() as i64) % 7 + 7 * (count - 1)))
    } else {
        let last = first.checked_add_months(chrono::Months::new(1))?.pred_opt()?;
        Some(last - Duration::days((7 + last.weekday().num_days_from_monday() as i64 - weekday) % 7 + 7 * (-count - 1)))
    }
}

/// Long lines go on in the next one, after a space.
fn unfold(file: &str) -> String {
    file.replace("\r\n", "\n").replace("\n ", "").replace("\n\t", "")
}

/// The id of the meeting this invitation file takes back.
pub fn cancelled(file: &str) -> Option<String> {
    let file = unfold(file);
    let off = file.lines().any(|line| line == "METHOD:CANCEL" || line == "STATUS:CANCELLED");
    off.then(|| file.lines().find_map(|line| line.strip_prefix("UID:")).unwrap_or_default().trim().to_string())
}

/// The invitation file of a mail (text/calendar). A cancelled meeting is none.
pub fn in_invite(file: &str) -> Option<Found> {
    let file = unfold(file);
    if cancelled(&file).is_some() {
        return None;
    }
    // (zone name, daylight, seconds from UTC, rule)
    let mut zones: Vec<(String, bool, i32, String)> = Vec::new();
    let (mut zone_name, mut part, mut offset, mut rule) = (String::new(), "", 0, String::new());
    let (mut start, mut end, mut summary, mut words, mut uid) = (None, None, String::new(), String::new(), String::new());
    for line in file.lines() {
        let Some((name, value)) = line.split_once(':') else { continue };
        let (name, options) = name.split_once(';').unwrap_or((name, ""));
        match (name, value) {
            ("BEGIN", "VTIMEZONE" | "STANDARD" | "DAYLIGHT" | "VEVENT" | "VALARM") => {
                part = value;
                rule.clear();
            }
            ("END", "STANDARD" | "DAYLIGHT") => zones.push((zone_name.clone(), value == "DAYLIGHT", offset, rule.clone())),
            ("END", "VALARM") => part = "VEVENT",
            // Only the first event: later ones are changed dates of a series.
            ("END", "VEVENT") => break,
            ("TZID", _) if part == "VTIMEZONE" => zone_name = value.into(),
            ("TZOFFSETTO", _) => {
                let number: i32 = value.trim().parse().ok()?;
                offset = (number / 100 * 60 + number % 100) * 60;
            }
            ("RRULE", _) if part != "VEVENT" => rule = value.into(),
            ("DTSTART" | "DTEND", _) if part == "VEVENT" => {
                let time = moment(value, options, &zones);
                if name == "DTSTART" { start = time } else { end = time }
            }
            ("UID", _) if part == "VEVENT" => uid = value.trim().into(),
            ("SUMMARY", _) if part == "VEVENT" => summary = plain(value),
            ("LOCATION" | "DESCRIPTION" | "URL" | "X-GOOGLE-CONFERENCE" | "X-MICROSOFT-SKYPETEAMSMEETINGURL", _) if part == "VEVENT" => {
                words.push_str(&plain(value));
                words.push(' ');
            }
            _ => {}
        }
    }
    let start = start?;
    Some(Found { title: summary, start, end: end.filter(|end| *end > start).unwrap_or(start + Duration::hours(1)), join: join_link(&words).unwrap_or_default(), uid })
}

fn plain(value: &str) -> String {
    value.replace("\\n", " ").replace("\\N", " ").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// "20261229T103000Z", or a time in the zone the options name. A whole day has no time and is no meeting.
fn moment(value: &str, options: &str, zones: &[(String, bool, i32, String)]) -> Option<DateTime<Local>> {
    let naive = NaiveDateTime::parse_from_str(value.trim().trim_end_matches('Z'), "%Y%m%dT%H%M%S").ok()?;
    if value.trim().ends_with('Z') {
        return Some(Utc.from_utc_datetime(&naive).with_timezone(&Local));
    }
    let name = options.split(';').find_map(|option| option.strip_prefix("TZID=")).map(|name| name.trim_matches('"'));
    let Some(name) = name else { return Local.from_local_datetime(&naive).earliest() };
    let known: Vec<_> = zones.iter().filter(|zone| zone.0 == name).collect();
    let seconds = match (known.iter().rfind(|z| !z.1), known.iter().rfind(|z| z.1)) {
        (Some(winter), Some(summer)) => {
            let on = change_day(&summer.3, naive.year())?;
            let off = change_day(&winter.3, naive.year())?;
            // South of the equator summer goes over the new year.
            let summer_now = if on < off { naive.date() >= on && naive.date() < off } else { naive.date() >= on || naive.date() < off };
            if summer_now { summer.2 } else { winter.2 }
        }
        (Some(only), None) | (None, Some(only)) => only.2,
        // An unknown zone: no time is better than a wrong one.
        (None, None) => return None,
    };
    FixedOffset::east_opt(seconds)?.from_local_datetime(&naive).single().map(|time| time.with_timezone(&Local))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(month: u32, day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, month, day, hour, minute, 0).unwrap()
    }
    // 29 December 2026 is a Tuesday.
    fn sent() -> DateTime<Local> {
        at(12, 29, 10, 0)
    }

    #[test]
    fn only_real_meeting_addresses_count() {
        for good in ["https://zoom.us/j/123?pwd=x", "https://acme.zoom.us/j/123", "https://meet.google.com/abc-defg-hij", "https://teams.microsoft.com/l/meetup-join/19%3a", "https://acme.webex.com/meet/ann"] {
            assert!(is_join(good), "{good}");
        }
        for bad in ["https://zoom.us.evil.com/j/123", "https://evilzoom.us/j/123", "https://zoom.us@evil.com/j/1", "http://zoom.us/j/123", "https://zoom.us/pricing", "https://meet.google.com/landing", "https://evil.com/?https://zoom.us/j/1"] {
            assert!(!is_join(bad), "{bad}");
        }
        assert_eq!(join_link("Join (https://zoom.us/j/9?a=1&amp;b=2). Bye").as_deref(), Some("https://zoom.us/j/9?a=1&b=2"));
    }

    #[test]
    fn times_as_people_write_them() {
        for (text, time) in [
            ("lets meet at 4pm", at(12, 29, 16, 0)),
            ("call 4:30 PM today", at(12, 29, 16, 30)),
            ("call at 16:00 tomorrow", at(12, 30, 16, 0)),
            ("Thursday 9am works", at(12, 31, 9, 0)),
            ("sync 4-5pm", at(12, 29, 16, 0)),
            ("Tue Dec 29, 2026 4pm \u{2013} 5pm", at(12, 29, 16, 0)),
            ("30 December, 11.30 am", at(12, 30, 11, 30)),
            ("12am 2026-12-31", at(12, 31, 0, 0)),
        ] {
            assert_eq!(time_in(text, sent()), Some(time), "{text}");
        }
        for text in ["we have 4 people", "version 1.16", "room 12", "https://zoom.us/j/16:00"] {
            assert_eq!(time_in(text, sent()), None, "{text}");
        }
        assert_eq!(time_in("4pm UTC", sent()).unwrap().with_timezone(&Utc).format("%d %H:%M").to_string(), "29 16:00");
        assert_eq!(time_in("4pm - 5pm IST", sent()).unwrap().with_timezone(&Utc).format("%d %H:%M").to_string(), "29 10:30");
        assert_eq!(time_in("4 January 3pm", sent()).unwrap().year(), 2027);
    }

    #[test]
    fn a_meeting_needs_a_link_or_the_word() {
        let found = in_text("Invitation: Weekly sync @ Tue Dec 29, 2026 4pm", "Join https://meet.google.com/abc-defg-hij", sent()).unwrap();
        assert_eq!((found.title.as_str(), found.start, found.join.as_str()), ("Weekly sync", at(12, 29, 16, 0), "https://meet.google.com/abc-defg-hij"));
        assert_eq!(in_text("", "team meeting at 4pm", sent()).unwrap().join, "");
        assert_eq!(in_text("Sale", "ends at 4pm", sent()), None);
        // "Join now" has no time.
        assert_eq!(in_text("", "hop on https://zoom.us/j/1", sent()).unwrap().start, sent());
    }

    #[test]
    fn invitations_with_and_without_a_zone() {
        let event = |start: &str| format!("BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VTIMEZONE\r\nTZID:Eastern\r\nBEGIN:STANDARD\r\nTZOFFSETTO:-0500\r\nRRULE:FREQ=YEARLY;BYDAY=1SU;BYMONTH=11\r\nEND:STANDARD\r\nBEGIN:DAYLIGHT\r\nTZOFFSETTO:-0400\r\nRRULE:FREQ=YEARLY;BYDAY=2SU;BYMONTH=3\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\n{start}\r\nSUMMARY:Plan\\, part 2\r\nDESCRIPTION:Join https://zoom.us/j/12\r\n 34\\nBye\r\nEND:VEVENT\r\nEND:VCALENDAR");
        let utc = |start: &str| in_invite(&event(start)).unwrap().start.with_timezone(&Utc).format("%m-%d %H:%M").to_string();
        assert_eq!(utc("DTSTART:20261229T103000Z"), "12-29 10:30");
        assert_eq!(utc("DTSTART;TZID=Eastern:20261229T100000"), "12-29 15:00");
        assert_eq!(utc("DTSTART;TZID=Eastern:20260701T100000"), "07-01 14:00");
        let found = in_invite(&event("DTSTART:20261229T103000Z")).unwrap();
        assert_eq!((found.title.as_str(), found.join.as_str()), ("Plan, part 2", "https://zoom.us/j/1234"));
        assert_eq!(in_invite(&event("DTSTART;TZID=Mars:20261229T100000")), None);
        assert_eq!(in_invite(&event("DTSTART;VALUE=DATE:20261229")), None);
        assert_eq!(in_invite(&event("DTSTART:20261229T103000Z").replace("REQUEST", "CANCEL")), None);
    }
}
