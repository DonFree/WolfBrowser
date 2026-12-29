use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::Aes256Gcm;
use base64::engine::general_purpose::{STANDARD as B64_STD, URL_SAFE_NO_PAD as B64_URL};
use base64::Engine;
use hkdf::Hkdf;
use pbkdf2::pbkdf2_hmac;
use regex_lite::{Regex, RegexBuilder};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use unicode_normalization::UnicodeNormalization;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_OPTION_REDIRECT_POLICY,
    WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_FLAG_SECURE,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

mod cache;
mod sensitive;
pub(crate) use sensitive::Sensitive;
use sensitive::Wipe;
type VaultKey = Sensitive<Box<[u8; 32]>>;
use cache::{load_cache_file, save_cache_file};
pub use cache::migrate_if_needed;

pub const WM_APP_PWV_DONE: u32 = WM_APP + 2;
const DEFAULT_KDF_ITER: u32 = 650_000;

const SECOND_LEVEL: &[&str] = &[
    "co.jp", "ne.jp", "or.jp", "ac.jp", "go.jp", "ad.jp", "ed.jp", "gr.jp", "lg.jp", "co.uk",
    "org.uk", "ac.uk", "gov.uk", "com.au", "net.au", "org.au", "co.nz", "com.cn", "com.tw",
    "com.hk", "co.kr", "com.sg", "com.br", "com.in", "com.id", "com.my", "com.th",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KdfParams {
    pub alg: String,
    pub iter: u32,
    pub salt: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EncryptedBlob {
    pub v: u32,
    pub kdf: KdfParams,
    pub iv: String,
    pub ct: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultCfg {
    pub api_url: String,
    pub token: Sensitive<String>,
    pub secret_key: Sensitive<String>,
    #[serde(default)]
    pub kdf: Option<KdfParams>,
}

/// 内部形式。接続用の秘密を含むため、そのままディスクに書き込まない。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultCacheFile {
    pub cfg: VaultCfg,
    pub rev: i64,
    pub blob: Option<EncryptedBlob>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VaultUrl {
    pub url: String,
    #[serde(default, rename = "match")]
    pub match_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultItem {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub urls: Vec<VaultUrl>,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: Sensitive<String>,
    #[serde(default)]
    pub used_at: i64,
    #[serde(default)]
    pub deleted: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VaultData {
    #[serde(default)]
    pub items: HashMap<String, VaultItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct SetupPayload {
    u: String,
    t: Sensitive<String>,
    s: Sensitive<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct ApiGetResponse {
    #[serde(default)]
    rev: i64,
    #[serde(default)]
    blob: Option<EncryptedBlob>,
    #[serde(default)]
    error: Option<String>,
}

/// M4: 候補はインデックスのみ保持（検索打鍵ごとの平文PW含む VaultItem 丸ごとクローンをゼロ化）
#[derive(Debug, Clone, Copy)]
pub struct CandidateRow {
    pub idx: usize,
    pub is_matched: bool,
}

pub enum PwVaultOpResult {
    Unlocked {
        cfg: VaultCfg,
        rev: i64,
        raw_key: VaultKey,
        vault: VaultData,
        status_msg: String,
        needs_bg_sync: bool,
    },
    Synced {
        rev: i64,
        vault: Option<VaultData>,
        status_msg: String,
    },
    PasswordChanged { idx: usize, password: Sensitive<String>, rev: i64, cached: bool },
    Error(String),
}

pub enum PwVaultDone {
    Unlocked { msg: String, trigger_bg_sync: bool },
    Synced(String),
    PasswordChanged(String),
    Error(String),
}

pub struct PwVaultState {
    cache_path: PathBuf,
    /// 起動時はファイルI/Oゼロ。ポップアップ初回表示時に遅延判定する。
    cfg_checked: bool,
    has_cfg: bool,
    cfg: Option<VaultCfg>,
    rev: i64,
    raw_key: Option<VaultKey>,
    vault: Option<IndexedVault>,
    busy: bool,
    rx: Option<Receiver<PwVaultOpResult>>,
}

impl PwVaultState {
    /// 起動時ゼロI/Oコンストラクタ
    pub fn new(cache_path: PathBuf) -> Self {
        Self {
            cache_path,
            cfg_checked: false,
            has_cfg: false,
            cfg: None,
            rev: 0,
            raw_key: None,
            vault: None,
            busy: false,
            rx: None,
        }
    }

    pub fn is_unlocked(&self) -> bool {
        self.raw_key.is_some() && self.vault.is_some()
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    /// 遅延チェック: キャッシュファイルの存在有無だけ初回オープン時に確認
    pub fn has_config(&mut self) -> bool {
        if !self.cfg_checked {
            self.cfg_checked = true;
            self.has_cfg = self.cache_path.try_exists().unwrap_or(true);
        }
        self.has_cfg
    }

    pub fn item_count(&self) -> usize {
        self.vault.as_ref().map(|v| v.items.len()).unwrap_or(0)
    }

    pub fn lock(&mut self) {
        self.raw_key = None;
        self.vault = None;
        self.cfg = None;
        self.rx = None;
        self.busy = false;
    }

    /// セットアップコード + マスターPWで接続・初回同期・復号をバックグラウンド実行
    pub fn start_join(&mut self, hwnd: HWND, setup_code: Sensitive<String>, master: Sensitive<String>) {
        if self.busy {
            return;
        }
        let cache_path = self.cache_path.clone();
        let hwnd_raw = hwnd.0 as isize;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;

        std::thread::Builder::new()
            .name("wolfb-pwv-join".to_string())
            .spawn(move || {
                let res = join_vault_blocking(&setup_code, &master, &cache_path);
                let _ = tx.send(res);
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_APP_PWV_DONE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            })
            .ok();
    }

    /// ローカル暗号キャッシュ（無ければサーバー取得）でロック解除 + 最新同期をバックグラウンド実行
    pub fn start_unlock(&mut self, hwnd: HWND, master: Sensitive<String>) {
        if self.busy {
            return;
        }
        let cache_path = self.cache_path.clone();
        let hwnd_raw = hwnd.0 as isize;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;

        std::thread::Builder::new()
            .name("wolfb-pwv-unlock".to_string())
            .spawn(move || {
                let res = unlock_vault_blocking(&master, &cache_path);
                let _ = tx.send(res);
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(hwnd_raw as *mut _)),
                        WM_APP_PWV_DONE,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            })
            .ok();
    }

    /// アンロック済みの鍵でサーバーから最新を取得・復号（PBKDF2再計算なしで超高速）
    /// silent=true の場合、オフライン・キャプティブポータル時はエラーにせずローカル状態を維持
    pub fn start_sync(&mut self, hwnd: HWND, silent: bool) {
        if self.busy {
            return;
        }
        let (Some(cfg), Some(raw_key)) = (self.cfg.clone(), self.raw_key.clone()) else {
            return;
        };
        let cur_rev = self.rev;
        let cur_count = self.item_count();
        let cache_path = self.cache_path.clone();
        let _ = self.start_worker(hwnd, "wolfb-pwv-sync", move || {
            sync_pull_blocking(&cfg, &raw_key, cur_rev, cur_count, silent, &cache_path)
        });
    }

    pub fn start_password_change(
        &mut self, hwnd: HWND, idx: usize, password: Sensitive<String>,
    ) -> Result<(), &'static str> {
        if self.busy || password.is_empty() {
            return Err("新しいパスワードを入力してください");
        }
        let item = self.get_item(idx).ok_or(CONFLICT)?;
        if item.id.is_empty() {
            return Err("この項目には識別子がありません");
        }
        if item.password == password {
            return Err("現在と異なるパスワードを入力してください");
        }
        let id = item.id.clone();
        let cfg = self.cfg.clone().ok_or(CONFLICT)?;
        let key = self.raw_key.clone().ok_or(CONFLICT)?;
        let rev = self.rev;
        let path = self.cache_path.clone();
        self.start_worker(hwnd, "wolfb-pwv-save", move || {
            let result = save_password(&cfg, &key, rev, &id, &password, &path);
            match result {
                Ok((rev, cached)) => PwVaultOpResult::PasswordChanged { idx, password, rev, cached },
                Err(msg) => PwVaultOpResult::Error(msg.into()),
            }
        })
    }

    fn start_worker(
        &mut self, hwnd: HWND, name: &str,
        work: impl FnOnce() -> PwVaultOpResult + Send + 'static,
    ) -> Result<(), &'static str> {
        let hwnd_raw = hwnd.0 as isize;
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                if tx.send(work()).is_ok() {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(hwnd_raw as *mut _)), WM_APP_PWV_DONE, WPARAM(0), LPARAM(0),
                        );
                    }
                }
            })
            .map_err(|_| "処理を開始できませんでした")?;
        self.rx = Some(rx);
        self.busy = true;
        Ok(())
    }

    /// ワーカースレッド完了通知を取り込んで状態更新。
    pub fn poll_result(&mut self) -> Option<PwVaultDone> {
        let rx = self.rx.as_ref()?;
        let res = rx.try_recv().ok()?;
        self.rx = None;
        self.busy = false;
        match res {
            PwVaultOpResult::Unlocked {
                cfg,
                rev,
                raw_key,
                vault,
                status_msg,
                needs_bg_sync,
            } => {
                self.lock();
                self.cfg_checked = true;
                self.has_cfg = true;
                self.cfg = Some(cfg);
                self.rev = rev;
                self.raw_key = Some(raw_key);
                self.vault = Some(IndexedVault::from_vault(vault));
                Some(PwVaultDone::Unlocked {
                    msg: status_msg,
                    trigger_bg_sync: needs_bg_sync,
                })
            }
            PwVaultOpResult::Synced {
                rev,
                vault,
                status_msg,
            } => {
                if self.raw_key.is_some() {
                    self.rev = rev;
                    if let Some(v) = vault {
                        self.vault = Some(IndexedVault::from_vault(v));
                    }
                }
                Some(PwVaultDone::Synced(status_msg))
            }
            PwVaultOpResult::PasswordChanged { idx, password, rev, cached } => {
                // 保存中は同期を開始できない。検索・自動入力の索引はそのまま使える。
                let entry = self.vault.as_mut()?.items.get_mut(idx)?;
                entry.item.password = password;
                self.rev = rev;
                Some(PwVaultDone::PasswordChanged(if cached {
                    "保存しました".into()
                } else {
                    "サーバー保存済み・端末保存失敗。再同期してください".into()
                }))
            }
            PwVaultOpResult::Error(msg) => Some(PwVaultDone::Error(msg)),
        }
    }

    /// 現在ページに自動入力すべき最適1件を O(1) ベースドメイン索引で返す（ロック中・非該当時は ~50ns で None）
    pub fn pick_autofill_for_url(&self, page_url: &str) -> Option<&VaultItem> {
        self.vault.as_ref()?.pick_autofill_for_url(page_url)
    }

    /// ポップアップ一覧表示用の候補インデックスリスト（平文パスワード複製ゼロ）
    pub fn list_for_popup(&self, page_url: &str, query: &str) -> Vec<CandidateRow> {
        let Some(vault) = self.vault.as_ref() else {
            return Vec::new();
        };
        vault.list_for_popup(page_url, query)
    }

    pub fn get_item(&self, idx: usize) -> Option<&VaultItem> {
        self.vault.as_ref()?.items.get(idx).map(|it| &it.item)
    }
}

