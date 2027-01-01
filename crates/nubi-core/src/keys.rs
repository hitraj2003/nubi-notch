//! Secret files (the phone connection, sync), encrypted by Windows for this Windows user (DPAPI). Never in settings or logs.
use serde::{de::DeserializeOwned, Serialize};
use std::path::Path;
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB};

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
            return Err("Windows could not open the saved file".into());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_not_readable_on_disk_and_comes_back() {
        let dir = std::env::temp_dir().join(format!("nubi-keys-{}", std::process::id()));
        let key = "very-secret".to_string();
        save(&dir, "phone", &key).unwrap();
        let raw = std::fs::read(dir.join("phone.bin")).unwrap();
        assert!(!raw.windows(11).any(|part| part == b"very-secret"));
        assert!(load::<String>(&dir, "phone") == Some(key));
        remove(&dir, "phone").unwrap();
        remove(&dir, "phone").unwrap();
        assert!(load::<String>(&dir, "phone").is_none());
        let _ = std::fs::remove_dir_all(dir);
    }
}
