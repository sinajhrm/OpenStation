//! Keys and tokens (ADR-013: the OS credential store).
//!
//! - Windows: Credential Manager, a generic credential per provider
//!   (`OpenStation/ai/<provider id>`), kept for this user on this computer.
//! - Elsewhere: no store yet ([UNVERIFIED] macOS Keychain / Secret Service
//!   come with their HTTPS transport); environment variables and token
//!   helper commands work everywhere.
//!
//! Secrets never go into settings, logs, chats or station files.

use crate::providers::{Auth, Provider};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Where keys are kept.
pub trait SecretStore: Send + Sync {
    /// The secret of this name, if one is kept.
    ///
    /// # Errors
    /// The store cannot be read.
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    /// Keep a secret.
    ///
    /// # Errors
    /// The store cannot be written.
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Forget a secret (none kept is fine).
    ///
    /// # Errors
    /// The store cannot be written.
    fn delete(&self, name: &str) -> Result<(), String>;
}

/// The name a provider's key is kept under.
#[must_use]
pub fn key_name(provider_id: &str) -> String {
    format!("OpenStation/ai/{provider_id}")
}

/// Secrets in memory (tests, verification runs).
#[derive(Debug, Default)]
pub struct MemoryStore(Mutex<HashMap<String, String>>);

impl SecretStore for MemoryStore {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.get(name).cloned())
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0
            .lock()
            .map_err(|e| e.to_string())?
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(name);
        Ok(())
    }
}

/// No store on this system.
#[derive(Debug, Default)]
pub struct NoStore;

impl SecretStore for NoStore {
    fn get(&self, _: &str) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn set(&self, _: &str, _: &str) -> Result<(), String> {
        Err("this system has no credential store in OpenStation yet: use an environment variable or a token command".to_owned())
    }

    fn delete(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// The credential store of this system.
#[must_use]
pub fn system() -> Box<dyn SecretStore> {
    #[cfg(windows)]
    {
        Box::new(windows::Credentials)
    }
    #[cfg(not(windows))]
    {
        Box::new(NoStore)
    }
}

#[cfg(windows)]
mod windows {
    //! Windows Credential Manager (`CredWriteW` / `CredReadW` /
    //! `CredDeleteW`), generic credentials.

    use super::SecretStore;
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree,
        CredReadW, CredWriteW,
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
                    std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                        .to_vec()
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
}

/// Tokens from helper commands, kept while fresh.
#[derive(Debug, Default)]
pub struct Helpers(Mutex<HashMap<String, (String, Instant)>>);

impl Helpers {
    /// The token a command prints (cached for `ttl`).
    ///
    /// # Errors
    /// The command cannot run, fails, or prints nothing.
    pub fn token(&self, command: &str, ttl: Duration) -> Result<String, String> {
        if let Ok(map) = self.0.lock()
            && let Some((t, at)) = map.get(command)
            && at.elapsed() < ttl
        {
            return Ok(t.clone());
        }
        let out = if cfg!(windows) {
            std::process::Command::new("cmd")
                .args(["/C", command])
                .output()
        } else {
            std::process::Command::new("sh")
                .args(["-c", command])
                .output()
        }
        .map_err(|e| format!("the token command could not start: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!(
                "the token command failed: {}",
                err.lines().next().unwrap_or("no message").trim()
            ));
        }
        let token = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if token.is_empty() {
            return Err("the token command printed nothing".to_owned());
        }
        if let Ok(mut map) = self.0.lock() {
            map.insert(command.to_owned(), (token.clone(), Instant::now()));
        }
        Ok(token)
    }

    /// Forget a command's token (after the provider refused it).
    pub fn forget(&self, command: &str) {
        if let Ok(mut map) = self.0.lock() {
            map.remove(command);
        }
    }
}

/// The sign-in headers of a provider.
///
/// # Errors
/// Why the key or token is not available.
pub fn headers(
    p: &Provider,
    store: &dyn SecretStore,
    helpers: &Helpers,
) -> Result<Vec<(String, String)>, String> {
    match &p.auth {
        Auth::None => Ok(Vec::new()),
        Auth::StoredKey(place) => {
            let key = store
                .get(&key_name(&p.id))?
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| format!("no key is kept for {} (Preferences, AI)", p.id))?;
            Ok(vec![place.header(key.trim())])
        }
        Auth::EnvKey(place, var) => {
            let key = std::env::var(var)
                .ok()
                .filter(|k| !k.trim().is_empty())
                .ok_or_else(|| format!("the environment variable {var} is not set"))?;
            Ok(vec![place.header(key.trim())])
        }
        Auth::Helper {
            command,
            place,
            ttl_s,
        } => {
            let t = helpers.token(command, Duration::from_secs(*ttl_s))?;
            Ok(vec![place.header(&t)])
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::providers::{KeyPlace, presets};

    #[test]
    fn keys_come_from_where_the_provider_says() {
        let store = MemoryStore::default();
        let helpers = Helpers::default();
        let mut p = presets().remove(0).provider;
        assert!(headers(&p, &store, &helpers).is_err(), "no key yet");
        store.set(&key_name(&p.id), "sk-test").unwrap();
        assert_eq!(
            headers(&p, &store, &helpers).unwrap(),
            vec![("x-api-key".to_owned(), "sk-test".to_owned())]
        );
        p.auth = Auth::Helper {
            command: "echo tok123".into(),
            place: KeyPlace::Bearer,
            ttl_s: 60,
        };
        assert_eq!(
            headers(&p, &store, &helpers).unwrap(),
            vec![("Authorization".to_owned(), "Bearer tok123".to_owned())]
        );
        p.auth = Auth::EnvKey(KeyPlace::Bearer, "OPENSTATION_TEST_SURELY_UNSET_VAR".into());
        assert!(
            headers(&p, &store, &helpers)
                .unwrap_err()
                .contains("not set")
        );
        p.auth = Auth::None;
        assert!(headers(&p, &store, &helpers).unwrap().is_empty());
        store.delete(&key_name("anthropic")).unwrap();
        assert!(store.get(&key_name("anthropic")).unwrap().is_none());
    }

    /// The real Credential Manager: writes, reads and deletes one test
    /// credential (only when OPENSTATION_TEST_CREDENTIALS=1, so ordinary
    /// runs leave the user's store alone).
    #[cfg(windows)]
    #[test]
    fn credential_manager_round_trip_when_asked() {
        if std::env::var("OPENSTATION_TEST_CREDENTIALS").as_deref() != Ok("1") {
            return;
        }
        let s = windows::Credentials;
        let name = format!("OpenStation/test/{}", std::process::id());
        s.set(&name, "secret-value").unwrap();
        assert_eq!(s.get(&name).unwrap().as_deref(), Some("secret-value"));
        s.delete(&name).unwrap();
        assert_eq!(s.get(&name).unwrap(), None);
        s.delete(&name).unwrap();
    }
}
