//! Which PCs belong to the person: a chain of signed records, `pcs/00000001` and up. And how a new PC gets onto it.
use crate::seal::{self, broken, digest, hash_of, hex, pack, Keys, Public, Recovery, Secret};
use crate::store::{Change, Tree};
use crate::Fault;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Signed with the recovery code: the first record is the real one.
pub const SPARE: &str = "pcs/spare";
const MAX_RECORD: usize = 1 << 20;
const MAX_JOIN: usize = 64 << 10;

pub fn path(n: u64) -> String {
    format!("pcs/{n:08}")
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pc {
    #[serde(flatten)]
    pub keys: Public,
    /// Locked with the person's key.
    #[serde(with = "seal::hex")]
    name: Vec<u8>,
    /// The person's key, locked for this PC.
    #[serde(with = "seal::hex")]
    key: Vec<u8>,
}

/// One record. It holds the whole list, not only what changed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Roster {
    /// Random name of this set of PCs. It keeps signatures of one repository out of another.
    pub family: String,
    pub n: u64,
    /// Hash of the record before this one.
    prev: String,
    /// Counts the person's keys. Every removal makes a new one.
    pub epoch: u64,
    pub pcs: Vec<Pc>,
    /// The recovery code, as if it were a PC.
    spare: Pc,
}

/// The newest record this PC has checked. The chain may only go on from here.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Trust {
    pub n: u64,
    pub hash: String,
}

fn about_key(family: &str, epoch: u64, id: &str) -> Vec<u8> {
    pack("person-key", &[family.as_bytes(), &epoch.to_le_bytes(), id.as_bytes()])
}

impl Pc {
    fn new(keys: Public, name: &str, key: &Secret, family: &str, epoch: u64) -> Result<Self, Fault> {
        let id = keys.id();
        Ok(Self {
            name: seal::lock(&key.derive("pc-name", &[family.as_bytes()]), id.as_bytes(), name.as_bytes())?,
            key: keys.lock(&about_key(family, epoch, &id), key.bytes())?,
            keys,
        })
    }
    pub fn id(&self) -> String {
        self.keys.id()
    }
}

impl Roster {
    pub fn first(me: &Keys, name: &str, key: &Secret, code: &Recovery) -> Result<Self, Fault> {
        let family = hex::text(&seal::random::<16>()?);
        let pc = |keys: Public, name: &str| Pc::new(keys, name, key, &family, 1);
        Ok(Self { n: 1, prev: String::new(), epoch: 1, pcs: vec![pc(me.public(), name)?], spare: pc(code.keys().public(), "")?, family })
    }

    pub fn find(&self, id: &str) -> Option<&Pc> {
        self.pcs.iter().find(|pc| pc.id() == id)
    }
    pub fn is_spare(&self, keys: &Public) -> bool {
        self.spare.keys == *keys
    }

    pub fn name(&self, pc: &Pc, key: &Secret) -> String {
        seal::open(&key.derive("pc-name", &[self.family.as_bytes()]), pc.id().as_bytes(), &pc.name).map(|name| String::from_utf8_lossy(&name).into()).unwrap_or_default()
    }

    /// The person's key, for the PC or the recovery code that `me` belongs to.
    pub fn key(&self, me: &Keys) -> Result<Secret, Fault> {
        let id = me.public().id();
        let pc = self.pcs.iter().chain([&self.spare]).find(|pc| pc.id() == id).ok_or(Fault::Removed)?;
        Secret::from_bytes(&me.open(&about_key(&self.family, self.epoch, &id), &pc.key)?)
    }

