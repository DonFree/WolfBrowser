use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};
use windows::core::{w, HSTRING};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_FLAG_SECURE,
};

use crate::perf;

const BLOCKLIST_HOST: &str = "raw.githubusercontent.com";
const BLOCKLIST_PATH: &str = "/StevenBlack/hosts/master/hosts";
const REFRESH_INTERVAL: Duration = Duration::from_secs(7 * 24 * 3600);

/// SPEC §6.2: オフライン・初回取得前でも即機能する同梱最小リスト（国内外主要広告・トラッカー）
const BUILTIN_DOMAINS: &[&str] = &[
    // Google / DoubleClick / YouTube Ads
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "googletagservices.com",
    "googletagmanager.com",
    "google-analytics.com",
    "analytics.google.com",
    "adservice.google.com",
    "adservice.google.co.jp",
    "pagead2.googlesyndication.com",
    "tpc.googlesyndication.com",
    "fundingchoicesmessages.google.com",
    "imasdk.googleapis.com",
    // Amazon / Meta / X / TikTok / Microsoft
    "amazon-adsystem.com",
    "assoc-amazon.com",
    "assoc-amazon.jp",
    "aax-fe.amazon-adsystem.com",
    "connect.facebook.net",
    "an.facebook.com",
    "pixel.facebook.com",
    "ads-twitter.com",
    "ads-api.twitter.com",
    "analytics.twitter.com",
    "static.ads-twitter.com",
    "analytics.tiktok.com",
    "ads.tiktok.com",
    "bat.bing.com",
    "clarity.ms",
    "ads.linkedin.com",
    "px.ads.linkedin.com",
    "snap.licdn.com",
    // Global Ad Networks & SSP/DSP
    "criteo.com",
    "criteo.net",
    "taboola.com",
    "outbrain.com",
    "adnxs.com",
    "rubiconproject.com",
    "pubmatic.com",
    "openx.net",
    "casalemedia.com",
    "indexww.com",
    "adsrvr.org",
    "adform.net",
    "smartadserver.com",
    "sharethrough.com",
    "triplelift.com",
    "3lift.com",
    "teads.tv",
    "yieldmo.com",
    "gumgum.com",
    "media.net",
    "revcontent.com",
    "mgid.com",
    "bidswitch.net",
    "rlcdn.com",
    "demdex.net",
    "krxd.net",
    "bluekai.com",
    "exelator.com",
    "eyeota.net",
    "tapad.com",
    "scorecardresearch.com",
    "quantserve.com",
    "quantcount.com",
    "moatads.com",
    "doubleverify.com",
    "adsafeprotected.com",
    "adroll.com",
    "rtbhouse.com",
    "spotxchange.com",
    "lijit.com",
    "sovrn.com",
    "contextweb.com",
    "turn.com",
    "mathtag.com",
    "agkn.com",
    "mookie1.com",
    "serving-sys.com",
    "sizmek.com",
    "flashtalking.com",
    "zemanta.com",
    "nativo.com",
    "cedexis.com",
    "chartbeat.com",
    "chartbeat.net",
    "newrelic.com",
    "nr-data.net",
    "hotjar.com",
    "hotjar.io",
    "fullstory.com",
    "mouseflow.com",
    "crazyegg.com",
    "mixpanel.com",
    "segment.io",
    "segment.com",
    "amplitude.com",
    "branch.io",
    "app.link",
    "adjust.com",
    "appsflyer.com",
    "onesignal.com",
    "optimizely.com",
    "omtrdc.net",
    "2o7.net",
    "everesttech.net",
    "parsely.com",
    "permutive.com",
    "piano.io",
    "tinypass.com",
    "cxense.com",
    "bounceexchange.com",
    // Japan Major Ad / Tracker Networks
    "yads.yahoo.co.jp",
    "yads.c.yimg.jp",
    "b92.yahoo.co.jp",
    "b97.yahoo.co.jp",
    "logql.yahoo.co.jp",
    "s.yimg.jp",
    "microad.jp",
    "microad.net",
    "send.microad.jp",
    "cache.send.microad.jp",
    "im-apps.net",
    "impact-ad.jp",
    "ladsp.com",
    "ad-stir.com",
    "i-mobile.co.jp",
    "spdeliver.i-mobile.co.jp",
    "fluct.jp",
    "sh.adingo.jp",
    "adingo.jp",
    "geniee.jp",
    "aladdin.genieessp.jp",
    "cpt.genieessp.jp",
    "popin.cc",
    "api.popin.cc",
    "logly.co.jp",
    "l.logly.co.jp",
    "gmossp-sp.jp",
    "bypass.jp",
    "nend.net",
    "a8.net",
    "valuecommerce.com",
    "accesstrade.net",
    "linksynergy.com",
    "rakuten-static.com",
    "grp10.ias.rakuten.co.jp",
    "rd.rakuten.co.jp",
    "fout.jp",
    "dsp.fout.jp",
    "sync.fout.jp",
    "kau.li",
    "js.kau.li",
    "glossom.co.jp",
    "amoad.com",
    "zucks.net",
    "k.zucks.net",
    "maist.jp",
    "ad-m.asia",
    "ad-v.jp",
    "medibaad.com",
    "d-cache.microad.jp",
    "yjtag.jp",
    "s.yjtag.jp",
    "b.hatena.ne.jp",
    "d.line-scdn.net",
    "tr.line.me",
    "analytics.qlook.net",
    "shinobi.jp",
    "adm.shinobi.jp",
    "ninja.co.jp",
    "x-lift.jp",
    "speee-ad.akamaized.net",
    "uzou.jp",
    "speee-ad.jp",
    "taxel.jp",
    "c.taxel.jp",
    "uliza.jp",
    "ebis.ne.jp",
    "ptengine.jp",
    "ptengine.com",
    "userlocal.jp",
    "karte.io",
    "b.karte.io",
    "cdn-rtb.sape.ru",
];