impl Drop for PwVaultState {
    fn drop(&mut self) {
        self.lock();
    }
}

// === セットアップコード・暗号化・復号 ===

pub fn parse_setup_code(code: &str) -> Result<VaultCfg, String> {
    let trimmed = code.trim();
    if !trimmed.starts_with("PWV1.") {
        return Err("セットアップコードは PWV1. で始まる必要があります".to_string());
    }
    let body = &trimmed[5..];
    let raw = B64_URL
        .decode(body).map(Sensitive)
        .map_err(|_| "セットアップコードの形式が不正です".to_string())?;
    let payload: SetupPayload = serde_json::from_slice(&raw)
        .map_err(|_| "セットアップコードのJSON解析に失敗しました".to_string())?;
    if payload.u.is_empty() || payload.t.is_empty() || payload.s.is_empty() {
        return Err("セットアップコードに必要な情報が不足しています".to_string());
    }
    vault_endpoint(&payload.u)?;
    Ok(VaultCfg {
        api_url: payload.u,
        token: payload.t,
        secret_key: payload.s,
        kdf: None,
    })
}

/// Chrome拡張 `lib/crypto.js` と完全互換の鍵導出:
/// PBKDF2-HMAC-SHA256(NFKC(master), salt, iter) XOR HKDF-SHA256(ikm=secretKey, salt=salt, info="pwv-secret-key")
pub fn derive_raw_key(
    master_password: &str,
    secret_key_b64: &str,
    salt_b64: &str,
    iter: u32,
) -> Result<VaultKey, String> {
    let norm_pw = Sensitive(master_password.nfkc().collect::<String>());
    let salt = B64_STD
        .decode(salt_b64.trim())
        .map_err(|_| "KDF salt のデコードに失敗しました".to_string())?;
    let secret_key = B64_STD
        .decode(secret_key_b64.trim()).map(Sensitive)
        .map_err(|_| "Secret Key のデコードに失敗しました".to_string())?;

    let iterations = if iter == 0 { DEFAULT_KDF_ITER } else { iter };
    let mut k1 = Sensitive(Box::new([0u8; 32]));
    pbkdf2_hmac::<Sha256>(norm_pw.as_bytes(), &salt, iterations, k1.0.as_mut());

    let hk = Hkdf::<Sha256>::new(Some(&salt), &secret_key);
    let mut k2 = Sensitive(Box::new([0u8; 32]));
    hk.expand(b"pwv-secret-key", k2.0.as_mut())
        .map_err(|_| "HKDF 展開に失敗しました".to_string())?;

    let mut out = Sensitive(Box::new([0u8; 32]));
    for i in 0..32 {
        out.0[i] = k1[i] ^ k2[i];
    }
    Ok(out)
}

pub fn decrypt_vault(raw_key: &[u8; 32], blob: &EncryptedBlob) -> Result<VaultData, String> {
    decrypt_payload(raw_key, blob)
}