    fn next(&self, trust: &Trust) -> Self {
        Self { n: self.n + 1, prev: trust.hash.clone(), ..self.clone() }
    }
    pub fn with(&self, trust: &Trust, keys: Public, name: &str, key: &Secret) -> Result<Self, Fault> {
        let mut next = self.next(trust);
        next.pcs.push(Pc::new(keys, name, key, &self.family, self.epoch)?);
        Ok(next)
    }
    /// Without one PC, and with a new key that this PC does not get.
    pub fn without(&self, trust: &Trust, id: &str, old: &Secret, new: &Secret) -> Result<Self, Fault> {
        let mut next = self.next(trust);
        next.epoch += 1;
        let again = |pc: &Pc| Pc::new(pc.keys.clone(), &self.name(pc, old), new, &self.family, next.epoch);
        next.pcs = self.pcs.iter().filter(|pc| pc.id() != id).map(again).collect::<Result<_, _>>()?;
        next.spare = again(&self.spare)?;
        Ok(next)
    }

    pub fn signed(&self, by: &Keys) -> Change {
        (path(self.n), Some(by.sign("pcs", &self.family, &serde_json::to_vec(self).expect("a list of texts"))))
    }

    /// Who may sign the next record: a PC on this one, or the recovery code.
    fn signer(&self, id: &str) -> Option<Public> {
        self.pcs.iter().chain([&self.spare]).find(|pc| pc.id() == id).map(|pc| pc.keys.clone())
    }

    /// May `next` come after this record?
    fn allows(&self, next: &Self, trust: &Trust) -> bool {
        let ids: Vec<String> = next.pcs.iter().map(Pc::id).collect();
        let gone = self.pcs.iter().any(|pc| !ids.contains(&pc.id()));
        let twice = ids.iter().enumerate().any(|(at, id)| ids[..at].contains(id));
        next.n == self.n + 1 && next.prev == trust.hash && next.family == self.family && next.spare.keys == self.spare.keys
            // Whoever goes must not have the key that is used afterwards.
            && next.epoch == self.epoch + u64::from(gone) && !ids.is_empty() && !twice
    }
}

/// The content of a signed record, without checking who signed it. Only for a record whose hash is already trusted.
fn body(file: &[u8]) -> Result<Roster, Fault> {
    serde_json::from_slice(seal::unchecked(file).ok_or_else(broken)?).map_err(|_| broken())
}

type Read<'a> = &'a dyn Fn(&str) -> Result<Vec<u8>, Fault>;

/// Goes on from the record this PC trusts to the newest one. Every step must be signed by a PC on the step before.
pub fn follow(tree: &Tree, read: Read, trust: &Trust) -> Result<(Roster, Trust), Fault> {
    let older = || Fault::Refused("The repository offers an older list of PCs than Nubi has already seen. Nothing of it was used.".into());
    let file = |n: u64| read(&path(n)).and_then(|file| if file.len() <= MAX_RECORD { Ok(file) } else { Err(broken()) });
    if !tree.files.contains_key(&path(trust.n)) {
        return Err(older());
    }
    let start = file(trust.n)?;
    if hash_of(&start) != trust.hash {
        return Err(older());
    }
    let (mut roster, mut trust) = (body(&start)?, trust.clone());
    while tree.files.contains_key(&path(trust.n + 1)) {
        let next = file(trust.n + 1)?;
        let (_, content) = seal::verify("pcs", &roster.family, &next, &|id| roster.signer(id))?;
        let list: Roster = serde_json::from_slice(content).map_err(|_| broken())?;
        if !roster.allows(&list, &trust) {
            return Err(broken());
        }
        trust = Trust { n: list.n, hash: hash_of(&next) };
        roster = list;
    }
    Ok((roster, trust))
}

/// Ties the first record to the recovery code, so that the code finds the person's own repository and no imitation.
pub fn spare_proof(code: &Recovery, first: &[u8]) -> Change {
    (SPARE.into(), Some(code.keys().sign("spare", "", hash_of(first).as_bytes())))
}