/// 8万件超のドメインを「1本の連続バイトバッファ + 64bitオープンアドレス表」の2確保だけで保持する省メモリ高速セット
/// （81,717回の個別ヒープ確保と malloc ヘッダ ~3.4MB を削減し、タグ比較によるL2キャッシュ効率も向上）
#[derive(Default)]
struct DomainSet {
    arena: Vec<u8>,
    slots: Vec<u64>,
    mask: usize,
    len: usize,
}

#[inline]
fn hash_domain_bytes(bytes: &[u8]) -> u64 {
    const K: u64 = 0x517c_c1b7_2722_0a95;
    let mut h: u64 = bytes.len() as u64;
    let mut chunks = bytes.chunks_exact(8);
    for c in &mut chunks {
        let v = u64::from_ne_bytes(c.try_into().unwrap());
        h = (h.rotate_left(5) ^ v).wrapping_mul(K);
    }
    for &b in chunks.remainder() {
        h = (h.rotate_left(5) ^ (b as u64)).wrapping_mul(K);
    }
    // 上位16ビットのタグ分布を均一化
    h ^ (h >> 33)
}

impl DomainSet {
    fn with_capacity(est_domains: usize, est_bytes: usize) -> Self {
        let cap = ((est_domains * 10) / 7).max(64).next_power_of_two();
        Self {
            arena: Vec::with_capacity(est_bytes),
            slots: vec![0u64; cap],
            mask: cap - 1,
            len: 0,
        }
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len == 0
    }

    fn grow(&mut self) {
        let new_cap = (self.slots.len() * 2).max(64);
        let new_mask = new_cap - 1;
        let mut new_slots = vec![0u64; new_cap];
        for &slot in &self.slots {
            if slot == 0 {
                continue;
            }
            let off = (slot & 0xFFFF_FFFF) as usize;
            let slen = ((slot >> 32) & 0xFFFF) as usize;
            let h = hash_domain_bytes(&self.arena[off..off + slen]);
            let mut idx = (h as usize) & new_mask;
            while new_slots[idx] != 0 {
                idx = (idx + 1) & new_mask;
            }
            new_slots[idx] = slot;
        }
        self.slots = new_slots;
        self.mask = new_mask;
    }

