//! Windows Credential Manager (`CredWriteW` / `CredReadW` /
//! `CredDeleteW`), generic credentials.

use super::SecretStore;
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};

/// `ERROR_NOT_FOUND`: no such credential.
const NOT_FOUND: i32 = 1168;

/// The store.
#[derive(Debug, Default)]
pub struct Credentials;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

impl SecretStore for Credentials {
    #[allow(unsafe_code)]
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        let target = wide(name);
        let mut cred: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: `target` is zero-terminated and outlives the call;
        // `cred` receives a buffer freed below with CredFree.
        let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &raw mut cred) };
        if ok == 0 {
            let e = std::io::Error::last_os_error();
            return if e.raw_os_error() == Some(NOT_FOUND) {
                Ok(None)
            } else {
                Err(format!("Credential Manager: {e}"))
            };
        }
        // SAFETY: CredReadW succeeded, so `cred` points to a valid
        // CREDENTIALW whose blob holds `CredentialBlobSize` bytes; both
        // are read before the buffer is freed, exactly once.
        let value = unsafe {
            let c = &*cred;
            let bytes = if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
            };
            CredFree(cred.cast::<core::ffi::c_void>());
            bytes
        };
        String::from_utf8(value)
            .map(Some)
            .map_err(|_| "the stored key is not text".to_owned())
    }

    #[allow(unsafe_code)]
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let mut target = wide(name);
        let mut user = wide("OpenStation");
        let mut blob = value.as_bytes().to_vec();
        let cred = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: u32::try_from(blob.len()).map_err(|_| "the key is too long")?,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: user.as_mut_ptr(),
            ..CREDENTIALW::default()
        };
        // SAFETY: every pointer in `cred` points into a buffer above
        // that outlives the call; the API copies what it keeps.
        let ok = unsafe { CredWriteW(&raw const cred, 0) };
        if ok == 0 {
            return Err(format!(
                "Credential Manager: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(())
    }

    #[allow(unsafe_code)]
    fn delete(&self, name: &str) -> Result<(), String> {
        let target = wide(name);
        // SAFETY: `target` is zero-terminated and outlives the call.
        let ok = unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let e = std::io::Error::last_os_error();
            if e.raw_os_error() != Some(NOT_FOUND) {
                return Err(format!("Credential Manager: {e}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The real Credential Manager: writes, reads and deletes one test
    /// credential, then a 6 KB value in parts (more than the 2560 bytes one
    /// credential holds). Only when OPENSTATION_TEST_CREDENTIALS=1, so
    /// ordinary runs leave the user's store alone; CI sets it in a job of
    /// its own, which finds this test by its name.
    #[test]
    fn credential_manager_round_trip_when_asked() {
        use crate::oauth::store::{MOST_PARTS, delete_long, get_long, part_name, put_long};
        if std::env::var("OPENSTATION_TEST_CREDENTIALS").as_deref() != Ok("1") {
            return;
        }
        let s = Credentials;
        let name = format!("OpenStation/test/{}", std::process::id());
        s.set(&name, "secret-value").unwrap();
        assert_eq!(s.get(&name).unwrap().as_deref(), Some("secret-value"));
        s.delete(&name).unwrap();
        assert_eq!(s.get(&name).unwrap(), None);
        s.delete(&name).unwrap();
        // One credential refuses 6 KB; the parts take it.
        let long: String = (0..6 * 1024)
            .map(|i| char::from(b'a' + u8::try_from(i % 26).unwrap()))
            .collect();
        let single = s.set(&name, &long);
        s.delete(&name).unwrap();
        assert!(single.is_err(), "one credential took 6 KB");
        put_long(&s, &name, &long).unwrap();
        assert_eq!(get_long(&s, &name).unwrap(), Some(long));
        delete_long(&s, &name).unwrap();
        assert_eq!(get_long(&s, &name).unwrap(), None);
        for k in 1..MOST_PARTS {
            assert_eq!(s.get(&part_name(&name, k)).unwrap(), None, "part {k}");
        }
    }
}
