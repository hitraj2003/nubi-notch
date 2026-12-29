//! What kind of work a request was, told from its words on this PC, without AI: similar work gets one tick.

/// Key and name, in the order of the page.
pub const KINDS: [(&str, &str); 8] = [
    ("build", "New work"), ("fix", "Fixes"), ("design", "Design"), ("test", "Tests and checks"),
    ("plan", "Planning and research"), ("write", "Writing"), ("release", "Releases"), ("other", "Other work"),
];

/// Words that tell the kind. The kind with most of them wins, the earlier one when they are even.
const WORDS: [(&str, &[&str]); 6] = [
    ("fix", &[
        "fix", "fixes", "fixed", "fixing", "bug", "bugs", "broken", "wrong", "crash", "crashes", "crashed", "error", "errors", "issue", "issues",
        "fail", "fails", "failed", "failing", "problem", "problems", "stuck", "slow", "isnt", "doesnt", "cant", "wont", "missing", "repair", "debug", "solve",
    ]),
    ("release", &["release", "releases", "publish", "deploy", "deployed", "install", "installer", "installed", "ship", "version", "push", "merge"]),
    ("test", &["test", "tests", "tested", "testing", "check", "checks", "verify", "review", "audit", "clippy", "lint", "coverage"]),
    ("write", &["docs", "documentation", "readme", "email", "translate", "article", "letter", "presentation", "slides", "changelog", "rewrite", "copywriting"]),
    ("design", &[
        "design", "designs", "redesign", "ui", "ux", "figma", "layout", "color", "colors", "colour", "colours", "font", "fonts", "icon", "icons",
        "theme", "mockup", "mockups", "spacing", "animation", "animations", "logo", "style", "styling", "css", "prototype",
    ]),
    ("plan", &["plan", "plans", "planning", "research", "idea", "ideas", "suggest", "suggestions", "compare", "explain", "why", "decide", "options", "analyze", "analyse", "roadmap"]),
];
/// Weak words: most requests of any kind have one, so they count only when nothing else does.
const BUILD: [&str; 16] = ["add", "adds", "added", "build", "create", "make", "implement", "feature", "features", "new", "support", "remove", "change", "update", "write", "move"];
const ASKS: [&str; 7] = ["what", "how", "which", "should", "can", "is", "where"];
/// A request says what it wants near its start; pasted text follows.
const LOOK_AT: usize = 60;

/// None when the words do not say, such as "yes, go on".
pub fn of(text: &str) -> Option<&'static str> {
    // "isn't" and "isnt" are the same word.
    let text = text.to_lowercase().replace(['\'', '’'], "");
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(LOOK_AT).collect();
    let mut best = (0, None);
    for (kind, known) in WORDS {
        let count = words.iter().filter(|w| known.contains(w)).count();
        if count > best.0 {
            best = (count, Some(kind));
        }
    }
    best.1
        .or_else(|| words.iter().any(|w| BUILD.contains(w)).then_some("build"))
        .or_else(|| (words.len() > 2 && ASKS.contains(&words[0])).then_some("plan"))
}

/// The kind of a commit: its label ("feat: ", "fix(app): ") before its words.
pub fn of_commit(subject: &str) -> Option<&'static str> {
    let label = subject.split_once(':').map_or("", |(label, _)| label);
    match label.split(['(', '!']).next().unwrap_or("").trim().to_lowercase().as_str() {
        "feat" => Some("build"),
        "fix" => Some("fix"),
        "docs" => Some("write"),
        "test" => Some("test"),
        "style" => Some("design"),
        _ => of(subject),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_tell_the_kind() {
        for (text, kind) in [
            ("add the page", "build"), ("Start with Windows isn't working on my device", "fix"), ("fix the test", "fix"),
            ("make the icons and colours calmer", "design"), ("make a release build", "release"), ("run the tests", "test"),
            ("why is it like this?", "plan"), ("how does the pipe know its owner", "plan"), ("update the readme", "write"),
        ] {
            assert_eq!(of(text), Some(kind), "{text}");
        }
        for text in ["yes", "continue work", "ok go on", ""] {
            assert_eq!(of(text), None, "{text}");
        }
        assert_eq!(of_commit("feat(app): fix button in the side list"), Some("build"));
        assert_eq!(of_commit("docs: full-size page pictures"), Some("write"));
        assert_eq!(of_commit("chore: release v0.1.6"), Some("release"));
    }
}
