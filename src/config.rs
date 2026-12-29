use directories::BaseDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::sync::OnceLock;

/// M6: 設定保存の単一常駐ワーカー（初回保存時のみ遅延起動・連続操作時の rename 順序逆転を完全防止）
enum ConfigCommand {
    Save(PathBuf, Config),
    Flush(Sender<()>),
}

pub fn flush_config() {
    if let Some(tx) = CFG_SAVER.get() {
        let (done, rx) = mpsc::channel();
        if tx.send(ConfigCommand::Flush(done)).is_ok() {
            let _ = rx.recv();
        }
    }
}

static CFG_SAVER: OnceLock<Sender<ConfigCommand>> = OnceLock::new();

fn config_saver_tx() -> &'static Sender<ConfigCommand> {
    CFG_SAVER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<ConfigCommand>();
        let _ = std::thread::Builder::new()
            .name("wolfb-cfg-save".to_string())
            .spawn(move || {
                while let Ok(cmd) = rx.recv() {
                    let mut latest = None;
                    let mut flush = None;
                    for cmd in std::iter::once(cmd).chain(rx.try_iter()) {
                        match cmd {
                            ConfigCommand::Save(path, cfg) => latest = Some((path, cfg)),
                            ConfigCommand::Flush(done) => {
                                flush = Some(done);
                                break;
                            }
                        }
                    }
                    if let Some((path, cfg)) = latest {
                        save_config(path, cfg);
                    }
                    if let Some(done) = flush {
                        let _ = done.send(());
                    }
                }
            });
        tx
    })
}

fn save_config(path: PathBuf, cfg: Config) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = toml::to_string_pretty(&cfg) {
        let tmp = path.with_extension(format!("toml.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, text).is_ok() {
            if std::fs::rename(&tmp, &path).is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
        }
    }
}

pub struct AppPaths {
    #[allow(dead_code)]
    pub root: PathBuf,
    pub config: PathBuf,
    pub db: PathBuf,
    pub session: PathBuf,
    pub blocklist: PathBuf,
    pub webview2_data: PathBuf,
    pub perf_log: PathBuf,
    pub pwvault: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let base = BaseDirs::new()
            .map(|b| b.data_local_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        Self::at(base.join("WolfB"))
    }

    pub fn at(root: PathBuf) -> Self {
        Self {
            config: root.join("config.toml"),
            db: root.join("data.db"),
            session: root.join("session.json"),
            blocklist: root.join("blocklist.txt"),
            webview2_data: root.join("webview2"),
            perf_log: root.join("perf.csv"),
            pwvault: root.join("pwvault.json"),
            root,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub search_url: String,
    pub home_url: String,
    pub block_whitelist: Vec<String>,
    pub sidebar_open: bool,
    pub memory_saver: bool,
    pub expanded_folders: Option<Vec<String>>,
    pub download_dir: String,
    pub daily_report_dir: Option<PathBuf>,
    pub weekly_report_dir: Option<PathBuf>,
    pub x_weekly_report_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            search_url: "https://www.google.com/search?q={}".to_string(),
            home_url: "about:blank".to_string(),
            block_whitelist: Vec::new(),
            sidebar_open: false,
            memory_saver: false,
            expanded_folders: None,
            download_dir: directories::UserDirs::new()
                .and_then(|dirs| dirs.download_dir().map(|p| p.to_string_lossy().into_owned()))
                .unwrap_or_default(),
            daily_report_dir: None,
            weekly_report_dir: None,
            x_weekly_report_dir: None,
        }
    }
}

impl Config {
    pub fn load_fast(path: &PathBuf) -> Self {
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Ok(cfg) = toml::from_str::<Config>(&text) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save_async(&self, path: PathBuf) {
        let _ = config_saver_tx().send(ConfigCommand::Save(path, self.clone()));
    }
}

/// ダウンロード保存先パスを決定（指定ディレクトリにファイル名を結合し、既存ファイルと衝突する場合は ` (1)` 等の連番を付与）
pub fn resolve_download_path(download_dir: &str, default_file_path: &str) -> PathBuf {
    let default_p = PathBuf::from(default_file_path);
    let dir_trimmed = download_dir.trim();
    if dir_trimmed.is_empty() {
        return default_p;
    }
    let dir = PathBuf::from(dir_trimmed);
    if !dir.is_dir() && std::fs::create_dir_all(&dir).is_err() {
        return default_p;
    }

    let file_name = default_p
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("download");
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }

    let fname_path = std::path::Path::new(file_name);
    let stem = fname_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(file_name);
    let ext = fname_path.extension().and_then(|s| s.to_str());

    for n in 1..1000u32 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let cand = dir.join(candidate_name);
        if !cand.exists() {
            return cand;
        }
    }
    first
}

/// SPEC §7.2: オムニボックス入力・コマンドライン引数確定時の判定（同期・ゼロ外部依存）
pub fn resolve_omnibox_input(raw: &str, search_url: &str) -> String {
    let mut s = raw.trim();
    if s.is_empty() {
        return "about:blank".to_string();
    }
    // 囲みダブルクォートが付いたローカルパス（エクスプローラー等からの貼り付け・起動引数）を剥がす
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        let inner = s[1..s.len() - 1].trim();
        if is_windows_local_path(inner) {
            s = inner;
        }
    }

    // 0. Windows ローカルパス（C:\..., C:/..., \\server\share\...）-> file:// URL へ変換
    if is_windows_local_path(s) {
        return windows_path_to_file_url(s);
    }

    // 0b. 半角・全角スペースを含む入力は URL 判定せず常に既定検索エンジン（Google）で検索
    if raw.contains(' ') || raw.contains('\u{3000}') {
        let encoded = percent_encode_query(s);
        return if search_url.contains("{}") {
            search_url.replace("{}", &encoded)
        } else {
            format!("{search_url}{encoded}")
        };
    }

    // 1. 明示的スキーム
    if let Some(idx) = s.find("://") {
        let scheme = &s[..idx];
        if !scheme.is_empty() && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.') {
            return s.to_string();
        }
    }
    if s.starts_with("about:") || s.starts_with("data:") || s.starts_with("file:") {
        return s.to_string();
    }

    // 空白を含まない場合のみドメイン / localhost / IP 判定
    if !s.bytes().any(|b| b.is_ascii_whitespace()) {
        let host_part = s.split(['/', '?', '#']).next().unwrap_or("");
        let host_no_port = if host_part.starts_with('[') {
            // IPv6 literal
            host_part
        } else {
            host_part.split(':').next().unwrap_or("")
        };

        // 2. localhost / IPアドレス -> http://
        if host_no_port.eq_ignore_ascii_case("localhost") || is_ip_literal(host_no_port) {
            return format!("http://{s}");
        }

        // 1b. ドメイン形式（ドットを含み、先頭/末尾がドットでなく、TLDが2文字以上の英字）
        if let Some(dot) = host_no_port.rfind('.') {
            let tld = &host_no_port[dot + 1..];
            if dot > 0 && tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()) {
                return format!("https://{s}");
            }
        }
    }

    // 3. それ以外は既定検索エンジンで検索
    let encoded = percent_encode_query(s);
    if search_url.contains("{}") {
        search_url.replace("{}", &encoded)
    } else {
        format!("{search_url}{encoded}")
    }
}

fn is_windows_local_path(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
    {
        return true;
    }
    b.len() >= 3 && b[0] == b'\\' && b[1] == b'\\' && b[2] != b'\\'
}

