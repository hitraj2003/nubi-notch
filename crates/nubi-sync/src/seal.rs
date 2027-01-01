//! Locking and signing, from known parts only: XChaCha20-Poly1305, X25519, Ed25519, HKDF and SHA-256.
//! Every use has its own label, and every list of parts goes through `pack`, so nothing made for one use fits another.
use crate::Fault;
use chacha20poly1305::{aead::{Aead, KeyInit, Payload}, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use x25519_dalek::{PublicKey, StaticSecret};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Stands in every signature, key and label. Another format gets another name, and neither can be read as the other.
const FORMAT: &[u8] = b"nubi-sync/1";
/// First bytes of a signed file.
const MAGIC: &[u8] = b"nubi-sync/1\n";
/// GitHub sees the size of a file only in steps of this.
const STEP: usize = 1024;

// No Debug on purpose: a key must not end in a log by accident.
#[derive(Clone, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct Secret(#[serde(with = "hex")] [u8; 32]);

impl Secret {
    pub fn random() -> Result<Self, Fault> {
        Ok(Self(random()?))
    }
    pub(crate) fn from_bytes(bytes: &[u8]) -> Result<Self, Fault> {
        Ok(Self(bytes.try_into().map_err(|_| broken())?))
    }
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
    /// A key for one use only.
    pub fn derive(&self, label: &str, parts: &[&[u8]]) -> Self {
        stretch(&self.0, label, parts)
    }
}

pub(crate) fn broken() -> Fault {
    Fault::Refused("A file in the repository is damaged or was not written by your PCs.".into())
}

pub fn random<const N: usize>() -> Result<[u8; N], Fault> {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).map_err(|_| Fault::Other("Windows gave no random number".into()))?;
    Ok(bytes)
}

/// Every part with its length in front, so that no two lists give the same bytes.
pub fn pack(label: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut all = Vec::new();
    for part in [FORMAT, label.as_bytes()].iter().chain(parts) {
        all.extend((part.len() as u64).to_le_bytes());
        all.extend(*part);
    }
    all
}

pub fn digest(label: &str, parts: &[&[u8]]) -> [u8; 32] {
    Sha256::digest(pack(label, parts)).into()
}

/// Names a file in the repository by its bytes.
pub fn hash_of(file: &[u8]) -> String {
    hex::text(&digest("file", &[file]))
}

fn stretch(input: &[u8], label: &str, parts: &[&[u8]]) -> Secret {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(FORMAT), input).expand(&pack(label, parts), &mut out).expect("32 bytes are a valid length");
    let secret = Secret(out);
    out.zeroize();
    secret
}

/// Locks `plain`. `about` is not in the result, but opening needs the same `about`.
pub fn lock(key: &Secret, about: &[u8], plain: &[u8]) -> Result<Vec<u8>, Fault> {
    // 24 random bytes: they do not repeat, however many files one key locks.
    let nonce: [u8; 24] = random()?;
    let locked = XChaCha20Poly1305::new((&key.0).into()).encrypt(&XNonce::from(nonce), Payload { msg: plain, aad: about }).map_err(|_| Fault::Other("A file could not be locked".into()))?;
    Ok([&nonce[..], &locked].concat())
}

pub fn open(key: &Secret, about: &[u8], locked: &[u8]) -> Result<Zeroizing<Vec<u8>>, Fault> {
    let (nonce, locked) = locked.split_first_chunk::<24>().ok_or_else(broken)?;
    XChaCha20Poly1305::new((&key.0).into()).decrypt(&XNonce::from(*nonce), Payload { msg: locked, aad: about }).map(Zeroizing::new).map_err(|_| broken())
}

/// Hides the exact size: length, content, then zeros up to the next step.
pub fn pad(plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity((8 + plain.len()).next_multiple_of(STEP));
    out.extend((plain.len() as u64).to_le_bytes());
    out.extend(plain);
    out.resize(out.len().next_multiple_of(STEP), 0);
    out
}

