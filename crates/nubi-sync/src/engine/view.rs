//! What the PC's page and the phone show, and the files they may read and change. Shape: `docs/phone-messages.md`, "Sync".
use super::{count, key, project_of, Engine, Entry, Fault, Kind};
use crate::places::{self, content_hash};
use crate::seal::{digest, hex};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Pc {
    pub id: String,
    pub name: String,
    pub state: &'static str,
    /// When it last sent something.
    pub seen_ms: Option<i64>,
    pub this: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Join {
    pub id: String,
    pub name: String,
    pub code: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Choice {
    pub pc: String,
    pub changed_ms: i64,
    /// Empty for a deleted file and for one that is no text.
    pub text: String,
    pub deleted: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Clash {
    pub id: String,
    pub name: String,
    pub versions: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct View {
    pub state: &'static str,
    pub changed_ms: i64,
    pub pcs: Vec<Pc>,
    pub rules: usize,
    pub notes: usize,
    pub projects: usize,
    pub skills: usize,
    pub joins: Vec<Join>,
    pub clashes: Vec<Clash>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct FileRow {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub changed_ms: i64,
}

pub(super) fn not_there() -> Fault {
    Fault::Other("This file is no longer there.".into())
}

/// Short, and it does not say where the file lies.
pub(super) fn file_id(key: &str) -> String {
    hex::text(&digest("file-id", &[key.as_bytes()])[..8])
}

/// One thing in one file.
pub(super) fn secret_id(key: &str, finding: &places::Finding) -> String {
    hex::text(&digest("secret-id", &[key.as_bytes(), finding.mark.as_bytes()])[..8])
}

pub(super) fn clash_id(key: &str, entry: &Entry) -> String {
    let hashes: Vec<&[u8]> = [key].into_iter().chain(entry.versions.iter().map(|version| version.hash().unwrap_or(""))).map(str::as_bytes).collect();
    hex::text(&digest("clash", &hashes)[..8])
}

/// The name without the part only Nubi needs. A second account is named, because its files are called the same.
pub(super) fn title(name: &str) -> String {
    let parts: Vec<&str> = name.split('/').collect();
    let below = parts.get(if Kind::of(name) == Some(Kind::Memory) { 3.. } else { 2.. }).unwrap_or_default().join("/");
    match parts.get(1) {
        Some(home) if !["claude", "codex", "agents"].contains(home) => format!("{below} ({home})"),
        _ => below,
    }
}

impl Engine {
    pub fn view(&self) -> View {
        let state = match &self.trouble {
            None if self.local.join.is_some() || self.repo.is_none() => "working",
            None => "ok",
            Some(Fault::SignedOut) => "signin",
            Some(_) => "offline",
        };
        let mut view = View { state, changed_ms: 0, pcs: Vec::new(), rules: 0, notes: 0, projects: 0, skills: 0, joins: self.joins.clone(), clashes: Vec::new() };
        let me = self.local.id();
        // On the new PC itself.
        view.joins.extend(self.local.join.as_ref().and_then(|join| join.code()).map(|code| Join { id: me.clone(), name: self.local.name.clone(), code }));
        let (Some(repo), Some(key)) = (&self.repo, &self.local.key) else { return view };
        view.pcs = repo.roster.pcs.iter().map(|pc| {
            let id = pc.id();
            Pc { name: repo.roster.name(pc, key), state: if id == me { state } else { "ok" }, seen_ms: repo.heads.get(&id).map(|head| head.ms), this: id == me, id }
        }).collect();
        let name_of = |id: &str| view.pcs.iter().find(|pc| pc.id == id).map_or("A removed PC".to_string(), |pc| pc.name.clone());
        view.clashes = repo.state.files.iter().filter(|(_, entry)| entry.versions.len() > 1).map(|(key, entry)| Clash {
            id: clash_id(key, entry),
            name: title(&entry.name),
            versions: entry.versions.iter().map(|version| Choice {
                pc: name_of(&version.pc),
                changed_ms: version.changed_ms,
                text: version.hash().and_then(|hash| self.kept(hash)).and_then(|bytes| String::from_utf8(bytes).ok()).unwrap_or_default(),
                deleted: version.file.is_none(),
            }).collect(),
        }).collect();
        view.changed_ms = repo.state.files.values().flat_map(|entry| &entry.versions).map(|version| version.changed_ms).max().unwrap_or(0);
        (view.rules, view.notes) = (count(&repo.state, Kind::Rules), count(&repo.state, Kind::Memory));
        view.projects = repo.state.live_projects().len();
        // A skill is a folder: `skills/<home>/<skill>/…`.
        let live = repo.state.files.iter().filter(|(_, entry)| entry.versions.iter().any(|version| version.file.is_some()));
        view.skills = live.filter(|(key, _)| Kind::of(key) == Some(Kind::Skills)).filter_map(|(key, _)| key.split('/').nth(2)).collect::<BTreeSet<_>>().len();
        view
    }

    /// Why the last round did not work, in words for the person.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.as_ref().map(Fault::to_string)
    }

    /// `sync-files`: the files of one kind on this PC.
    pub fn files(&self, kind: Kind) -> Result<Vec<FileRow>, Fault> {
        let scan = self.places.scan(&self.known_folders())?;
        let project = |key: &str| {
            let id = project_of(key)?;
            self.repo.as_ref().and_then(|repo| repo.state.projects.get(id)).or(self.names.get(id)).cloned()
        };
        Ok(scan.files.iter().filter(|(key, _)| Kind::of(key) == Some(kind)).map(|(key, found)| FileRow { id: file_id(key), name: title(&found.name), project: project(key), changed_ms: found.changed_ms }).collect())
    }

    /// `sync-file`: the text, and the version to give back when saving.
    pub fn file(&self, id: &str) -> Result<(String, String), Fault> {
        let scan = self.places.scan(&self.known_folders())?;
        let found = scan.files.into_iter().find(|(key, _)| file_id(key) == id).map(|(_, found)| found).ok_or_else(not_there)?;
        Ok((String::from_utf8(found.bytes).map_err(|_| Fault::Other("This file is no text.".into()))?, found.hash))
    }

    /// `sync-save`: writes the file on this PC, with a copy of the old one. It goes to the other PCs like every other change.
    pub fn save_file(&mut self, id: &str, text: &str, version: &str, now: i64) -> Result<(), Fault> {
        let folders = self.known_folders();
        let scan = self.places.scan(&folders)?;
        let found = scan.files.values().find(|found| file_id(&key(&found.name)) == id).ok_or_else(not_there)?;
        if text.len() as u64 > places::MAX_FILE {
            return Err(Fault::Other("The text is larger than 1 MB.".into()));
        }
        if found.twin {
            return Err(Fault::Other("This file has a second name on the PC, so Nubi does not change it.".into()));
        }
        if content_hash(text.as_bytes()) == version {
            return Ok(());
        }
        let path = self.places.place(&found.name, &folders).ok_or_else(not_there)?;
        match places::put(&path, Some(version), Some(text.as_bytes()), &|old| self.back_up(&found.name, old, now)) {
            Ok(true) => Ok(()),
            Ok(false) => Err(Fault::Other("The file changed on the PC meanwhile. Open it again.".into())),
            Err(_) => Err(Fault::Other("The file is in use by another program. Try again.".into())),
        }
    }
}
