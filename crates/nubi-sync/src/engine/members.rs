//! PCs come and go: the first one, one that joins, one with the recovery code, one that is removed.
use super::{again, blob_path, broken, hash_of, lock_blob, read, view, Engine, Fault, Local, Places, Remote, Repo, State, STATE};
use crate::pcs::{self, Guest, Joining, Roster, Step, Trust};
use crate::seal::{Keys, Recovery, Secret};
use crate::store::Change;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use zeroize::Zeroizing;

/// So long a PC may wait to be let in.
const JOIN_MS: i64 = 3_600_000;
/// So many may wait at once.
const MAX_JOINS: usize = 3;

fn new_local(keys: Keys, name: &str) -> Local {
    Local {
        keys, name: name.into(), family: String::new(), key: None, epoch: 0, trust: None, seen: BTreeMap::new(), base: BTreeMap::new(),
        folders: BTreeMap::new(), allowed: BTreeSet::new(), sent: None, join: None,
    }
}

/// All three messages of one PC that joins.
fn without_join(repo: &Repo, id: &str) -> Vec<Change> {
    repo.tree.files.keys().filter(|path| path.starts_with(&format!("join/{id}/"))).map(|path| (path.clone(), None)).collect()
}

impl Engine {
    /// The first PC. The second value is the recovery code: show it once, keep it nowhere.
    pub fn create(dir: &Path, name: &str, places: Places, remote: Box<dyn Remote>, now: i64) -> Result<(Self, Zeroizing<String>), Fault> {
        let tree = remote.tree()?;
        if tree.files.keys().any(|path| path == STATE || path.starts_with("pcs/")) {
            return Err(Fault::Other("This repository is in use already. Let this PC join, or use the recovery code.".into()));
        }
        let (keys, key, code) = (Keys::random()?, Secret::random()?, Recovery::random()?);
        let roster = Roster::first(&keys, name, &key, &code)?;
        let (path, record) = roster.signed(&keys);
        let record = record.ok_or_else(broken)?;
        let mut local = new_local(keys, name);
        (local.family, local.key, local.epoch, local.trust) = (roster.family.clone(), Some(key.clone()), 1, Some(Trust { n: 1, hash: hash_of(&record) }));
        let engine = Self::new(dir, places, remote, local);
        let mut state = State { pc: String::new(), seq: 0, ms: 0, heads: BTreeMap::new(), projects: BTreeMap::new(), files: BTreeMap::new() };
        let state = engine.seal_state(&mut state, &BTreeMap::new(), &key, 1, now)?;
        let changes = [pcs::spare_proof(&code, &record), (path.clone(), Some(record.clone())), (STATE.into(), Some(state))];
        if let Err(fault) = engine.remote.commit(&tree.head, &changes) {
            // It may have arrived although the answer did not.
            let arrived = engine.remote.tree().and_then(|tree| read(&*engine.remote, &tree, &path)).is_ok_and(|there| there == record);
            if !arrived {
                return Err(fault);
            }
        }
        engine.save()?;
        Ok((engine, code.text()))
    }

    /// A PC that asks to be let in. `round` goes on with it; `view().joins` has the code as soon as an old PC answered.
    pub fn join(dir: &Path, name: &str, places: Places, remote: Box<dyn Remote>, now: i64) -> Result<Self, Fault> {
        let keys = Keys::random()?;
        let join = Joining::new(&keys, name, now)?;
        let id = keys.public().id();
        again(|| {
            let tree = remote.tree()?;
            if !tree.files.contains_key(&pcs::path(1)) {
                return Err(Fault::Other("Nothing is set up in this repository. Begin on your first PC.".into()));
            }
            remote.commit(&tree.head, &[(Step::Ask.path(&id), Some(join.ask.clone()))])
        })?;
        let mut local = new_local(keys, name);
        local.join = Some(join);
        let engine = Self::new(dir, places, remote, local);
        engine.save()?;
        Ok(engine)
    }

