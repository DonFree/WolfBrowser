use rusqlite::{params, Connection};
use rustc_hash::FxHashMap;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::perf;

pub const WM_APP_INDEX_READY: u32 = WM_APP + 1;
/// 履歴の自動保持日数（これより古い history レコードはバックグラウンド起動時に自動削除・ブックマークは対象外）
pub const HISTORY_RETENTION_DAYS: i64 = 30;
const HISTORY_RETENTION_SECS: i64 = HISTORY_RETENTION_DAYS * 86_400;
// ホスト前方一致を採点済みの場合、残りの一致ボーナスは URL 前方一致が最大。
const URL_PREFIX_BONUS: f64 = 350.0;

#[inline]
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Debug)]
struct SuggestEntry {
    // 元の URL は検索マップと共有。ASCII 大文字を含む場合だけ検索用の別コピーを持つ。
    url: Arc<str>,
    url_lower: Option<Box<str>>,
    host: Range<usize>,
    title_lower: Box<str>,
    original_title: Option<Box<str>>,
    visit_count: i64,
    freq_ln: f64,
    last_visited_at: i64,
    is_bookmark: bool,
}

impl SuggestEntry {
    fn new(url: Arc<str>, title: &str, visits: i64, ts: i64, is_bookmark: bool) -> Self {
        let (title_lower, original_title) = Self::split_title(title);
        let url_lower = url
            .as_bytes()
            .iter()
            .any(u8::is_ascii_uppercase)
            .then(|| url.to_ascii_lowercase().into_boxed_str());
        Self {
            host: host_range(&url),
            url,
            url_lower,
            title_lower,
            original_title,
            visit_count: visits,
            freq_ln: (visits.max(1) as f64).ln_1p(),
            last_visited_at: ts,
            is_bookmark,
        }
    }

    fn search_url(&self) -> &str {
        self.url_lower.as_deref().unwrap_or(&self.url)
    }

    fn host_lower(&self) -> &str {
        &self.search_url()[self.host.clone()]
    }

    // 全件検索は小文字版を直接参照する。表記が異なる場合だけ表示用に原文を残す。
    fn split_title(title: &str) -> (Box<str>, Option<Box<str>>) {
        let lower = title.to_lowercase().into_boxed_str();
        let original = (lower.as_ref() != title).then(|| Box::from(title));
        (lower, original)
    }

    fn title(&self) -> &str {
        self.original_title.as_deref().unwrap_or(&self.title_lower)
    }

    fn set_title(&mut self, title: &str) {
        if self.title() != title {
            (self.title_lower, self.original_title) = Self::split_title(title);
        }
    }

    fn match_bonus(
        &self,
        q: &str,
        finder: &memchr::memmem::Finder<'_>,
        prefix_scored: bool,
    ) -> Option<f64> {
        // ホストは URL の一部。URL が不一致ならタイトルだけを検索する。
        let Some(pos) = finder.find(self.search_url().as_bytes()) else {
            return finder
                .find(self.title_lower.as_bytes())
                .map(|i| if i == 0 { 240.0 } else { 120.0 });
        };

        // スキーム等が先に一致する場合も、ホスト前方一致を最優先にする。
        if pos <= self.host.start && self.host_lower().starts_with(q) {
            return (!prefix_scored).then_some(500.0);
        }
        if pos == 0 {
            return Some(URL_PREFIX_BONUS);
        }
        let in_host = if pos < self.host.start {
            finder.find(self.host_lower().as_bytes()).is_some()
        } else {
            pos + q.len() <= self.host.end
        };
        if in_host {
            Some(280.0)
        } else if self.title_lower.starts_with(q) {
            Some(240.0)
        } else {
            Some(150.0)
        }
    }

    fn item(&self, score: f64) -> SuggestItem {
        SuggestItem {
            url: self.url.to_string(),
            title: self.title().to_string(),
            is_bookmark: self.is_bookmark,
            score,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SuggestItem {
    pub url: String,
    pub title: String,
    pub is_bookmark: bool,
    #[allow(dead_code)]
    pub score: f64,
}

#[derive(Debug, Clone)]
pub struct BookmarkEntry {
    pub url: String,
    pub title: String,
    pub folder: String,
    pub sort_order: i64,
    // entries は追記専用。検索時にURLのハッシュを再計算せず参照する。
    pub(crate) entry_idx: usize,
}

/// SPEC §7.2: メモリ上 Vec + 前方一致インデックスによる爆速 frecency サジェスト
pub struct SuggestIndex {
    entries: Vec<SuggestEntry>,
    url_to_idx: FxHashMap<Arc<str>, usize>,
    /// entries 内のインデックスを host_lower 昇順ソート（重複Stringを持たず省メモリ）
    host_prefix: Vec<usize>,
    /// フォルダ構造・並び順を保持したブックマーク一覧（左ペインツリー用）
    bookmark_tree: Vec<BookmarkEntry>,
}

impl SuggestIndex {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            url_to_idx: FxHashMap::default(),
            host_prefix: Vec::new(),
            bookmark_tree: Vec::new(),
        }
    }

    fn build_from_entries(
        entries: Vec<SuggestEntry>,
        url_to_idx: FxHashMap<Arc<str>, usize>,
        mut bookmark_tree: Vec<BookmarkEntry>,
    ) -> Self {
        let mut host_prefix = Vec::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            if !e.host.is_empty() {
                host_prefix.push(i);
            }
        }
        host_prefix.sort_unstable_by(|&a, &b| entries[a].host_lower().cmp(entries[b].host_lower()));
        bookmark_tree.sort_unstable_by(|a, b| a.sort_order.cmp(&b.sort_order));
        Self {
            entries,
            url_to_idx,
            host_prefix,
            bookmark_tree,
        }
    }

