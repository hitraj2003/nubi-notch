//! Where the locked files lie. The real one will be GitHub; `Pretend` is a repository in memory, for tests.
use crate::{seal::hex, Fault};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree {
    /// The commit. Empty: nothing was ever written.
    pub head: String,
    /// Path to blob id.
    pub files: BTreeMap<String, String>,
}

/// A path and its new content. Nothing: the file goes.
pub type Change = (String, Option<Vec<u8>>);

pub trait Remote: Send {
    fn tree(&self) -> Result<Tree, Fault>;
    fn blob(&self, id: &str) -> Result<Vec<u8>, Fault>;
    /// All changes in one commit or none. `Fault::Conflict` when the head is no longer `parent`.
    fn commit(&self, parent: &str, changes: &[Change]) -> Result<(), Fault>;
}

#[derive(Default)]
struct Inner {
    blobs: HashMap<String, Vec<u8>>,
    commits: Vec<BTreeMap<String, String>>,
    offline: bool,
    lose_reply: bool,
    before_commit: Option<Box<dyn FnOnce() + Send>>,
}

/// A repository in memory. Clones are the same repository. Whoever holds one can do what a thief of the GitHub sign-in could.
#[derive(Clone, Default)]
pub struct Pretend(Arc<Mutex<Inner>>);

impl Pretend {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|broken| broken.into_inner())
    }
    pub fn set_offline(&self, offline: bool) {
        self.inner().offline = offline;
    }
    /// The next commit lands, but the one who sent it hears nothing.
    pub fn lose_next_reply(&self) {
        self.inner().lose_reply = true;
    }
    /// Something that happens just before the next commit arrives.
    pub fn before_next_commit(&self, act: impl FnOnce() + Send + 'static) {
        self.inner().before_commit = Some(Box::new(act));
    }
    pub fn commits(&self) -> usize {
        self.inner().commits.len()
    }
    pub fn read(&self, path: &str) -> Option<Vec<u8>> {
        let inner = self.inner();
        inner.blobs.get(inner.commits.last()?.get(path)?).cloned()
    }
    pub fn paths(&self) -> Vec<String> {
        self.inner().commits.last().map(|files| files.keys().cloned().collect()).unwrap_or_default()
    }
    /// Everything that was ever written, as GitHub sees it.
    pub fn everything(&self) -> Vec<Vec<u8>> {
        self.inner().blobs.values().cloned().collect()
    }
    /// Writes without asking anybody.
    pub fn force(&self, changes: &[Change]) {
        self.inner().write(changes);
    }
    /// Offers the content of commit number `commit` (from 1) as the newest one.
    pub fn go_back_to(&self, commit: usize) {
        let mut inner = self.inner();
        let old = inner.commits[commit - 1].clone();
        inner.commits.push(old);
    }
}

impl Inner {
    fn head(&self) -> String {
        if self.commits.is_empty() { String::new() } else { format!("commit-{}", self.commits.len()) }
    }
    fn write(&mut self, changes: &[Change]) {
        let mut files = self.commits.last().cloned().unwrap_or_default();
        for (path, content) in changes {
            match content {
                Some(content) => {
                    let id = hex::text(&Sha256::digest(content));
                    self.blobs.insert(id.clone(), content.clone());
                    files.insert(path.clone(), id);
                }
                None => { files.remove(path); }
            }
        }
        self.commits.push(files);
    }
}

impl Remote for Pretend {
    fn tree(&self) -> Result<Tree, Fault> {
        let inner = self.inner();
        if inner.offline {
            return Err(Fault::Offline);
        }
        Ok(Tree { head: inner.head(), files: inner.commits.last().cloned().unwrap_or_default() })
    }
    fn blob(&self, id: &str) -> Result<Vec<u8>, Fault> {
        let inner = self.inner();
        if inner.offline {
            return Err(Fault::Offline);
        }
        inner.blobs.get(id).cloned().ok_or_else(|| Fault::Other("GitHub does not have this file".into()))
    }
    fn commit(&self, parent: &str, changes: &[Change]) -> Result<(), Fault> {
        let act = self.inner().before_commit.take();
        if let Some(act) = act {
            act();
        }
        let mut inner = self.inner();
        if inner.offline {
            return Err(Fault::Offline);
        }
        if inner.head() != parent {
            return Err(Fault::Conflict);
        }
        inner.write(changes);
        if std::mem::take(&mut inner.lose_reply) { Err(Fault::Offline) } else { Ok(()) }
    }
}