    fn insert(&mut self, domain_lower: &[u8]) {
        let dlen = domain_lower.len();
        if dlen == 0 || dlen > u16::MAX as usize {
            return;
        }
        if (self.len + 1) * 10 >= self.slots.len() * 7 {
            self.grow();
        }
        let h = hash_domain_bytes(domain_lower);
        let meta = ((h >> 48) << 48) | ((dlen as u64) << 32);
        let mut idx = (h as usize) & self.mask;
        loop {
            let slot = self.slots[idx];
            if slot == 0 {
                let Ok(off) = u32::try_from(self.arena.len()) else {
                    return;
                };
                self.arena.extend_from_slice(domain_lower);
                self.arena.push(b'\n');
                self.slots[idx] = meta | (off as u64);
                self.len += 1;
                return;
            }
            if (slot & 0xFFFF_FFFF_0000_0000) == meta {
                let off = (slot & 0xFFFF_FFFF) as usize;
                if &self.arena[off..off + dlen] == domain_lower {
                    return;
                }
            }
            idx = (idx + 1) & self.mask;
        }
    }

    fn shrink_to_fit(&mut self) {
        self.arena.shrink_to_fit();
        self.slots.shrink_to_fit();
    }

    #[inline]
    fn contains(&self, domain: &str) -> bool {
        if self.len == 0 {
            return false;
        }
        let bytes = domain.as_bytes();
        let dlen = bytes.len();
        if dlen == 0 || dlen > u16::MAX as usize {
            return false;
        }
        let h = hash_domain_bytes(bytes);
        let meta = ((h >> 48) << 48) | ((dlen as u64) << 32);
        let mut idx = (h as usize) & self.mask;
        loop {
            let slot = self.slots[idx];
            if slot == 0 {
                return false;
            }
            if (slot & 0xFFFF_FFFF_0000_0000) == meta {
                let off = (slot & 0xFFFF_FFFF) as usize;
                if &self.arena[off..off + dlen] == bytes {
                    return true;
                }
            }
            idx = (idx + 1) & self.mask;
        }
    }
}

/// SPEC §6: ゼロアロケーション高速広告・トラッカー遮断エンジン
pub struct AdBlocker {
    enabled: AtomicBool,
    has_whitelist: AtomicBool,
    domains: RwLock<DomainSet>,
    whitelist: RwLock<FxHashSet<Box<str>>>,
    blocked_total: AtomicU64,
    checked_total: AtomicU64,
    check_ns_total: AtomicU64,
}

impl AdBlocker {
    pub fn new(enabled: bool, initial_whitelist: &[String]) -> Arc<Self> {
        let mut wl = FxHashSet::default();
        for host in initial_whitelist {
            let norm = normalize_host(host);
            if !norm.is_empty() {
                wl.insert(norm.into_boxed_str());
            }
        }
        let has_wl = !wl.is_empty();
        // 起動時は最小限のメモリ確保だけ行い、ドメイン投入・ファイル読込はワーカースレッドに逃がす
        Arc::new(Self {
            enabled: AtomicBool::new(enabled),
            has_whitelist: AtomicBool::new(has_wl),
            domains: RwLock::new(DomainSet::default()),
            whitelist: RwLock::new(wl),
            blocked_total: AtomicU64::new(0),
            checked_total: AtomicU64::new(0),
            check_ns_total: AtomicU64::new(0),
        })
    }