    pub fn bookmark_entries(&self) -> &[BookmarkEntry] {
        &self.bookmark_tree
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 訪問記録の差分更新（起動時以外の全件再構築なし）
    pub fn record_visit(&mut self, url: &str, title: &str, ts: i64) {
        self.upsert_visit(url, ts);
        if !title.is_empty() {
            self.update_title(url, title);
        }
    }

    pub fn upsert_visit(&mut self, url: &str, ts: i64) {
        if url.is_empty() || url == "about:blank" || url.starts_with("data:") {
            return;
        }
        if let Some(&idx) = self.url_to_idx.get(url) {
            let e = &mut self.entries[idx];
            e.visit_count += 1;
            e.freq_ln = (e.visit_count.max(1) as f64).ln_1p();
            e.last_visited_at = ts;
            return;
        }
        let idx = self.entries.len();
        let entry = SuggestEntry::new(url.into(), "", 1, ts, false);
        self.url_to_idx.insert(entry.url.clone(), idx);
        self.entries.push(entry);
        let key = self.entries[idx].host_lower();
        if !key.is_empty() {
            let pos = self
                .host_prefix
                .partition_point(|&i| self.entries[i].host_lower() < key);
            self.host_prefix.insert(pos, idx);
        }
    }

    pub fn update_title(&mut self, url: &str, title: &str) {
        if let Some(&idx) = self.url_to_idx.get(url) {
            self.entries[idx].set_title(title);
        }
    }

    pub fn set_bookmark(&mut self, url: &str, title: &str, bookmarked: bool, ts: i64) {
        if bookmarked && !self.url_to_idx.contains_key(url) {
            self.upsert_visit(url, ts);
        }
        let Some(&idx) = self.url_to_idx.get(url) else { return };
        if bookmarked {
            if let Some(bm) = self.bookmark_tree.iter_mut().find(|b| b.url == url) {
                if !title.is_empty() {
                    bm.title = title.to_string();
                }
            } else {
                let next_order = self
                    .bookmark_tree
                    .iter()
                    .map(|b| b.sort_order)
                    .max()
                    .unwrap_or(-1)
                    + 1;
                self.bookmark_tree.push(BookmarkEntry {
                    url: url.to_string(),
                    title: title.to_string(),
                    folder: String::new(),
                    sort_order: next_order,
                    entry_idx: idx,
                });
            }
        } else {
            self.bookmark_tree.retain(|b| b.url != url);
        }

        let e = &mut self.entries[idx];
        e.is_bookmark = bookmarked;
        if !title.is_empty() && e.title_lower.is_empty() {
            e.set_title(title);
        }
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.url_to_idx
            .get(url)
            .is_some_and(|&i| self.entries[i].is_bookmark)
    }

    pub fn bookmark_title(&self, url: &str) -> Option<&str> {
        self.bookmark_tree
            .iter()
            .find(|b| b.url == url)
            .map(|b| b.title.as_str())
    }

    pub fn rename_bookmark(&mut self, url: &str, new_title: &str) {
        if let Some(bm) = self.bookmark_tree.iter_mut().find(|b| b.url == url) {
            bm.title = new_title.to_string();
        }
        self.update_title(url, new_title);
    }

    pub fn rename_folder(&mut self, old_path: &str, new_path: &str) {
        let prefix = format!("{old_path}/");
        for bm in &mut self.bookmark_tree {
            if bm.folder == old_path {
                bm.folder = new_path.to_string();
            } else if let Some(rest) = bm.folder.strip_prefix(&prefix) {
                bm.folder = format!("{new_path}/{rest}");
            }
        }
    }

    /// フォルダ配下（サブフォルダ含む）のブックマーク件数を数える
    pub fn count_folder_bookmarks(&self, folder_path: &str) -> usize {
        if folder_path.is_empty() {
            return 0;
        }
        let prefix = format!("{folder_path}/");
        self.bookmark_tree
            .iter()
            .filter(|b| b.folder == folder_path || b.folder.starts_with(&prefix))
            .count()
    }

    /// フォルダ配下（サブフォルダ含む）の全ブックマークを削除し、削除件数を返す
    pub fn delete_folder(&mut self, folder_path: &str) -> usize {
        if folder_path.is_empty() {
            return 0;
        }
        let prefix = format!("{folder_path}/");
        let before = self.bookmark_tree.len();
        self.bookmark_tree.retain(|b| {
            let hit = b.folder == folder_path || b.folder.starts_with(&prefix);
            if hit {
                if let Some(&idx) = self.url_to_idx.get(b.url.as_str()) {
                    self.entries[idx].is_bookmark = false;
                }
            }
            !hit
        });
        before - self.bookmark_tree.len()
    }

    /// 左ペインのドラッグ＆ドロップ確定：bookmark_tree の並び順・フォルダを更新し、DB保存用の差分を返す
    pub fn apply_bookmark_tree_order(
        &mut self,
        new_tree: Vec<BookmarkEntry>,
    ) -> Vec<(String, String, i64)> {
        let mut old_state: FxHashMap<&str, (&str, i64)> = FxHashMap::default();
        old_state.reserve(self.bookmark_tree.len());
        for b in &self.bookmark_tree {
            old_state.insert(&b.url, (&b.folder, b.sort_order));
        }
        let mut updates = Vec::new();
        let mut normalized = new_tree;
        for (i, b) in normalized.iter_mut().enumerate() {
            let new_ord = i as i64;
            b.sort_order = new_ord;
            let changed = match old_state.get(b.url.as_str()) {
                Some(&(of, oo)) => of != b.folder || oo != new_ord,
                None => true,
            };
            if changed {
                updates.push((b.url.clone(), b.folder.clone(), new_ord));
            }
        }
        self.bookmark_tree = normalized;
        updates
    }

    /// 最近の履歴上位 limit 件（履歴パネル用：select_nth_unstable_by で O(N + k log k)）
    pub fn recent_history(&self, limit: usize) -> Vec<SuggestItem> {
        Self::latest_items(self.entries.iter().collect(), limit)
    }

    fn latest_items(mut refs: Vec<&SuggestEntry>, limit: usize) -> Vec<SuggestItem> {
        if limit > 0 && refs.len() > limit {
            refs.select_nth_unstable_by(limit, |a, b| b.last_visited_at.cmp(&a.last_visited_at));
            refs.truncate(limit);
        }
        refs.sort_unstable_by(|a, b| b.last_visited_at.cmp(&a.last_visited_at));
        refs.into_iter()
            .map(|e| e.item(e.last_visited_at as f64))
            .collect()
    }

    /// 履歴／ブックマークパネル用の高速インメモリ検索（空白区切りAND検索・最新順・limit件上限）
    pub fn search_panel_items(
        &self,
        raw_query: &str,
        bookmarks_only: bool,
        limit: usize,
    ) -> Vec<SuggestItem> {
        let terms: Vec<String> = raw_query
            .split(|c: char| c.is_whitespace() || c == '\u{3000}')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_lowercase())
            .collect();

        if terms.is_empty() && !bookmarks_only {
            return self.recent_history(limit);
        }

        let finders: Vec<memchr::memmem::Finder<'_>> = terms
            .iter()
            .map(|t| memchr::memmem::Finder::new(t.as_bytes()))
            .collect();

        if bookmarks_only {
            // 履歴全件の走査を避け、表示する別名とURLを検索する。
            let mut matches: Vec<_> = self.bookmark_tree.iter().filter_map(|bm| {
                let e = &self.entries[bm.entry_idx];
                let title = if bm.title.is_empty() { e.title() } else { &bm.title };
                if !finders.is_empty() {
                    let alias;
                    let lower = if title == e.title() {
                        &*e.title_lower
                    } else {
                        alias = title.to_lowercase();
                        &alias
                    };
                    if !finders.iter().all(|f| f.find(lower.as_bytes()).is_some()
                        || f.find(e.search_url().as_bytes()).is_some()) {
                        return None;
                    }
                }
                Some((e, title))
            }).collect();
            matches.sort_unstable_by_key(|(e, _)| std::cmp::Reverse(e.last_visited_at));
            if !terms.is_empty() && limit > 0 {
                matches.truncate(limit);
            }
            return matches.into_iter().map(|(e, title)| SuggestItem {
                url: e.url.to_string(),
                title: title.to_string(),
                is_bookmark: true,
                score: e.last_visited_at as f64,
            }).collect();
        }

        let refs = self
            .entries
            .iter()
            .filter(|e| {
                finders.iter().all(|f| {
                    f.find(e.title_lower.as_bytes()).is_some()
                        || f.find(e.search_url().as_bytes()).is_some()
                })
            })
            .collect();
        Self::latest_items(refs, limit)
    }

