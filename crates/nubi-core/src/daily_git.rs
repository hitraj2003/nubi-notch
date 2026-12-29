//! The person's own commits of one day. Read only; any error means "no commits".
use chrono::{Local, TimeZone};
use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;
const LIMIT: Duration = Duration::from_secs(5);
const AT_ONCE: usize = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    /// Unix milliseconds, author time.
    pub at_ms: u64,
    pub subject: String,
    hash: String,
}

#[derive(Debug, Default)]
pub struct Found {
    /// Folder asked for -> top folder of its repository. Folders without one are absent.
    pub tops: BTreeMap<String, String>,
    /// Top folder -> commits, oldest first.
    pub commits: BTreeMap<String, Vec<Commit>>,
}

fn git(folder: &str, args: &[&str]) -> Option<String> {
    let mut child = Command::new("git")
        .args(["-c", "core.fsmonitor=false", "-C", folder])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = Instant::now();
    let mut out = child.stdout.take()?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.read_to_end(&mut bytes);
        let _ = send.send(bytes);
    });
    let bytes = receive.recv_timeout(LIMIT).ok();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return bytes.filter(|_| status.success()).map(|b| String::from_utf8_lossy(&b).into_owned()),
            Ok(None) if started.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Runs `work` on every item, at most four at a time.
fn each<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = AtomicUsize::new(0);
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..AT_ONCE.min(items.len()) {
            scope.spawn(|| loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some(item) = items.get(at) else { break };
                let result = work(item);
                done.lock().unwrap().push((at, result));
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(at, _)| *at);
    done.into_iter().map(|(_, result)| result).collect()
}

fn stamp(ms: u64) -> Option<String> {
    Some(Local.timestamp_millis_opt(ms as i64).earliest()?.to_rfc3339())
}

fn log(folder: &str, from_ms: u64, to_ms: u64) -> Vec<Commit> {
    let email = git(folder, &["config", "user.email"]).unwrap_or_default();
    let email = email.trim();
    let (Some(since), Some(until), false) = (stamp(from_ms), stamp(to_ms), email.is_empty()) else {
        return vec![];
    };
    let out = git(folder, &[
        "log",
        "--all",
        "--no-merges",
        &format!("--since={since}"),
        &format!("--until={until}"),
        &format!("--author={email}"),
        "--fixed-strings",
        "-z",
        "--format=%H%x00%at%x00%ae%x00%s",
    ])
    .unwrap_or_default();
    let fields: Vec<&str> = out.split('\0').collect();
    let mut commits: Vec<Commit> = fields
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|c| c[2] == email)
        .filter_map(|c| {
            let at_ms = c[1].parse::<u64>().ok()? * 1000;
            (from_ms..to_ms).contains(&at_ms).then(|| Commit { at_ms, subject: c[3].trim().into(), hash: c[0].trim().into() })
        })
        .collect();
    commits.sort_by_key(|c| c.at_ms);
    commits
}

/// Commits made in `from_ms..to_ms` in the repositories of these folders.
pub fn commits(folders: &[String], from_ms: u64, to_ms: u64) -> Found {
    let tops = each(folders, |folder| {
        let top = git(folder, &["rev-parse", "--show-toplevel"])?;
        let top = top.trim().replace('/', "\\");
        (!top.is_empty()).then_some(top)
    });
    let mut found = Found::default();
    let mut repositories: BTreeMap<String, String> = BTreeMap::new();
    for (folder, top) in folders.iter().zip(tops) {
        let Some(top) = top else { continue };
        let top = repositories.entry(top.to_lowercase()).or_insert(top).clone();
        found.tops.insert(folder.clone(), top);
    }
    let repositories: Vec<String> = repositories.into_values().collect();
    let logs = each(&repositories, |top| log(top, from_ms, to_ms));
    // Two folders can share history (a copy, a worktree): a commit counts once.
    let mut seen = HashSet::new();
    for (top, mut commits) in repositories.into_iter().zip(logs) {
        commits.retain(|c| seen.insert(c.hash.clone()));
        found.commits.insert(top, commits);
    }
    found
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::activity::test_dir;

    /// A commit in a temp repository, authored at `at_ms`.
    pub(crate) fn commit(folder: &str, email: &str, at_ms: u64, subject: &str) {
        let date = format!("@{} +0000", at_ms / 1000);
        let status = Command::new("git")
            .args(["-C", folder, "-c", "core.hooksPath=nul", "-c", "commit.gpgsign=false", "-c", "user.name=Test"])
            .args(["-c", &format!("user.email={email}"), "commit", "-q", "--allow-empty", "--no-verify", "-m", subject])
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .creation_flags(NO_WINDOW)
            .status()
            .unwrap();
        assert!(status.success());
    }
    pub(crate) fn repository(folder: &str, email: &str) {
        std::fs::create_dir_all(folder).unwrap();
        assert!(git(folder, &["init", "-q"]).is_some());
        assert!(git(folder, &["config", "user.email", email]).is_some());
    }

    #[test]
    fn only_my_commits_of_the_day_once_per_repository() {
        let dir = test_dir("git");
        let repo = dir.join("app").to_string_lossy().into_owned();
        let me = "me@example.com";
        repository(&repo, me);
        let day = 1_798_000_000_000;
        commit(&repo, me, day - 3_600_000, "yesterday");
        commit(&repo, me, day + 1000, "first");
        commit(&repo, "other@example.com", day + 2000, "not mine");
        commit(&repo, "xme@example.com", day + 3000, "almost mine");
        commit(&repo, me, day + 4000, "second");
        commit(&repo, me, day + 90_000_000, "tomorrow");
        let sub = format!("{repo}\\src");
        std::fs::create_dir_all(&sub).unwrap();
        let none = dir.join("gone").to_string_lossy().into_owned();
        let found = commits(&[repo.clone(), sub.clone(), none.clone()], day, day + 86_400_000);
        assert_eq!(found.tops[&repo], found.tops[&sub]);
        assert!(!found.tops.contains_key(&none));
        assert_eq!(found.commits.len(), 1);
        let subjects: Vec<&str> = found.commits.values().next().unwrap().iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["first", "second"]);
        let _ = std::fs::remove_dir_all(dir);
    }
}