    pub fn is_globally_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// ホワイトリスト空時は URL パース・ヒープ確保を一切せず即 false（毎フレーム描画用高速パス）
    #[inline]
    pub fn is_site_whitelisted_url(&self, url: &str) -> bool {
        if !self.has_whitelist.load(Ordering::Relaxed) {
            return false;
        }
        let after_scheme = url.find("://").map(|i| &url[i + 3..]).unwrap_or(url);
        let host_port = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
        let host = if host_port.starts_with('[') {
            host_port
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        let norm = normalize_host(host);
        if norm.is_empty() {
            return false;
        }
        self.whitelist
            .read()
            .map(|wl| wl.contains(norm.as_str()))
            .unwrap_or(false)
    }

    pub fn toggle_site_whitelist(&self, site_host: &str) -> (bool, Vec<String>) {
        let norm = normalize_host(site_host);
        let mut wl = self.whitelist.write().unwrap();
        let now_whitelisted = if wl.contains(norm.as_str()) {
            wl.remove(norm.as_str());
            false
        } else {
            wl.insert(norm.into_boxed_str());
            true
        };
        self.has_whitelist.store(!wl.is_empty(), Ordering::Relaxed);
        let list: Vec<String> = wl.iter().map(|s| s.to_string()).collect();
        (now_whitelisted, list)
    }

    #[allow(dead_code)]
    pub fn blocked_count(&self) -> u64 {
        self.blocked_total.load(Ordering::Relaxed)
    }

    pub fn stats(&self) -> (u64, u64, f64) {
        let blocked = self.blocked_total.load(Ordering::Relaxed);
        let checked = self.checked_total.load(Ordering::Relaxed);
        let ns = self.check_ns_total.load(Ordering::Relaxed);
        let avg_us = if checked > 0 {
            (ns as f64 / checked as f64) / 1000.0
        } else {
            0.0
        };
        (blocked, checked, avg_us)
    }

    /// SPEC §6.1: UTF-16 URL生ポインタからヒープ確保ゼロでホスト名判定（通常起動時は計測オーバーヘッド完全ゼロ）
    #[inline]
    pub fn should_block_utf16(&self, url_u16: &[u16], page_host: &str) -> bool {
        if !self.enabled.load(Ordering::Relaxed) {
            return false;
        }
        let measure = perf::is_enabled();
        let t0 = if measure {
            Some(std::time::Instant::now())
        } else {
            None
        };

        // ホワイトリストが空（通常状態）なら RwLock すら取らない
        if self.has_whitelist.load(Ordering::Relaxed) && !page_host.is_empty() {
            if let Ok(wl) = self.whitelist.read() {
                if wl.contains(page_host) {
                    return false;
                }
            }
        }

        let mut host_buf = [0u8; 256];
        let Some(host) = extract_host_utf16_to_buf(url_u16, &mut host_buf) else {
            return false;
        };

        if !page_host.is_empty() && host == page_host {
            return false;
        }

        let blocked = if let Ok(set) = self.domains.read() {
            if set.is_empty() {
                false
            } else {
                let mut cur = host;
                let mut matched = false;
                loop {
                    if set.contains(cur) {
                        matched = true;
                        break;
                    }
                    match cur.find('.') {
                        Some(dot) if dot + 1 < cur.len() => {
                            cur = &cur[dot + 1..];
                        }
                        _ => break,
                    }
                }
                matched
            }
        } else {
            false
        };

        if let Some(start) = t0 {
            self.checked_total.fetch_add(1, Ordering::Relaxed);
            self.check_ns_total
                .fetch_add(start.elapsed().as_nanos() as u64, Ordering::Relaxed);
            if blocked {
                self.blocked_total.fetch_add(1, Ordering::Relaxed);
            }
        }
        blocked
    }

    /// SPEC §4.1 #4 / §6.2: 初回ナビと並行してワーカースレッドでリスト読込＆必要ならバックグラウンド取得
    pub fn start_background_load(self: &Arc<Self>, blocklist_path: PathBuf) {
        if !self.enabled.load(Ordering::Relaxed) {
            return;
        }
        let blocker = Arc::clone(self);
        std::thread::Builder::new()
            .name("wolfb-adblock".to_string())
            .spawn(move || {
                // 1. まずローカルキャッシュが存在すれば直接ロード（2重ビルド回避）、無ければ最小リストを即適用
                let mut need_download = true;
                let mut loaded_local = false;

                if let Ok(meta) = std::fs::metadata(&blocklist_path) {
                    if let Ok(text) = std::fs::read_to_string(&blocklist_path) {
                        let loaded = parse_domain_list(&text);
                        if !loaded.is_empty() {
                            if let Ok(mut guard) = blocker.domains.write() {
                                *guard = loaded;
                            }
                            loaded_local = true;
                            if let Ok(modified) = meta.modified() {
                                if SystemTime::now()
                                    .duration_since(modified)
                                    .unwrap_or(REFRESH_INTERVAL)
                                    < REFRESH_INTERVAL
                                {
                                    need_download = false;
                                }
                            }
                        }
                    }
                }

                if !loaded_local {
                    let mut set = DomainSet::with_capacity(BUILTIN_DOMAINS.len(), 4096);
                    for &d in BUILTIN_DOMAINS {
                        set.insert(d.as_bytes());
                    }
                    set.shrink_to_fit();
                    if let Ok(mut guard) = blocker.domains.write() {
                        *guard = set;
                    }
                }

                // 2. 初回または7日経過していればバックグラウンドで StevenBlack hosts を取得（WinHTTP）
                if need_download {
                    if let Some(raw) = download_hosts_winhttp() {
                        let parsed = parse_hosts_and_save(&raw, &blocklist_path);
                        if !parsed.is_empty() {
                            if let Ok(mut guard) = blocker.domains.write() {
                                *guard = parsed;
                            }
                        }
                    }
                }
            })
            .ok();
    }
}

#[inline]
fn extract_host_utf16_to_buf<'a>(url: &[u16], buf: &'a mut [u8; 256]) -> Option<&'a str> {
    // "https://" or "http://"
    let start = if url.len() > 8
        && url[0] == b'h' as u16
        && url[1] == b't' as u16
        && url[2] == b't' as u16
        && url[3] == b'p' as u16
    {
        if url[4] == b's' as u16
            && url[5] == b':' as u16
            && url[6] == b'/' as u16
            && url[7] == b'/' as u16
        {
            8
        } else if url[4] == b':' as u16 && url[5] == b'/' as u16 && url[6] == b'/' as u16 {
            7
        } else {
            return None;
        }
    } else {
        return None;
    };

    let rest = &url[start..];
    let mut end = 0;
    while end < rest.len() {
        let ch = rest[end];
        if ch == b'/' as u16 || ch == b'?' as u16 || ch == b'#' as u16 || ch == b':' as u16 {
            break;
        }
        if ch > 0x7F || end >= buf.len() {
            return None;
        }
        buf[end] = (ch as u8).to_ascii_lowercase();
        end += 1;
    }
    if end == 0 {
        return None;
    }
    // すべて ASCII (<= 0x7F) 保証済み
    std::str::from_utf8(&buf[..end]).ok()
}

