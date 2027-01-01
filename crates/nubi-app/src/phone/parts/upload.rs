//! Files that come from a phone in parts. They wait in memory until they are whole.
use super::lock;
use base64::Engine;
use serde_json::Value;
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const PART: usize = 150_000;
const MOST: usize = 50_000_000;
/// Unfinished ones of one phone.
const AT_ONCE: usize = 2;
const FORGET: Duration = Duration::from_secs(120);

pub struct Upload {
    phone: String,
    id: String,
    /// "clip" or "shelf"
    pub what: String,
    /// "text", "image" or "file"
    pub kind: String,
    /// Already one that Windows takes. Empty for the clipboard.
    pub name: String,
    parts: u64,
    next: u64,
    pub data: Vec<u8>,
    at: Instant,
}

static WAITING: Mutex<Vec<Upload>> = Mutex::new(Vec::new());

/// Takes one part. The whole thing comes back with its last one. What does not fit ends the upload.
pub fn part(phone: &str, action: &Value, now: Instant) -> Result<Option<Upload>, String> {
    let word = |name: &str| action[name].as_str().unwrap_or_default();
    let id = word("upload");
    if id.is_empty() || id.len() > 64 {
        return Err("The PC does not know this file".into());
    }
    let mut waiting = lock(&WAITING);
    waiting.retain(|one| now.saturating_duration_since(one.at) < FORGET);
    let before = waiting.iter().position(|one| one.phone == phone && one.id == id).map(|at| waiting.remove(at));
    let part = action["part"].as_u64().ok_or("Which part?")?;
    let mut upload = match before {
        Some(upload) => upload,
        None if part == 0 => {
            if waiting.iter().filter(|one| one.phone == phone).count() >= AT_ONCE {
                return Err("Two files are already on their way. Wait for them.".into());
            }
            begin(phone, id, action, now)?
        }
        None => return Err("This took too long. Send it again.".into()),
    };
    let same = (upload.what.as_str(), upload.kind.as_str(), Some(upload.parts)) == (word("what"), word("kind"), action["parts"].as_u64());
    if part != upload.next || !same {
        return Err("The parts came in the wrong order. Send it again.".into());
    }
    let data = word("data");
    // Asked before it is decoded.
    let piece = Some(data).filter(|data| data.len() <= PART.div_ceil(3) * 4).and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).ok());
    let last = part + 1 == upload.parts;
    // Only the last one is shorter, and only the only one is empty.
    let piece = piece.filter(|piece| if last { piece.len() <= PART && (part == 0 || !piece.is_empty()) } else { piece.len() == PART }).ok_or("A part of the file is broken. Send it again.")?;
    if upload.data.len() + piece.len() > MOST {
        return Err(TOO_LARGE.into());
    }
    upload.data.extend(piece);
    upload.next += 1;
    upload.at = now;
    if last {
        return Ok(Some(upload));
    }
    if waiting.is_empty() {
        std::thread::spawn(sweep);
    }
    waiting.push(upload);
    Ok(None)
}

const TOO_LARGE: &str = "This is too large. 50 MB fit.";

fn begin(phone: &str, id: &str, action: &Value, now: Instant) -> Result<Upload, String> {
    let word = |name: &str| action[name].as_str().unwrap_or_default();
    let (what, kind) = (word("what"), word("kind"));
    if !matches!((what, kind), ("clip", "text" | "image") | ("shelf", "text" | "image" | "file")) {
        return Err("The PC cannot take this".into());
    }
    let parts = action["parts"].as_u64().filter(|parts| *parts > 0).ok_or("How many parts?")?;
    if parts > MOST.div_ceil(PART) as u64 {
        return Err(TOO_LARGE.into());
    }
    let name = if what == "shelf" { crate::tools::phone::safe_name(word("name"))? } else { String::new() };
    Ok(Upload { phone: phone.into(), id: id.into(), what: what.into(), kind: kind.into(), name, parts, next: 0, data: Vec::new(), at: now })
}