    /// SPEC §7.2: frecency 上位8件（目標：1万件時 5ms 以内）
    pub fn query(&self, raw_query: &str, limit: usize) -> Vec<SuggestItem> {
        if limit == 0 {
            return Vec::new();
        }
        let t0 = if perf::is_enabled() {
            Some(Instant::now())
        } else {
            None
        };
        let q = raw_query.trim().to_lowercase();
        let now = now_unix();
        let mut top: Vec<(usize, f64)> = Vec::with_capacity(limit + 1);

        if q.is_empty() {
            for (idx, e) in self.entries.iter().enumerate() {
                let s = frecency_score(e, now, 0.0);
                insert_top(&mut top, idx, s, limit);
            }
        } else {
            let is_ascii_single = q.is_ascii() && !q.contains(' ');

            // 1. まず前方一致インデックス（host_lower）を二分探索して最優先候補を高速収集
            if is_ascii_single {
                let start = self
                    .host_prefix
                    .partition_point(|&idx| self.entries[idx].host_lower() < q.as_str());
                // 同じ接頭辞を持つホストは連続する。一致の終端も二分探索し、
                // 大量にヒットしても各 URL のホストを読み直さずに採点する。
                let tail = &self.host_prefix[start..];
                let count =
                    tail.partition_point(|&idx| self.entries[idx].host_lower().starts_with(&q));
                for &idx in &tail[..count] {
                    let s = frecency_score(&self.entries[idx], now, 500.0);
                    insert_top(&mut top, idx, s, limit);
                }
            }

            // 2. 前方一致だけで十分埋まらなかった、または部分一致/タイトル一致を補完
            // H4: memchr::memmem::Finder をクエリ単位で1回構築し SIMD 高速部分一致検索
            if top.len() < limit || self.entries.len() <= 25_000 {
                let finder = memchr::memmem::Finder::new(q.as_bytes());
                // 既に上位が埋まっていれば、最大点でも最下位を超えない行は検索不要。
                // insert_top は同点を入れ替えず、以降の最下位点は下がらない。
                let cutoff = (is_ascii_single && top.len() == limit).then(|| top[limit - 1].1);
                for (idx, e) in self.entries.iter().enumerate() {
                    if cutoff.is_some_and(|min| frecency_score(e, now, URL_PREFIX_BONUS) <= min) {
                        continue;
                    }
                    let Some(bonus) = e.match_bonus(&q, &finder, is_ascii_single) else {
                        continue;
                    };
                    let s = frecency_score(e, now, bonus);
                    insert_top(&mut top, idx, s, limit);
                }
            }
        }

        let result = top
            .into_iter()
            .map(|(idx, score)| self.entries[idx].item(score))
            .collect();

        if let Some(start) = t0 {
            perf::record_suggest(start.elapsed().as_secs_f64() * 1_000_000.0, q.len());
        }
        result
    }
}