fn decrypt_payload<T: serde::de::DeserializeOwned>(
    raw_key: &[u8; 32], blob: &EncryptedBlob,
) -> Result<T, String> {
    let iv_bytes = B64_STD
        .decode(blob.iv.trim())
        .map_err(|_| "IV のデコードに失敗しました".to_string())?;
    if iv_bytes.len() != 12 {
        return Err("IV長が不正です".to_string());
    }
    let ct_bytes = B64_STD
        .decode(blob.ct.trim())
        .map_err(|_| "暗号文のデコードに失敗しました".to_string())?;

    let cipher = Aes256Gcm::new(raw_key.into());
    let nonce_arr: [u8; 12] = iv_bytes
        .try_into()
        .map_err(|_| "IV変換に失敗しました".to_string())?;
    let plain = cipher
        .decrypt((&nonce_arr).into(), ct_bytes.as_ref()).map(Sensitive)
        .map_err(|_| "マスターパスワードが違うか、データが破損しています".to_string())?;

    serde_json::from_slice(&plain)
        .map_err(|_| "復号後のVault JSON解析に失敗しました".to_string())
}

// === ローカルキャッシュ I/O & ブロッキング同期 ===

const CONFLICT: &str = "他の更新があります。同期して再度変更してください";
const UNCONFIRMED: &str = "保存結果が不明です。同期して確認してください";
const INVALID: &str = "保存データが不正です。同期してください";

// VaultData は閲覧用の抜粋。書き戻し時は拡張の履歴や未使用の項目も保持する。
fn update_password(
    data: &mut serde_json::Value, id: &str, password: &str, now: i64,
) -> Result<(), &'static str> {
    use serde_json::{Value, json};
    let item = data.get_mut("items").and_then(|v| v.get_mut(id))
        .and_then(Value::as_object_mut).ok_or(CONFLICT)?;
    if item.get("id").and_then(Value::as_str) != Some(id)
        || item.get("deleted").is_some_and(|v| v != false) {
        return Err(CONFLICT);
    }
    if password.is_empty() || item.get("password").is_some_and(|v| v == password) {
        return Err("現在と異なるパスワードを入力してください");
    }
    let updated = item.get("updatedAt").and_then(Value::as_i64).unwrap_or(0);
    let now = now.max(updated.checked_add(1).ok_or(INVALID)?);
    if let Some(previous) = item.get("password") {
        if !previous.as_str().ok_or(INVALID)?.is_empty() {
            let history = item.entry("history").or_insert_with(|| json!([]))
                .as_array_mut().ok_or(INVALID)?;
            history.iter_mut().skip(9).for_each(Wipe::wipe);
            history.truncate(9);
            let mut record = json!({"at": now});
            record["password"] = item.remove("password").ok_or(INVALID)?;
            item["history"].as_array_mut().ok_or(INVALID)?.insert(0, record);
        }
    }
    item.insert("password".into(), password.into());
    item.insert("updatedAt".into(), now.into());
    Ok(())
}

fn encrypt_payload(
    key: &[u8; 32], kdf: KdfParams, data: &serde_json::Value,
) -> Result<EncryptedBlob, &'static str> {
    let mut iv = [0u8; 12];
    unsafe { BCryptGenRandom(None, &mut iv, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }
        .ok().map_err(|_| "乱数を生成できませんでした")?;
    let plain = serde_json::to_vec(data).map(Sensitive).map_err(|_| INVALID)?;
    let ct = Aes256Gcm::new(key.into()).encrypt((&iv).into(), plain.as_slice())
        .map_err(|_| "暗号化に失敗しました")?;
    Ok(EncryptedBlob { v: 1, kdf, iv: B64_STD.encode(iv), ct: B64_STD.encode(ct) })
}

fn save_password(
    cfg: &VaultCfg, key: &[u8; 32], rev: i64, id: &str, password: &str, path: &Path,
) -> Result<(i64, bool), &'static str> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let url = &cfg.api_url;
    vault_endpoint(url)?;
    let remote = fetch_remote_vault(url, &cfg.token)
        .map_err(|_| "サーバーに接続できません。未保存です")?;
    if remote.rev != rev || rev < 1 || remote.error.is_some() {
        return Err(CONFLICT);
    }
    let old = remote.blob.filter(|b| b.v == 1).ok_or(INVALID)?;
    let mut data: Sensitive<serde_json::Value> = decrypt_payload(key, &old).map(Sensitive).map_err(|_| INVALID)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| INVALID)?;
    update_password(&mut data.0, id, password, now.as_millis() as i64)?;
    let blob = encrypt_payload(key, old.kdf, &data)?;
    drop(data);
    let next = rev.checked_add(1).ok_or(INVALID)?;
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Put<'a> { token: &'a str, base_rev: i64, blob: &'a EncryptedBlob }
    let body = serde_json::to_vec(&Put { token: &cfg.token, base_rev: rev, blob: &blob })
        .map(Sensitive).map_err(|_| INVALID)?;
    if body.len() > 8 * 1024 * 1024 {
        return Err("Vaultが容量上限を超えています");
    }
    let ack = request_vault(url, "put", &body)
        .map_err(|err| if err == CONFLICT { CONFLICT } else { UNCONFIRMED })?;
    if ack.rev != next || ack.error.is_some() {
        return Err(UNCONFIRMED);
    }
    // 送信後も保存先の版と暗号文が一致した場合のみ、キャッシュを切り替える。
    let check = fetch_remote_vault(url, &cfg.token).map_err(|_| UNCONFIRMED)?;
    if check.rev != next || check.blob.as_ref() != Some(&blob) || check.error.is_some() {
        return Err(UNCONFIRMED);
    }
    let mut cfg = cfg.clone();
    cfg.kdf = Some(blob.kdf.clone());
    let cache = VaultCacheFile { cfg, rev: next, blob: Some(blob) };
    Ok((next, save_cache_file(path, &cache).is_ok()))
}

fn join_vault_blocking(setup_code: &str, master: &str, cache_path: &Path) -> PwVaultOpResult {
    if master.is_empty() {
        return PwVaultOpResult::Error("マスターパスワードを入力してください".to_string());
    }
    if cache_path.try_exists().unwrap_or(true) {
        if let Err(message) = load_cache_file(cache_path) {
            return PwVaultOpResult::Error(message.into());
        }
    }
    let mut cfg = match parse_setup_code(setup_code) {
        Ok(c) => c,
        Err(e) => return PwVaultOpResult::Error(e),
    };
    let remote = match fetch_remote_vault(&cfg.api_url, &cfg.token) {
        Ok(r) => r,
        Err(e) => return PwVaultOpResult::Error(e),
    };
    let Some(blob) = remote.blob else {
        return PwVaultOpResult::Error("サーバーにVaultデータがありません".to_string());
    };
    let raw_key = match derive_raw_key(master, &cfg.secret_key, &blob.kdf.salt, blob.kdf.iter) {
        Ok(k) => k,
        Err(e) => return PwVaultOpResult::Error(e),
    };
    let vault = match decrypt_vault(&raw_key, &blob) {
        Ok(v) => v,
        Err(e) => {
            return PwVaultOpResult::Error(e);
        }
    };
    cfg.kdf = Some(blob.kdf.clone());
    let cache = VaultCacheFile {
        cfg: cfg.clone(),
        rev: remote.rev,
        blob: Some(blob),
    };
    if let Err(message) = save_cache_file(cache_path, &cache) {
        return PwVaultOpResult::Error(message.into());
    }
    let count = vault.items.values().filter(|it| !it.deleted).count();
    PwVaultOpResult::Unlocked {
        cfg,
        rev: remote.rev,
        raw_key,
        vault,
        status_msg: format!("同期完了 ({count}件 / rev.{})", remote.rev),
        needs_bg_sync: false,
    }
}