/// Lets go of the memory when a phone does not come back. Ends with the last upload.
fn sweep() {
    loop {
        std::thread::sleep(FORGET / 4);
        let mut waiting = lock(&WAITING);
        waiting.retain(|one| one.at.elapsed() < FORGET);
        if waiting.is_empty() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn piece(id: &str, part: u64, parts: u64, bytes: usize) -> Value {
        let data = base64::engine::general_purpose::STANDARD.encode(vec![(part as u8).wrapping_add(1); bytes]);
        json!({ "do": "put", "what": "shelf", "upload": id, "name": "a.bin", "kind": "file", "part": part, "parts": parts, "data": data })
    }
    fn with(mut action: Value, name: &str, value: Value) -> Value {
        action[name] = value;
        action
    }

    #[test]
    fn parts_become_the_file_again() {
        let now = Instant::now();
        assert!(part("whole", &piece("a", 0, 3, PART), now).unwrap().is_none());
        // Another phone with the same number is another file.
        assert!(part("other", &piece("a", 1, 3, PART), now).is_err());
        assert!(part("whole", &piece("a", 1, 3, PART), now).unwrap().is_none());
        let whole = part("whole", &piece("a", 2, 3, 7), now).unwrap().unwrap();
        assert_eq!((whole.data.len(), whole.data[0], whole.data[PART], *whole.data.last().unwrap()), (2 * PART + 7, 1, 2, 3));
        assert!(part("whole", &piece("empty", 0, 1, 0), now).unwrap().unwrap().data.is_empty());
    }

    #[test]
    fn what_does_not_fit_is_refused_and_forgotten() {
        let now = Instant::now();
        for (n, wrong) in [
            piece("", 0, 1, 5), piece(&"x".repeat(65), 0, 1, 5), piece("w", 1, 2, 5), piece("w", 0, 0, 5), piece("w", 0, 335, PART), piece("w", 0, 2, 5), piece("w", 0, 1, PART + 1),
            with(piece("w", 0, 1, 5), "data", json!("not base64!")), with(piece("w", 0, 1, 5), "name", json!("..\\a.exe")), with(piece("w", 0, 1, 5), "name", json!("nul.txt")),
            with(piece("w", 0, 1, 5), "what", json!("art")), with(piece("w", 0, 1, 5), "part", Value::Null), with(with(piece("w", 0, 1, 5), "what", json!("clip")), "kind", json!("file")),
        ].into_iter().enumerate() {
            assert!(part("wrong", &wrong, now).is_err(), "{n}");
        }
        // Twice the same part, or another count: the upload is over.
        for (n, second) in [piece("w", 0, 3, PART), piece("w", 2, 3, 5), piece("w", 1, 4, PART), with(piece("w", 1, 3, PART), "kind", json!("text"))].into_iter().enumerate() {
            part("wrong", &piece("w", 0, 3, PART), now).unwrap();
            assert!(part("wrong", &second, now).is_err(), "{n}");
            assert!(part("wrong", &piece("w", 1, 3, PART), now).is_err(), "{n}");
        }
    }

    #[test]
    fn two_at_once_and_none_for_long() {
        let now = Instant::now();
        for id in ["a", "b"] {
            part("busy", &piece(id, 0, 2, PART), now).unwrap();
        }
        assert!(part("busy", &piece("c", 0, 2, PART), now).is_err());
        assert!(part("busy", &piece("a", 1, 2, 5), now).unwrap().is_some());
        assert!(part("busy", &piece("c", 0, 2, PART), now).unwrap().is_none());
        // Time only moves here for this phone: others in the list are from other tests.
        lock(&WAITING).iter_mut().filter(|one| one.phone == "busy").for_each(|one| one.at -= FORGET);
        assert!(part("busy", &piece("b", 1, 2, 5), now).is_err());
        assert!(!lock(&WAITING).iter().any(|one| one.phone == "busy"));
    }

    #[test]
    fn fifty_megabytes_are_the_most() {
        let now = Instant::now();
        for n in 0..333 {
            part("large", &piece("a", n, 334, PART), now).unwrap();
        }
        assert_eq!(part("large", &piece("a", 333, 334, PART), now).err().as_deref(), Some(TOO_LARGE));
    }
}
