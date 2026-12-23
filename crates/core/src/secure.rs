//! Credential isolation (REQUIREMENTS.md sections 6.4-6.7).
//!
//! RustyPipe hands its whole cache JSON (client versions, deobfuscation code
//! AND the auth cookie / OAuth token) to a single `CacheStorage::write`.
//! [`SecureCacheStorage`] splits that JSON: credentials go to an encrypted
//! [`CredentialStore`], the rest to a plaintext file that never holds secrets.

use crate::error::{CoreError, CoreResult};
use rustypipe::cache::CacheStorage;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// JSON keys RustyPipe uses for credentials (verified in rustypipe 0.11.4
/// `client/mod.rs::CacheData`). Everything under these keys is secret.
const SECRET_KEYS: [&str; 2] = ["auth_cookie", "oauth_token"];

/// Encrypts/decrypts opaque blobs. Windows: DPAPI. Android: Keystore-held
/// AES-GCM key, implemented in Kotlin and bridged by UniFFI in Milestone 6.
pub trait BlobCipher: Send + Sync {
    fn encrypt(&self, plain: &[u8]) -> CoreResult<Vec<u8>>;
    /// Must return `CoreError::CredentialKeyInvalid` when the key is gone.
    fn decrypt(&self, sealed: &[u8]) -> CoreResult<Vec<u8>>;
}

/// Persistent holder of the (already secret) credential blob.
pub trait CredentialStore: Send + Sync {
    fn save(&self, secret: &[u8]) -> CoreResult<()>;
    fn load(&self) -> CoreResult<Option<Vec<u8>>>;
    fn clear(&self) -> CoreResult<()>;
}

/// Ciphertext in an app-private file, written atomically.
pub struct EncryptedFileStore {
    path: PathBuf,
    cipher: Box<dyn BlobCipher>,
}

impl EncryptedFileStore {
    pub fn new(path: impl Into<PathBuf>, cipher: Box<dyn BlobCipher>) -> Self {
        Self { path: path.into(), cipher }
    }
}

impl CredentialStore for EncryptedFileStore {
    fn save(&self, secret: &[u8]) -> CoreResult<()> {
        let sealed = self.cipher.encrypt(secret)?;
        write_atomic(&self.path, &sealed)
    }
    fn load(&self) -> CoreResult<Option<Vec<u8>>> {
        match std::fs::read(&self.path) {
            Ok(sealed) => Ok(Some(self.cipher.decrypt(&sealed)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(CoreError::SecureStorage("read credential file")),
        }
    }
    fn clear(&self) -> CoreResult<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(CoreError::SecureStorage("remove credential file")),
        }
    }
}

/// RAM-only store (tests, guest sessions).
#[derive(Default)]
pub struct MemoryCredentialStore(Mutex<Option<Vec<u8>>>);

