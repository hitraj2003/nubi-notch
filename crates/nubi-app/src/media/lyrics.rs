//! Lyrics for the Music tab from LRCLIB (https://lrclib.net), a free public lyrics database.
//! Synced lyrics come as LRC text: one `[mm:ss.xx]line` per row.
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Start of the line in seconds.
    pub at: f32,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Lyrics {
    /// Lines with start times, sorted.
    Synced(Vec<Line>),
    /// Lines without times.
    Plain(Vec<String>),
    Instrumental,
    None,
}

/// What a track is looked up by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Query {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// Whole seconds; 0 when unknown.
    pub seconds: u32,
}

/// Parses LRC text. Rows without a time tag (headers like `[ar:...]`) are skipped; a row with
/// several time tags repeats its text at each time.
pub fn parse(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    for row in text.lines() {
        let mut rest = row.trim();
        let mut times = Vec::new();
        while let Some(tag) = rest.strip_prefix('[') {
            let Some(end) = tag.find(']') else { break };
            match stamp(&tag[..end]) {
                Some(at) => times.push(at),
                None => break,
            }
            rest = &tag[end + 1..];
        }
        let text = rest.trim();
        lines.extend(times.into_iter().map(|at| Line { at, text: text.to_string() }));
    }
    lines.sort_by(|a, b| a.at.total_cmp(&b.at));
    lines
}

/// `mm:ss`, `mm:ss.xx` or `mm:ss.xxx` as seconds.
fn stamp(tag: &str) -> Option<f32> {
    let (minutes, seconds) = tag.split_once(':')?;
    let minutes: u32 = minutes.trim().parse().ok()?;
    let seconds: f32 = seconds.trim().parse().ok()?;
    (0.0..60.0).contains(&seconds).then_some(minutes as f32 * 60. + seconds)
}

/// Index of the line playing at `position` seconds, or `None` before the first line.
pub fn current(lines: &[Line], position: f32) -> Option<usize> {
    lines.partition_point(|line| line.at <= position).checked_sub(1)
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    #[serde(default)]
    instrumental: bool,
    /// Track length in seconds; 0 when LRCLIB has none.
    #[serde(default)]
    duration: f32,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

fn from_record(record: Record) -> Lyrics {
    if let Some(lines) = record.synced_lyrics.as_deref().map(parse).filter(|lines| !lines.is_empty()) {
        return Lyrics::Synced(lines);
    }
    if record.instrumental {
        return Lyrics::Instrumental;
    }
    match record.plain_lyrics {
        Some(text) if !text.trim().is_empty() => Lyrics::Plain(text.lines().map(str::to_string).collect()),
        _ => Lyrics::None,
    }
}

/// Looks the track up on LRCLIB: the exact match first, then a search by title and artist.
/// Network errors count as "no lyrics" so the tab never shows an error for a missing song.
pub fn fetch(query: &Query) -> Lyrics {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("Nubi/", env!("CARGO_PKG_VERSION"), " (https://github.com/hitraj2003/nubi-notch)"))
        .build();
    let mut exact = agent
        .get("https://lrclib.net/api/get")
        .query("track_name", &query.title)
        .query("artist_name", &query.artist);
    if !query.album.is_empty() {
        exact = exact.query("album_name", &query.album);
    }
    if query.seconds > 0 {
        exact = exact.query("duration", &query.seconds.to_string());
    }
    // The exact endpoint needs an artist; skip it for browser videos that report none.
    let exact = (!query.artist.trim().is_empty()).then_some(exact);
    let mut fallback = exact.and_then(|exact| exact.call().ok()).and_then(|response| response.into_json::<Record>().ok())
        .map(from_record).unwrap_or(Lyrics::None);
    if matches!(fallback, Lyrics::Synced(_)) {
        return fallback;
    }
    let search = |request: ureq::Request| -> Lyrics {
        let Some(records) = request.call().ok().and_then(|response| response.into_json::<Vec<Record>>().ok()) else {
            return Lyrics::None;
        };
        // Prefer a synced result, and among those the one whose length is closest to the
        // playing track: a short edit or another version has different line times.
        let mut best = Lyrics::None;
        let mut best_gap = f32::INFINITY;
        for record in records {
            let gap = if query.seconds > 0 && record.duration > 0. {
                (record.duration - query.seconds as f32).abs()
            } else {
                f32::MAX
            };
            match from_record(record) {
                synced @ Lyrics::Synced(_) => {
                    if !matches!(best, Lyrics::Synced(_)) || gap < best_gap {
                        best = synced;
                        best_gap = gap;
                    }
                }
                other => best = prefer(best, other),
            }
        }
        best
    };
    for (title, artist) in search_queries(query) {
        let mut request = agent.get("https://lrclib.net/api/search").query("track_name", &title);
        if !artist.is_empty() {
            request = request.query("artist_name", &artist);
        }
        match search(request) {
            found @ Lyrics::Synced(_) => return found,
            found => fallback = prefer(fallback, found),
        }
    }
    fallback
}