pub fn unpad(padded: &[u8]) -> Result<Vec<u8>, Fault> {
    let (length, rest) = padded.split_first_chunk::<8>().ok_or_else(broken)?;
    let length = usize::try_from(u64::from_le_bytes(*length)).map_err(|_| broken())?;
    Ok(rest.get(..length).ok_or_else(broken)?.to_vec())
}

/// What everybody may know of a PC: its keys for signing and for locking something for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Public {
    #[serde(with = "hex")]
    pub sign: [u8; 32],
    #[serde(with = "hex")]
    pub open: [u8; 32],
}

impl Public {
    /// Made from the keys, so nobody can use the id of another PC.
    pub fn id(&self) -> String {
        hex::text(&digest("pc", &[&self.sign, &self.open])[..16])
    }

    /// Only the owner of these keys can open it. It does not say who locked it: a signature around it must.
    pub fn lock(&self, about: &[u8], plain: &[u8]) -> Result<Vec<u8>, Fault> {
        let once = StaticSecret::from(random::<32>()?);
        let sender = PublicKey::from(&once).to_bytes();
        let shared = once.diffie_hellman(&PublicKey::from(self.open));
        if !shared.was_contributory() {
            return Err(broken());
        }
        let locked = lock(&stretch(shared.as_bytes(), "for-pc", &[&sender, &self.open]), about, plain)?;
        Ok([&sender[..], &locked].concat())
    }
}

/// The private half. It never leaves this PC.
#[derive(Clone, Serialize, Deserialize)]
pub struct Keys {
    sign: Secret,
    open: Secret,
}

impl Keys {
    pub fn random() -> Result<Self, Fault> {
        Ok(Self { sign: Secret::random()?, open: Secret::random()? })
    }

    pub fn public(&self) -> Public {
        Public { sign: SigningKey::from_bytes(&self.sign.0).verifying_key().to_bytes(), open: PublicKey::from(&StaticSecret::from(self.open.0)).to_bytes() }
    }

    pub fn open(&self, about: &[u8], locked: &[u8]) -> Result<Zeroizing<Vec<u8>>, Fault> {
        let (sender, locked) = locked.split_first_chunk::<32>().ok_or_else(broken)?;
        let shared = StaticSecret::from(self.open.0).diffie_hellman(&PublicKey::from(*sender));
        if !shared.was_contributory() {
            return Err(broken());
        }
        open(&stretch(shared.as_bytes(), "for-pc", &[sender, &self.public().open]), about, locked)
    }

    /// A signed file: first bytes, id of the PC, signature, content. `label` says what it is, `family` whose.
    pub fn sign(&self, label: &str, family: &str, body: &[u8]) -> Vec<u8> {
        let id = self.public().id();
        let signature = SigningKey::from_bytes(&self.sign.0).sign(&pack(label, &[family.as_bytes(), id.as_bytes(), body]));
        [MAGIC, id.as_bytes(), &signature.to_bytes(), body].concat()
    }
}

/// The content of a signed file without a look at the signature. Only where something else proves the file.
pub fn unchecked(file: &[u8]) -> Option<&[u8]> {
    file.get(MAGIC.len() + 32 + 64..)
}

/// Who signed the file, and its content. Only a PC that `known` gives keys for counts.
pub fn verify<'a>(label: &str, family: &str, file: &'a [u8], known: &dyn Fn(&str) -> Option<Public>) -> Result<(String, &'a [u8]), Fault> {
    let rest = file.strip_prefix(MAGIC).ok_or_else(broken)?;
    let (id, rest) = rest.split_first_chunk::<32>().ok_or_else(broken)?;
    let (signature, body) = rest.split_first_chunk::<64>().ok_or_else(broken)?;
    let id = std::str::from_utf8(id).map_err(|_| broken())?;
    let stranger = || Fault::Refused("A change in the repository came from a PC that is not on your list. Nothing of it was used.".into());
    let keys = known(id).filter(|keys| keys.id() == id).ok_or_else(stranger)?;
    let signer = VerifyingKey::from_bytes(&keys.sign).map_err(|_| broken())?;
    signer.verify_strict(&pack(label, &[family.as_bytes(), id.as_bytes(), body]), &Signature::from_bytes(signature)).map_err(|_| stranger())?;
    Ok((id.into(), body))
}