fn unlock_vault_blocking(master: &str, cache_path: &Path) -> PwVaultOpResult {
    if master.is_empty() {
        return PwVaultOpResult::Error("マスターパスワードを入力してください".to_string());
    }
    let mut cache = match load_cache_file(cache_path) {
        Ok(c) => c,
        Err(message) => return PwVaultOpResult::Error(message.into()),
    };

    // ローカル優先（オフライン／公衆Wi-Fiログイン前でも即座に復号して使える）
    // ローカルキャッシュが無い場合だけ初回ネットワーク取得を試みる
    let blocked = vault_endpoint(&cache.cfg.api_url).err();
    let fetch = cache.blob.is_none();
    if fetch {
        if let Some(reason) = blocked {
            return PwVaultOpResult::Error(reason.into());
        }
        match fetch_remote_vault(&cache.cfg.api_url, &cache.cfg.token) {
            Ok(remote) => {
                if let Some(blob) = remote.blob {
                    cache.rev = remote.rev;
                    cache.cfg.kdf = Some(blob.kdf.clone());
                    cache.blob = Some(blob);
                }
            }
            Err(_) => {
                return PwVaultOpResult::Error(
                    "サーバーに接続できず、ローカルキャッシュもありません".to_string(),
                );
            }
        }
    }

    let Some(blob) = cache.blob.as_ref() else {
        return PwVaultOpResult::Error("Vaultデータが空です".to_string());
    };
    let raw_key = match derive_raw_key(master, &cache.cfg.secret_key, &blob.kdf.salt, blob.kdf.iter)
    {
        Ok(k) => k,
        Err(e) => return PwVaultOpResult::Error(e),
    };
    let vault = match decrypt_vault(&raw_key, blob) {
        Ok(v) => v,
        Err(e) => {
            return PwVaultOpResult::Error(e);
        }
    };
    if fetch {
        if let Err(message) = save_cache_file(cache_path, &cache) {
            return PwVaultOpResult::Error(message.into());
        }
    }
    let count = vault.items.values().filter(|it| !it.deleted).count();
    PwVaultOpResult::Unlocked {
        cfg: cache.cfg,
        rev: cache.rev,
        raw_key,
        vault,
        status_msg: if let Some(reason) = blocked {
            format!("ローカル解除済み・{reason}")
        } else {
            let note = if fetch { "同期済み" } else { "解除完了" };
            format!("{note} ({count}件 / rev.{})", cache.rev)
        },
        needs_bg_sync: !fetch && blocked.is_none(),
    }
}

fn sync_pull_blocking(
    cfg: &VaultCfg,
    raw_key: &[u8; 32],
    cur_rev: i64,
    cur_count: usize,
    silent: bool,
    cache_path: &Path,
) -> PwVaultOpResult {
    let remote = match fetch_remote_vault(&cfg.api_url, &cfg.token) {
        Ok(r) => r,
        Err(e) => {
            if silent {
                return PwVaultOpResult::Synced {
                    rev: cur_rev,
                    vault: None,
                    status_msg: format!("オフライン ({cur_count}件 / rev.{cur_rev})"),
                };
            }
            return PwVaultOpResult::Error(e);
        }
    };
    let Some(blob) = remote.blob else {
        if silent {
            return PwVaultOpResult::Synced {
                rev: cur_rev,
                vault: None,
                status_msg: format!("オフライン ({cur_count}件 / rev.{cur_rev})"),
            };
        }
        return PwVaultOpResult::Error("サーバーにVaultデータがありません".to_string());
    };
    let vault = match decrypt_vault(raw_key, &blob) {
        Ok(v) => v,
        Err(e) => {
            if silent {
                return PwVaultOpResult::Synced {
                    rev: cur_rev,
                    vault: None,
                    status_msg: format!("ローカル使用中 ({cur_count}件 / rev.{cur_rev})"),
                };
            }
            return PwVaultOpResult::Error(e);
        }
    };
    let mut cfg_updated = cfg.clone();
    cfg_updated.kdf = Some(blob.kdf.clone());
    let cache = VaultCacheFile {
        cfg: cfg_updated,
        rev: remote.rev,
        blob: Some(blob),
    };
    if let Err(message) = save_cache_file(cache_path, &cache) {
        return PwVaultOpResult::Error(message.into());
    }
    let count = vault.items.values().filter(|it| !it.deleted).count();
    let label = if remote.rev == cur_rev {
        "同期済み"
    } else {
        "更新完了"
    };
    PwVaultOpResult::Synced {
        rev: remote.rev,
        vault: Some(vault),
        status_msg: format!("{label} ({count}件 / rev.{})", remote.rev),
    }
}

// === WinHTTP POST クライアント（追加クレートゼロ） ===

fn fetch_remote_vault(api_url: &str, token: &str) -> Result<ApiGetResponse, String> {
    #[derive(Serialize)]
    struct Get<'a> { token: &'a str }
    let body = serde_json::to_vec(&Get { token }).map(Sensitive).map_err(|_| INVALID)?;
    request_vault(api_url, "get", &body)
}

const HTTPS_REQUIRED: &str = "保管庫の通信にはHTTPSが必要です";

fn vault_endpoint(url: &str) -> Result<ParsedUrl, &'static str> {
    let parsed = ParsedUrl::parse(url).ok_or("API URL が不正です")?;
    if parsed.scheme != "https" {
        return Err(HTTPS_REQUIRED);
    }
    Ok(parsed)
}

fn request_vault(api_url: &str, action: &str, body_bytes: &[u8]) -> Result<ApiGetResponse, String> {
    let parsed = vault_endpoint(api_url)?;
    let port = parsed.port.unwrap_or(443);
    let mut path_and_query = parsed.pathname.clone();
    if path_and_query.is_empty() {
        path_and_query.push('/');
    }
    if let Some(q) = &parsed.query {
        path_and_query.push('?');
        path_and_query.push_str(q);
        path_and_query.push_str("&a=");
    } else {
        path_and_query.push_str("?a=");
    }
    path_and_query.push_str(action);

    unsafe {
        let session = WinHttpOpen(
            w!("WolfB/0.1"),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            None,
            None,
            0,
        );
        if session.is_null() {
            return Err("WinHttpOpen に失敗しました".to_string());
        }
        // オフライン／キャプティブポータル環境で数十秒固まらないよう短いタイムアウトを設定
        let _ = WinHttpSetTimeouts(session, 2500, 3000, 5000, 6000);

        let host_w = HSTRING::from(parsed.hostname.as_str());
        let connect = WinHttpConnect(session, &host_w, port, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return Err("サーバーへの接続に失敗しました".to_string());
        }

        let path_w = HSTRING::from(path_and_query.as_str());
        let request = WinHttpOpenRequest(
            connect,
            w!("POST"),
            &path_w,
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("リクエスト初期化に失敗しました".to_string());
        }

        let headers: Vec<u16> = "Content-Type: application/json\r\n"
            .encode_utf16()
            .collect();
        let send_ok = WinHttpSetOption(
            Some(request), WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()),
        ).is_ok() && WinHttpSendRequest(
            request,
            Some(&headers),
            Some(body_bytes.as_ptr() as *const std::ffi::c_void),
            body_bytes.len() as u32,
            body_bytes.len() as u32,
            0,
        )
        .is_ok()
            && WinHttpReceiveResponse(request, std::ptr::null_mut()).is_ok();

        if !send_ok {
            let _ = WinHttpCloseHandle(request);
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return Err("サーバー通信に失敗しました".to_string());
        }

        let mut status_code: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        let _ = WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some(&mut status_code as *mut u32 as *mut std::ffi::c_void),
            &mut status_len,
            std::ptr::null_mut(),
        );

        let mut data = Vec::with_capacity(64 * 1024);
        let mut buf = [0u8; 16384];
        loop {
            let mut avail = 0u32;
            if WinHttpQueryDataAvailable(request, &mut avail).is_err() || avail == 0 {
                break;
            }
            let to_read = (avail as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            if WinHttpReadData(
                request,
                buf.as_mut_ptr() as *mut std::ffi::c_void,
                to_read,
                &mut read,
            )
            .is_err()
                || read == 0
            {
                break;
            }
            data.extend_from_slice(&buf[..read as usize]);
            if data.len() > 16 * 1024 * 1024 {
                break;
            }
        }

        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);

        if status_code == 409 {
            return Err(CONFLICT.into());
        }
        if status_code < 200 || status_code >= 300 {
            if let Ok(err_json) = serde_json::from_slice::<ApiGetResponse>(&data) {
                if let Some(msg) = err_json.error {
                    return Err(format!("サーバーエラー ({status_code}): {msg}"));
                }
            }
            return Err(format!("サーバーエラー (HTTP {status_code})"));
        }

        serde_json::from_slice::<ApiGetResponse>(&data)
            .map_err(|_| "サーバー応答のJSON解析に失敗しました".to_string())
    }
}

