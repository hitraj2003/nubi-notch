//! Nubi's own notes for the daily summary: one line of JSON per finished turn, a file per local day.
use crate::state::Session;
use chrono::{Local, NaiveDate, TimeZone};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const TEXT_MAX: usize = 400;
const FILES_MAX: usize = 40;
const KEEP_DAYS: i64 = 90;

/// One finished turn, from Nubi's notes or from a session file.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Entry {
    pub ended_ms: u64,
    pub took_ms: u64,
    pub provider: String,
    pub session_id: String,
    /// The full working folder.
    pub folder: String,
    pub name: String,
    pub asked: String,
    pub files: Vec<String>,
    pub tests: Option<bool>,
    pub failed: bool,
    pub message: String,
}

impl Entry {
    /// Keeps long texts and file lists short.
    pub fn cut(&mut self) {
        for text in [&mut self.asked, &mut self.message] {
            if let Some((at, _)) = text.char_indices().nth(TEXT_MAX) {
                text.truncate(at);
            }
        }
        self.files.truncate(FILES_MAX);
    }
}

/// Nubi's own writer runs in a temp folder named "nubi-...". Its turns are not the person's work.
pub fn own_writer(folder: &str) -> bool {
    let plain = |path: &str| path.trim_start_matches(r"\\?\").replace('/', "\\").to_lowercase();
    let folder = plain(folder);
    let temp = std::env::temp_dir();
    // The temp folder can be given in its short (8.3) form.
    [Some(temp.clone()), temp.canonicalize().ok()].into_iter().flatten().any(|temp| {
        let temp = plain(&temp.to_string_lossy());
        folder.strip_prefix(temp.trim_end_matches('\\')).is_some_and(|rest| rest.starts_with("\\nubi-"))
    })
}

/// The note for the turn that just ended in this session. None when there is nothing to keep.
pub fn of_turn(session: &Session) -> Option<Entry> {
    let done = session.done.as_ref()?;
    if done.took_ms == 0 && done.asked.trim().is_empty() && done.files.is_empty() {
        return None;
    }
    let folder = session.cwd.clone().unwrap_or_default();
    if own_writer(&folder) {
        return None;
    }
    let mut entry = Entry {
        ended_ms: done.ended_ms,
        took_ms: done.took_ms,
        provider: session.provider.clone(),
        session_id: session.session_id.clone(),
        folder,
        name: session.name.clone(),
        asked: done.asked.clone(),
        files: done.files.clone(),
        tests: done.tests,
        failed: done.failed,
        message: done.message.clone(),
    };
    entry.cut();
    Some(entry)
}

pub fn local_date(ms: u64) -> NaiveDate {
    Local.timestamp_millis_opt(ms as i64).earliest().unwrap_or_else(Local::now).date_naive()
}

fn file(dir: &Path, date: NaiveDate) -> PathBuf {
    dir.join("activity").join(format!("{}.jsonl", date.format("%Y-%m-%d")))
}

/// Adds one line to the file of the day the turn ended. A failure only loses this note.
pub fn note(dir: &Path, entry: &Entry) {
    let mut entry = entry.clone();
    entry.cut();
    if let Err(error) = append(&file(dir, local_date(entry.ended_ms)), &entry) {
        eprintln!("[nubi] daily note: {error}");
    }
}

fn append(path: &Path, entry: &Entry) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let mut file = std::fs::OpenOptions::new().read(true).append(true).create(true).open(path)?;
    let mut line = Vec::new();
    if file.seek(SeekFrom::End(0))? > 0 {
        let mut last = [0u8];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
        // A crash can leave half a line: the next note starts its own.
        if last[0] != b'\n' {
            line.push(b'\n');
        }
    }
    serde_json::to_writer(&mut line, entry)?;
    line.push(b'\n');
    file.write_all(&line)
}