    /// All other PCs are lost: the recovery code lets this one in. PCs that are gone can be removed afterwards.
    pub fn recover(dir: &Path, name: &str, places: Places, remote: Box<dyn Remote>, code: &str) -> Result<Self, Fault> {
        let code = Recovery::read(code)?;
        let keys = Keys::random()?;
        let trust = again(|| {
            let tree = remote.tree()?;
            let (roster, trust) = pcs::recover(&tree, &|path| read(&*remote, &tree, path), &code)?;
            let next = roster.with(&trust, keys.public(), name, &roster.key(&code.keys())?)?;
            remote.commit(&tree.head, &[next.signed(&code.keys())])?;
            Ok((roster.family, trust))
        })?;
        let mut local = new_local(keys, name);
        (local.family, local.trust) = (trust.0, Some(trust.1));
        let engine = Self::new(dir, places, remote, local);
        engine.save()?;
        Ok(engine)
    }

    /// The new PC waits. What it reads here proves nothing until the person has compared the codes.
    pub(super) fn join_round(&mut self, now: i64) -> Result<(), Fault> {
        let Some(mut join) = self.local.join.clone() else { return Ok(()) };
        let id = self.local.id();
        let over = || Fault::Other("This PC was not let in, or nobody answered for an hour. Start again.".into());
        if now - join.started > JOIN_MS {
            self.forget()?;
            return Err(over());
        }
        let tree = self.remote.tree()?;
        let get = |path: &str| read(&*self.remote, &tree, path);
        let there = |step: Step| tree.files.contains_key(&step.path(&id));
        if join.offer.is_none() && there(Step::Offer) && join.take(&get(&Step::Offer.path(&id))?) {
            // Kept before the own number is told. Otherwise somebody could exchange the offer until the codes match.
            self.local.join = Some(join.clone());
            self.save()?;
        }
        let Some(offer) = join.offer() else {
            if there(Step::Ask) {
                return Ok(());
            }
            self.forget()?;
            return Err(over());
        };
        let (roster, _) = pcs::follow(&tree, &get, &offer.trust)?;
        if roster.find(&id).is_some() {
            if join.yes {
                (self.local.family, self.local.trust, self.local.seen, self.local.join) = (offer.family, Some(offer.trust), offer.seen, None);
                self.save()?;
                return self.look(now);
            }
            return Ok(());
        }
        if !there(Step::Ask) {
            self.forget()?;
            return Err(over());
        }
        if !there(Step::Reveal) {
            let reveal = join.reveal(&get(&pcs::path(offer.trust.n))?, &self.local.name)?;
            match self.remote.commit(&tree.head, &[(Step::Reveal.path(&id), Some(reveal))]) {
                Err(Fault::Conflict) => {}
                other => return other,
            }
        }
        Ok(())
    }

    /// Sync is no longer set up here. The person's files stay.
    fn forget(&mut self) -> Result<(), Fault> {
        self.local.join = None;
        Ok(std::fs::remove_file(self.dir.join("sync.bin"))?)
    }

    /// An old PC answers those who ask, and shows who waits. The result goes into the next commit.
    pub(super) fn guests(&mut self, repo: &Repo, now: i64) -> Result<Vec<Change>, Fault> {
        let mut changes = Vec::new();
        self.joins.clear();
        let ids: BTreeSet<&str> = repo.tree.files.keys().filter_map(|path| path.strip_prefix("join/")?.split('/').next()).collect();
        self.door = !ids.is_empty();
        for id in ids.into_iter().take(MAX_JOINS) {
            let ask = self.message(repo, Step::Ask, id)?.filter(|ask| pcs::is_ask(id, ask) && repo.roster.find(id).is_none());
            match (ask, self.message(repo, Step::Offer, id)?) {
                (Some(ask), None) => {
                    let trust = self.local.trust.as_ref().ok_or_else(broken)?;
                    changes.push((Step::Offer.path(id), Some(pcs::offer(&ask, &self.local.keys, &repo.roster, trust, &repo.heads, now)?)));
                }
                (Some(ask), Some(offer)) if pcs::offered(&ask, &offer, &repo.roster).is_some_and(|ms| (now - ms).abs() < JOIN_MS) => {
                    let guest = self.message(repo, Step::Reveal, id)?.and_then(|reveal| pcs::guest(&ask, &offer, &reveal, &self.local.keys));
                    self.joins.extend(guest.map(|guest| view::Join { id: id.into(), name: guest.name, code: guest.code }));
                }
                // Too old, or not from where it should be.
                _ => changes.extend(without_join(repo, id)),
            }
        }
        Ok(changes)
    }

