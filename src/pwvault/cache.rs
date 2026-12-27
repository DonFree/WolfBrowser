use super::{B64_STD, Engine, VaultCacheFile};
use crate::dpapi;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::Path;
use windows::core::w;

const READ_ERROR: &str = "保管庫を読み込めません。元のWindowsユーザーとファイルを確認してください";
const WRITE_ERROR: &str = "保管庫の保護・保存に失敗しました。元のファイルを保持しています";
const BUSY: &str = "保管庫に書き込めません。他のウィンドウを閉じて再試行してください";
const VERSION: u32 = 1;
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Protected {
    version: u32,
    dpapi: String,
}

struct Sensitive(Vec<u8>);

impl Drop for Sensitive {
    fn drop(&mut self) {
        dpapi::wipe(&mut self.0);
    }
}

fn unseal(data: &[u8]) -> Result<Sensitive> {
    let envelope: Protected = serde_json::from_slice(data).map_err(|_| READ_ERROR)?;
    if envelope.version != VERSION {
        return Err(READ_ERROR);
    }
    let bytes = B64_STD.decode(envelope.dpapi).map_err(|_| READ_ERROR)?;
    dpapi::unprotect(&bytes).map(Sensitive).ok_or(READ_ERROR)
}

fn parse(data: &[u8]) -> Result<VaultCacheFile> {
    let cache: VaultCacheFile = serde_json::from_slice(data).map_err(|_| READ_ERROR)?;
    if cache.cfg.api_url.is_empty() || cache.cfg.token.is_empty() || cache.cfg.secret_key.is_empty()
    {
        return Err(READ_ERROR);
    }
    Ok(cache)
}

// Serialize migrations with saves across windows. Windows releases the handle even on a crash.
fn writer(path: &Path) -> Result<File> {
    File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(path.with_extension("json.lock"))
        .map_err(|_| BUSY)
}

// Called with the writer handle held. Only the sealed envelope ever reaches the temporary file.
fn replace(path: &Path, original: &[u8]) -> Result<()> {
    let sealed = dpapi::protect(original, w!("WolfB vault")).ok_or(WRITE_ERROR)?;
    let envelope = Protected {
        version: VERSION,
        dpapi: B64_STD.encode(sealed),
    };
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut file = File::create_new(&tmp).map_err(|_| WRITE_ERROR)?;
    let commit = || -> Result<()> {
        let bytes = serde_json::to_vec(&envelope).map_err(|_| WRITE_ERROR)?;
        file.write_all(&bytes).map_err(|_| WRITE_ERROR)?;
        file.sync_all().map_err(|_| WRITE_ERROR)?;
        drop(file);
        let disk = fs::read(&tmp).map_err(|_| WRITE_ERROR)?;
        if unseal(&disk).map_err(|_| WRITE_ERROR)?.0 != original {
            return Err(WRITE_ERROR);
        }
        fs::rename(&tmp, path).map_err(|_| WRITE_ERROR)
    };
    let result = commit();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

// Keep startup cheap on subsequent launches. The prefix is only a fast path, never a trust check.
pub fn migrate_if_needed(path: &Path) -> Result<()> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(READ_ERROR),
    };
    const PREFIX: &[u8] = br#"{"version":"#;
    let mut prefix = [0; PREFIX.len()];
    if file.read_exact(&mut prefix).is_ok() && prefix == PREFIX {
        return Ok(());
    }
    drop(file);
    load_cache_file(path).map(drop)
}

pub(super) fn load_cache_file(path: &Path) -> Result<VaultCacheFile> {
    let raw = Sensitive(fs::read(path).map_err(|_| READ_ERROR)?);
    // The legacy schema rejects extra top-level fields, including mixed/new envelopes.
    if let Ok(cache) = parse(&raw.0) {
        let _guard = writer(path)?;
        let current = Sensitive(fs::read(path).map_err(|_| READ_ERROR)?);
        if current.0 != raw.0 {
            return Err(BUSY);
        }
        // Preserve the exact original, including extension fields and whitespace.
        replace(path, &raw.0)?;
        return Ok(cache);
    }
    parse(&unseal(&raw.0)?.0)
}