// Keep searching after plain/instrumental matches: a later query may have timestamps.
fn prefer(old: Lyrics, new: Lyrics) -> Lyrics {
    let rank = |lyrics: &Lyrics| match lyrics {
        Lyrics::Synced(_) => 3, Lyrics::Plain(_) => 2,
        Lyrics::Instrumental => 1, Lyrics::None => 0,
    };
    if rank(&new) > rank(&old) { new } else { old }
}

/// Remove upload annotations without damaging Unicode song names.
fn without_annotations(title: &str) -> String {
    let mut out = String::new();
    let mut depth: usize = 0;
    for ch in title.chars() {
        match ch {
            '(' | '[' | '{' => { depth += 1; out.push(' '); }
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => break,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn descriptor(word: &str) -> bool {
    matches!(word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().as_str(),
        "slowed" | "slow" | "reverb" | "reverbed" | "lofi" | "lo-fi" | "lyrics" | "lyric"
        | "official" | "video" | "audio" | "visualizer" | "sped" | "nightcore" | "hd" | "4k")
}

fn clean_suffix(title: &str) -> String {
    let words: Vec<_> = title.split_whitespace().collect();
    let end = (1..words.len()).find(|&index| descriptor(words[index])
        && words[index..].iter().all(|word| descriptor(word)
            || matches!(word.to_lowercase().as_str(), "+" | "&" | "and" | "music" | "version" | "edit" | "up")))
        .unwrap_or(words.len());
    words[..end].join(" ").trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '\u{2013}' | '\u{2014}' | '+' | '&')).to_string()
}

/// Bare song name, with upload suffixes and bracketed credits removed.
fn bare_title(title: &str) -> String {
    let clean = without_annotations(title);
    let end = [" - ", " \u{2013} ", " \u{2014} ", " ft.", " feat."].iter()
        .filter_map(|sep| clean.find(sep)).min().unwrap_or(clean.len());
    clean_suffix(&clean[..end])
}

fn clean_artist(artist: &str) -> String {
    let lower = artist.to_lowercase();
    if lower.split(|c: char| !c.is_alphanumeric()).any(|word| matches!(word, "lofi" | "topic" | "vevo"))
        || lower.ends_with("vevo") || lower.contains("lo-fi") {
        String::new()
    } else {
        artist.trim().to_string()
    }
}

/// Ordered and deduplicated fallbacks; channel metadata must not constrain a song lookup.
fn search_queries(query: &Query) -> Vec<(String, String)> {
    let title = without_annotations(&query.title);
    let artist = clean_artist(&query.artist);
    let mut queries = Vec::new();
    let mut add = |title: String, artist: String| {
        if !title.is_empty() && !queries.contains(&(title.clone(), artist.clone())) {
            queries.push((title, artist));
        }
    };
    let split = [" - ", " \u{2013} ", " \u{2014} "].iter().find_map(|sep| title.split_once(sep))
        .filter(|(left, right)| !left.trim().is_empty() && !clean_suffix(right).is_empty());
    if let Some((left, right)) = split {
        add(clean_suffix(right), clean_artist(left));
    }
    if !artist.is_empty() {
        add(query.title.trim().to_string(), artist.clone());
        add(bare_title(&query.title), artist);
    }
    if let Some((_, right)) = split {
        add(clean_suffix(right), String::new());
    }
    add(bare_title(&query.title), String::new());
    queries
}

#[cfg(test)]
mod tests {
    #[test]
    fn later_synced_fallback_beats_earlier_plain_and_empty_results() {
        let plain = Lyrics::Plain(vec!["plain".into()]);
        let synced = Lyrics::Synced(parse("[00:01]synced"));
        let best = [plain.clone(), Lyrics::None, Lyrics::Instrumental, synced.clone()]
            .into_iter().fold(Lyrics::None, prefer);
        assert_eq!(best, synced);
        assert_eq!(prefer(plain.clone(), Lyrics::Instrumental), plain);
    }

    #[test]
    fn bare_titles() {
        assert_eq!(super::bare_title("Alfaaz (Hamza malik [x]) | Lofi"), "Alfaaz");
        assert_eq!(super::bare_title("Song - Slowed"), "Song");
    }

    #[test]
    fn cleans_youtube_titles_and_channel_artists() {
        assert_eq!(super::bare_title("Alfaaz (Hamza malik zain zohaib) slowed reverb | lofi"), "Alfaaz");
        assert_eq!(super::bare_title("Song [Official Video] - lyrics"), "Song");
        assert_eq!(super::bare_title("\u{65e5}\u{672c}\u{8a9e} slowed + reverb"), "\u{65e5}\u{672c}\u{8a9e}");
        assert_eq!(super::bare_title("Song Official Audio HD"), "Song");
        assert_eq!(super::bare_title("Video Games"), "Video Games");
        assert_eq!(super::bare_title("Slow Dancing in the Dark"), "Slow Dancing in the Dark");
        for artist in ["AK Lofi", "Singer - Topic", "SingerVEVO", "Lo-Fi Channel"] {
            assert!(super::clean_artist(artist).is_empty());
        }
        assert_eq!(super::clean_artist("Hamza Malik"), "Hamza Malik");
    }

    #[test]
    fn searches_embedded_artist_then_title_without_channel() {
        let query = Query { title: "Hamza Malik - Alfaaz (Official Video) slowed reverb | lofi".into(),
            artist: "AK Lofi".into(), album: String::new(), seconds: 0 };
        let queries = search_queries(&query);
        assert_eq!(queries[0], ("Alfaaz".into(), "Hamza Malik".into()));
        assert_eq!(queries[1], ("Alfaaz".into(), String::new()));
        assert!(queries.iter().all(|(_, artist)| artist != "AK Lofi"));
        assert_eq!(bare_title("Song - Slowed"), "Song");
        assert_eq!(bare_title("Song [unfinished"), "Song");
    }

    use super::*;

    #[test]
    fn parses_times_headers_and_repeated_tags() {
        let lines = parse("[ar:Someone]\n[00:12.50]First\n[01:02.123][00:20.00]Chorus\n[00:30]  \nno tag\n");
        let got: Vec<(f32, &str)> = lines.iter().map(|line| (line.at, line.text.as_str())).collect();
        assert_eq!(got, [(12.5, "First"), (20.0, "Chorus"), (30.0, ""), (62.123, "Chorus")]);
    }

    #[test]
    fn current_line_follows_position() {
        let lines = parse("[00:05.00]a\n[00:10.00]b\n[00:15.00]c");
        assert_eq!(current(&lines, 1.0), None);
        assert_eq!(current(&lines, 5.0), Some(0));
        assert_eq!(current(&lines, 14.9), Some(1));
        assert_eq!(current(&lines, 300.0), Some(2));
    }

    #[test]
    fn synced_wins_then_instrumental_then_plain() {
        let record = |synced: Option<&str>, plain: Option<&str>, instrumental| Record { duration: 0.,
            instrumental,
            plain_lyrics: plain.map(str::to_string),
            synced_lyrics: synced.map(str::to_string),
        };
        assert!(matches!(from_record(record(Some("[00:01.00]x"), Some("x"), false)), Lyrics::Synced(_)));
        assert_eq!(from_record(record(None, None, true)), Lyrics::Instrumental);
        assert_eq!(from_record(record(None, Some("a\nb"), false)), Lyrics::Plain(vec!["a".into(), "b".into()]));
        assert_eq!(from_record(record(Some(""), Some("  "), false)), Lyrics::None);
    }
}