#[inline]
fn frecency_score(e: &SuggestEntry, now: i64, match_bonus: f64) -> f64 {
    let age = (now - e.last_visited_at).max(0);
    let recency = if age < 3600 {
        100.0
    } else if age < 86_400 {
        70.0
    } else if age < 86_400 * 7 {
        50.0
    } else if age < 86_400 * 30 {
        30.0
    } else {
        10.0
    };
    let bm = if e.is_bookmark { 150.0 } else { 0.0 };
    match_bonus + bm + e.freq_ln * recency
}

#[inline]
fn insert_top(top: &mut Vec<(usize, f64)>, idx: usize, score: f64, limit: usize) {
    // 各候補は一度だけ採点されるため、既存の上位候補を重複チェックする必要はない。
    if top.len() >= limit && score <= top[limit - 1].1 {
        return;
    }

    let insert_pos = top
        .iter()
        .position(|&(_, s)| score > s)
        .unwrap_or(top.len());
    top.insert(insert_pos, (idx, score));
    if top.len() > limit {
        top.pop();
    }
}

pub fn extract_host_lower(url: &str) -> String {
    url[host_range(url)].to_ascii_lowercase()
}

// ASCII 小文字化はバイト長を変えない。www. の判定は従来どおり元の URL で行う。
fn host_range(url: &str) -> Range<usize> {
    let after_scheme = url
        .find("://")
        .map(|i| &url[i + 3..])
        .unwrap_or(url);
    let host_port = after_scheme.split(['/', '?', '#']).next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        host_port
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let start = url.len() - after_scheme.len();
    let skip = if host.starts_with("www.") { 4 } else { 0 };
    start + skip..start + host.len()
}

#[derive(Clone)]
enum DbCommand {
    RecordVisit { url: String, title: String, ts: i64 },
    UpdateTitle { url: String, title: String },
    SetBookmark { url: String, title: String, bookmarked: bool, ts: i64 },
    RenameBookmark { url: String, title: String },
    RenameFolder { old_path: String, new_path: String },
    DeleteFolder { folder_path: String },
    ReorderBookmarks { updates: Vec<(String, String, i64)> },
}