/// No I, L, O or U: they are misread too easily.
const LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The first `count` times 5 bits as letters, in groups of four.
pub fn letters(bytes: &[u8], count: usize) -> String {
    let bit = |at: usize| usize::from(bytes[at / 8] >> (7 - at % 8) & 1);
    let mut text = String::new();
    for index in 0..count {
        if index > 0 && index % 4 == 0 {
            text.push(' ');
        }
        text.push(LETTERS[(0..5).fold(0, |value, step| value * 2 + bit(index * 5 + step))] as char);
    }
    text
}

/// 128 random bits and 12 bits to notice a typing mistake: 28 letters. Shown once and kept nowhere.
pub struct Recovery([u8; 16]);

impl Drop for Recovery {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Recovery {
    pub fn random() -> Result<Self, Fault> {
        Ok(Self(random()?))
    }

    pub fn text(&self) -> Zeroizing<String> {
        let check = digest("recovery-check", &[&self.0]);
        // 128 bits do not end between two letters, so the check follows bit by bit.
        Zeroizing::new(letters(&[&self.0[..], &check[..2]].concat(), 28))
    }

    pub fn read(text: &str) -> Result<Self, Fault> {
        let wrong = || Fault::Other("This is not a recovery code. Check it for typing mistakes.".into());
        let mut bits = Zeroizing::new(Vec::new());
        for letter in text.chars().filter(|c| !c.is_whitespace() && *c != '-') {
            let letter = match letter.to_ascii_uppercase() { 'O' => '0', 'I' | 'L' => '1', other => other };
            let value = LETTERS.iter().position(|l| *l as char == letter).ok_or_else(wrong)?;
            bits.extend((0..5).rev().map(|shift| (value >> shift & 1) as u8));
        }
        if bits.len() != 140 {
            return Err(wrong());
        }
        let mut code = Self([0; 16]);
        for (at, bit) in bits[..128].iter().enumerate() {
            code.0[at / 8] |= bit << (7 - at % 8);
        }
        let typed: String = text.chars().filter(|c| !c.is_whitespace() && *c != '-').collect::<String>().to_ascii_uppercase().replace('O', "0").replace(['I', 'L'], "1");
        if code.text().replace(' ', "") == typed { Ok(code) } else { Err(wrong()) }
    }