pub(crate) fn windows_path_to_file_url(path: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let is_unc = path.starts_with(r"\\");
    let body = if is_unc { &path[2..] } else { path };
    let mut out = String::with_capacity(body.len() * 2 + 8);
    out.push_str(if is_unc { "file://" } else { "file:///" });

    for (i, &b) in body.as_bytes().iter().enumerate() {
        if b == b'\\' || b == b'/' {
            out.push('/');
        } else if b.is_ascii_alphanumeric()
            || matches!(b, b'-' | b'_' | b'.' | b'~' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'+' | b',' | b';' | b'=')
            || (!is_unc && i == 1 && b == b':')
        {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn is_ip_literal(host: &str) -> bool {
    if host.starts_with('[') && host.ends_with(']') {
        return true;
    }
    let mut parts = host.split('.');
    let mut count = 0;
    for p in &mut parts {
        if p.is_empty() || p.len() > 3 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        if p.parse::<u8>().is_err() {
            return false;
        }
        count += 1;
    }
    count == 4
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0F) as usize] as char);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flush_persists_last_config() {
        let path = std::env::temp_dir().join(format!("wolfb-{}-config.toml", std::process::id()));
        let mut cfg = Config::default();
        for i in 0..40 {
            cfg.home_url = format!("https://example.test/{i}");
            cfg.save_async(path.clone());
        }
        flush_config();
        assert_eq!(Config::load_fast(&path).home_url, cfg.home_url);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn test_resolve_windows_local_html_paths() {
        let search = "https://www.google.com/search?q={}";
        assert_eq!(
            resolve_omnibox_input(
                r"C:\Users\Example\Documents\Report_戦略解説.html",
                search
            ),
            "file:///C:/Users/Example/Documents/Report_%E6%88%A6%E7%95%A5%E8%A7%A3%E8%AA%AC.html"
        );
        assert_eq!(
            resolve_omnibox_input(r#""C:\foo bar\test #1.html""#, search),
            "file:///C:/foo%20bar/test%20%231.html"
        );
        assert_eq!(
            resolve_omnibox_input(r"\\fileserver\share\index.html", search),
            "file://fileserver/share/index.html"
        );
        // パスではない通常の検索語はそのまま検索
        assert!(resolve_omnibox_input("C: Rust入門", search).starts_with("https://www.google.com/search?q="));
    }

    #[test]
    fn test_resolve_space_forces_search() {
        let search = "https://www.google.com/search?q={}";
        // スペースなしは URL 扱い
        assert_eq!(resolve_omnibox_input("example.com", search), "https://example.com");
        // 半角スペース（末尾・語間）を含む場合は Google 検索
        assert_eq!(
            resolve_omnibox_input("example.com ", search),
            "https://www.google.com/search?q=example.com"
        );
        assert_eq!(
            resolve_omnibox_input("https://example.com test", search),
            "https://www.google.com/search?q=https%3A%2F%2Fexample.com+test"
        );
        // 全角スペース（末尾・語間）を含む場合も Google 検索
        assert_eq!(
            resolve_omnibox_input("example.com\u{3000}", search),
            "https://www.google.com/search?q=example.com"
        );
        assert!(resolve_omnibox_input("example.com/a\u{3000}b", search)
            .starts_with("https://www.google.com/search?q="));
    }

    #[test]
    fn test_resolve_download_path_and_dedup() {
        let tmp = std::env::temp_dir().join(format!("wolfb_dl_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let dir_s = tmp.to_string_lossy().to_string();

        // 初回はそのままのファイル名
        let p1 = resolve_download_path(&dir_s, r"C:\Users\Example\Downloads\report.pdf");
        assert_eq!(p1, tmp.join("report.pdf"));

        // 既存衝突時は "report (1).pdf" -> "report (2).pdf"
        std::fs::write(&p1, b"a").unwrap();
        let p2 = resolve_download_path(&dir_s, r"C:\Users\Example\Downloads\report.pdf");
        assert_eq!(p2, tmp.join("report (1).pdf"));
        std::fs::write(&p2, b"b").unwrap();
        let p3 = resolve_download_path(&dir_s, r"C:\Users\Example\Downloads\report.pdf");
        assert_eq!(p3, tmp.join("report (2).pdf"));

        // 拡張子なしファイルも連番付与
        let n1 = resolve_download_path(&dir_s, r"C:\tmp\README");
        assert_eq!(n1, tmp.join("README"));
        std::fs::write(&n1, b"x").unwrap();
        let n2 = resolve_download_path(&dir_s, r"C:\tmp\README");
        assert_eq!(n2, tmp.join("README (1)"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
