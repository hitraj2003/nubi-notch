//! The Claude accounts on this PC. Each has a config folder: `~/.claude`, and those that `CLAUDE_CONFIG_DIR` points to.
//!
//! The main one has no name. Another is known by the name of its folder, and its usage is kept under `claude:<name>`.
use serde_json::Value;
use std::path::{Path, PathBuf};

fn folder_name(folder: &Path) -> String {
    folder.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The folder of this process: for a hook that of its session, for Nubi the main one.
pub fn folder() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR").filter(|dir| !dir.is_empty()).map(PathBuf::from).or_else(|| Some(dirs::home_dir()?.join(".claude")))
}

/// What a hook says about its account.
pub fn here() -> String {
    folder().map(|folder| folder_name(&folder)).unwrap_or_default()
}

/// The account as Nubi knows it: empty for the main one, and for a hook that does not say.
pub fn known(said: &str) -> String {
    if said.eq_ignore_ascii_case(&here()) { String::new() } else { said.into() }
}

/// Every account with a sign-in, the main one first.
pub fn all() -> Vec<(String, PathBuf)> {
    let Some(main) = folder() else { return vec![] };
    let mut others = dirs::home_dir().map(|home| others(&home, &main)).unwrap_or_default();
    others.insert(0, (String::new(), main));
    others
}

fn others(home: &Path, main: &Path) -> Vec<(String, PathBuf)> {
    let mut found: Vec<_> = std::fs::read_dir(home).into_iter().flatten().flatten()
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
        .filter(|(name, path)| name.starts_with(".claude") && !name.eq_ignore_ascii_case(&folder_name(main)) && path.join(".credentials.json").is_file())
        .collect();
    found.sort();
    found
}

/// Where the usage of an account is kept.
pub fn key(provider: &str, account: &str) -> String {
    if account.is_empty() { provider.into() } else { format!("{provider}:{account}") }
}

/// The provider and the account in such a key.
pub fn parts(key: &str) -> (&str, &str) {
    key.split_once(':').unwrap_or((key, ""))
}

/// "Claude", "Claude account2" for `.claude-account2`, "Codex".
pub fn title(key: &str) -> String {
    let (provider, account) = parts(key);
    let name = if provider == "claude" { "Claude" } else { "Codex" };
    let account = account.trim_start_matches(".claude").trim_start_matches(['-', '_', '.', ' ']);
    if account.is_empty() { name.into() } else { format!("{name} {account}") }
}

/// A session that is open right now, from the list Claude keeps itself. Nubi hears of a session only with its first event.
#[derive(Clone, Debug, PartialEq)]
pub struct Open {
    pub account: String,
    pub session_id: String,
    pub cwd: String,
    pub pid: u32,
    /// When the process began, as Windows counts it. Tells it from a later one with the same number.
    pub born: u64,
    pub working: bool,
    pub transcript: Option<String>,
}

pub fn open_sessions() -> Vec<Open> {
    all().iter().flat_map(|(account, folder)| open_in(account, folder)).collect()
}

fn open_in(account: &str, folder: &Path) -> Vec<Open> {
    std::fs::read_dir(folder.join("sessions")).into_iter().flatten().flatten().filter_map(|file| {
        let path = file.path();
        if path.extension().is_none_or(|kind| kind != "json") {
            return None;
        }
        let value: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        // Background sessions go on without a window of their own; their hooks tell about them.
        if value["kind"] == "bg" {
            return None;
        }
        let (session_id, cwd) = (value["sessionId"].as_str()?.to_owned(), value["cwd"].as_str()?.to_owned());
        let project: String = cwd.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let transcript = folder.join("projects").join(project).join(format!("{session_id}.jsonl"));
        Some(Open {
            account: account.into(),
            pid: value["pid"].as_u64()?.try_into().ok()?,
            born: value["procStart"].as_str()?.parse().ok()?,
            working: value["status"] == "busy",
            transcript: transcript.is_file().then(|| transcript.to_string_lossy().into_owned()),
            session_id,
            cwd,
        })
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_have_their_own_key_and_title() {
        assert_eq!((key("claude", ""), key("claude", ".claude-account2")), ("claude".into(), "claude:.claude-account2".into()));
        assert_eq!(parts("claude:.claude-account2"), ("claude", ".claude-account2"));
        assert_eq!([title("claude"), title("claude:.claude-account2"), title("codex")], ["Claude", "Claude account2", "Codex"]);
        assert_eq!(known(""), "");
        assert_eq!(known(&here()), "");
        assert_eq!(known(".claude-account2"), ".claude-account2");
    }

    /// Reads the real folders of this PC and changes nothing.
    #[test]
    #[ignore = "shows what is open on this PC"]
    fn what_is_open_here() {
        println!("accounts: {:?}", all().iter().map(|(name, _)| key("claude", name)).collect::<Vec<_>>());
        let mut state = crate::state::Inner::default();
        state.meet(&open_sessions());
        for session in state.sessions.values() {
            println!("{:?} {} {} pids {}", session.account, session.folder, session.state, session.pids.len());
        }
    }

    #[test]
    fn other_accounts_and_open_sessions_are_found() {
        let home = std::env::temp_dir().join(format!("nubi-accounts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for (name, signed_in) in [(".claude", true), (".claude-account2", true), (".claude-old", false), (".codex", true)] {
            std::fs::create_dir_all(home.join(name).join("sessions")).unwrap();
            if signed_in {
                std::fs::write(home.join(name).join(".credentials.json"), "{}").unwrap();
            }
        }
        let second = home.join(".claude-account2");
        assert_eq!(others(&home, &home.join(".claude")), [(".claude-account2".to_string(), second.clone())]);
        std::fs::create_dir_all(second.join("projects/C--Work-shop")).unwrap();
        std::fs::write(second.join("projects/C--Work-shop/s1.jsonl"), "").unwrap();
        for (file, text) in [
            ("1.json", r#"{"pid":7,"sessionId":"s1","cwd":"C:\\Work\\shop","procStart":"134431626105253963","kind":"interactive","entrypoint":"claude-vscode","status":"busy"}"#),
            ("2.json", r#"{"pid":8,"sessionId":"s2","cwd":"C:\\Work","procStart":"5","kind":"bg"}"#),
            ("3.json", "{ half"),
            ("4.txt", "{}"),
        ] {
            std::fs::write(second.join("sessions").join(file), text).unwrap();
        }
        let open = open_in(".claude-account2", &second);
        assert_eq!(open.len(), 1);
        assert_eq!((open[0].session_id.as_str(), open[0].pid, open[0].born, open[0].working), ("s1", 7, 134431626105253963, true));
        assert!(open[0].transcript.as_deref().is_some_and(|path| path.ends_with("s1.jsonl")));
        std::fs::remove_dir_all(&home).unwrap();
    }
}