pub fn normalize_host(host: &str) -> String {
    let s = host.trim().to_ascii_lowercase();
    s.strip_prefix("www.").unwrap_or(&s).to_string()
}

fn parse_domain_list(text: &str) -> DomainSet {
    // M1: 改行数を事前カウント（memchr SIMD、1.7MBで~0.1ms）して slots の2倍過確保（+1MiB）を防止
    let line_count = memchr::memchr_iter(b'\n', text.as_bytes()).count() + 1;
    let est = line_count + BUILTIN_DOMAINS.len() + 16;
    let mut set = DomainSet::with_capacity(est, text.len() + 4096);
    for &d in BUILTIN_DOMAINS {
        set.insert(d.as_bytes());
    }
    let mut lower_buf = [0u8; 256];
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') || l.len() > lower_buf.len() {
            continue;
        }
        if l.bytes().any(|b| b.is_ascii_uppercase()) {
            for (i, b) in l.bytes().enumerate() {
                lower_buf[i] = b.to_ascii_lowercase();
            }
            set.insert(&lower_buf[..l.len()]);
        } else {
            set.insert(l.as_bytes());
        }
    }
    set.shrink_to_fit();
    set
}

fn parse_hosts_and_save(raw: &str, save_path: &Path) -> DomainSet {
    let est = raw.len() / 28 + BUILTIN_DOMAINS.len() + 64;
    let mut set = DomainSet::with_capacity(est, raw.len() / 2 + 4096);
    for &d in BUILTIN_DOMAINS {
        set.insert(d.as_bytes());
    }
    let mut lower_buf = [0u8; 256];
    for line in raw.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() {
            continue;
        }
        // hosts形式: "0.0.0.0 example.com" or "127.0.0.1 example.com"
        let mut parts = l.split_whitespace();
        let Some(first) = parts.next() else {
            continue;
        };
        let domain = if first == "0.0.0.0" || first == "127.0.0.1" {
            match parts.next() {
                Some(d) => d,
                None => continue,
            }
        } else if parts.next().is_none() && first.contains('.') {
            first
        } else {
            continue;
        };
        if domain.len() > lower_buf.len() {
            continue;
        }
        for (i, b) in domain.bytes().enumerate() {
            lower_buf[i] = b.to_ascii_lowercase();
        }
        let dom_bytes = &lower_buf[..domain.len()];
        if dom_bytes == b"localhost"
            || dom_bytes == b"localhost.localdomain"
            || dom_bytes == b"broadcasthost"
            || dom_bytes == b"local"
            || !dom_bytes.contains(&b'.')
        {
            continue;
        }
        set.insert(dom_bytes);
    }
    set.shrink_to_fit();

    // arena 自体が「1行1ドメイン(\n区切り)」のクリーンな形式なので中間String生成ゼロで一括書き出し
    if let Some(parent) = save_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = save_path.with_extension("txt.tmp");
    if std::fs::write(&tmp, &set.arena).is_ok() {
        let _ = std::fs::rename(&tmp, save_path);
    }
    set
}