/// SPEC §4.1 #4 / §8: SQLite WAL ワーカースレッド（起動を1msも待たせない）
pub struct StorageHandle {
    tx: Sender<DbCommand>,
    ready_rx: Receiver<SuggestIndex>,
    pending: Option<Vec<DbCommand>>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl StorageHandle {
    pub fn spawn(db_path: PathBuf, notify_hwnd: isize) -> Self {
        let (tx, rx) = mpsc::channel::<DbCommand>();
        let (ready_tx, ready_rx) = mpsc::channel::<SuggestIndex>();

        let worker = std::thread::Builder::new()
            .name("wolfb-db".to_string())
            .spawn(move || {
                let conn = match open_db(&db_path) {
                    Ok(c) => c,
                    Err(_) => return,
                };

                // 30日より古い履歴をバックグラウンドで自動削除（ブックマークは対象外・起動速度への影響ゼロ）
                let cutoff = now_unix().saturating_sub(HISTORY_RETENTION_SECS);
                let _ = prune_old_history(&conn, cutoff);

                // 初回インデックス構築をワーカースレッドで完了させてUIスレッドへ通知
                let index = load_suggest_index(&conn);
                let _ = ready_tx.send(index);
                if notify_hwnd != 0 {
                    unsafe {
                        let _ = PostMessageW(
                            Some(HWND(notify_hwnd as *mut _)),
                            WM_APP_INDEX_READY,
                            WPARAM(0),
                            LPARAM(0),
                        );
                    }
                }

                // 以降は書き込みコマンドを非同期処理（L4: prepare_cached でステートメント再コンパイル回避）
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        DbCommand::RecordVisit { url, title, ts } => {
                            if let Ok(mut stmt) = conn.prepare_cached(
                                "INSERT INTO history (url, title, visit_count, last_visited_at)
                                 VALUES (?1, ?3, 1, ?2)
                                 ON CONFLICT(url) DO UPDATE SET
                                   title = COALESCE(NULLIF(excluded.title, ''), history.title),
                                   visit_count = visit_count + 1,
                                   last_visited_at = excluded.last_visited_at",
                            ) {
                                let _ = stmt.execute(params![url, ts, title]);
                            }
                        }
                        DbCommand::UpdateTitle { url, title } => {
                            if let Ok(mut stmt) = conn
                                .prepare_cached("UPDATE history SET title = ?2 WHERE url = ?1")
                            {
                                let _ = stmt.execute(params![url, title]);
                            }
                        }
                        DbCommand::SetBookmark {
                            url,
                            title,
                            bookmarked,
                            ts,
                        } => {
                            if bookmarked {
                                if let Ok(mut stmt) = conn.prepare_cached(
                                    "INSERT INTO bookmarks (url, title, created_at, sort_order)
                                     VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort_order), -1) + 1 FROM bookmarks))
                                     ON CONFLICT(url) DO UPDATE SET title = excluded.title",
                                ) {
                                    let _ = stmt.execute(params![url, title, ts]);
                                }
                            } else if let Ok(mut stmt) =
                                conn.prepare_cached("DELETE FROM bookmarks WHERE url = ?1")
                            {
                                let _ = stmt.execute(params![url]);
                            }
                        }
                        DbCommand::RenameBookmark { url, title } => {
                            if let Ok(mut stmt) = conn
                                .prepare_cached("UPDATE bookmarks SET title = ?2 WHERE url = ?1")
                            {
                                let _ = stmt.execute(params![url, title]);
                            }
                        }
                        DbCommand::RenameFolder { old_path, new_path } => {
                            let prefix = format!("{old_path}/");
                            if let Ok(mut stmt) = conn.prepare_cached(
                                "UPDATE bookmarks
                                 SET folder = CASE
                                     WHEN folder = ?1 THEN ?2
                                     ELSE ?2 || substr(folder, length(?1) + 1)
                                 END
                                 WHERE folder = ?1 OR substr(folder, 1, length(?3)) = ?3",
                            ) {
                                let _ = stmt.execute(params![old_path, new_path, prefix]);
                            }
                        }
                        DbCommand::DeleteFolder { folder_path } => {
                            let _ = delete_folder_in_db(&conn, &folder_path);
                        }
                        DbCommand::ReorderBookmarks { updates } => {
                            let _ = reorder_bookmarks_in_db(&conn, &updates);
                        }
                    }
                }
            })
            .ok();

        Self { tx, ready_rx, pending: Some(Vec::new()), worker }
    }

    // DB読込中の操作はスナップショットに含まれない。UI側だけに一度反映する。
    fn send_change(&mut self, change: DbCommand) {
        if let Some(pending) = &mut self.pending {
            pending.push(change.clone());
        }
        if self.tx.send(change).is_err() {
            self.pending = None;
        }
    }

    pub fn try_take_index(&mut self) -> Option<SuggestIndex> {
        let mut index = self.ready_rx.try_recv().ok()?;
        for change in self.pending.take().unwrap_or_default() {
            match change {
                DbCommand::RecordVisit { url, title, ts } => index.record_visit(&url, &title, ts),
                DbCommand::UpdateTitle { url, title } => index.update_title(&url, &title),
                DbCommand::SetBookmark { url, title, bookmarked, ts } => {
                    index.set_bookmark(&url, &title, bookmarked, ts);
                }
                _ => unreachable!("only startup edits are buffered"),
            }
        }
        Some(index)
    }

    pub fn record_visit(&mut self, url: String, title: String, ts: i64) {
        if url.is_empty() || url == "about:blank" || url.starts_with("data:") {
            return;
        }
        self.send_change(DbCommand::RecordVisit { url, title, ts });
    }

    pub fn update_title(&mut self, url: String, title: String) {
        if url.is_empty() || url == "about:blank" || title.is_empty() {
            return;
        }
        self.send_change(DbCommand::UpdateTitle { url, title });
    }

    pub fn set_bookmark(&mut self, url: String, title: String, bookmarked: bool, ts: i64) {
        if url.is_empty() || url == "about:blank" {
            return;
        }
        self.send_change(DbCommand::SetBookmark {
            url,
            title,
            bookmarked,
            ts,
        });
    }

    pub fn rename_bookmark(&self, url: String, title: String) {
        if url.is_empty() {
            return;
        }
        let _ = self.tx.send(DbCommand::RenameBookmark { url, title });
    }

    pub fn rename_folder(&self, old_path: String, new_path: String) {
        if old_path.is_empty() || new_path.is_empty() || old_path == new_path {
            return;
        }
        let _ = self
            .tx
            .send(DbCommand::RenameFolder { old_path, new_path });
    }

    pub fn delete_folder(&self, folder_path: String) {
        if folder_path.is_empty() {
            return;
        }
        let _ = self.tx.send(DbCommand::DeleteFolder { folder_path });
    }

    pub fn reorder_bookmarks(&self, updates: Vec<(String, String, i64)>) {
        if updates.is_empty() {
            return;
        }
        let _ = self.tx.send(DbCommand::ReorderBookmarks { updates });
    }

    pub fn finish(self) {
        drop(self.tx);
        if let Some(worker) = self.worker {
            let _ = worker.join();
        }
    }
}

fn reorder_bookmarks_in_db(conn: &Connection, updates: &[(String, String, i64)]) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    {
        let mut stmt = tx.prepare_cached(
            "UPDATE bookmarks SET folder = ?2, sort_order = ?3 WHERE url = ?1",
        )?;
        for (url, folder, sort_order) in updates {
            stmt.execute(params![url, folder, sort_order])?;
        }
    }
    tx.commit()
}

pub fn open_db(path: &PathBuf) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA temp_store = MEMORY;
         CREATE TABLE IF NOT EXISTS history (
             url TEXT PRIMARY KEY,
             title TEXT NOT NULL DEFAULT '',
             visit_count INTEGER NOT NULL DEFAULT 1,
             last_visited_at INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS bookmarks (
             url TEXT PRIMARY KEY,
             title TEXT NOT NULL DEFAULT '',
             created_at INTEGER NOT NULL,
             folder TEXT NOT NULL DEFAULT '',
             sort_order INTEGER NOT NULL DEFAULT 0
         );",
    )?;
    // user_version で初回のみマイグレーション（毎起動時の不要なALTER TABLE回避）
    let ver: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap_or(0);
    if ver < 2 {
        let _ = conn.execute("ALTER TABLE bookmarks ADD COLUMN folder TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE bookmarks ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0", []);
        let _ = conn.execute_batch("PRAGMA user_version = 2;");
    }
    Ok(conn)
}