// === URLパーサ & マッチング（lib/match.js 完全互換） ===

#[derive(Debug, Clone)]
struct ParsedUrl {
    href: String,
    scheme: String,   // "http" or "https"
    hostname: String, // lowercase host without port
    host: String,     // lowercase host with non-default port
    port: Option<u16>,
    origin: String,   // "https://example.com" or "https://example.com:8443"
    pathname: String, // starts with '/'
    query: Option<String>,
}

impl ParsedUrl {
    fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let (scheme, rest) = if let Some(r) = s.strip_prefix("https://") {
            ("https", r)
        } else if let Some(r) = s.strip_prefix("http://") {
            ("http", r)
        } else if s.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://")) {
            ("https", &s[8..])
        } else if s.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://")) {
            ("http", &s[7..])
        } else {
            return None;
        };

        // authority ends at '/', '?', or '#'
        let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..auth_end];
        if authority.is_empty() {
            return None;
        }
        // strip userinfo if present
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let (hostname_raw, port_opt) = if host_port.starts_with('[') {
            if let Some(close) = host_port.find(']') {
                let h = &host_port[..=close];
                let p = host_port[close + 1..]
                    .strip_prefix(':')
                    .and_then(|ps| ps.parse::<u16>().ok());
                (h, p)
            } else {
                return None;
            }
        } else if let Some(colon) = host_port.rfind(':') {
            let h = &host_port[..colon];
            let p = host_port[colon + 1..].parse::<u16>().ok();
            (h, p)
        } else {
            (host_port, None)
        };

        if hostname_raw.is_empty() {
            return None;
        }
        let hostname = hostname_raw.to_ascii_lowercase();
        let default_port = if scheme == "https" { 443 } else { 80 };
        let non_default_port = port_opt.filter(|&p| p != default_port);
        let host = match non_default_port {
            Some(p) => format!("{hostname}:{p}"),
            None => hostname.clone(),
        };
        let origin = format!("{scheme}://{host}");

        let tail = &rest[auth_end..];
        let without_hash = tail.split('#').next().unwrap_or(tail);
        let (path_raw, query) = match without_hash.find('?') {
            Some(qpos) => (
                &without_hash[..qpos],
                Some(without_hash[qpos + 1..].to_string()),
            ),
            None => (without_hash, None),
        };
        let pathname = if path_raw.is_empty() {
            "/".to_string()
        } else if path_raw.starts_with('/') {
            path_raw.to_string()
        } else {
            format!("/{path_raw}")
        };

        Some(Self {
            href: s.to_string(),
            scheme: scheme.to_string(),
            hostname,
            host,
            port: port_opt,
            origin,
            pathname,
            query,
        })
    }
}

/// ゼロアロケーションでベースドメインを切り出す（入力は小文字ホスト名）
pub fn base_domain_slice(h: &str) -> &str {
    if h == "localhost"
        || h.bytes().all(|b| b.is_ascii_digit() || b == b'.')
        || h.contains(':')
    {
        return h;
    }
    let Some(dot1) = h.rfind('.') else {
        return h;
    };
    let Some(dot2) = h[..dot1].rfind('.') else {
        return h;
    };
    let last2 = &h[dot2 + 1..];
    if SECOND_LEVEL.contains(&last2) {
        if let Some(dot3) = h[..dot2].rfind('.') {
            return &h[dot3 + 1..];
        }
        return h;
    }
    last2
}

#[cfg(test)]
pub fn base_domain(host: &str) -> String {
    let lower = host.to_ascii_lowercase();
    base_domain_slice(&lower).to_string()
}