pub fn recover(tree: &Tree, read: Read, code: &Recovery) -> Result<(Roster, Trust), Fault> {
    let keys = code.keys().public();
    let wrong = || Fault::Other("This recovery code does not belong to this repository.".into());
    if !tree.files.contains_key(SPARE) {
        return Err(wrong());
    }
    let proof = read(SPARE)?;
    let (_, hash) = seal::verify("spare", "", &proof, &|id| (id == keys.id()).then(|| keys.clone())).map_err(|_| wrong())?;
    let (roster, trust) = follow(tree, read, &Trust { n: 1, hash: String::from_utf8_lossy(hash).into() })?;
    if roster.is_spare(&keys) { Ok((roster, trust)) } else { Err(wrong()) }
}

// ---- A new PC joins. Three messages, all in the repository, which may be read and written by an attacker.
//
// 1. ask     new PC: its public keys, and a promise: the hash of keys, name and a random number it does not tell yet.
// 2. offer   old PC: its own random number, the hash of `ask`, where the list of PCs stands. Signed.
// 3. reveal  new PC: the random number from its promise.
//
// The code on both screens is made from all three. Each side has fixed everything of its own before it sees the random
// number of the other: the old one answers one `ask` with one number, the new one takes one `offer` and never a second one.
// So an attacker in the middle cannot try out keys until both codes match; one attempt has one chance in 2^60.
// Without the promise he could: he would try 2^30 keys on each side at home until two codes are the same.

#[derive(Clone, Copy, PartialEq)]
pub enum Step { Ask, Offer, Reveal }

impl Step {
    pub fn path(self, id: &str) -> String {
        format!("join/{id}/{}", match self { Self::Ask => "ask", Self::Offer => "offer", Self::Reveal => "reveal" })
    }
}

#[derive(Serialize, Deserialize)]
struct Ask {
    #[serde(flatten)]
    keys: Public,
    #[serde(with = "seal::hex")]
    promise: [u8; 32],
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Offer {
    pub family: String,
    /// Hash of the `ask` this answers.
    ask: String,
    #[serde(with = "seal::hex")]
    nonce: [u8; 32],
    pub trust: Trust,
    /// How far the changes are, so that the new PC cannot be given an older state.
    pub seen: BTreeMap<String, Head>,
    pub ms: i64,
}

#[derive(Serialize, Deserialize)]
struct Reveal {
    #[serde(with = "seal::hex")]
    nonce: [u8; 32],
    /// The name of the new PC, locked for every PC on the list: GitHub does not need it.
    names: BTreeMap<String, String>,
}

/// The last change of one PC.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    pub seq: u64,
    pub hash: String,
    pub ms: i64,
}

/// What the new PC remembers while it waits.
#[derive(Clone, Serialize, Deserialize)]
pub struct Joining {
    nonce: Secret,
    #[serde(with = "seal::hex")]
    pub ask: Vec<u8>,
    /// The first offer. Kept before the number is told, and never exchanged for another one.
    pub offer: Option<String>,
    pub started: i64,
    pub yes: bool,
}

fn promise(keys: &Public, nonce: &[u8; 32], name: &str) -> [u8; 32] {
    digest("join-promise", &[&keys.sign, &keys.open, nonce, name.as_bytes()])
}

fn code(ask: &[u8], offer: &[u8], nonce: &[u8; 32]) -> String {
    seal::letters(&digest("join-code", &[ask, offer, nonce]), 12)
}

fn about_name(ask: &[u8], id: &str) -> Vec<u8> {
    pack("join-name", &[hash_of(ask).as_bytes(), id.as_bytes()])
}

impl Joining {
    pub fn new(me: &Keys, name: &str, now: i64) -> Result<Self, Fault> {
        let nonce = Secret::random()?;
        let ask = Ask { promise: promise(&me.public(), nonce.bytes(), name), keys: me.public() };
        Ok(Self { nonce, ask: serde_json::to_vec(&ask).expect("only texts"), offer: None, started: now, yes: false })
    }

    pub fn offer(&self) -> Option<Offer> {
        parse_offer(&hex::bytes(self.offer.as_ref()?)?)
    }