impl CredentialStore for MemoryCredentialStore {
    fn save(&self, secret: &[u8]) -> CoreResult<()> {
        *self.0.lock().unwrap() = Some(secret.to_vec());
        Ok(())
    }
    fn load(&self) -> CoreResult<Option<Vec<u8>>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn clear(&self) -> CoreResult<()> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

pub(crate) fn write_atomic(path: &Path, data: &[u8]) -> CoreResult<()> {
    let err = |_| CoreError::SecureStorage("write file");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(err)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

/// Shared slot receiving the account key (derived from non-secret sync ids
/// inside the credential JSON) whenever credentials are read or written.
pub type AccountHint = Arc<Mutex<Option<String>>>;

/// RustyPipe `CacheStorage` that keeps secrets out of the plaintext cache.
pub struct SecureCacheStorage {
    plain_path: PathBuf,
    creds: Arc<dyn CredentialStore>,
    account: AccountHint,
}

impl SecureCacheStorage {
    /// `plain_path` must not be named `rustypipe_cache.json`; it holds only
    /// non-sensitive extraction data.
    pub fn new(plain_path: impl Into<PathBuf>, creds: Arc<dyn CredentialStore>, account: AccountHint) -> Self {
        Self { plain_path: plain_path.into(), creds, account }
    }

    /// Split a full cache JSON into (plaintext part, secret part).
    pub fn split(json: &str) -> Option<(String, Option<Vec<u8>>)> {
        let Value::Object(mut obj) = serde_json::from_str::<Value>(json).ok()? else { return None };
        let mut secret = Map::new();
        for k in SECRET_KEYS {
            if let Some(v) = obj.remove(k) {
                secret.insert(k.to_string(), v);
            }
        }
        let secret = if secret.is_empty() { None } else { Some(serde_json::to_vec(&Value::Object(secret)).ok()?) };
        Some((serde_json::to_string(&Value::Object(obj)).ok()?, secret))
    }

    fn account_key(secret: &[u8]) -> Option<String> {
        let v: Value = serde_json::from_slice(secret).ok()?;
        let c = v.get("auth_cookie")?;
        let user = c.get("user_syncid")?.as_str()?;
        let chan = c.get("channel_syncid").and_then(|v| v.as_str()).unwrap_or("");
        Some(format!("ytm:{user}:{chan}"))
    }
}

impl CacheStorage for SecureCacheStorage {
    fn write(&self, data: &str) {
        // Never log `data`: it contains the cookie.
        let Some((plain, secret)) = Self::split(data) else { return };
        let _ = write_atomic(&self.plain_path, plain.as_bytes());
        match secret {
            Some(s) => {
                *self.account.lock().unwrap() = Self::account_key(&s);
                let _ = self.creds.save(&s);
            }
            None => {
                *self.account.lock().unwrap() = None;
                let _ = self.creds.clear();
            }
        }
    }

    fn read(&self) -> Option<String> {
        let plain = std::fs::read_to_string(&self.plain_path).ok();
        // Drop any secret keys a legacy/hostile plaintext file might carry.
        let mut obj = match plain.and_then(|p| serde_json::from_str::<Value>(&p).ok()) {
            Some(Value::Object(mut o)) => {
                for k in SECRET_KEYS {
                    o.remove(k);
                }
                o
            }
            _ => Map::new(),
        };
        // Failure (e.g. invalidated key) means "no session": user re-imports.
        if let Ok(Some(secret)) = self.creds.load() {
            if let Ok(Value::Object(s)) = serde_json::from_slice::<Value>(&secret) {
                *self.account.lock().unwrap() = Self::account_key(&secret);
                obj.extend(s);
            }
        }
        if obj.is_empty() { None } else { serde_json::to_string(&Value::Object(obj)).ok() }
    }
}

#[cfg(windows)]
pub use dpapi::DpapiCipher;

#[cfg(windows)]
mod dpapi {
    use super::BlobCipher;
    use crate::error::{CoreError, CoreResult};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    /// Current-user DPAPI with fixed app entropy (section 6.4).
    pub struct DpapiCipher;

    const ENTROPY: &[u8] = b"music-app/credentials/v1";

    fn blob(d: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: d.len() as u32, pbData: d.as_ptr() as *mut u8 }
    }

    fn run(input: &[u8], protect: bool) -> CoreResult<Vec<u8>> {
        let inb = blob(input);
        let ent = blob(ENTROPY);
        let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
        // SAFETY: pointers reference live stack/slice data for the call; output
        // buffer is copied then freed with LocalFree as the API requires.
        let ok = unsafe {
            if protect {
                CryptProtectData(&inb, std::ptr::null(), &ent, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            } else {
                CryptUnprotectData(&inb, std::ptr::null_mut(), &ent, std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
            }
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(if protect {
                CoreError::SecureStorage("DPAPI protect failed")
            } else {
                CoreError::CredentialKeyInvalid
            });
        }
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
        unsafe { LocalFree(out.pbData as *mut core::ffi::c_void) };
        Ok(v)
    }

    impl BlobCipher for DpapiCipher {
        fn encrypt(&self, plain: &[u8]) -> CoreResult<Vec<u8>> {
            run(plain, true)
        }
        fn decrypt(&self, sealed: &[u8]) -> CoreResult<Vec<u8>> {
            run(sealed, false)
        }
    }
}
