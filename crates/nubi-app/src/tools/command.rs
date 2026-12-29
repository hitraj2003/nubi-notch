//! The board's command line: decides what a typed line does. No side effects here.
use super::{calculator, timer};
use std::time::Duration;

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Minutes, as the timer field takes them.
    Timer(String),
    /// Seconds; -1 stays awake until turned off, 0 turns it off.
    Awake(i32),
    /// Minutes; `None` cancels.
    Lock(Option<String>),
    Note(String),
    Open(i32),
    Stopwatch,
    /// Pomodoro: focus time and breaks.
    Focus,
    /// Picks a color from the screen.
    Pick,
    Answer(String),
    /// Nothing else matched: look for it in the clipboard.
    Find(String),
    Problem(String),
}

const NAMES: [(&str, Action); 21] = [
    ("clipboard", Action::Open(0)),
    ("history", Action::Open(0)),
    ("calculator", Action::Open(1)),
    ("converter", Action::Open(9)),
    ("timer", Action::Open(2)),
    ("stopwatch", Action::Stopwatch),
    ("pomodoro", Action::Focus),
    ("focus", Action::Focus),
    ("awake", Action::Open(3)),
    ("keep awake", Action::Open(3)),
    ("lock", Action::Open(4)),
    ("auto-lock", Action::Open(4)),
    ("note", Action::Open(5)),
    ("color", Action::Pick),
    ("pick", Action::Pick),
    ("system", Action::Open(7)),
    ("monitor", Action::Open(7)),
    ("daily summary", Action::Open(10)),
    ("summary", Action::Open(10)),
    ("files", Action::Open(8)),
    ("shelf", Action::Open(8)),
];

/// Reads "25", "25m", "1h 30m" or "90 sec" as minutes. A bare number is minutes.
fn span(text: &str) -> Option<f64> {
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    let mut total = 0.;
    while !rest.is_empty() {
        let digits = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        let value: f64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let letters = rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
        total += match &rest[..letters] {
            "" | "m" | "min" | "mins" | "minute" | "minutes" => value,
            "h" | "hr" | "hrs" | "hour" | "hours" => value * 60.,
            "s" | "sec" | "secs" | "second" | "seconds" => value / 60.,
            _ => return None,
        };
        rest = rest[letters..].trim_start();
        // "25 30" is not a time.
        if letters == 0 && !rest.is_empty() {
            return None;
        }
    }
    Some(total)
}

/// Minutes the timer accepts, or why it does not.
fn minutes(value: f64) -> Result<(String, Duration), Action> {
    let text = value.to_string();
    timer::minutes(&text).map(|time| (text, time)).map_err(Action::Problem)
}

pub fn parse(input: &str) -> Option<Action> {
    let input = input.trim();
    if input.is_empty() {
        return None;
    }
    let lower = input.to_lowercase();
    let (verb, rest) = lower.split_once(char::is_whitespace).unwrap_or((&lower, ""));
    let rest = rest.trim();
    Some(match (verb, rest) {
        // The note keeps the capitals the user typed.
        ("note", text) if !text.is_empty() => Action::Note(input[verb.len()..].trim().into()),
        ("awake", "off") => Action::Awake(0),
        ("awake", "on") => Action::Awake(-1),
        ("lock", "off") => Action::Lock(None),
        ("timer" | "awake" | "lock", text) if span(text).is_some() => {
            match (verb, minutes(span(text).unwrap_or_default())) {
                (_, Err(problem)) => problem,
                ("timer", Ok((text, _))) => Action::Timer(text),
                ("lock", Ok((text, _))) => Action::Lock(Some(text)),
                (_, Ok((_, time))) => Action::Awake(time.as_secs() as i32),
            }
        }
        _ => {
            if let Some(value) = span(&lower) {
                return Some(match minutes(value) {
                    Ok((text, _)) => Action::Timer(text),
                    Err(problem) => problem,
                });
            }
            if lower.len() >= 2 {
                if let Some((_, action)) = NAMES.into_iter().find(|(name, _)| name.starts_with(&lower)) {
                    return Some(action);
                }
            }
            match calculator::calculate(input) {
                Ok(answer) => Action::Answer(answer),
                Err(error) if lower.starts_with(|c: char| c.is_ascii_digit() || "(-.".contains(c))
                    && (lower.contains(" to ") || !lower.contains(|c: char| c.is_alphabetic())) => Action::Problem(error),
                Err(_) => Action::Find(input.into()),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_line_does_what_it_says() {
        for (line, action) in [
            ("25", Action::Timer("25".into())),
            ("25m", Action::Timer("25".into())),
            ("1h 30m", Action::Timer("90".into())),
            ("Timer 90 sec", Action::Timer("1.5".into())),
            ("awake 2h", Action::Awake(7200)),
            ("awake off", Action::Awake(0)),
            ("lock 10", Action::Lock(Some("10".into()))),
            ("lock off", Action::Lock(None)),
            ("note Buy Milk", Action::Note("Buy Milk".into())),
            ("NOTE Ünï", Action::Note("Ünï".into())),
            ("cal", Action::Open(1)),
            ("awake", Action::Open(3)),
            ("pomo", Action::Focus),
            ("focus", Action::Focus),
            ("stopwatch", Action::Stopwatch),
            ("pick", Action::Pick),
            ("2*(3+4)", Action::Answer("14".into())),
            ("90 min to h", Action::Answer("1.5 h".into())),
            ("invoice 42", Action::Find("invoice 42".into())),
        ] {
            assert_eq!(parse(line), Some(action), "{line}");
        }
        assert_eq!(parse("  "), None);
        for line in ["0", "99999h", "12*", "12 cm to kg"] {
            assert!(matches!(parse(line), Some(Action::Problem(_))), "{line}: {:?}", parse(line));
        }
    }
}
