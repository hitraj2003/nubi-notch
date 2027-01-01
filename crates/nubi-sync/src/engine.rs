//! One PC's side of the sync: looks at the files, reads the repository, puts both together, writes.
//! Order in a round: check everything, send, and only then change files here. So a cut at any point loses nothing.
mod members;
#[cfg(test)]
mod tests;
mod view;

use crate::pcs::{self, Head, Joining, Roster, Trust};
use crate::places::{self, content_hash, cut, key, Folders, Found, Kind, Places, Scan};
use crate::seal::{self, broken, hash_of, hex, pack, Keys, Secret};
use crate::store::{Change, Remote, Tree};
use crate::{merge, Fault};
use nubi_core::keys;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

pub use view::{Clash, FileRow, Pc, View};

/// A file that changed is left alone until nobody has touched it for this long.
pub const QUIET_MS: i64 = 30_000;
/// How often the repository is looked at when nothing changed here.
pub const LOOK_MS: i64 = 300_000;
/// How long the copy of an overwritten file is kept.
pub const KEEP_MS: i64 = 30 * 86_400_000;
/// More deleted files than this at once, and Nubi asks.
pub const MAX_DELETES: usize = 20;
/// How long the repository remembers that a file was deleted, and by whom.
const GONE_MS: i64 = 90 * 86_400_000;
const TRIES: usize = 5;
const STATE: &str = "state";
const MAX_STATE: usize = 16 << 20;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Blob {
    /// Random, so that the path in the repository says nothing.
    id: String,
    /// SHA-256 of the content.
    hash: String,
    size: u64,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Version {
    pc: String,
    changed_ms: i64,
    /// Nothing: the file was deleted.
    file: Option<Blob>,
}

impl Version {
    fn hash(&self) -> Option<&str> {
        self.file.as_ref().map(|file| file.hash.as_str())
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Entry {
    name: String,
    /// More than one: the person has to choose, and until then each PC keeps its own.
    versions: Vec<Version>,
}

/// The one list of all files. Locked with the person's key and signed by the PC that wrote it.
#[derive(Clone, Serialize, Deserialize)]
struct State {
    pc: String,
    /// Higher than every number before.
    seq: u64,
    ms: i64,
    /// The last change of every PC before this one. A PC that does not find its own newest change here was given an older state.
    heads: BTreeMap<String, Head>,
    /// Project id to its name.
    projects: BTreeMap<String, String>,
    /// By `places::key`.
    files: BTreeMap<String, Entry>,
}

impl State {
    fn blobs(&self) -> impl Iterator<Item = &Blob> {
        self.files.values().flat_map(|entry| &entry.versions).filter_map(|version| version.file.as_ref())
    }
    /// Projects that have a note right now.
    fn live_projects(&self) -> BTreeSet<&str> {
        let live = self.files.iter().filter(|(_, entry)| entry.versions.iter().any(|version| version.file.is_some()));
        live.filter_map(|(key, _)| project_of(key)).collect()
    }
}

/// The checked content of the repository.
#[derive(Clone)]
struct Repo {
    tree: Tree,
    roster: Roster,
    state: State,
    heads: BTreeMap<String, Head>,
}

/// What this PC remembers. On disk encrypted by Windows for this Windows user (`nubi_core::keys`).
#[derive(Clone, Serialize, Deserialize)]
struct Local {
    keys: Keys,
    name: String,
    family: String,
    /// The person's key, and its number.
    key: Option<Secret>,
    epoch: u64,
    trust: Option<Trust>,
    /// The newest change of every PC that was seen. Nothing older is ever taken.
    seen: BTreeMap<String, Head>,
    /// Hash of each file as this PC and the repository last agreed on it. The text itself lies in `base`.
    base: BTreeMap<String, String>,
    /// Project id to Claude's folder. Nothing: left out on this PC.
    folders: BTreeMap<String, Option<String>>,
    /// Things that look like a password but may be sent.
    allowed: BTreeSet<String>,
    sent: Option<Sent>,
    join: Option<Joining>,
}

/// Written down before sending: the change may arrive although the answer, or this PC, does not make it.
#[derive(Clone, Serialize, Deserialize)]
struct Sent {
    hash: String,
    base: BTreeMap<String, Option<String>>,
}

/// Something only the person can decide.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Ask {
    /// Looks like a password or key, so the file is not sent. `Engine::allow`.
    Secret { id: String, name: String, line: usize, what: &'static str },
    /// Many files are gone at once. `Engine::delete`.
    Deletes { names: Vec<String> },
    /// No folder here belongs to this project. `Engine::pick`.
    Project { id: String, name: String },
    /// Left alone, and why. Only to know.
    Left { name: String, why: String },
}

struct Wait {
    hash: Option<String>,
    since: i64,
    /// The repository was asked already, and the change is still here: it waits for the person.
    tried: bool,
}

struct Write {
    key: String,
    name: String,
    path: PathBuf,
    old: Option<String>,
    new: Option<Vec<u8>>,
}

struct Plan {
    state: State,
    changed: bool,
    files: Vec<Change>,
    base: BTreeMap<String, Option<String>>,
    writes: Vec<Write>,
}

impl Plan {
    fn put(&mut self, key: &str, name: &str, versions: Vec<Version>) {
        self.changed = true;
        // The first name stays, also when another PC writes it with other capitals.
        self.state.files.entry(key.into()).or_insert_with(|| Entry { name: name.into(), versions: Vec::new() }).versions = versions;
    }
}

pub struct Engine {
    dir: PathBuf,
    places: Places,
    remote: Box<dyn Remote>,
    local: Local,
    repo: Option<Repo>,
    /// When the repository was looked at. 0: look at once.
    looked: i64,
    waits: BTreeMap<String, Wait>,
    asks: Vec<Ask>,
    joins: Vec<view::Join>,
    /// Somebody is joining: look more often.
    door: bool,
    names: BTreeMap<String, String>,
    gone: BTreeSet<String>,
    may_delete: BTreeSet<String>,
    trouble: Option<Fault>,
    /// When the last round began. After trouble Nubi rests a little.
    tried: i64,
}

/// `memory/<account>/<project>/…`
fn project_of(key: &str) -> Option<&str> {
    key.strip_prefix("memory/")?.split('/').nth(1)
}

fn older() -> Fault {
    Fault::Refused("The repository offers an older state than Nubi has already seen. Nothing of it was used.".into())
}

fn read(remote: &dyn Remote, tree: &Tree, path: &str) -> Result<Vec<u8>, Fault> {
    remote.blob(tree.files.get(path).ok_or_else(broken)?)
}

fn again<T>(mut act: impl FnMut() -> Result<T, Fault>) -> Result<T, Fault> {
    for _ in 1..TRIES {
        match act() {
            Err(Fault::Conflict) => {}
            other => return other,
        }
    }
    act()
}

fn about_state(family: &str, epoch: u64) -> Vec<u8> {
    pack("state", &[family.as_bytes(), &epoch.to_le_bytes()])
}

fn about_file(family: &str, id: &str) -> Vec<u8> {
    pack("file", &[family.as_bytes(), id.as_bytes()])
}

fn blob_path(id: &str) -> String {
    format!("files/{id}")
}

/// A new locked file in the repository.
fn lock_blob(key: &Secret, family: &str, bytes: &[u8]) -> Result<(Blob, Change), Fault> {
    let blob = Blob { id: hex::text(&seal::random::<16>()?), hash: content_hash(bytes), size: bytes.len() as u64 };
    let locked = seal::lock(&key.derive("file", &[]), &about_file(family, &blob.id), &seal::pad(bytes))?;
    let path = blob_path(&blob.id);
    Ok((blob, (path, Some(locked))))
}

fn open_state(file: &[u8], roster: &Roster, key: &Secret) -> Result<State, Fault> {
    if file.len() > MAX_STATE {
        return Err(broken());
    }
    let (pc, locked) = seal::verify("state", &roster.family, file, &|id| roster.find(id).map(|pc| pc.keys.clone()))?;
    let state = seal::unpad(&seal::open(&key.derive("state", &[]), &about_state(&roster.family, roster.epoch), locked)?)?;
    let state: State = serde_json::from_slice(&state).map_err(|_| broken())?;
    let id = |id: &str| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit());
    let sound = state.pc == pc
        && state.heads.values().all(|head| head.seq < state.seq)
        && state.files.len() <= 2 * places::MAX_FILES
        && state.files.iter().all(|(at, entry)| *at == key_of(entry) && !entry.versions.is_empty())
        && state.blobs().all(|blob| id(&blob.id) && blob.size <= places::MAX_FILE);
    if sound { Ok(state) } else { Err(broken()) }
}

fn key_of(entry: &Entry) -> String {
    key(&entry.name)
}

impl Local {
    fn id(&self) -> String {
        self.keys.public().id()
    }
    fn know(&mut self, key: &str, hash: Option<String>) {
        match hash {
            Some(hash) => { self.base.insert(key.into(), hash); }
            None => { self.base.remove(key); }
        }
    }
    /// The folder of a project is another one now. Nothing in it counts as deleted.
    fn forget_project(&mut self, project: &str) {
        self.base.retain(|key, _| project_of(key) != Some(project));
    }
}

impl Engine {
    fn new(dir: &Path, places: Places, remote: Box<dyn Remote>, local: Local) -> Self {
        Self {
            dir: dir.into(), places, remote, local, repo: None, looked: 0, waits: BTreeMap::new(), asks: Vec::new(), joins: Vec::new(), door: false,
            names: BTreeMap::new(), gone: BTreeSet::new(), may_delete: BTreeSet::new(), trouble: None, tried: 0,
        }
    }

    /// Goes on where this PC stopped. Nothing: sync is not set up here. `dir` is a folder of Nubi's own.
    pub fn open(dir: &Path, places: Places, remote: Box<dyn Remote>) -> Result<Option<Self>, Fault> {
        if !dir.join("sync.bin").exists() {
            return Ok(None);
        }
        let local = keys::load(dir, "sync").ok_or_else(|| Fault::Other("Windows could not open what Nubi knows about sync. Let this PC join again.".into()))?;
        Ok(Some(Self::new(dir, places, remote, local)))
    }

    fn save(&self) -> Result<(), Fault> {
        cut("save")?;
        // On the disk before it gets its name: a power cut leaves the old file or the new one.
        keys::save(&self.dir, "sync-next", &self.local).map_err(Fault::Other)?;
        let next = self.dir.join("sync-next.bin");
        fs::OpenOptions::new().write(true).open(&next)?.sync_all()?;
        Ok(fs::rename(next, self.dir.join("sync.bin"))?)
    }

    /// One step. Call it about every 30 seconds, and every few seconds while somebody joins. It reads the files each time,
    /// but goes to the repository only when there is a reason.
    pub fn round(&mut self, now: i64) -> Result<(), Fault> {
        if let Some(fault) = self.trouble.as_ref().filter(|_| (0..QUIET_MS).contains(&(now - self.tried))) {
            return Err(fault.clone());
        }
        self.tried = now;
        let done = if self.local.join.is_some() { self.join_round(now) } else { self.look(now) };
        self.trouble = done.as_ref().err().cloned();
        done
    }

    /// "Check now": the next round looks at the repository in any case.
    pub fn check_now(&mut self) {
        (self.looked, self.tried) = (0, 0);
    }

    fn look(&mut self, now: i64) -> Result<(), Fault> {
        let folders = self.known_folders();
        let scan = self.places.scan(&folders)?;
        self.watch(&scan, now);
        let ready = self.waits.iter().any(|(key, wait)| !wait.tried && self.quiet(key, now));
        let every = if self.door { QUIET_MS / 6 } else { LOOK_MS };
        if self.repo.is_some() && !ready && (0..every).contains(&(now - self.looked)) {
            return Ok(());
        }
        again(|| self.exchange(now))?;
        self.looked = now;
        self.tidy(now);
        Ok(())
    }

    /// Notes since when each changed file has been as it is now.
    fn watch(&mut self, scan: &Scan, now: i64) {
        let mut waits = BTreeMap::new();
        for key in scan.files.keys().chain(self.local.base.keys()) {
            let found = scan.files.get(key);
            let hash = found.map(|found| found.hash.clone());
            if scan.holds(key) || hash.as_ref() == self.local.base.get(key) {
                continue;
            }
            // A file that is gone has no time, and an editor may just be replacing it.
            let first = found.map_or(now, |found| found.changed_ms.min(now));
            let wait = self.waits.remove(key).filter(|wait| wait.hash == hash).unwrap_or(Wait { hash, since: first, tried: false });
            waits.insert(key.clone(), wait);
        }
        self.waits = waits;
    }

    fn quiet(&self, key: &str, now: i64) -> bool {
        self.waits.get(key).is_some_and(|wait| now - wait.since >= QUIET_MS)
    }

    fn exchange(&mut self, now: i64) -> Result<(), Fault> {
        self.fetch()?;
        let repo = self.repo.clone().ok_or_else(broken)?;
        self.asks.clear();
        let mut changes = self.guests(&repo, now)?;
        let folders = self.settle_folders(&repo.state)?;
        let scan = self.places.scan(&folders)?;
        for path in &scan.leftovers {
            let _ = fs::remove_file(path);
        }
        self.watch(&scan, now);
        let plan = self.plan(&repo, &scan, &folders, now)?;
        changes.extend(plan.files);
        if plan.changed {
            self.send(&repo, plan.state, changes, plan.base, now)?;
        } else {
            if !changes.is_empty() {
                self.remote.commit(&repo.tree.head, &changes)?;
            }
            for (key, hash) in plan.base {
                self.local.know(&key, hash);
            }
        }
        self.may_delete.clear();
        self.write(plan.writes, &folders, now)?;
        let quiet: Vec<String> = self.waits.keys().filter(|key| self.quiet(key, now)).cloned().collect();
        for key in quiet {
            self.waits.entry(key).and_modify(|wait| wait.tried = true);
        }
        Ok(())
    }

    /// Reads the repository and checks all of it before anything counts.
    fn fetch(&mut self) -> Result<(), Fault> {
        let trust = self.local.trust.as_ref().ok_or_else(|| Fault::Other("Sync is not set up on this PC.".into()))?;
        let tree = self.remote.tree()?;
        if self.repo.as_ref().is_some_and(|repo| repo.tree.head == tree.head) {
            return Ok(());
        }
        let get = |path: &str| read(&*self.remote, &tree, path);
        let (roster, trust) = pcs::follow(&tree, &get, trust)?;
        let me = self.local.id();
        if roster.find(&me).is_none() {
            // The key it had opens nothing new; it need not lie around.
            (self.local.key, self.repo) = (None, None);
            self.save()?;
            return Err(Fault::Removed);
        }
        let key = match &self.local.key {
            Some(key) if self.local.epoch == roster.epoch => key.clone(),
            _ => roster.key(&self.local.keys)?,
        };
        if !tree.files.contains_key(STATE) {
            return Err(older());
        }
        let file = get(STATE)?;
        let state = open_state(&file, &roster, &key)?;
        let mut heads = state.heads.clone();
        heads.insert(state.pc.clone(), Head { seq: state.seq, hash: hash_of(&file), ms: state.ms });
        let newer = |(pc, old): (&String, &Head)| heads.get(pc).is_some_and(|head| head.seq > old.seq || (head.seq == old.seq && head.hash == old.hash));
        if !self.local.seen.iter().all(newer) {
            return Err(older());
        }
        if let Some(sent) = self.local.sent.take().filter(|sent| heads.get(&me).is_some_and(|head| head.hash == sent.hash)) {
            for (key, hash) in sent.base {
                self.local.know(&key, hash);
            }
        }
        (self.local.epoch, self.local.key, self.local.trust, self.local.seen) = (roster.epoch, Some(key), Some(trust), heads.clone());
        self.save()?;
        self.repo = Some(Repo { tree, roster, state, heads });
        Ok(())
    }

    fn plan(&mut self, repo: &Repo, scan: &Scan, folders: &Folders, now: i64) -> Result<Plan, Fault> {
        let mut plan = Plan { state: repo.state.clone(), changed: false, files: Vec::new(), base: BTreeMap::new(), writes: Vec::new() };
        let me = self.local.id();
        let mut gone = Vec::new();
        for (name, why) in scan.held.iter().filter(|(_, why)| !why.is_empty()) {
            self.asks.push(Ask::Left { name: view::title(name), why: (*why).into() });
        }
        for link in &scan.outside {
            self.asks.push(Ask::Left { name: link.to_string_lossy().trim_start_matches(r"\\?\").into(), why: "a link to a place Nubi does not read".into() });
        }
        let keys: BTreeSet<String> = scan.files.keys().chain(self.local.base.keys()).chain(repo.state.files.keys()).cloned().collect();
        for key in keys.into_iter().filter(|key| !scan.holds(key)) {
            let (found, entry) = (scan.files.get(&key), repo.state.files.get(&key));
            let Some(name) = entry.map(|entry| entry.name.clone()).or(found.map(|found| found.name.clone())) else {
                plan.base.insert(key, None);
                continue;
            };
            let Some(path) = self.places.place(&name, folders) else { continue };
            let (mine, base) = (found.map(|found| found.hash.clone()), self.local.base.get(&key).cloned());
            let changed = mine != base;
            if changed && !self.quiet(&key, now) {
                continue;
            }
            let versions = entry.map_or(&[][..], |entry| &entry.versions);
            let known = versions.iter().any(|version| version.hash() == mine.as_deref());
            if let Some(found) = found.filter(|_| changed && !known) {
                let secrets = self.secrets(&key, found);
                if !secrets.is_empty() {
                    self.asks.extend(secrets);
                    continue;
                }
            }
            if versions.len() > 1 {
                if changed {
                    let own = |version: &Version| version.pc == me || (base.is_some() && version.hash() == base.as_deref());
                    let mut next: Vec<Version> = versions.iter().filter(|version| !own(version) || version.hash() == mine.as_deref()).cloned().collect();
                    if !known {
                        next.push(self.version(found.map(|found| &found.bytes[..]), now, &mut plan)?);
                    }
                    if next != versions {
                        plan.put(&key, &name, next);
                    }
                    plan.base.insert(key, mine);
                }
                continue;
            }
            let theirs = versions.first().and_then(|version| version.file.as_ref());
            let their_hash = theirs.map(|blob| blob.hash.clone());
            if mine == their_hash {
                if changed {
                    if let Some(found) = found {
                        self.keep(&found.hash, &found.bytes)?;
                    }
                    plan.base.insert(key, mine);
                }
                continue;
            }
            let new = if !changed {
                theirs.map(|blob| self.text(repo, blob)).transpose()?
            } else if their_hash == base {
                match found {
                    None => gone.push((key, name)),
                    Some(found) => {
                        let version = self.version(Some(&found.bytes), now, &mut plan)?;
                        plan.put(&key, &name, vec![version]);
                        plan.base.insert(key, mine);
                    }
                }
                continue;
            } else {
                let merged = match (found, theirs) {
                    (Some(found), Some(blob)) => {
                        let old = base.as_ref().and_then(|hash| self.kept(hash)).unwrap_or_default();
                        merge::three(&old, &found.bytes, &self.text(repo, blob)?).filter(|text| text.len() as u64 <= places::MAX_FILE)
                    }
                    _ => None,
                };
                let Some(merged) = merged else {
                    let mut next = versions.to_vec();
                    if next.is_empty() {
                        next.push(Version { pc: String::new(), changed_ms: 0, file: None });
                    }
                    next.push(self.version(found.map(|found| &found.bytes[..]), now, &mut plan)?);
                    plan.put(&key, &name, next);
                    plan.base.insert(key, mine);
                    continue;
                };
                if Some(content_hash(&merged)) != their_hash {
                    if let Some(found) = found {
                        self.keep(&found.hash, &found.bytes)?;
                    }
                    let version = self.version(Some(&merged), now, &mut plan)?;
                    plan.put(&key, &name, vec![version]);
                    // The repository now knows what stands here, also if writing below does not work.
                    plan.base.insert(key.clone(), mine.clone());
                }
                Some(merged)
            };
            if found.is_some_and(|found| found.twin) {
                self.asks.push(Ask::Left { name: view::title(&name), why: "it has a second name on this disk (hard link), and Nubi does not tear the two apart".into() });
            } else if new.as_deref().map(content_hash) != mine {
                plan.writes.push(Write { key, name, path, old: mine, new });
            }
        }
        self.gone = gone.iter().map(|(key, _)| key.clone()).collect();
        if gone.len() > MAX_DELETES && !self.gone.is_subset(&self.may_delete) {
            self.asks.push(Ask::Deletes { names: gone.iter().map(|(_, name)| view::title(name)).collect() });
        } else {
            for (key, name) in gone {
                plan.put(&key, &name, vec![Version { pc: me.clone(), changed_ms: now, file: None }]);
                plan.base.insert(key, None);
            }
        }
        if plan.changed {
            plan.state.files.retain(|_, entry| entry.versions.iter().any(|version| version.file.is_some() || now - version.changed_ms < GONE_MS));
            for project in plan.state.live_projects().into_iter().map(String::from).collect::<Vec<_>>() {
                let name = self.names.get(&project).or(self.local.folders.get(&project).and_then(Option::as_ref)).cloned().unwrap_or_default();
                plan.state.projects.entry(project).or_insert(name);
            }
            let used: BTreeSet<&str> = plan.state.blobs().map(|blob| blob.id.as_str()).collect();
            plan.files.extend(repo.state.blobs().filter(|blob| !used.contains(blob.id.as_str())).map(|blob| (blob_path(&blob.id), None)));
        }
        // The person sees all versions, so all are fetched.
        for blob in plan.state.files.values().filter(|entry| entry.versions.len() > 1).flat_map(|entry| &entry.versions).filter_map(|version| version.file.as_ref()) {
            self.text(repo, blob)?;
        }
        Ok(plan)
    }

    /// What looks like a password, was not allowed, and is not in the repository already.
    fn secrets(&self, key: &str, found: &Found) -> Vec<Ask> {
        let before = self.local.base.get(key).and_then(|hash| self.kept(hash)).map(|old| places::secrets(&old)).unwrap_or_default();
        let new = |finding: &places::Finding| !self.local.allowed.contains(&finding.mark) && !before.iter().any(|old| old.mark == finding.mark);
        places::secrets(&found.bytes).into_iter().filter(new).map(|finding| Ask::Secret { id: view::secret_id(key, &finding), name: view::title(&found.name), line: finding.line, what: finding.what }).collect()
    }

    /// This PC's own version of a file, locked and ready to be sent. No `bytes`: deleted.
    fn version(&self, bytes: Option<&[u8]>, now: i64, plan: &mut Plan) -> Result<Version, Fault> {
        let mut file = None;
        if let Some(bytes) = bytes {
            let (blob, change) = lock_blob(self.key()?, &self.local.family, bytes)?;
            self.keep(&blob.hash, bytes)?;
            plan.files.push(change);
            file = Some(blob);
        }
        Ok(Version { pc: self.local.id(), changed_ms: now, file })
    }

    fn key(&self) -> Result<&Secret, Fault> {
        self.local.key.as_ref().ok_or(Fault::Removed)
    }

    /// Signs `state` as the next one after `repo`.
    fn seal_state(&self, state: &mut State, heads: &BTreeMap<String, Head>, key: &Secret, epoch: u64, now: i64) -> Result<Vec<u8>, Fault> {
        state.pc = self.local.id();
        state.seq = heads.values().map(|head| head.seq).max().unwrap_or(0) + 1;
        state.ms = now;
        state.heads = heads.clone();
        let text = seal::pad(&serde_json::to_vec(state).expect("only texts and numbers"));
        let file = self.local.keys.sign("state", &self.local.family, &seal::lock(&key.derive("state", &[]), &about_state(&self.local.family, epoch), &text)?);
        if file.len() <= MAX_STATE && state.files.len() <= 2 * places::MAX_FILES { Ok(file) } else { Err(Fault::Other("There are too many files to sync.".into())) }
    }

    fn send(&mut self, repo: &Repo, mut state: State, mut changes: Vec<Change>, base: BTreeMap<String, Option<String>>, now: i64) -> Result<(), Fault> {
        let file = self.seal_state(&mut state, &repo.heads, self.key()?, repo.roster.epoch, now)?;
        let hash = hash_of(&file);
        changes.push((STATE.into(), Some(file)));
        self.commit(repo, &state, hash, changes, base)?;
        // Seen by the person at once. No commit has this name, so the next look reads everything again.
        if let Some(repo) = &mut self.repo {
            repo.state = state;
            repo.tree.head = "sent".into();
        }
        Ok(())
    }

    /// Sends a new state. `base` counts from the moment it arrives.
    fn commit(&mut self, repo: &Repo, state: &State, hash: String, changes: Vec<Change>, base: BTreeMap<String, Option<String>>) -> Result<(), Fault> {
        self.local.sent = Some(Sent { hash: hash.clone(), base: base.clone() });
        self.save()?;
        cut("before sending")?;
        let answer = self.remote.commit(&repo.tree.head, &changes);
        cut("after sending")?;
        if let Err(fault) = answer {
            if fault == Fault::Conflict {
                self.local.sent = None;
            }
            return Err(fault);
        }
        self.local.sent = None;
        for (key, hash) in base {
            self.local.know(&key, hash);
        }
        self.local.seen = repo.heads.clone();
        self.local.seen.insert(state.pc.clone(), Head { seq: state.seq, hash, ms: state.ms });
        self.save()
    }

    fn write(&mut self, writes: Vec<Write>, folders: &Folders, now: i64) -> Result<(), Fault> {
        for write in writes {
            // Looked up again: a link may have come in between.
            if self.places.place(&write.name, folders).as_ref() != Some(&write.path) {
                continue;
            }
            let hash = write.new.as_deref().map(content_hash);
            if let (Some(hash), Some(new)) = (&hash, &write.new) {
                self.keep(hash, new)?;
            }
            match places::put(&write.path, write.old.as_deref(), write.new.as_deref(), &|old| self.back_up(&write.name, old, now)) {
                Ok(true) => {
                    cut("written")?;
                    if hash.is_none() {
                        // Folders that are empty now, up to the skill itself or to `memory`.
                        let folders = write.name.split('/').count().saturating_sub(if Kind::of(&write.name) == Some(Kind::Skills) { 3 } else { 4 });
                        let _ = write.path.ancestors().skip(1).take(folders).try_for_each(fs::remove_dir);
                    }
                    self.local.know(&write.key, hash);
                }
                // Changed since it was read: the next round sees both.
                Ok(false) => {}
                Err(_) => self.asks.push(Ask::Left { name: view::title(&write.name), why: "in use by another program".into() }),
            }
        }
        self.save()
    }

    fn back_up(&self, name: &str, bytes: &[u8], now: i64) -> std::io::Result<()> {
        let free = (now..).map(|ms| self.dir.join("backup").join(ms.to_string()).join(name)).find(|path| !path.exists()).expect("a free number");
        fs::create_dir_all(free.parent().expect("a folder"))?;
        fs::write(&free, bytes)?;
        fs::OpenOptions::new().write(true).open(&free)?.sync_all()
    }

    fn keep(&self, hash: &str, bytes: &[u8]) -> Result<(), Fault> {
        let path = self.dir.join("base").join(hash);
        if self.kept(hash).is_none() {
            fs::create_dir_all(self.dir.join("base"))?;
            let next = path.with_extension("tmp");
            fs::write(&next, bytes)?;
            fs::rename(next, path)?;
        }
        Ok(())
    }

    /// A text that was kept, when it is still whole.
    fn kept(&self, hash: &str) -> Option<Vec<u8>> {
        fs::read(self.dir.join("base").join(hash)).ok().filter(|bytes| content_hash(bytes) == hash)
    }

    fn text(&self, repo: &Repo, blob: &Blob) -> Result<Vec<u8>, Fault> {
        if let Some(bytes) = self.kept(&blob.hash) {
            return Ok(bytes);
        }
        let locked = read(&*self.remote, &repo.tree, &blob_path(&blob.id))?;
        if locked.len() as u64 > places::MAX_FILE + 4096 {
            return Err(broken());
        }
        let bytes = seal::unpad(&seal::open(&self.key()?.derive("file", &[]), &about_file(&repo.roster.family, &blob.id), &locked)?)?;
        // The signed list says what must be in it, so an older or exchanged file is noticed here.
        if content_hash(&bytes) != blob.hash || bytes.len() as u64 != blob.size {
            return Err(broken());
        }
        self.keep(&blob.hash, &bytes)?;
        Ok(bytes)
    }

    /// Old copies, and texts nobody needs any more.
    fn tidy(&self, now: i64) {
        for copy in fs::read_dir(self.dir.join("backup")).into_iter().flatten().flatten() {
            if copy.file_name().to_string_lossy().parse::<i64>().is_ok_and(|ms| now - ms > KEEP_MS) {
                let _ = fs::remove_dir_all(copy.path());
            }
        }
        let clashes = self.repo.iter().flat_map(|repo| repo.state.files.values()).filter(|entry| entry.versions.len() > 1);
        let mut used: BTreeSet<&str> = clashes.flat_map(|entry| &entry.versions).filter_map(Version::hash).collect();
        used.extend(self.local.base.values().map(String::as_str));
        used.extend(self.local.sent.iter().flat_map(|sent| sent.base.values().flatten()).map(String::as_str));
        for text in fs::read_dir(self.dir.join("base")).into_iter().flatten().flatten() {
            if !used.contains(text.file_name().to_string_lossy().as_ref()) {
                let _ = fs::remove_file(text.path());
            }
        }
    }

    // ---- Projects

    fn known_folders(&self) -> Folders {
        self.local.folders.iter().filter_map(|(id, folder)| Some((id.clone(), folder.clone()?))).collect()
    }

    /// Which folder here belongs to which project: by its Git address, else as the person picked it.
    fn settle_folders(&mut self, state: &State) -> Result<Folders, Fault> {
        let (mut projects, memories) = (self.places.projects(), self.places.memories());
        let same = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
        // Of two copies of a project, the one Claude has notes for.
        projects.sort_by_key(|(folder, ..)| !memories.iter().any(|memory| same(memory, folder)));
        let before = self.local.folders.clone();
        for (folder, name, address) in &projects {
            let Some(id) = address.as_deref().map(places::project_id) else { continue };
            self.names.entry(id.clone()).or_insert_with(|| name.clone());
            match self.local.folders.get(&id) {
                None => {}
                // The project was moved.
                Some(Some(old)) if !projects.iter().any(|(folder, ..)| same(folder, old)) => self.local.forget_project(&id),
                Some(_) => continue,
            }
            self.local.folders.insert(id, Some(folder.clone()));
        }
        let asked: Vec<(String, String)> = state.live_projects().into_iter().filter(|id| !self.local.folders.contains_key(*id))
            .map(|id| (id.to_string(), state.projects.get(id).cloned().unwrap_or_default())).collect();
        for memory in memories {
            if self.local.folders.values().flatten().any(|folder| same(folder, &memory)) {
                continue;
            }
            let project = projects.iter().find(|(folder, ..)| same(folder, &memory));
            let name = project.map_or(memory.clone(), |(_, name, _)| name.clone());
            if let Some(id) = project.and_then(|(.., address)| address.as_deref()).map(places::project_id) {
                if self.local.folders.get(&id).is_some_and(Option::is_some) {
                    self.asks.push(Ask::Left { name, why: "a second folder of the same project".into() });
                }
            } else if asked.is_empty() {
                // No Git address: it gets a name of its own, unless it may be one of the projects the person is asked about.
                let id = hex::text(&seal::random::<8>()?);
                self.names.insert(id.clone(), name);
                self.local.folders.insert(id, Some(memory));
            }
        }
        self.asks.extend(asked.into_iter().map(|(id, name)| Ask::Project { id, name }));
        if self.local.folders != before {
            self.save()?;
        }
        Ok(self.known_folders())
    }

    // ---- Answers of the person

    pub fn asks(&self) -> &[Ask] {
        &self.asks
    }

    /// This one thing may be sent although it looks like a password. The file goes when nothing in it is left to ask.
    pub fn allow(&mut self, id: &str) -> Result<(), Fault> {
        let scan = self.places.scan(&self.known_folders())?;
        let all = scan.files.iter().flat_map(|(key, found)| places::secrets(&found.bytes).into_iter().map(move |finding| (view::secret_id(key, &finding), finding.mark)));
        let mark = all.into_iter().find(|(one, _)| one == id).map(|(_, mark)| mark).ok_or_else(view::not_there)?;
        self.local.allowed.insert(mark);
        self.check_now();
        self.save()
    }

    /// Yes: the many deleted files go on the other PCs too. No: they come back.
    pub fn delete(&mut self, yes: bool) -> Result<(), Fault> {
        if yes {
            self.may_delete = self.gone.clone();
        } else {
            self.local.base.retain(|key, _| !self.gone.contains(key));
        }
        self.check_now();
        self.save()
    }

    /// The folder of a project on this PC. Nothing: the project is left out here.
    pub fn pick(&mut self, project: &str, folder: Option<&Path>) -> Result<(), Fault> {
        let folder = folder.map(places::claude_folder);
        let others: Vec<String> = self.local.folders.iter().filter(|(id, old)| folder.is_some() && **old == folder && *id != project).map(|(id, _)| id.clone()).collect();
        for other in others {
            self.local.forget_project(&other);
            self.local.folders.insert(other, None);
        }
        self.local.forget_project(project);
        self.local.folders.insert(project.into(), folder);
        self.check_now();
        self.save()
    }

    /// Settles a clash: one of the versions, or with no `index` all of them below each other.
    pub fn choose(&mut self, clash: &str, index: Option<usize>, now: i64) -> Result<(), Fault> {
        again(|| {
            self.fetch()?;
            let repo = self.repo.clone().ok_or_else(broken)?;
            // The id stands for the versions the person saw. When one of them changed, it is another clash.
            let (key, entry) = repo.state.files.iter().find(|(key, entry)| entry.versions.len() > 1 && view::clash_id(key, entry) == clash)
                .ok_or_else(|| Fault::Other("This was settled already, or the file changed meanwhile. Look again.".into()))?;
            let mut plan = Plan { state: repo.state.clone(), changed: false, files: Vec::new(), base: BTreeMap::new(), writes: Vec::new() };
            let version = match index {
                Some(index) => Version { pc: self.local.id(), changed_ms: now, ..entry.versions.get(index).ok_or_else(view::not_there)?.clone() },
                None => {
                    let mut all = Vec::new();
                    for blob in entry.versions.iter().filter_map(|version| version.file.as_ref()) {
                        all = merge::both(&all, &self.text(&repo, blob)?).ok_or_else(|| Fault::Other("Only texts can be put together. Choose one.".into()))?;
                    }
                    if all.len() as u64 > places::MAX_FILE {
                        return Err(Fault::Other("Together the versions are larger than 1 MB. Choose one.".into()));
                    }
                    self.version(Some(&all), now, &mut plan)?
                }
            };
            let used = version.file.as_ref().map(|blob| blob.id.clone());
            plan.files.extend(entry.versions.iter().filter_map(|version| version.file.as_ref()).filter(|blob| Some(&blob.id) != used.as_ref()).map(|blob| (blob_path(&blob.id), None)));
            plan.put(key, &entry.name, vec![version]);
            self.send(&repo, plan.state, plan.files, plan.base, now)
        })?;
        self.check_now();
        self.round(now)
    }
}

/// Counts what is there of one kind.
fn count(state: &State, kind: Kind) -> usize {
    state.files.iter().filter(|(key, entry)| Kind::of(key) == Some(kind) && entry.versions.iter().any(|version| version.file.is_some())).count()
}
