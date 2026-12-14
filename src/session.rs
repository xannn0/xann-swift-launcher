//! The saved Microsoft sign-in.
//!
//! Only the refresh token is stored. On Windows it is encrypted with DPAPI, so the
//! file can only be read back by the same Windows user. Other systems do not save it.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn path() -> PathBuf {
    crate::settings::data_dir().join("account.bin")
}

pub(crate) fn save(refresh_token: &str) -> Result<(), String> {
    save_to(&path(), refresh_token)
}

/// `None` when nothing is saved, or the file is damaged or belongs to another user.
pub(crate) fn load() -> Option<String> {
    load_from(&path())
}

/// Returns true when a saved sign-in exists, without decrypting it.
pub fn exists() -> bool {
    cfg!(windows) && path().is_file()
}

/// Deletes the saved sign-in. Succeeds when there is nothing to delete.
pub fn clear() -> Result<(), String> {
    match fs::remove_file(path()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(format!("Could not delete the saved sign-in: {}", e))
        }
        _ => Ok(()),
    }
}

fn save_to(path: &Path, token: &str) -> Result<(), String> {
    let failed = |e: io::Error| format!("Could not save your sign-in: {}", e);
    let data = dpapi::protect(token.as_bytes()).map_err(failed)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(failed)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, data).map_err(failed)?;
    fs::rename(&tmp, path).map_err(failed)
}

fn load_from(path: &Path) -> Option<String> {
    let data = dpapi::unprotect(&fs::read(path).ok()?).ok()?;
    String::from_utf8(data).ok().filter(|t| !t.is_empty())
}

#[cfg(windows)]
mod dpapi {
    use std::io;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    /// Copies a DPAPI output buffer and frees it.
    unsafe fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        data
    }

    pub fn protect(data: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(data);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
        // SAFETY: `input` outlives the call; `out` is only read after success.
        unsafe {
            if CryptProtectData(&input, null(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(take(out))
        }
    }

    pub fn unprotect(data: &[u8]) -> io::Result<Vec<u8>> {
        let input = blob(data);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
        // SAFETY: `input` outlives the call; `out` is only read after success.
        unsafe {
            if CryptUnprotectData(&input, null_mut(), null(), null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(take(out))
        }
    }
}

#[cfg(not(windows))]
mod dpapi {
    use std::io;

    fn unsupported() -> io::Error {
        io::Error::new(io::ErrorKind::Unsupported, "saving sign-ins is only supported on Windows")
    }

    pub fn protect(_: &[u8]) -> io::Result<Vec<u8>> {
        Err(unsupported())
    }

    pub fn unprotect(_: &[u8]) -> io::Result<Vec<u8>> {
        Err(unsupported())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn token_round_trips_and_is_not_stored_in_plain_text() {
        let dir = std::env::temp_dir().join(format!("swift-session-{}", std::process::id()));
        let file = dir.join("account.bin");
        let token = "M.C123_test-refresh-token";
        save_to(&file, token).unwrap();
        assert!(!fs::read(&file).unwrap().windows(token.len()).any(|w| w == token.as_bytes()));
        assert_eq!(load_from(&file).as_deref(), Some(token));
        // Replacing an existing file must work, because Microsoft rotates tokens.
        save_to(&file, "second").unwrap();
        assert_eq!(load_from(&file).as_deref(), Some("second"));
        fs::write(&file, b"damaged").unwrap();
        assert_eq!(load_from(&file), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
