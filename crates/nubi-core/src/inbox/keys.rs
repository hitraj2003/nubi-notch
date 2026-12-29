//! Sign-in keys and the to-do list, encrypted by Windows for this Windows user (DPAPI). Never in settings or logs.
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCryptHash, CryptProtectData, CryptUnprotectData, BCRYPT_SHA256_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

// No Debug on purpose: a key must not end in a log by accident.
#[derive(Serialize, Deserialize, Clone, Default, PartialEq)]
#[serde(default)]
pub struct Key {
    pub access: String,
    pub refresh: String,
    /// Unix seconds. 0: does not run out.
    pub expires: i64,
    /// The mail address, or the name of the workspace.
    pub account: String,
    /// The person's own id (Slack).
    pub user: String,
}

fn crypt(data: &[u8], lock: bool) -> Result<Vec<u8>, String> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    // SAFETY: `input` points at `data`, which is only read. Windows fills `out`, freed below.
    unsafe {
        let none = std::ptr::null();
        let ok = if lock {
            CryptProtectData(&input, none, none.cast(), none.cast(), none.cast(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), none.cast(), none.cast(), none.cast(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        if ok == 0 {
            return Err("Windows could not open the saved sign-in".into());
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}

pub fn save<T: Serialize>(dir: &Path, name: &str, value: &T) -> Result<(), String> {
    let data = crypt(&serde_json::to_vec(value).map_err(|e| e.to_string())?, true)?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let (path, tmp) = (dir.join(format!("{name}.bin")), dir.join(format!("{name}.tmp")));
    std::fs::write(&tmp, data).and_then(|()| std::fs::rename(tmp, path)).map_err(|e| e.to_string())
}

/// Nothing when it is missing or belongs to another Windows user.
pub fn load<T: DeserializeOwned>(dir: &Path, name: &str) -> Option<T> {
    let data = std::fs::read(dir.join(format!("{name}.bin"))).ok()?;
    serde_json::from_slice(&crypt(&data, false).ok()?).ok()
}

pub fn remove(dir: &Path, name: &str) -> Result<(), String> {
    match std::fs::remove_file(dir.join(format!("{name}.bin"))) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.to_string()),
        _ => Ok(()),
    }
}

pub(super) fn random() -> Result<[u8; 32], String> {
    let mut bytes = [0u8; 32];
    // SAFETY: the length is the length of `bytes`.
    let status = unsafe { BCryptGenRandom(std::ptr::null_mut(), bytes.as_mut_ptr(), 32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status == 0 { Ok(bytes) } else { Err("Windows gave no random number".into()) }
}

pub(super) fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    let mut hash = [0u8; 32];
    // SAFETY: both lengths belong to their buffers; the input is only read.
    let status = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, std::ptr::null_mut(), 0, data.as_ptr() as *mut u8, data.len() as u32, hash.as_mut_ptr(), 32) };
    if status == 0 { Ok(hash) } else { Err("Windows could not make a checksum".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_not_readable_on_disk_and_comes_back() {
        let dir = std::env::temp_dir().join(format!("nubi-keys-{}", std::process::id()));
        let key = Key { access: "very-secret".into(), account: "a@b.c".into(), ..Default::default() };
        save(&dir, "gmail", &key).unwrap();
        let raw = std::fs::read(dir.join("gmail.bin")).unwrap();
        assert!(!raw.windows(11).any(|part| part == b"very-secret"));
        assert!(load::<Key>(&dir, "gmail") == Some(key));
        remove(&dir, "gmail").unwrap();
        remove(&dir, "gmail").unwrap();
        assert!(load::<Key>(&dir, "gmail").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_checksum_is_sha256() {
        assert_eq!(sha256(b"abc").unwrap()[..4], [0xba, 0x78, 0x16, 0xbf]);
    }
}