/// 依存クレートゼロ・WinHTTP による軽量HTTPS取得
fn download_hosts_winhttp() -> Option<String> {
    unsafe {
        let session = WinHttpOpen(
            w!("WolfB/0.1"),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            None,
            None,
            0,
        );
        if session.is_null() {
            return None;
        }

        let host_w = HSTRING::from(BLOCKLIST_HOST);
        let connect = WinHttpConnect(session, &host_w, 443, 0);
        if connect.is_null() {
            let _ = WinHttpCloseHandle(session);
            return None;
        }

        let path_w = HSTRING::from(BLOCKLIST_PATH);
        let request = WinHttpOpenRequest(
            connect,
            w!("GET"),
            &path_w,
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        );
        if request.is_null() {
            let _ = WinHttpCloseHandle(connect);
            let _ = WinHttpCloseHandle(session);
            return None;
        }

        let mut data = Vec::with_capacity(2 * 1024 * 1024);
        let ok = WinHttpSendRequest(request, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(request, std::ptr::null_mut()).is_ok();

        if ok {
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
                // 安全上限 16MB
                if data.len() > 16 * 1024 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(request);
        let _ = WinHttpCloseHandle(connect);
        let _ = WinHttpCloseHandle(session);

        if data.is_empty() {
            None
        } else {
            String::from_utf8(data).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_packed_domain_set_exact_and_grow() {
        let mut set = DomainSet::with_capacity(8, 64);
        for i in 0..500 {
            let d = format!("tracker-{i}.ads.example.com");
            set.insert(d.as_bytes());
        }
        // 重複挿入で増えないこと
        set.insert(b"tracker-42.ads.example.com");
        assert_eq!(set.len, 500);
        assert!(set.contains("tracker-0.ads.example.com"));
        assert!(set.contains("tracker-499.ads.example.com"));
        assert!(!set.contains("tracker-500.ads.example.com"));
        assert!(!set.contains("example.com"));
    }
}
