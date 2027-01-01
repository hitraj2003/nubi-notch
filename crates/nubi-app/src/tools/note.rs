//! Debounced plain-text note, stored beside settings.json with an atomic replacement.
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
pub const DEBOUNCE: Duration = Duration::from_millis(500);
pub struct Note {
    pub text: String,
    path: PathBuf,
    changed: Option<Instant>,
    pub failed: bool,
    /// Goes up with every change. It starts at the time, so an old one from before a restart does not fit by chance.
    pub version: u64,
}
impl Note {
    pub fn empty(path: PathBuf) -> Self {
        Self {
            text: String::new(),
            path,
            changed: None,
            failed: false,
            version: nubi_core::state::now_ms() / 1000,
        }
    }
    pub fn load(path: PathBuf) -> Result<Self, String> {
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        Ok(Self {
            text,
            ..Self::empty(path)
        })
    }
    pub fn edit(&mut self, text: String, now: Instant) {
        self.text = text;
        self.version += 1;
        self.changed = Some(now);
        self.failed = false;
    }
    pub fn dirty(&self) -> bool {
        self.changed.is_some()
    }
    pub fn due(&self, now: Instant) -> bool {
        !self.failed
            && self
                .changed
                .is_some_and(|changed| now.saturating_duration_since(changed) >= DEBOUNCE)
    }
    pub fn save(&mut self) -> Result<(), String> {
        if !self.dirty() {
            return Ok(());
        }
        let result = (|| -> std::io::Result<()> {
            if let Some(parent) = self.path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let temp = self.path.with_extension("txt.tmp");
            std::fs::write(&temp, &self.text)?;
            std::fs::rename(temp, &self.path)
        })();
        match result {
            Ok(()) => {
                self.changed = None;
                self.failed = false;
                Ok(())
            }
            Err(error) => {
                self.failed = true;
                Err(error.to_string())
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn debounce_restarts_then_saves_and_reloads() {
        let path = std::env::temp_dir().join(format!(
            "nubi-note-test-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let now = Instant::now();
        let mut note = Note::load(path.clone()).unwrap();
        note.edit("First".into(), now);
        assert!(!note.due(now + Duration::from_millis(499)));
        note.edit("Second\nline".into(), now + Duration::from_millis(400));
        assert!(!note.due(now + Duration::from_millis(899)));
        assert!(!path.exists());
        assert!(note.due(now + Duration::from_millis(900)));
        note.save().unwrap();
        assert!(!note.dirty());
        assert!(!note.due(now + Duration::from_secs(10)));
        assert_eq!(Note::load(path.clone()).unwrap().text, "Second\nline");
        note.edit("Replacement".into(), now);
        note.save().unwrap(); // Closing flushes without waiting.
        assert_eq!(Note::load(path.clone()).unwrap().text, "Replacement");
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn failures_retain_text_without_a_busy_retry_loop() {
        let path = std::env::temp_dir()
            .join(format!("nubi-note-missing-{}", std::process::id()))
            .join("bad\0name");
        let now = Instant::now();
        let mut note = Note::empty(path.clone());
        note.edit("Keep me".into(), now);
        assert!(note.save().is_err());
        assert!(note.dirty());
        assert!(!note.due(now + DEBOUNCE));
        assert_eq!(note.text, "Keep me");
        note.edit("Try again".into(), now);
        assert!(note.due(now + DEBOUNCE));
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}