/// The notes of one day. Broken lines are skipped.
pub fn read(dir: &Path, date: NaiveDate) -> Vec<Entry> {
    let Ok(file) = std::fs::File::open(file(dir, date)) else {
        return vec![];
    };
    std::io::BufReader::new(file)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_slice::<Entry>(&line).ok())
        .filter(|entry| entry.ended_ms > 0)
        .collect()
}

/// Deletes the note files older than 90 days, and nothing else.
pub fn clean(dir: &Path, today: NaiveDate) {
    let Ok(files) = std::fs::read_dir(dir.join("activity")) else {
        return;
    };
    for found in files.flatten() {
        let name = found.file_name().to_string_lossy().into_owned();
        let date = name.strip_suffix(".jsonl").filter(|day| day.len() == 10).and_then(|day| NaiveDate::parse_from_str(day, "%Y-%m-%d").ok());
        if date.is_some_and(|date| (today - date).num_days() > KEEP_DAYS) {
            let _ = std::fs::remove_file(found.path());
        }
    }
}

#[cfg(test)]
pub(crate) fn test_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("daily-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(asked: &str) -> Entry {
        Entry { ended_ms: 1_800_000_000_000, provider: "claude".into(), session_id: "s".into(), asked: asked.into(), ..Default::default() }
    }

    #[test]
    fn a_half_line_is_skipped_and_the_next_note_is_whole() {
        let dir = test_dir("activity-half");
        let date = local_date(entry("").ended_ms);
        note(&dir, &entry("one"));
        let mut raw = std::fs::OpenOptions::new().append(true).open(file(&dir, date)).unwrap();
        raw.write_all(b"{\"ended_ms\":18000").unwrap();
        note(&dir, &entry("two"));
        let asked: Vec<String> = read(&dir, date).into_iter().map(|e| e.asked).collect();
        assert_eq!(asked, ["one", "two"]);
        note(&dir, &entry(&"é".repeat(500)));
        assert_eq!(read(&dir, date)[2].asked.chars().count(), 400);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_notes_older_than_90_days_are_deleted() {
        let dir = test_dir("activity-old");
        let today = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap();
        let folder = dir.join("activity");
        std::fs::create_dir_all(&folder).unwrap();
        let day = |ago: u64| format!("{}.jsonl", today - chrono::Days::new(ago));
        for name in [day(0), day(90), day(91), "notes.jsonl".into(), "2020-01-01.txt".into()] {
            std::fs::write(folder.join(name), "x").unwrap();
        }
        clean(&dir, today);
        assert!(!folder.join(day(91)).exists());
        for name in [day(0), day(90), "notes.jsonl".into(), "2020-01-01.txt".into()] {
            assert!(folder.join(&name).exists(), "{name}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_finished_turn_becomes_a_note_with_its_last_message() {
        let mut state = crate::state::Inner::default();
        let send = |state: &mut crate::state::Inner, event: &str, message: Option<&str>| {
            state.on_event(&crate::protocol::HookMsg {
                provider: "claude".into(),
                session_id: "s".into(),
                event: event.into(),
                cwd: Some(r"C:\work\app".into()),
                message: message.map(String::from),
                ..Default::default()
            });
        };
        send(&mut state, "UserPromptSubmit", Some("add a page"));
        send(&mut state, "Stop", Some("Added it."));
        let note = of_turn(&state.sessions["claude:s"]).unwrap();
        assert_eq!((note.asked.as_str(), note.message.as_str(), note.folder.as_str()), ("add a page", "Added it.", r"C:\work\app"));
        // A second end with nothing before it is not a turn.
        send(&mut state, "Stop", None);
        assert_eq!(of_turn(&state.sessions["claude:s"]), None);
    }

    #[test]
    fn nubis_own_writer_is_known() {
        let temp = std::env::temp_dir();
        assert!(own_writer(&temp.join("nubi-ask-1-2").to_string_lossy()));
        assert!(!own_writer(&temp.join("other").to_string_lossy()));
        assert!(!own_writer(r"C:\work\nubi-notch"));
    }
}