pub(crate) fn host_of(raw: &str) -> String {
    if let Some(p) = ParsedUrl::parse(raw) {
        return p.host;
    }
    if let Some(p) = ParsedUrl::parse(&format!("https://{raw}")) {
        return p.host;
    }
    raw.trim().to_ascii_lowercase()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchMode {
    Exact,
    Prefix,
    Regex,
    Host,
    Domain,
}

struct PreParsedUrl {
    mode: MatchMode,
    scheme_https: bool,
    origin_path: Box<str>,
    host_lower: Box<str>,
    base_domain: Box<str>,
    path_segs: Box<[Box<str>]>,
    regex: Option<Regex>,
    raw_lower: Box<str>,
}

struct IndexedItem {
    item: VaultItem,
    urls: Vec<PreParsedUrl>,
    name_lower: Box<str>,
    user_lower: Box<str>,
}

/// 復号時に1回だけ構築する事前解析済みインデックス（ナビ完了時の O(1) 判定＆正規表現再コンパイルゼロ）
struct IndexedVault {
    items: Vec<IndexedItem>,
    by_base_domain: FxHashMap<Box<str>, Vec<usize>>,
    regex_items: Vec<usize>,
}

impl IndexedVault {
    fn from_vault(vault: VaultData) -> Self {
        let mut items = Vec::with_capacity(vault.items.len());
        let mut by_base_domain: FxHashMap<Box<str>, Vec<usize>> = FxHashMap::default();
        let mut regex_items = Vec::new();

        for it in vault.items.into_values() {
            if it.deleted {
                continue;
            }
            let idx = items.len();
            let mut pre_urls = Vec::with_capacity(it.urls.len());
            let mut has_regex = false;

            for u in &it.urls {
                if u.url.is_empty() {
                    continue;
                }
                let mode = match u.match_mode.as_deref().unwrap_or("domain") {
                    "exact" => MatchMode::Exact,
                    "prefix" => MatchMode::Prefix,
                    "regex" => MatchMode::Regex,
                    "host" => MatchMode::Host,
                    _ => MatchMode::Domain,
                };
                let parsed = ParsedUrl::parse(&u.url);
                let scheme_https = parsed.as_ref().is_some_and(|p| p.scheme == "https");
                let origin_path: Box<str> = match &parsed {
                    Some(p) => format!("{}{}", p.origin, p.pathname).into_boxed_str(),
                    None => Box::from(""),
                };
                let host_lower_str = match &parsed {
                    Some(p) => p.host.clone(),
                    None if mode != MatchMode::Regex => host_of(&u.url),
                    None => String::new(),
                };
                let host_no_port = host_lower_str
                    .split(':')
                    .next()
                    .unwrap_or(&host_lower_str);
                let bd: Box<str> = if mode != MatchMode::Regex && !host_no_port.is_empty() {
                    Box::from(base_domain_slice(host_no_port))
                } else {
                    Box::from("")
                };
                let path_segs: Box<[Box<str>]> = match &parsed {
                    Some(p) if mode != MatchMode::Regex => p
                        .pathname
                        .split('/')
                        .filter(|s| !s.is_empty())
                        .map(Box::from)
                        .collect(),
                    _ => Box::new([]),
                };
                let regex = if mode == MatchMode::Regex {
                    has_regex = true;
                    RegexBuilder::new(&u.url).case_insensitive(true).build().ok()
                } else {
                    None
                };

                if !bd.is_empty() {
                    let entry = by_base_domain.entry(bd.clone()).or_default();
                    if entry.last().copied() != Some(idx) && !entry.contains(&idx) {
                        entry.push(idx);
                    }
                }
                pre_urls.push(PreParsedUrl {
                    mode,
                    scheme_https,
                    origin_path,
                    host_lower: host_lower_str.into_boxed_str(),
                    base_domain: bd,
                    path_segs,
                    regex,
                    raw_lower: u.url.to_ascii_lowercase().into_boxed_str(),
                });
            }

            if has_regex {
                regex_items.push(idx);
            }
            let name_lower = it.name.to_ascii_lowercase().into_boxed_str();
            let user_lower = it.username.to_ascii_lowercase().into_boxed_str();
            items.push(IndexedItem {
                item: it,
                urls: pre_urls,
                name_lower,
                user_lower,
            });
        }

        Self {
            items,
            by_base_domain,
            regex_items,
        }
    }

    fn score_item(it: &IndexedItem, page: &ParsedUrl, page_op: &str, page_bd: &str) -> i32 {
        let page_https = page.scheme == "https";
        let mut best = -1;
        for u in &it.urls {
            if u.scheme_https && !page_https {
                continue;
            }
            let sc = match u.mode {
                MatchMode::Exact => {
                    if !u.origin_path.is_empty() && u.origin_path.as_ref() == page_op {
                        5000
                    } else {
                        -1
                    }
                }
                MatchMode::Prefix => {
                    let s = u.origin_path.as_ref();
                    if !s.is_empty()
                        && (page_op.starts_with(s)
                            || (s.ends_with('/') && page_op == &s[..s.len() - 1]))
                    {
                        4000 + s.len() as i32
                    } else {
                        -1
                    }
                }
                MatchMode::Regex => {
                    if u.regex.as_ref().is_some_and(|re| re.is_match(&page.href)) {
                        3000
                    } else {
                        -1
                    }
                }
                MatchMode::Host => {
                    if !u.host_lower.is_empty() && u.host_lower.as_ref() == page.host.as_str() {
                        2000
                    } else {
                        -1
                    }
                }
                MatchMode::Domain => {
                    if !u.base_domain.is_empty() && u.base_domain.as_ref() == page_bd {
                        1000
                    } else {
                        -1
                    }
                }
            };
            if sc > best {
                best = sc;
            }
        }
        best
    }

    fn same_site(it: &IndexedItem, page: &ParsedUrl, page_bd: &str) -> bool {
        let page_https = page.scheme == "https";
        it.urls.iter().any(|u| {
            u.mode != MatchMode::Regex
                && !(u.scheme_https && !page_https)
                && !u.base_domain.is_empty()
                && u.base_domain.as_ref() == page_bd
        })
    }

    fn path_affinity(it: &IndexedItem, page: &ParsedUrl) -> i32 {
        let mut best = 0i32;
        for u in &it.urls {
            if u.mode == MatchMode::Regex || u.path_segs.is_empty() {
                continue;
            }
            let mut n = 0i32;
            for (p_seg, s_seg) in page
                .pathname
                .split('/')
                .filter(|s| !s.is_empty())
                .zip(u.path_segs.iter())
            {
                if p_seg == s_seg.as_ref() {
                    n += 1;
                } else {
                    break;
                }
            }
            if n > best {
                best = n;
            }
        }
        best
    }

    fn pick_autofill_for_url(&self, page_url: &str) -> Option<&VaultItem> {
        let page = ParsedUrl::parse(page_url)?;
        let page_bd = base_domain_slice(&page.hostname);
        let domain_list = self.by_base_domain.get(page_bd).map(|v| v.as_slice()).unwrap_or(&[]);
        if domain_list.is_empty() && self.regex_items.is_empty() {
            return None;
        }
        let page_op = format!("{}{}", page.origin, page.pathname);
        let mut best: Option<(&IndexedItem, i32, i32)> = None;

        let mut consider = |idx: usize| {
            let it = &self.items[idx];
            let sc = Self::score_item(it, &page, &page_op, page_bd);
            if sc < 0 {
                return;
            }
            let aff = Self::path_affinity(it, &page);
            let better = match best {
                None => true,
                Some((prev, prev_sc, prev_aff)) => {
                    sc > prev_sc
                        || (sc == prev_sc && aff > prev_aff)
                        || (sc == prev_sc && aff == prev_aff && it.item.used_at > prev.item.used_at)
                }
            };
            if better {
                best = Some((it, sc, aff));
            }
        };

        for &idx in domain_list {
            consider(idx);
        }
        for &idx in &self.regex_items {
            if !domain_list.contains(&idx) {
                consider(idx);
            }
        }
        best.map(|(it, _, _)| &it.item)
    }

    fn list_for_popup(&self, page_url: &str, query: &str) -> Vec<CandidateRow> {
        let q = query.trim().to_ascii_lowercase();
        if !q.is_empty() {
            let mut idxs: Vec<usize> = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| {
                    it.name_lower.contains(&q)
                        || it.user_lower.contains(&q)
                        || it.urls.iter().any(|u| u.raw_lower.contains(&q))
                })
                .map(|(i, _)| i)
                .collect();
            idxs.sort_unstable_by(|&a, &b| self.items[a].name_lower.cmp(&self.items[b].name_lower));
            return idxs
                .into_iter()
                .map(|idx| CandidateRow {
                    idx,
                    is_matched: false,
                })
                .collect();
        }

        let Some(page) = ParsedUrl::parse(page_url) else {
            return Vec::new();
        };
        let page_bd = base_domain_slice(&page.hostname);
        let domain_list = self.by_base_domain.get(page_bd).map(|v| v.as_slice()).unwrap_or(&[]);
        if domain_list.is_empty() && self.regex_items.is_empty() {
            return Vec::new();
        }
        let page_op = format!("{}{}", page.origin, page.pathname);
        let mut matched: Vec<(usize, i32)> = Vec::new();
        let mut others: Vec<usize> = Vec::new();

        let mut visit = |idx: usize| {
            let it = &self.items[idx];
            let sc = Self::score_item(it, &page, &page_op, page_bd);
            if sc >= 0 {
                matched.push((idx, sc));
            } else if Self::same_site(it, &page, page_bd) {
                others.push(idx);
            }
        };
        for &idx in domain_list {
            visit(idx);
        }
        for &idx in &self.regex_items {
            if !domain_list.contains(&idx) {
                visit(idx);
            }
        }

        matched.sort_unstable_by(|a, b| {
            b.1.cmp(&a.1)
                .then_with(|| self.items[b.0].item.used_at.cmp(&self.items[a.0].item.used_at))
        });
        others.sort_unstable_by(|&a, &b| self.items[a].name_lower.cmp(&self.items[b].name_lower));

        let mut out = Vec::with_capacity(matched.len() + others.len());
        for (idx, _) in matched {
            out.push(CandidateRow {
                idx,
                is_matched: true,
            });
        }
        for idx in others {
            out.push(CandidateRow {
                idx,
                is_matched: false,
            });
        }
        out
    }
}

