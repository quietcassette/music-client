//! Wires DB + secure cache + RustyPipe + services for one installation.

use crate::db::Db;
use crate::error::CoreResult;
use crate::client_policy::ClientPolicy;
use crate::clock::SystemClock;
use crate::remote::{build_client_with_botguard, RustyPipeRemote};
use crate::resolver::{Resolver, RustyPipePlayer};
use crate::secure::{AccountHint, BlobCipher, EncryptedFileStore, SecureCacheStorage};
use crate::service::{AuthManager, Core};
use std::path::Path;
use std::sync::Arc;

pub struct App {
    pub core: Core<RustyPipeRemote>,
    pub auth: AuthManager<RustyPipeRemote>,
    pub resolver: Arc<Resolver<RustyPipePlayer>>,
}

/// Files in `data_dir`: `app.db` (no secrets), `extraction_cache.json`
/// (no secrets), `credentials.bin` (cipher output only).
pub fn open_app(data_dir: &Path, cipher: Box<dyn BlobCipher>) -> CoreResult<App> {
    open_app_with(data_dir, cipher, None)
}

/// `botguard_bin`: optional user-installed `rustypipe-botguard` (enables the Desktop player client).
pub fn open_app_with(data_dir: &Path, cipher: Box<dyn BlobCipher>, botguard_bin: Option<&Path>) -> CoreResult<App> {
    let db = Arc::new(Db::open(&data_dir.join("app.db"))?);
    let hint: AccountHint = Arc::default();
    let creds = Arc::new(EncryptedFileStore::new(data_dir.join("credentials.bin"), cipher));
    let storage = SecureCacheStorage::new(data_dir.join("extraction_cache.json"), creds, hint.clone());
    let remote = RustyPipeRemote::new(build_client_with_botguard(storage, botguard_bin)?);
    let resolver = Arc::new(Resolver::new(
        RustyPipePlayer::new(remote.client()),
        ClientPolicy { botguard_available: botguard_bin.is_some() },
        Arc::new(SystemClock),
    ));
    let auth = AuthManager::new(remote.clone(), db.clone(), hint);
    Ok(App { core: Core::new(db, Arc::new(remote)), auth, resolver })
}