pub fn delete_folder_in_db(conn: &Connection, folder_path: &str) -> rusqlite::Result<usize> {
    if folder_path.is_empty() {
        return Ok(0);
    }
    let prefix = format!("{folder_path}/");
    conn.execute(
        "DELETE FROM bookmarks WHERE folder = ?1 OR substr(folder, 1, length(?2)) = ?2",
        params![folder_path, prefix],
    )
}

pub fn prune_old_history(conn: &Connection, cutoff_ts: i64) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM history WHERE last_visited_at < ?1",
        params![cutoff_ts],
    )
}

fn load_suggest_index(conn: &Connection) -> SuggestIndex {
    let mut entries: Vec<SuggestEntry> = Vec::new();
    let mut seen: FxHashMap<Arc<str>, usize> = FxHashMap::default();
    let mut bookmark_tree: Vec<BookmarkEntry> = Vec::new();

    if let Ok(mut stmt) =
        conn.prepare("SELECT url, title, visit_count, last_visited_at FROM history")
    {
        if let Ok(rows) = stmt.query_map([], |r| {
            // SQLite の行を借りたまま検索用タイトルを作り、原文の不要なコピーを避ける。
            let value = r.get_ref(1)?;
            let title = value.as_str().map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(1, value.data_type(), Box::new(err))
            })?;
            Ok(SuggestEntry::new(r.get(0)?, title, r.get(2)?, r.get(3)?, false))
        }) {
            for entry in rows.flatten() {
                seen.insert(entry.url.clone(), entries.len());
                entries.push(entry);
            }
        }
    }

    if let Ok(mut stmt) =
        conn.prepare("SELECT url, title, created_at, folder, sort_order FROM bookmarks ORDER BY sort_order ASC, created_at DESC")
    {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        }) {
            for row in rows.flatten() {
                let (url, title, created_at, folder, sort_order) = row;
                let entry_idx = if let Some(&idx) = seen.get(url.as_str()) {
                    entries[idx].is_bookmark = true;
                    if entries[idx].title_lower.is_empty() && !title.is_empty() {
                        entries[idx].set_title(&title);
                    }
                    idx
                } else {
                    let entry = SuggestEntry::new(url.as_str().into(), &title, 1, created_at, true);
                    seen.insert(entry.url.clone(), entries.len());
                    entries.push(entry);
                    entries.len() - 1
                };
                bookmark_tree.push(BookmarkEntry {
                    entry_idx,
                    url,
                    title,
                    folder,
                    sort_order,
                });
            }
        }
    }

    // M2: 構築済みの seen マップをそのまま move して URL 全件再クローンを回避
    SuggestIndex::build_from_entries(entries, seen, bookmark_tree)
}