    /// The code acts like one more PC on the list.
    pub fn keys(&self) -> Keys {
        Keys { sign: stretch(&self.0, "recovery-sign", &[]), open: stretch(&self.0, "recovery-open", &[]) }
    }
}

/// Bytes as text in JSON.
pub mod hex {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub fn text(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    pub fn bytes(text: &str) -> Option<Vec<u8>> {
        let digit = |d: u8| (d as char).to_digit(16).map(|d| d as u8);
        let (pairs, rest) = text.as_bytes().as_chunks::<2>();
        rest.is_empty().then_some(())?;
        pairs.iter().map(|[high, low]| Some(digit(*high)? << 4 | digit(*low)?)).collect()
    }
    pub fn serialize<S: Serializer, T: AsRef<[u8]>>(value: &T, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&text(value.as_ref()))
    }
    pub fn deserialize<'de, D: Deserializer<'de>, T: TryFrom<Vec<u8>>>(from: D) -> Result<T, D::Error> {
        bytes(&String::deserialize(from)?).and_then(|b| b.try_into().ok()).ok_or_else(|| D::Error::custom("not hex"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_locked_file_opens_only_with_the_same_key_and_purpose() {
        let (key, other) = (Secret::random().unwrap(), Secret::random().unwrap());
        let locked = lock(&key, b"file 1", b"text").unwrap();
        assert_eq!(open(&key, b"file 1", &locked).unwrap().as_slice(), b"text");
        assert_ne!(lock(&key, b"file 1", b"text").unwrap(), locked, "never the same bytes twice");
        assert!(open(&key, b"file 2", &locked).is_err() && open(&other, b"file 1", &locked).is_err());
        assert!(open(&key.derive("file", &[]), b"file 1", &locked).is_err());
        for at in 0..locked.len() {
            let mut damaged = locked.clone();
            damaged[at] ^= 1;
            assert!(open(&key, b"file 1", &damaged).is_err());
        }
        assert!(open(&key, b"file 1", &locked[..20]).is_err());
    }

    #[test]
    fn only_the_right_pc_opens_what_is_locked_for_it() {
        let (me, you) = (Keys::random().unwrap(), Keys::random().unwrap());
        let locked = me.public().lock(b"key 1", b"secret").unwrap();
        assert_eq!(me.open(b"key 1", &locked).unwrap().as_slice(), b"secret");
        assert!(you.open(b"key 1", &locked).is_err() && me.open(b"key 2", &locked).is_err() && me.open(b"key 1", &locked[..31]).is_err());
        // Keys that would give everybody the same result.
        assert!(Public { sign: [0; 32], open: [0; 32] }.lock(b"", b"x").is_err());
        assert!(me.open(b"", &[0; 80]).is_err());
    }

    #[test]
    fn a_signature_counts_for_one_purpose_one_family_and_one_pc() {
        let (me, you) = (Keys::random().unwrap(), Keys::random().unwrap());
        let file = me.sign("state", "family", b"content");
        let mine = |id: &str| (id == me.public().id()).then(|| me.public());
        assert_eq!(verify("state", "family", &file, &mine).unwrap(), (me.public().id(), &b"content"[..]));
        assert!(verify("pcs", "family", &file, &mine).is_err() && verify("state", "other", &file, &mine).is_err());
        assert!(verify("state", "family", &file, &|_| None).is_err() && verify("state", "family", &file, &|_| Some(you.public())).is_err());
        for at in 0..file.len() {
            let mut damaged = file.clone();
            damaged[at] ^= 1;
            assert!(verify("state", "family", &damaged, &mine).is_err(), "byte {at}");
        }
        assert_ne!(pack("a", &[b"bc", b"d"]), pack("a", &[b"b", b"cd"]));
    }

    #[test]
    fn sizes_are_rounded_up() {
        for length in [0, 1, 1015, 1016, 1017, 5000] {
            let text = vec![7; length];
            let padded = pad(&text);
            assert!(padded.len().is_multiple_of(STEP) && unpad(&padded).unwrap() == text, "{length}");
        }
        assert!(unpad(&[255; 1024]).is_err() && unpad(b"").is_err());
    }

    #[test]
    fn the_recovery_code_is_forgiving_but_notices_mistakes() {
        let code = Recovery([0x5a; 16]);
        let text = code.text();
        assert_eq!((text.len(), text.split(' ').count()), (34, 7));
        let same = |typed: &str| Recovery::read(typed).is_ok_and(|read| read.keys().public() == code.keys().public());
        assert!(same(&text) && same(&text.to_lowercase().replace(' ', "")) && same(&text.replace(' ', "-")));
        let mut wrong = 0;
        for at in (0..text.len()).filter(|at| text.as_bytes()[*at] != b' ') {
            let mut typed = text.as_bytes().to_vec();
            typed[at] = if typed[at] == b'7' { b'8' } else { b'7' };
            wrong += usize::from(Recovery::read(std::str::from_utf8(&typed).unwrap()).is_ok());
        }
        assert_eq!(wrong, 0);
        assert!(Recovery::read(&text[..30]).is_err());
        assert_eq!(letters(&[0, 0x44, 0x32, 0x14, 0xc7, 0x42, 0x54, 0xb6], 12), "0123 4567 89AB");
    }
}