pub(super) fn save_cache_file(path: &Path, cache: &VaultCacheFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| WRITE_ERROR)?;
    }
    let _guard = writer(path)?;
    // Never overwrite an unreadable cache, even after explicit setup or a background sync.
    match fs::read(path) {
        Ok(data) => {
            parse(&unseal(&data)?.0)?;
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(_) => return Err(READ_ERROR),
    }
    let raw = Sensitive(serde_json::to_vec(cache).map_err(|_| WRITE_ERROR)?);
    parse(&raw.0)?;
    replace(path, &raw.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pwvault::{PwVaultOpResult, PwVaultState, unlock_vault_blocking};
    use std::path::PathBuf;

    const ORIGINAL: &[u8] = br#"{
        "cfg":{"apiUrl":"https://example.invalid/api","token":"test-only-token",
               "secretKey":"test-only-secret","extra":"preserve-me"},
        "rev":3,"blob":null
    }"#;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new(label: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("wolfb-cache-{}-{label}", std::process::id()));
            fs::create_dir(&dir).unwrap();
            Self(dir.join("pwvault.json"))
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    #[test]
    fn exact_migration_is_offline_and_idempotent() {
        let path = &Fixture::new("legacy").0;
        migrate_if_needed(path).unwrap();
        assert!(!path.exists());
        fs::write(path, ORIGINAL).unwrap();
        migrate_if_needed(path).unwrap();
        let sealed = fs::read(path).unwrap();
        assert!(!String::from_utf8_lossy(&sealed).contains("test-only"));
        assert_eq!(unseal(&sealed).unwrap().0, ORIGINAL);
        migrate_if_needed(path).unwrap();
        let mut cache = load_cache_file(path).unwrap();
        assert_eq!(fs::read(path).unwrap(), sealed);
        cache.rev += 1;
        save_cache_file(path, &cache).unwrap();
        assert_eq!(load_cache_file(path).unwrap().rev, 4);
        assert_eq!(
            unseal(&fs::read(path).unwrap()).unwrap().0,
            serde_json::to_vec(&cache).unwrap()
        );
    }

    #[test]
    fn unreadable_unknown_and_mixed_formats_are_never_replaced() {
        let path = &Fixture::new("corrupt").0;
        let cache = parse(ORIGINAL).unwrap();
        save_cache_file(path, &cache).unwrap();
        let mut envelope: Protected = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let mut damaged = B64_STD.decode(&envelope.dpapi).unwrap();
        damaged[0] ^= 1;
        envelope.dpapi = B64_STD.encode(damaged);
        let mut mixed: serde_json::Value = serde_json::from_slice(ORIGINAL).unwrap();
        mixed["dpapi"] = "invalid".into();
        for bytes in [
            serde_json::to_vec(&envelope).unwrap(),
            serde_json::to_vec(&mixed).unwrap(),
            br#"{"version":2,"dpapi":"AAAA"}"#.to_vec(),
            b"{".to_vec(),
        ] {
            fs::write(path, &bytes).unwrap();
            assert!(PwVaultState::new(path.clone()).has_config());
            assert!(matches!(
                unlock_vault_blocking("fixture", path),
                PwVaultOpResult::Error(_)
            ));
            assert!(save_cache_file(path, &cache).is_err());
            assert_eq!(fs::read(path).unwrap(), bytes);
        }
    }

    #[test]
    fn failed_replacement_and_concurrent_write_leave_original_intact() {
        let path = &Fixture::new("locked").0;
        fs::write(path, ORIGINAL).unwrap();
        let guard = writer(path).unwrap();
        assert_eq!(migrate_if_needed(path), Err(BUSY));
        drop(guard);
        // Allow reads but refuse Windows delete sharing to force the final rename to fail.
        let held = File::options().read(true).share_mode(1).open(path).unwrap();
        assert_eq!(migrate_if_needed(path), Err(WRITE_ERROR));
        assert_eq!(fs::read(path).unwrap(), ORIGINAL);
        assert!(
            !path
                .with_extension(format!("json.{}.tmp", std::process::id()))
                .exists()
        );
        drop(held);
        migrate_if_needed(path).unwrap();
        assert_eq!(load_cache_file(path).unwrap().rev, 3);
    }
}