#[cfg(test)]
fn match_score_parsed(item_url: &str, mode: &str, page: &ParsedUrl) -> i32 {
    let mut items = HashMap::new();
    items.insert(
        "t".to_string(),
        VaultItem {
            id: "t".to_string(),
            name: "t".to_string(),
            urls: vec![VaultUrl {
                url: item_url.to_string(),
                match_mode: Some(mode.to_string()),
            }],
            username: String::new(),
            password: Sensitive::default(),
            used_at: 0,
            deleted: false,
        },
    );
    let idx = IndexedVault::from_vault(VaultData { items });
    let page_op = format!("{}{}", page.origin, page.pathname);
    let page_bd = base_domain_slice(&page.hostname);
    idx.items
        .first()
        .map(|it| IndexedVault::score_item(it, page, &page_op, page_bd))
        .unwrap_or(-1)
}

#[cfg(test)]
pub fn find_candidates(vault: &VaultData, page_url: &str) -> (Vec<(VaultItem, i32)>, Vec<VaultItem>) {
    let idx = IndexedVault::from_vault(vault.clone());
    let rows = idx.list_for_popup(page_url, "");
    let mut matched = Vec::new();
    let mut others = Vec::new();
    for r in rows {
        let item = idx.items[r.idx].item.clone();
        if r.is_matched {
            matched.push((item, 1));
        } else {
            others.push(item);
        }
    }
    (matched, others)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_key() -> String {
        B64_STD.encode(std::array::from_fn::<u8, 16, _>(|i| (i as u8 + 1) * 10))
    }

    #[test]
    fn password_change_roundtrip_preserves_extension_fields_and_history() {
        use serde_json::json;
        let history = (0..10).map(|i| json!({"at": 100-i, "password": format!("pw{i}")}))
            .collect::<Vec<_>>();
        let mut data = json!({"schema": 1, "items": {
            "a": {"id":"a", "username":"test", "password":"old", "notes":"keep",
                  "history":history, "usedAt":55, "createdAt":10, "updatedAt":100},
            "b": {"id":"b", "deleted":true, "updatedAt":90}
        }});
        let kdf = KdfParams { alg:"test".into(), iter:2000, salt:"dummy".into() };
        let key = [7; 32];
        let original = encrypt_payload(&key, kdf.clone(), &data).unwrap();
        update_password(&mut data, "a", " 日本語🔑 ", 123).unwrap();
        let changed = encrypt_payload(&key, kdf.clone(), &data).unwrap();
        assert_ne!(original.iv, changed.iv);
        assert_eq!(changed.kdf, kdf);
        let saved: serde_json::Value = decrypt_payload(&key, &changed).unwrap();
        assert_eq!(saved["schema"], 1);
        assert_eq!(saved["items"]["b"], json!({"id":"b","deleted":true,"updatedAt":90}));
        let a = &saved["items"]["a"];
        assert_eq!(a["history"].as_array().unwrap().len(), 10);
        assert_eq!(a["history"][0], json!({"password":"old","at":123}));
        assert_eq!(a["history"][9], history[8]);
        assert_eq!(a["updatedAt"], 123);
        assert_eq!(a["usedAt"], 55);
        assert_eq!(a["createdAt"], 10);
        assert_eq!(a["notes"], "keep");
        let vault = IndexedVault::from_vault(decrypt_vault(&key, &changed).unwrap());
        assert_eq!(vault.items[0].item.password.as_str(), " 日本語🔑 ");
    }

    #[test]
    fn password_change_rejects_wrong_target_and_invalid_input() {
        let mut data = serde_json::json!({"items":{
            "a":{"id":"a","password":"old"}, "b":{"id":"b","deleted":true},
            "c":{"id":"mismatch","password":"unchanged"}
        }});
        let original = data.clone();
        for (id, pw) in [("a",""), ("a","old"), ("b","new"), ("c","new"), ("missing","new")] {
            assert!(update_password(&mut data, id, pw, 1).is_err());
        }
        assert_eq!(data, original);
    }

    #[test]
    fn vault_rejects_http_before_setup_or_network_io() {
        for url in ["http://example.invalid/api", "HTTP://127.0.0.1:8080/", " http://localhost "] {
            let json = serde_json::json!({"u":url,"t":"example","s":"example"});
            let code = format!("PWV1.{}", B64_URL.encode(json.to_string()));
            assert_eq!(parse_setup_code(&code).unwrap_err(), HTTPS_REQUIRED);
            for action in ["get", "put"] {
                assert_eq!(request_vault(url, action, b"{}").unwrap_err(), HTTPS_REQUIRED);
            }
        }
        assert!(vault_endpoint("HTTPS://example.invalid:8443/api").is_ok());
        assert!(vault_endpoint("https://").is_err());
    }

    #[test]
    fn test_parse_setup_code() {
        let json = r#"{"u":"https://vault.example.com/api.php","t":"tok123","s":"AAAAAAAAAAAAAAAAAAAAAA=="}"#;
        let code = format!("PWV1.{}", B64_URL.encode(json.as_bytes()));
        let cfg = parse_setup_code(&code).unwrap();
        assert_eq!(cfg.api_url, "https://vault.example.com/api.php");
        assert_eq!(cfg.token.as_str(), "tok123");
        assert_eq!(cfg.secret_key.as_str(), "AAAAAAAAAAAAAAAAAAAAAA==");
    }

    #[test]
    fn test_base_domain_second_level() {
        assert_eq!(base_domain("login.yahoo.co.jp"), "yahoo.co.jp");
        assert_eq!(base_domain("sub.example.com"), "example.com");
        assert_eq!(base_domain("127.0.0.1"), "127.0.0.1");
        assert_eq!(base_domain("localhost"), "localhost");
    }

    #[test]
    fn test_match_modes_and_https_downgrade_guard() {
        let https_page = ParsedUrl::parse("https://app.example.co.jp/admin/login?a=1").unwrap();
        let http_page = ParsedUrl::parse("http://app.example.co.jp/admin/login").unwrap();

        assert_eq!(
            match_score_parsed("https://app.example.co.jp/admin/login", "exact", &https_page),
            5000
        );
        assert!(
            match_score_parsed("https://app.example.co.jp/admin/", "prefix", &https_page) > 4000
        );
        assert_eq!(
            match_score_parsed(r"example\.co\.jp/admin", "regex", &https_page),
            3000
        );
        assert_eq!(
            match_score_parsed("https://app.example.co.jp/", "host", &https_page),
            2000
        );
        assert_eq!(
            match_score_parsed("https://other.example.co.jp/", "domain", &https_page),
            1000
        );
        // HTTPS credential must NEVER match HTTP page
        assert_eq!(
            match_score_parsed("https://app.example.co.jp/admin/login", "exact", &http_page),
            -1
        );
        assert_eq!(
            match_score_parsed("https://app.example.co.jp/", "domain", &http_page),
            -1
        );
    }

    #[test]
    fn test_kdf_and_aes_gcm_roundtrip_and_nfkc() {
        use aes_gcm::aead::Aead;
        let salt_b64 = B64_STD.encode([1u8; 16]);
        let sk_b64 = B64_STD.encode([2u8; 16]);
        // 全角 "ＡＢＣ" と半角 "ABC" は NFKC 正規化で同一鍵になること
        let k_zen = derive_raw_key("ＡＢＣ１２３", &sk_b64, &salt_b64, 1000).unwrap();
        let k_han = derive_raw_key("ABC123", &sk_b64, &salt_b64, 1000).unwrap();
        assert_eq!(k_zen, k_han);

        let iv = [7u8; 12];
        let cipher = Aes256Gcm::new(k_han.0.as_ref().into());
        let plain = br#"{"items":{"id1":{"id":"id1","name":"Test","urls":[{"url":"https://example.com","match":"domain"}],"username":"alice","password":"secret"}}}"#;
        let ct = cipher.encrypt((&iv).into(), plain.as_ref()).unwrap();
        let blob = EncryptedBlob {
            v: 1,
            kdf: KdfParams {
                alg: "PBKDF2-SHA256+HKDF-SK".to_string(),
                iter: 1000,
                salt: salt_b64,
            },
            iv: B64_STD.encode(iv),
            ct: B64_STD.encode(ct),
        };
        let dec = decrypt_vault(&k_zen, &blob).unwrap();
        let it = dec.items.get("id1").unwrap();
        assert_eq!(it.username, "alice");
        assert_eq!(it.password.as_str(), "secret");
    }

    #[test]
    fn test_chrome_extension_crypto_js_vector_compat() {
        // WebCrypto で実生成した暗号化ベクタを Rust 側で完全復号できること
        let blob_json = r#"{"v":1,"kdf":{"alg":"PBKDF2-SHA256+HKDF-SK","iter":2000,"salt":"AQMFBwkLDQ8RExUXGRsdHw=="},"iv":"NjAf3aN/gc9LVcHa","ct":"5xkAtYaZdfgrn53cPoNcxBI1GMcy4/yrvG8wr0+1oLxdQQCuL7wTtG0Ntpojr4Ro4Nd31K/RCKrRicy6POM8oJ/Bq9VKWashMsnp5e8jFjzANKgmrbqq+k2IUd0IE8YFcxI/Wj5K4NAImiaTlulswX3Igop4wNp6zdl5uldYoRqEVGmp9Wd/fwBA8Tsf54k+JObjx8cDgSopoS+jH4mHelhVNQ2zxQBDsRE29ibcqDB4CtvXArydd8M2YyZC8NzvXHIVDR5HR5+70Z4RfzbkqtTBAEPI722/HjXp8EaxnQ=="}"#;
        let blob: EncryptedBlob = serde_json::from_str(blob_json).unwrap();
        let secret_key_b64 = fixture_key();

        let raw = derive_raw_key("ＰＷｖａｕｌｔ!2026", &secret_key_b64, &blob.kdf.salt, blob.kdf.iter)
            .unwrap();
        let hex: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "6e09d1436fed5f2294ed3966e9e4ba704154c00a2d8b6023df97728fd6efacc3"
        );

        let vault = decrypt_vault(&raw, &blob).unwrap();
        let it = vault.items.get("abc-1").unwrap();
        assert_eq!(it.name, "Example Portal");
        assert_eq!(it.username, "example_user");
        assert_eq!(it.password.as_str(), "s3cr3t\"'\\pw");
        assert_eq!(it.used_at, 1700000000000);

        let (matched, others) = find_candidates(&vault, "https://vault.example.com/wp-login.php?redirect=1");
        assert_eq!(matched.len(), 1);
        assert!(others.is_empty());
        assert_eq!(matched[0].0.id, "abc-1");
    }

    #[test]
    fn test_offline_local_first_unlock_never_hits_network() {
        let blob_json = r#"{"v":1,"kdf":{"alg":"PBKDF2-SHA256+HKDF-SK","iter":2000,"salt":"AQMFBwkLDQ8RExUXGRsdHw=="},"iv":"NjAf3aN/gc9LVcHa","ct":"5xkAtYaZdfgrn53cPoNcxBI1GMcy4/yrvG8wr0+1oLxdQQCuL7wTtG0Ntpojr4Ro4Nd31K/RCKrRicy6POM8oJ/Bq9VKWashMsnp5e8jFjzANKgmrbqq+k2IUd0IE8YFcxI/Wj5K4NAImiaTlulswX3Igop4wNp6zdl5uldYoRqEVGmp9Wd/fwBA8Tsf54k+JObjx8cDgSopoS+jH4mHelhVNQ2zxQBDsRE29ibcqDB4CtvXArydd8M2YyZC8NzvXHIVDR5HR5+70Z4RfzbkqtTBAEPI722/HjXp8EaxnQ=="}"#;
        let blob: EncryptedBlob = serde_json::from_str(blob_json).unwrap();
        let cache = VaultCacheFile {
            cfg: VaultCfg {
                // 到達不能なダミーURLでもローカルキャッシュから即座に復号できること
                api_url: "https://10.255.255.1/unreachable.php".to_string(),
                token: Sensitive("tok".to_string()),
                secret_key: Sensitive(fixture_key()),
                kdf: Some(blob.kdf.clone()),
            },
            rev: 42,
            blob: Some(blob),
        };
        let tmp_path = std::env::temp_dir().join(format!("wolfb-pwv-offline-{}.json", std::process::id()));
        assert!(!tmp_path.exists());
        std::fs::write(&tmp_path, serde_json::to_vec(&cache).unwrap()).unwrap();
        migrate_if_needed(&tmp_path).unwrap();
        assert!(matches!(unlock_vault_blocking("wrong", &tmp_path), PwVaultOpResult::Error(_)));

        let t0 = std::time::Instant::now();
        let res = unlock_vault_blocking("ＰＷｖａｕｌｔ!2026", &tmp_path);
        let elapsed_ms = t0.elapsed().as_millis();
        let mut legacy = cache;
        legacy.cfg.api_url = "http://example.invalid/vault".into();
        save_cache_file(&tmp_path, &legacy).unwrap();
        let offline = unlock_vault_blocking("ＰＷｖａｕｌｔ!2026", &tmp_path);
        assert!(matches!(offline, PwVaultOpResult::Unlocked {
            needs_bg_sync: false, status_msg, ..
        } if status_msg.contains(HTTPS_REQUIRED)));
        assert_eq!(save_password(&legacy.cfg, &[0; 32], 42, "abc", "test", &tmp_path),
            Err(HTTPS_REQUIRED));
        legacy.blob = None;
        save_cache_file(&tmp_path, &legacy).unwrap();
        assert!(matches!(unlock_vault_blocking("test", &tmp_path),
            PwVaultOpResult::Error(msg) if msg == HTTPS_REQUIRED));
        let _ = std::fs::remove_file(&tmp_path);
        let _ = std::fs::remove_file(tmp_path.with_extension("json.lock"));

        assert!(elapsed_ms < 1000, "offline unlock took {elapsed_ms}ms");
        match res {
            PwVaultOpResult::Unlocked {
                rev,
                vault,
                needs_bg_sync,
                ..
            } => {
                assert_eq!(rev, 42);
                assert!(needs_bg_sync);
                assert_eq!(vault.items.get("abc-1").unwrap().username, "example_user");
            }
            _ => panic!("expected Unlocked"),
        }
    }
}