    fn message(&self, repo: &Repo, step: Step, id: &str) -> Result<Option<Vec<u8>>, Fault> {
        let path = step.path(id);
        repo.tree.files.contains_key(&path).then(|| read(&*self.remote, &repo.tree, &path)).transpose()
    }

    /// The person compared the code on both screens. The same call on the new PC and on the old one.
    pub fn answer(&mut self, id: &str, yes: bool, now: i64) -> Result<(), Fault> {
        if let Some(join) = &mut self.local.join {
            if yes && join.offer.is_some() {
                join.yes = true;
                self.save()?;
                return self.round(now);
            }
            let path = |step: Step| (step.path(&self.local.keys.public().id()), None);
            let _ = self.remote.tree().and_then(|tree| self.remote.commit(&tree.head, &[path(Step::Ask), path(Step::Offer), path(Step::Reveal)]));
            return self.forget();
        }
        let shown = self.joins.iter().find(|join| join.id == id).cloned().ok_or_else(|| Fault::Other("This PC no longer asks to join.".into()))?;
        again(|| {
            self.fetch()?;
            let repo = self.repo.clone().ok_or_else(broken)?;
            let mut changes = without_join(&repo, id);
            if yes {
                let guest = self.guest(&repo, id, now)?.filter(|guest| guest.code == shown.code)
                    .ok_or_else(|| Fault::Refused("The code changed after you saw it. Start again on the new PC.".into()))?;
                let trust = self.local.trust.as_ref().ok_or_else(broken)?;
                changes.push(repo.roster.with(trust, guest.keys, &guest.name, self.key()?)?.signed(&self.local.keys));
            }
            self.remote.commit(&repo.tree.head, &changes)
        })?;
        self.joins.retain(|join| join.id != id);
        self.check_now();
        self.round(now)
    }

    fn guest(&self, repo: &Repo, id: &str, now: i64) -> Result<Option<Guest>, Fault> {
        let (Some(ask), Some(offer), Some(reveal)) = (self.message(repo, Step::Ask, id)?, self.message(repo, Step::Offer, id)?, self.message(repo, Step::Reveal, id)?) else { return Ok(None) };
        let fits = pcs::is_ask(id, &ask) && pcs::offered(&ask, &offer, &repo.roster).is_some_and(|ms| (now - ms).abs() < JOIN_MS);
        Ok(if fits { pcs::guest(&ask, &offer, &reveal, &self.local.keys) } else { None })
    }

    /// Takes a PC off the list. The others get a new key and everything is locked again; what it already has, it keeps.
    pub fn remove(&mut self, pc: &str, now: i64) -> Result<(), Fault> {
        if pc == self.local.id() {
            return Err(Fault::Other("Remove this PC from another one.".into()));
        }
        again(|| {
            self.fetch()?;
            let repo = self.repo.clone().ok_or_else(broken)?;
            if repo.roster.find(pc).is_none() {
                return Ok(());
            }
            let (new, trust) = (Secret::random()?, self.local.trust.clone().ok_or_else(broken)?);
            let roster = repo.roster.without(&trust, pc, self.key()?, &new)?;
            let mut changes: Vec<Change> = repo.tree.files.keys().filter(|path| path.starts_with("files/") || path.starts_with("join/")).map(|path| (path.clone(), None)).collect();
            let mut state = repo.state.clone();
            for blob in state.files.values_mut().flat_map(|entry| &mut entry.versions).filter_map(|version| version.file.as_mut()) {
                let (locked, change) = lock_blob(&new, &repo.roster.family, &self.text(&repo, blob)?)?;
                debug_assert!(change.0 == blob_path(&locked.id));
                *blob = locked;
                changes.push(change);
            }
            let file = self.seal_state(&mut state, &repo.heads, &new, roster.epoch, now)?;
            let hash = hash_of(&file);
            changes.extend([(STATE.into(), Some(file)), roster.signed(&self.local.keys)]);
            self.commit(&repo, &state, hash, changes, BTreeMap::new())
        })?;
        self.check_now();
        self.round(now)
    }
}