/// Phase 3 受け入れ検証用: 指定件数のテスト履歴DB生成 & サジェスト速度計測
pub fn run_suggest_benchmark(db_path: &PathBuf, count: usize) -> String {
    let mut conn = match open_db(db_path) {
        Ok(c) => c,
        Err(e) => return format!("db_open_error: {e}"),
    };
    let now = now_unix();

    let t_insert = Instant::now();
    if let Ok(tx) = conn.transaction() {
        let _ = tx.execute("DELETE FROM history", []);
        let domains = [
            "github.com",
            "docs.rs",
            "rust-lang.org",
            "news.ycombinator.com",
            "developer.mozilla.org",
            "stackoverflow.com",
            "en.wikipedia.org",
            "google.com",
            "youtube.com",
            "reddit.com",
        ];
        if let Ok(mut stmt) = tx.prepare(
            "INSERT INTO history (url, title, visit_count, last_visited_at) VALUES (?1, ?2, ?3, ?4)",
        ) {
            for i in 0..count {
                let dom = domains[i % domains.len()];
                let url = format!("https://{dom}/article/{i}/speed-test-page");
                let title = format!("Article #{i} on {dom} - Fast Browser Guide");
                let visits = ((i % 25) + 1) as i64;
                let ts = now - ((i as i64) * 37);
                let _ = stmt.execute(params![url, title, visits, ts]);
            }
        }
        let _ = tx.commit();
    }
    let insert_ms = t_insert.elapsed().as_secs_f64() * 1000.0;

    let t_load = Instant::now();
    let idx = load_suggest_index(&conn);
    let load_ms = t_load.elapsed().as_secs_f64() * 1000.0;

    let queries = ["git", "rust", "docs", "speed", "article #999", "wiki", "z"];
    let mut max_us = 0.0f64;
    let mut sum_us = 0.0f64;
    let mut lines = vec![format!(
        "entries={}, insert_ms={:.2}, bg_index_load_ms={:.2}",
        idx.len(),
        insert_ms,
        load_ms
    )];

    for q in &queries {
        let t0 = Instant::now();
        let res = idx.query(q, 8);
        let us = t0.elapsed().as_secs_f64() * 1_000_000.0;
        max_us = max_us.max(us);
        sum_us += us;
        lines.push(format!(
            "query={q:?} hits={} elapsed_us={us:.1} ({:.3}ms)",
            res.len(),
            us / 1000.0
        ));
    }
    let avg_us = sum_us / queries.len() as f64;
    lines.push(format!(
        "SUMMARY avg_us={avg_us:.1} ({:.3}ms) max_us={max_us:.1} ({:.3}ms)",
        avg_us / 1000.0,
        max_us / 1000.0
    ));
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_changes_survive_index_load_and_shutdown() {
        let path = std::env::temp_dir().join(format!("wolfb-{}-pending.db", std::process::id()));
        let url = "https://example.test/";
        let mut db = StorageHandle::spawn(path.clone(), 0);
        db.record_visit(url.into(), "First".into(), now_unix());
        db.set_bookmark(url.into(), "My Link".into(), true, now_unix());
        db.update_title(url.into(), "Updated".into());
        db.set_bookmark("https://second.test/".into(), "Second".into(), true, now_unix());
        let start = Instant::now();
        let index = loop {
            if let Some(index) = db.try_take_index() {
                break index;
            }
            assert!(start.elapsed().as_secs() < 5);
            std::thread::sleep(std::time::Duration::from_millis(2));
        };
        assert!(db.try_take_index().is_none());
        db.finish();
        let conn = open_db(&path).unwrap();
        for idx in [index, load_suggest_index(&conn)] {
            assert_eq!(idx.entries[idx.url_to_idx[url]].visit_count, 1);
            assert_eq!(idx.bookmark_entries()[0].url, url);
            assert_eq!(idx.search_panel_items("my example", true, 1)[0].title, "My Link");
            assert_eq!(idx.search_panel_items("updated", false, 1)[0].title, "Updated");
        }
        drop(conn);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn failed_reorder_rolls_back_the_whole_move() {
        let conn = init_mem_db();
        conn.execute_batch(
            "INSERT INTO bookmarks VALUES ('a','A',1,'',0), ('b','B',2,'',1);
             CREATE TRIGGER reject_move BEFORE UPDATE ON bookmarks WHEN OLD.url = 'b'
             BEGIN SELECT RAISE(ABORT, 'rejected'); END;",
        ).unwrap();
        let updates = [("a".into(), "X".into(), 1), ("b".into(), "X".into(), 0)];
        assert!(reorder_bookmarks_in_db(&conn, &updates).is_err());
        assert!(load_suggest_index(&conn).bookmark_entries().iter().all(|b| b.folder.is_empty()));
    }

    fn init_mem_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE history (
                 url TEXT PRIMARY KEY,
                 title TEXT NOT NULL DEFAULT '',
                 visit_count INTEGER NOT NULL DEFAULT 1,
                 last_visited_at INTEGER NOT NULL
             );
             CREATE TABLE bookmarks (
                 url TEXT PRIMARY KEY,
                 title TEXT NOT NULL DEFAULT '',
                 created_at INTEGER NOT NULL,
                 folder TEXT NOT NULL DEFAULT '',
                 sort_order INTEGER NOT NULL DEFAULT 0
             );",
        )
        .unwrap();
        conn
    }

    #[test]
    fn test_prune_old_history_keeps_recent_and_bookmarks() {
        let conn = init_mem_db();
        let now = 2_000_000_000i64;
        let cutoff = now - HISTORY_RETENTION_SECS;

        // 31日前の履歴（削除されるべき）
        conn.execute(
            "INSERT INTO history (url, title, visit_count, last_visited_at) VALUES (?1, ?2, 1, ?3)",
            params!["https://old.example.com", "Old Page", cutoff - 86_400],
        )
        .unwrap();
        // 5日前の履歴（残るべき）
        conn.execute(
            "INSERT INTO history (url, title, visit_count, last_visited_at) VALUES (?1, ?2, 2, ?3)",
            params!["https://recent.example.com", "Recent Page", now - 5 * 86_400],
        )
        .unwrap();
        // 60日前のブックマーク（history 削除の影響を受けず必ず残るべき）
        conn.execute(
            "INSERT INTO bookmarks (url, title, created_at, folder, sort_order) VALUES (?1, ?2, ?3, '', 0)",
            params!["https://old-bm.example.com", "Old Bookmark", cutoff - 30 * 86_400],
        )
        .unwrap();

        let deleted = prune_old_history(&conn, cutoff).unwrap();
        assert_eq!(deleted, 1);

        let idx = load_suggest_index(&conn);
        let hist = idx.recent_history(50);
        assert!(hist.iter().all(|i| i.url != "https://old.example.com"));
        assert!(hist.iter().any(|i| i.url == "https://recent.example.com"));
        let bms = idx.search_panel_items("", true, 0);
        assert_eq!(bms.len(), 1);
        assert_eq!(bms[0].url, "https://old-bm.example.com");
    }

    #[test]
    fn title_copy_tracks_unicode_case_changes() {
        let url = "https://example.test/";
        let mut idx = SuggestIndex::new();
        idx.upsert_visit(url, 1);
        for (title, needs_copy, query) in [
            ("日本語 🦀 guide", false, "GUIDE"),
            ("İstanbul ΟΣ", true, "İSTANBUL"),
            ("日本語だけ", false, "だけ"),
        ] {
            idx.update_title(url, title);
            assert_eq!(idx.entries[0].original_title.is_some(), needs_copy);
            assert_eq!(idx.query(query, 1)[0].title, title);
            assert_eq!(idx.search_panel_items(query, false, 1)[0].title, title);
        }
        idx.update_title(url, "");
        assert!(idx.query("だけ", 1).is_empty());
    }

    #[test]
    fn suggest_preserves_match_priority_and_skips_duplicate_prefixes() {
        let mut idx = SuggestIndex::new();
        let url = "https://www.HTTPs-test.example:443/Path/Guide";
        idx.upsert_visit(url, 1);
        idx.update_title(url, "Guide 日本語");
        let base = idx.query("", 8)[0].score;
        for (query, bonus) in [
            ("https", 500.0), // スキームとホストが両方一致
            ("https://", 350.0),
            ("test", 280.0),
            ("Guide", 240.0),
            ("path", 150.0),
            ("日本語", 120.0),
        ] {
            let hits = idx.query(query, 8);
            assert_eq!(hits.len(), 1, "{query}");
            assert_eq!(hits[0].url, url);
            assert_eq!(hits[0].score, base + bonus, "{query}");
        }
        assert!(idx.query("https", 0).is_empty());
        assert_eq!(idx.search_panel_items("PATH 日本語", false, 5)[0].url, url);
    }

    #[test]
    fn full_prefix_results_keep_ties_and_allow_stronger_url_matches() {
        let mut idx = SuggestIndex::new();
        let host = "https://http.test/";
        let other = "https://other.test/";
        let now = now_unix();
        idx.upsert_visit(other, now);
        idx.upsert_visit(host, now);
        idx.set_bookmark(other, "other", true, now);
        // URL 前方一致 + ブックマークはホスト前方一致と同点。先に採点したホストを残す。
        assert_eq!(idx.query("http", 1)[0].url, host);
        idx.upsert_visit(other, now);
        assert_eq!(idx.query("http", 1)[0].url, other);
        idx.set_bookmark(other, "", false, now);
        assert_eq!(idx.query("http", 1)[0].url, host);
    }

    #[test]
    fn loaded_bookmarks_preserve_titles_and_tree_order() {
        let conn = init_mem_db();
        conn.execute_batch(
            "INSERT INTO history VALUES ('https://a.test', '', 2, 1), ('https://b.test', '履歴', 3, 2);
             INSERT INTO bookmarks VALUES ('https://a.test', 'Title A', 1, 'f', 2),
                                          ('https://b.test', '別名', 2, 'f', 1),
                                          ('https://c.test', 'Title C', 3, '', 0);",
        ).unwrap();
        let idx = load_suggest_index(&conn);
        assert_eq!(idx.len(), 3);
        let tree = idx.bookmark_entries();
        assert_eq!(tree[0].url, "https://c.test");
        assert_eq!(tree[1].title, "別名");
        assert_eq!(tree[2].folder, "f");
        for (q, title) in [("a.test", "Title A"), ("b.test", "履歴"), ("c.test", "Title C")] {
            let hits = idx.query(q, 1);
            assert!(hits[0].is_bookmark);
            assert_eq!(hits[0].title, title);
        }
    }

    #[test]
    fn suggest_keeps_distinct_paths_and_stable_ties_after_updates() {
        let mut idx = SuggestIndex::new();
        let a = "https://例.jp/Abc";
        let b = "https://例.jp/abc";
        for url in [a, b] {
            idx.upsert_visit(url, 1);
        }
        let results = idx.query("例", 8);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].url, a);
        assert_eq!(results[1].url, b);
        idx.set_bookmark(b, "Rust", true, 1);
        idx.rename_bookmark(b, "New Title");
        assert!(idx.query("rust", 8).is_empty());
        assert_eq!(idx.query("new", 8)[0].url, b);
        assert_eq!(idx.query("ABC", 1)[0].url, b);
    }

    #[test]
    fn test_search_panel_items_multi_keyword_and_sort() {
        let mut idx = SuggestIndex::new();
        idx.upsert_visit("https://github.com/rust-lang/rust", 100);
        idx.update_title("https://github.com/rust-lang/rust", "Rust Compiler Repo");
        idx.upsert_visit("https://docs.rs/rusqlite", 300);
        idx.update_title("https://docs.rs/rusqlite", "rusqlite Rust Docs");
        idx.upsert_visit("https://news.ycombinator.com", 200);
        idx.update_title("https://news.ycombinator.com", "Hacker News");
        idx.set_bookmark("https://docs.rs/rusqlite", "rusqlite Rust Docs", true, 300);

        // 単一キーワード（最新順）
        let res = idx.search_panel_items("rust", false, 200);
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].url, "https://docs.rs/rusqlite");
        assert_eq!(res[1].url, "https://github.com/rust-lang/rust");

        // 全角・半角スペース混在の複数キーワード AND 検索
        let res2 = idx.search_panel_items("github\u{3000}compiler", false, 200);
        assert_eq!(res2.len(), 1);
        assert_eq!(res2[0].url, "https://github.com/rust-lang/rust");

        // ブックマーク限定検索
        let res3 = idx.search_panel_items("rust", true, 200);
        assert_eq!(res3.len(), 1);
        assert_eq!(res3[0].url, "https://docs.rs/rusqlite");
    }

    #[test]
    fn test_delete_folder_recursive_in_db_and_index() {
        let conn = init_mem_db();
        let rows = [
            ("https://a1.example.com", "A1", "Work", 0),
            ("https://a2.example.com", "A2", "Work/Sub", 1),
            ("https://ab.example.com", "AB", "Work2", 2),
            ("https://root.example.com", "Root", "", 3),
        ];
        for (url, title, folder, ord) in rows {
            conn.execute(
                "INSERT INTO bookmarks (url, title, created_at, folder, sort_order) VALUES (?1, ?2, 100, ?3, ?4)",
                params![url, title, folder, ord],
            )
            .unwrap();
        }

        let mut idx = load_suggest_index(&conn);
        assert_eq!(idx.count_folder_bookmarks("Work"), 2);
        assert_eq!(idx.delete_folder("Work"), 2);
        assert!(!idx.is_bookmarked("https://a1.example.com"));
        assert!(!idx.is_bookmarked("https://a2.example.com"));
        // 類似接頭辞フォルダ "Work2" とルートブックマークは残る
        assert!(idx.is_bookmarked("https://ab.example.com"));
        assert!(idx.is_bookmarked("https://root.example.com"));

        let db_del = delete_folder_in_db(&conn, "Work").unwrap();
        assert_eq!(db_del, 2);
        let reloaded = load_suggest_index(&conn);
        assert_eq!(reloaded.bookmark_entries().len(), 2);
        assert!(reloaded.is_bookmarked("https://ab.example.com"));
        assert!(reloaded.is_bookmarked("https://root.example.com"));
    }
}