    /// Takes the first offer that answers this `ask`. The person compares the code; until then it proves nothing.
    pub fn take(&mut self, offer: &[u8]) -> bool {
        let fits = offer.len() <= MAX_JOIN && parse_offer(offer).is_some_and(|it| it.ask == hash_of(&self.ask));
        if self.offer.is_none() && fits {
            self.offer = Some(hex::text(offer));
            return true;
        }
        false
    }

    pub fn code(&self) -> Option<String> {
        Some(code(&self.ask, &hex::bytes(self.offer.as_ref()?)?, self.nonce.bytes()))
    }

    /// `record`: the list of PCs the offer points at.
    pub fn reveal(&self, record: &[u8], name: &str) -> Result<Vec<u8>, Fault> {
        if self.offer().is_none_or(|offer| offer.trust.hash != hash_of(record)) {
            return Err(broken());
        }
        let names = body(record)?.pcs.iter().map(|pc| Ok((pc.id(), hex::text(&pc.keys.lock(&about_name(&self.ask, &pc.id()), name.as_bytes())?)))).collect::<Result<_, Fault>>()?;
        Ok(serde_json::to_vec(&Reveal { nonce: *self.nonce.bytes(), names }).expect("only texts"))
    }
}

/// Without a look at the signature: the new PC cannot know the signer yet.
fn parse_offer(file: &[u8]) -> Option<Offer> {
    serde_json::from_slice(seal::unchecked(file)?).ok()
}

/// The answer of an old PC. The random number is new every time.
pub fn offer(ask: &[u8], me: &Keys, roster: &Roster, trust: &Trust, seen: &BTreeMap<String, Head>, now: i64) -> Result<Vec<u8>, Fault> {
    let offer = Offer { family: roster.family.clone(), ask: hash_of(ask), nonce: seal::random()?, trust: trust.clone(), seen: seen.clone(), ms: now };
    Ok(me.sign("join-offer", &roster.family, &serde_json::to_vec(&offer).expect("only texts")))
}

pub fn is_ask(id: &str, ask: &[u8]) -> bool {
    ask.len() <= MAX_JOIN && serde_json::from_slice::<Ask>(ask).is_ok_and(|ask| ask.keys.id() == id)
}

/// When a PC of the list made this offer for this `ask`. Nothing: it does not count.
pub fn offered(ask: &[u8], offer: &[u8], roster: &Roster) -> Option<i64> {
    let (_, content) = seal::verify("join-offer", &roster.family, offer, &|id| roster.find(id).map(|pc| pc.keys.clone())).ok()?;
    let offer: Offer = serde_json::from_slice(content).ok()?;
    (offer.ask == hash_of(ask)).then_some(offer.ms)
}

pub struct Guest {
    pub keys: Public,
    pub name: String,
    pub code: String,
}

/// Who asks to join, when all three messages fit together. `offered` was checked before.
pub fn guest(ask: &[u8], offer: &[u8], reveal: &[u8], me: &Keys) -> Option<Guest> {
    let keys = serde_json::from_slice::<Ask>(ask).ok()?;
    let reveal: Reveal = (reveal.len() <= MAX_JOIN).then(|| serde_json::from_slice(reveal).ok())??;
    let id = me.public().id();
    let name = me.open(&about_name(ask, &id), &hex::bytes(reveal.names.get(&id)?)?).ok()?;
    let name = String::from_utf8(name.to_vec()).ok()?;
    let kept = promise(&keys.keys, &reveal.nonce, &name) == keys.promise;
    // Nobody has said yes to this PC so far, so its name is only a short piece of plain text.
    let name = name.chars().filter(|c| c.is_alphanumeric() || " -_.()".contains(*c)).take(40).collect();
    kept.then(|| Guest { code: code(ask, offer, &reveal.nonce), keys: keys.keys, name })
}
