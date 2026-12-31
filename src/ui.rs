mod bench;
mod resources;
mod touchpad;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::Instant;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2Environment, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC,
};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW,
    EndPaint, FillRect, InvalidateRect, LineTo, MoveToEx, ScreenToClient, SelectObject, SetBkMode,
    SetTextColor, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH,
    DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, FF_SWISS, FW_NORMAL,
    HBRUSH, HFONT, HPEN, OUT_DEFAULT_PRECIS, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData, COPYDATASTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_ESCAPE, VK_MENU, VK_RETURN, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyMenu, DestroyWindow, DispatchMessageW, FindWindowW, GetClientRect, GetCursorPos,
    GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, KillTimer, LoadCursorW, LoadImageW, MessageBoxW, PostQuitMessage,
    PostMessageW, RegisterClassExW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
    SetWindowPos,
    SetWindowTextW, ShowWindow, TrackPopupMenu, TranslateMessage, BN_CLICKED, BS_DEFPUSHBUTTON,
    BS_PUSHBUTTON, CREATESTRUCTW, CW_USEDEFAULT, EN_CHANGE, EN_KILLFOCUS, ES_AUTOHSCROLL,
    ES_PASSWORD, GWLP_USERDATA, HICON, HMENU, HWND_TOPMOST, IDC_ARROW, IDC_SIZEWE, IDYES,
    IMAGE_ICON, LBN_DBLCLK, LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LB_ADDSTRING, LB_GETCURSEL,
    LB_INITSTORAGE, LB_RESETCONTENT, LB_SETCURSEL, LR_DEFAULTCOLOR, MA_NOACTIVATE, MB_DEFBUTTON2,
    MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_YESNO, MF_SEPARATOR, MF_STRING, MSG,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWMAXIMIZED,
    SW_SHOWNOACTIVATE, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_TOPALIGN, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_COPYDATA, WM_CREATE, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_ACTIVATE, WM_INPUT, WM_INPUT_DEVICE_CHANGE, WM_MBUTTONDOWN,
    WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_MOVE, WM_NCCREATE, WM_PAINT, WM_RBUTTONDOWN,
    WM_SETCURSOR, WM_SETFONT, WM_SETREDRAW, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION,
    WS_CHILD,
    WS_CLIPCHILDREN,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_MAXIMIZE, WS_OVERLAPPED, WS_OVERLAPPEDWINDOW, WS_POPUP,
    WS_SYSMENU, WS_TABSTOP, WS_THICKFRAME, WS_VISIBLE, WS_VSCROLL,
};

use crate::adblock::AdBlocker;
use crate::config::{resolve_omnibox_input, AppPaths, Config};
use crate::page;
use crate::perf;
use crate::translation;
use crate::pwvault::{CandidateRow, PwVaultDone, PwVaultState, Sensitive, WM_APP_PWV_DONE};
use crate::session::{load_session_fast, save_session_sync, SavedTab, SessionData, SessionSaver};
use crate::storage::{
    extract_host_lower, now_unix, StorageHandle, SuggestIndex, SuggestItem, WM_APP_INDEX_READY,
};
use crate::webview::{
    create_controller_async, create_environment_async, fill_credentials, is_browser_shortcut,
    navigate, show_lightweight_error_page, start_find_in_page, step_find_in_page,
    stop_find_in_page, trigger_image_download, ContextMenuRequest, DownloadStatus, WebViewEvent,
    GmailPopup, WebViewInstance,
};

const TAB_BAR_H: i32 = 32;
const NAV_BAR_H: i32 = 36;
const FIND_BAR_H: i32 = 32;
const SIDEBAR_W: i32 = 240;
const SIDEBAR_ROW_H: i32 = 24;
const BTN_W: i32 = 30;
const BTN_GAP: i32 = 4;
const PAD_X: i32 = 6;
const OMNI_ID: isize = 1001;
const FIND_EDIT_ID: isize = 1002;
const HIST_LIST_ID: isize = 2001;
const HIST_SEARCH_ID: isize = 2002;
const EM_SETCUEBANNER_MSG: u32 = 0x1501;
const PWV_CODE_EDIT_ID: isize = 2101;
const PWV_PW_EDIT_ID: isize = 2102;
const PWV_SUBMIT_BTN_ID: isize = 2103;
const PWV_ALT_BTN_ID: isize = 2104;
const PWV_SEARCH_EDIT_ID: isize = 2105;
const PWV_SYNC_BTN_ID: isize = 2106;
const PWV_LOCK_BTN_ID: isize = 2107;
const PWV_LIST_ID: isize = 2108;
const PWV_FILL_BTN_ID: isize = 2109;
const PWV_COPY_ID_BTN_ID: isize = 2110;
const PWV_COPY_PW_BTN_ID: isize = 2111;
const PWV_STATUS_ID: isize = 2112;
const PWV_CHANGE_BTN_ID: isize = 2113;
const PWV_CONFIRM_EDIT_ID: isize = 2114;
const MAX_LIVE_WEBVIEWS: usize = 40;
const MAX_CONCURRENT_PRELOAD: usize = 5;

const MENU_HISTORY: u32 = 3001;
const MENU_BOOKMARKS: u32 = 3002;
const MENU_NEW_TAB: u32 = 3003;
const MENU_ZOOM_RESET: u32 = 3004;

const MENU_SAVE_PAGE: u32 = 3005;
const MENU_SEARCH_SITE: u32 = 3006;
const MENU_COPY_ALL: u32 = 3007;
const MENU_COPY_TITLE: u32 = 3008;
const MENU_COPY_MARKDOWN: u32 = 3009;
const MENU_COPY_CLEAN: u32 = 3010;

const CTX_BACK: u32 = 4001;
const CTX_FORWARD: u32 = 4002;
const CTX_RELOAD: u32 = 4003;
const CTX_OPEN_LINK_TAB: u32 = 4004;
const CTX_COPY_LINK: u32 = 4005;
const CTX_SAVE_IMAGE: u32 = 4006;
const CTX_COPY_SEL: u32 = 4007;
const CTX_SEARCH_SEL: u32 = 4008;
const CTX_OPEN_IN_CHROME: u32 = 4009;
const CTX_TRANSLATE_SEL: u32 = 4010;
const WM_COPY_FAILED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 9;
const CTX_BODY_MD: u32 = 4011;
const CTX_SELECTION_MD: u32 = 4012;
const CTX_BODY_TEXT: u32 = 4013;
const MENU_MEMORY_SAVER: u32 = 4014;

const TAB_MENU_PIN: u32 = 5001;
const TAB_MENU_CLOSE: u32 = 5002;
const TAB_MENU_CLOSE_OTHERS: u32 = 5003;
const TAB_MENU_SPLIT: u32 = 5004;
const TAB_MENU_OPEN_IN_CHROME: u32 = 5005;
const TAB_MENU_DUPLICATE: u32 = 5006;
const TAB_MENU_CLOSE_RIGHT: u32 = 5007;
const TAB_MENU_MUTE: u32 = 5008;

const SPLIT_DIVIDER_W: i32 = 6;
const SPLIT_TOP_BAR_H: i32 = 3;

const SB_MENU_OPEN_TAB: u32 = 5101;
const SB_MENU_RENAME: u32 = 5102;
const SB_MENU_COPY_URL: u32 = 5103;
const SB_MENU_DELETE: u32 = 5104;
const SB_MENU_OPEN_FOLDER_ALL: u32 = 5105;
const SB_MENU_RENAME_FOLDER: u32 = 5106;
const SB_MENU_DELETE_FOLDER: u32 = 5107;

const RENAME_EDIT_ID: isize = 2201;
const RENAME_OK_ID: isize = 2202;
const RENAME_CANCEL_ID: isize = 2203;

const PINNED_TAB_W: i32 = 46;
const DOUBLE_CTRL_W_MS: u128 = 800;
const MAX_CLOSED_TABS: usize = 5;
const SUGGEST_LIMIT: usize = 8;
const DL_TOAST_TIMER_ID: usize = 1;
const DL_TOAST_HIDE_MS: u32 = 2500;

const CF_UNICODETEXT_FMT: u32 = 13;
const COPYDATA_OPEN_URL: usize = 0x574F_4C46; // "WOLF"
const COPYDATA_ACTIVATE: usize = 0x574F_4C47;

// ミニマルなライトテーマ配色（アニメーション一切なし）
const COL_TABBAR_BG: u32 = 0x00ECEEF1;
const COL_TAB_ACTIVE: u32 = 0x00FFFFFF;
const COL_TAB_HOVER: u32 = 0x00E0E4EA;
const COL_NAVBAR_BG: u32 = 0x00FFFFFF;
const COL_SIDEBAR_BG: u32 = 0x00F8F9FA;
const COL_BORDER: u32 = 0x00D4D8DD;
const COL_BTN_HOVER: u32 = 0x00E6E9EE;
const COL_SUGGEST_SEL: u32 = 0x00F6E8D8; // 薄いブルーハイライト (BGR)
const COL_TEXT: u32 = 0x00222222;
const COL_TEXT_MUTED: u32 = 0x00666666;
const COL_STAR_ACTIVE: u32 = 0x0000A5E8; // ゴールド/アンバー (BGR)
const COL_SHIELD_ON: u32 = 0x0046881E; // 落ち着いたグリーン (BGR)
const COL_SHIELD_OFF: u32 = 0x00999999;
const COL_PWV_GREEN: u32 = 0x004AA316; // はっきり視認できるエメラルドグリーン (#16A34A, BGR)
const COL_PWV_GREEN_BG: u32 = 0x00E7FCDC; // 解除済みキーの淡いグリーン背景 (#DCFCE7, BGR)
const COL_DROP_LINE: u32 = 0x00EB6325; // ブックマーク並び替え挿入ライン (#2563EB, BGR)
const COL_DL_PROGRESS: u32 = 0x00D47819; // ブルー (BGR)
const COL_DL_FAIL: u32 = 0x002B2BD6; // レッド (BGR)

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitTarget {
    None,
    SidebarToggle,
    SidebarRow(usize),
    Back,
    Forward,
    Reload,
    Download,
    SplitToggle,
    SplitDivider,
    Shield,
    Bookmark,
    PwVault,
    Menu,
    FindPrev,
    FindNext,
    FindClose,
    NewTab,
    Tab(usize),
    TabClose(usize),
}

/// 毎フレームの CreateSolidBrush/CreatePen/DeleteObject をゼロにする永続GDIキャッシュ
struct GdiCache {
    br_tabbar_bg: HBRUSH,
    br_tab_active: HBRUSH,
    br_tab_hover: HBRUSH,
    br_navbar_bg: HBRUSH,
    br_sidebar_bg: HBRUSH,
    br_btn_hover: HBRUSH,
    br_border: HBRUSH,
    br_suggest_sel: HBRUSH,
    br_pwv_unlocked_bg: HBRUSH,
    br_drop_line: HBRUSH,
    pen_border: HPEN,
    pen_text: HPEN,
    pen_muted: HPEN,
    pen_pwv_unlocked: HPEN,
}

impl Default for GdiCache {
    fn default() -> Self {
        Self {
            br_tabbar_bg: HBRUSH::default(),
            br_tab_active: HBRUSH::default(),
            br_tab_hover: HBRUSH::default(),
            br_navbar_bg: HBRUSH::default(),
            br_sidebar_bg: HBRUSH::default(),
            br_btn_hover: HBRUSH::default(),
            br_border: HBRUSH::default(),
            br_suggest_sel: HBRUSH::default(),
            br_pwv_unlocked_bg: HBRUSH::default(),
            br_drop_line: HBRUSH::default(),
            pen_border: HPEN::default(),
            pen_text: HPEN::default(),
            pen_muted: HPEN::default(),
            pen_pwv_unlocked: HPEN::default(),
        }
    }
}

impl GdiCache {
    fn create() -> Self {
        unsafe {
            Self {
                br_tabbar_bg: CreateSolidBrush(COLORREF(COL_TABBAR_BG)),
                br_tab_active: CreateSolidBrush(COLORREF(COL_TAB_ACTIVE)),
                br_tab_hover: CreateSolidBrush(COLORREF(COL_TAB_HOVER)),
                br_navbar_bg: CreateSolidBrush(COLORREF(COL_NAVBAR_BG)),
                br_sidebar_bg: CreateSolidBrush(COLORREF(COL_SIDEBAR_BG)),
                br_btn_hover: CreateSolidBrush(COLORREF(COL_BTN_HOVER)),
                br_border: CreateSolidBrush(COLORREF(COL_BORDER)),
                br_suggest_sel: CreateSolidBrush(COLORREF(COL_SUGGEST_SEL)),
                br_pwv_unlocked_bg: CreateSolidBrush(COLORREF(COL_PWV_GREEN_BG)),
                br_drop_line: CreateSolidBrush(COLORREF(COL_DROP_LINE)),
                pen_border: CreatePen(PS_SOLID, 1, COLORREF(COL_BORDER)),
                pen_text: CreatePen(PS_SOLID, 1, COLORREF(COL_TEXT)),
                pen_muted: CreatePen(PS_SOLID, 1, COLORREF(COL_TEXT_MUTED)),
                pen_pwv_unlocked: CreatePen(PS_SOLID, 2, COLORREF(COL_PWV_GREEN)),
            }
        }
    }

    fn destroy(&mut self) {
        unsafe {
            for b in [
                &mut self.br_tabbar_bg,
                &mut self.br_tab_active,
                &mut self.br_tab_hover,
                &mut self.br_navbar_bg,
                &mut self.br_sidebar_bg,
                &mut self.br_btn_hover,
                &mut self.br_border,
                &mut self.br_suggest_sel,
                &mut self.br_pwv_unlocked_bg,
                &mut self.br_drop_line,
            ] {
                if !b.is_invalid() {
                    let _ = DeleteObject((*b).into());
                    *b = HBRUSH::default();
                }
            }
            for p in [
                &mut self.pen_border,
                &mut self.pen_text,
                &mut self.pen_muted,
                &mut self.pen_pwv_unlocked,
            ] {
                if !p.is_invalid() {
                    let _ = DeleteObject((*p).into());
                    *p = HPEN::default();
                }
            }
        }
    }
}

/// 超軽量インメモリ仮想ツリー（構築<0.5ms・描画は可視~30行のみ・UTF-16キャッシュで描画時ゼロ確保）
struct TreeNode {
    /// 描画用UTF-16キャッシュ（フォルダは先頭が '▸'/'▾'、ブックマークは "  "）
    display_w: Vec<u16>,
    /// フォルダのフルパス（展開状態保存用・ブックマークノードは空）
    folder_path: String,
    url: Option<String>, // None = folder
    children: Vec<usize>,
    expanded: bool,
}

const ARROW_COLLAPSED: u16 = 0x25B8; // ▸
const ARROW_EXPANDED: u16 = 0x25BE; // ▾

fn make_folder_utf16(name: &str, expanded: bool) -> Vec<u16> {
    // 末尾の " (123)" 追記分の余裕を含めて事前確保し再確保をゼロ化
    let mut w = Vec::with_capacity(name.len() + 10);
    w.push(if expanded {
        ARROW_EXPANDED
    } else {
        ARROW_COLLAPSED
    });
    w.push(b' ' as u16);
    w.extend(name.encode_utf16());
    w
}

/// フォルダ表示キャッシュの末尾に " (N)" をヒープ確保ゼロで追記
fn append_folder_count_utf16(w: &mut Vec<u16>, count: usize) {
    w.push(b' ' as u16);
    w.push(b'(' as u16);
    let mut digits = [0u8; 20];
    let mut n = count;
    let mut len = 0usize;
    if n == 0 {
        digits[0] = b'0';
        len = 1;
    } else {
        while n > 0 {
            digits[len] = b'0' + (n % 10) as u8;
            n /= 10;
            len += 1;
        }
    }
    for &d in digits[..len].iter().rev() {
        w.push(d as u16);
    }
    w.push(b')' as u16);
}

fn make_bookmark_utf16(name: &str) -> Vec<u16> {
    let mut w = Vec::with_capacity(name.len() + 2);
    w.push(b' ' as u16);
    w.push(b' ' as u16);
    w.extend(name.encode_utf16());
    w
}

#[derive(Default)]
struct BookmarkTree {
    nodes: Vec<TreeNode>,
    roots: Vec<usize>,
    visible: Vec<(usize, u16)>, // (node_idx, depth)
}

impl BookmarkTree {
    fn rebuild(
        &mut self,
        entries: &[crate::storage::BookmarkEntry],
        saved_expanded: Option<&[String]>,
    ) {
        self.nodes.clear();
        self.roots.clear();
        self.visible.clear();

        let expanded_set: Option<FxHashSet<&str>> = saved_expanded
            .map(|list| list.iter().map(|s| s.as_str()).collect());

        let mut folder_map: FxHashMap<String, usize> = FxHashMap::default();
        self.nodes.reserve(entries.len() + 64);
        let mut counts: Vec<usize> = Vec::with_capacity(entries.len() + 64);

        for bm in entries {
            let mut parent: Option<usize> = None;
            if !bm.folder.is_empty() {
                let mut acc = String::with_capacity(bm.folder.len());
                for seg in bm.folder.split('/') {
                    if seg.is_empty() {
                        continue;
                    }
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(seg);
                    if let Some(&idx) = folder_map.get(&acc) {
                        counts[idx] += 1;
                        parent = Some(idx);
                    } else {
                        let idx = self.nodes.len();
                        let expanded = match &expanded_set {
                            Some(set) => set.contains(acc.as_str()),
                            None => parent.is_none() && self.roots.is_empty(),
                        };
                        self.nodes.push(TreeNode {
                            display_w: make_folder_utf16(seg, expanded),
                            folder_path: acc.clone(),
                            url: None,
                            children: Vec::new(),
                            expanded,
                        });
                        counts.push(1);
                        if let Some(p) = parent {
                            self.nodes[p].children.push(idx);
                        } else {
                            self.roots.push(idx);
                        }
                        folder_map.insert(acc.clone(), idx);
                        parent = Some(idx);
                    }
                }
            }

            let label = if bm.title.is_empty() {
                bm.url.as_str()
            } else {
                bm.title.as_str()
            };
            let idx = self.nodes.len();
            self.nodes.push(TreeNode {
                display_w: make_bookmark_utf16(label),
                folder_path: String::new(),
                url: Some(bm.url.clone()),
                children: Vec::new(),
                expanded: false,
            });
            counts.push(0);
            if let Some(p) = parent {
                self.nodes[p].children.push(idx);
            } else {
                self.roots.push(idx);
            }
        }

        for (node, &cnt) in self.nodes.iter_mut().zip(counts.iter()) {
            if node.url.is_none() {
                append_folder_count_utf16(&mut node.display_w, cnt);
            }
        }

        self.rebuild_visible();
    }

    fn expanded_paths(&self) -> Vec<String> {
        self.nodes
            .iter()
            .filter(|n| n.url.is_none() && n.expanded && !n.folder_path.is_empty())
            .map(|n| n.folder_path.clone())
            .collect()
    }

    fn toggle_folder(&mut self, idx: usize) {
        let node = &mut self.nodes[idx];
        node.expanded = !node.expanded;
        if let Some(first) = node.display_w.first_mut() {
            *first = if node.expanded {
                ARROW_EXPANDED
            } else {
                ARROW_COLLAPSED
            };
        }
        self.rebuild_visible();
    }

    fn rebuild_visible(&mut self) {
        self.visible.clear();
        for &r in &self.roots {
            push_visible_rec(&self.nodes, &mut self.visible, r, 0);
        }
    }

    /// フォルダ配下のブックマークURLを収集（直下にブックマークがあれば直下のみ、無ければサブフォルダ再帰）
    fn collect_folder_urls(&self, folder_idx: usize) -> Vec<String> {
        let mut direct = Vec::new();
        for &c in &self.nodes[folder_idx].children {
            if let Some(ref u) = self.nodes[c].url {
                direct.push(u.clone());
            }
        }
        if !direct.is_empty() {
            return direct;
        }
        let mut all = Vec::new();
        self.collect_urls_recursive(folder_idx, &mut all);
        all
    }

    fn collect_urls_recursive(&self, idx: usize, out: &mut Vec<String>) {
        for &c in &self.nodes[idx].children {
            if let Some(ref u) = self.nodes[c].url {
                out.push(u.clone());
            } else {
                self.collect_urls_recursive(c, out);
            }
        }
    }
}

fn push_visible_rec(nodes: &[TreeNode], visible: &mut Vec<(usize, u16)>, idx: usize, depth: u16) {
    visible.push((idx, depth));
    if nodes[idx].url.is_none() && nodes[idx].expanded {
        for &c in &nodes[idx].children {
            push_visible_rec(nodes, visible, c, depth + 1);
        }
    }
}

pub struct LaunchOptions {
    pub initial_url: Option<String>,
    pub exit_after_nav: bool,
    pub bench_tabs: bool,
    pub bench_profile: bool,
    pub no_session: bool,
    pub no_adblock: bool,
}

struct Tab {
    id: u64,
    title_current: bool,
    url: String,
    title: String,
    pinned: bool,
    muted: bool,
    webview: Option<WebViewInstance>,
    last_bounds: RECT,
    creating: bool,
    bg_preloading: bool,
    loading: bool,
    low_memory: bool,
    idle_minutes: u8,
    needs_nav: bool,
    zoom_factor: f64,
    last_active_seq: u64,
    opener_id: Option<u64>,
    /// アクティブタブから新規タブを開いたときの元タブID（このタブを閉じたら元タブへ戻す）
    return_tab_id: Option<u64>,
}

struct ClosedTab {
    url: String,
    title: String,
    orig_index: usize,
}

impl Tab {
    fn release_creation(&mut self) {
        self.creating = false;
        self.loading = false;
        self.low_memory = false;
        self.idle_minutes = 0;
        self.bg_preloading = false;
        self.needs_nav = true;
    }

    fn new(id: u64, url: String, title: String) -> Self {
        Self {
            id,
            title_current: false,
            url,
            title,
            pinned: false,
            muted: false,
            webview: None,
            last_bounds: RECT::default(),
            creating: false,
            bg_preloading: false,
            loading: false,
            low_memory: false,
            idle_minutes: 0,
            needs_nav: true,
            zoom_factor: 1.0,
            last_active_seq: 0,
            opener_id: None,
            return_tab_id: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SidebarDropPos {
    Before(usize),
    After(usize),
    Into(usize),
}

struct SidebarDrag {
    src_row: usize,
    start_x: i32,
    start_y: i32,
    active: bool,
    drop: Option<SidebarDropPos>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum DragItem {
    Bookmark(String),
    Folder(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DropKind {
    Before,
    After,
    Into,
}

#[derive(Default)]
enum RenameTarget {
    #[default]
    None,
    Bookmark {
        url: String,
    },
    Folder {
        old_path: String,
    },
}

#[derive(Default)]
struct RenameUi {
    hwnd: HWND,
    label: HWND,
    edit: HWND,
    ok_btn: HWND,
    cancel_btn: HWND,
    target: RenameTarget,
}

#[derive(Default)]
struct PwVaultUi {
    hwnd: HWND,
    code_label: HWND,
    code_edit: HWND,
    pw_label: HWND,
    pw_edit: HWND,
    submit_btn: HWND,
    alt_btn: HWND,
    search_edit: HWND,
    sync_btn: HWND,
    lock_btn: HWND,
    list_box: HWND,
    fill_btn: HWND,
    copy_id_btn: HWND,
    copy_pw_btn: HWND,
    change_btn: HWND,
    target_label: HWND,
    confirm_edit: HWND,
    editing: Option<usize>,
    pending_status: bool,
    status_label: HWND,
    setup_mode: bool,
    suppress_search: bool,
    candidates: Vec<CandidateRow>,
}

struct BrowserState {
    touchpad: touchpad::Touchpad,
    self_weak: Weak<RefCell<BrowserState>>,
    hwnd: HWND,
    omni_hwnd: HWND,
    find_hwnd: HWND,
    suggest_hwnd: HWND,
    history_hwnd: HWND,
    history_search_hwnd: HWND,
    history_list_hwnd: HWND,
    ui_font: HFONT,
    gdi: GdiCache,
    dpi: u32,
    paths: AppPaths,
    config: Config,
    launch: LaunchOptions,
    session_saver: Option<SessionSaver>,

    // Phase 3: 履歴・ブックマーク・サジェスト
    storage: Option<StorageHandle>,
    adblock_started: bool,
    bg_workers_started: bool,
    suggest_index: SuggestIndex,
    suggest_items: Vec<SuggestItem>,
    /// L1: サジェスト行の事前UTF-16キャッシュ（paint_suggest 時のヒープ確保をゼロ化）
    suggest_display_w: [Vec<u16>; SUGGEST_LIMIT],
    suggest_selected: Option<usize>,
    suggest_visible: bool,
    suppress_omni_change: bool,
    suggest_pending: bool,
    omni_select_all_on_up: bool,
    history_panel_items: Vec<SuggestItem>,
    history_bookmarks_only: bool,
    suppress_hist_search: bool,

    // 左ペインブックマークツリー（自前仮想描画・comctl32不使用・<0.5ms構築）
    sidebar_open: bool,
    sidebar_tree_dirty: bool,
    sidebar_tree: BookmarkTree,
    sidebar_scroll_y: i32,
    sidebar_selected: Option<usize>,
    sidebar_drag: Option<SidebarDrag>,

    // Phase 4: 広告・トラッカー遮断
    adblocker: Arc<AdBlocker>,

    // Phase 5: ダウンロード状態・右上軽量トースト・ページ内検索
    download_dir: Arc<str>,
    download_status: DownloadStatus,
    dl_toast_hwnd: HWND,
    dl_toast_visible: bool,
    dl_toast_path: Option<PathBuf>,
    dl_toast_filename: String,
    find_visible: bool,
    find_active_query: String,
    find_active_tab_id: u64,
    find_match_active: i32,
    find_match_total: i32,

    // PW Vault ネイティブクライアント（起動時ゼロコスト・遅延初期化）
    pwv: PwVaultState,
    pwv_ui: PwVaultUi,
    rename_ui: RenameUi,

    env: Option<ICoreWebView2Environment>,
    tabs: Vec<Tab>,
    active_index: usize,
    next_tab_id: u64,
    active_seq: u64,

    // 分割ビュー（Split View: 非分割時は split_tab_id == None でオーバーヘッド完全ゼロ）
    split_tab_id: Option<u64>,
    split_active_right: bool,
    split_ratio: f32,
    split_dragging: bool,

    // SPEC §4.4: 予備WebViewプール & 一括オープン用並行制御先行ロードキュー
    spare: Option<WebViewInstance>,
    spare_creating: bool,
    preload_queue: VecDeque<u64>,
    closed_tabs: VecDeque<ClosedTab>,

    first_nav_done: bool,
    bench_tabs_done: bool,
    closing: bool,
    pending_translation: Option<(u64, String)>,
    last_ctrl_w: Option<(u64, Instant)>,
    hover: HitTarget,

    // レイアウトキャッシュ
    sidebar_btn_rect: RECT,
    back_rect: RECT,
    forward_rect: RECT,
    reload_rect: RECT,
    omni_rect: RECT,
    download_rect: RECT,
    split_btn_rect: RECT,
    split_divider_rect: RECT,
    shield_rect: RECT,
    bookmark_rect: RECT,
    pwv_rect: RECT,
    menu_rect: RECT,
    find_edit_rect: RECT,
    find_count_rect: RECT,
    find_prev_rect: RECT,
    find_next_rect: RECT,
    find_close_rect: RECT,
    tab_rects: Vec<RECT>,
    tab_close_rects: Vec<RECT>,
    new_tab_rect: RECT,
}

impl BrowserState {
    fn scale(&self, px: i32) -> i32 {
        (px * self.dpi as i32 + 48) / 96
    }

    fn chrome_height(&self) -> i32 {
        let extra = if self.find_visible { FIND_BAR_H } else { 0 };
        self.scale(TAB_BAR_H + NAV_BAR_H + extra)
    }

    fn sidebar_width(&self) -> i32 {
        if self.sidebar_open {
            self.scale(SIDEBAR_W)
        } else {
            0
        }
    }

    fn webview_bounds(&self) -> RECT {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let left = self.sidebar_width();
        RECT {
            left,
            top: self.chrome_height(),
            right: rc.right.max(left),
            bottom: rc.bottom.max(self.chrome_height()),
        }
    }

    fn layout(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let tab_h = self.scale(TAB_BAR_H);
        let nav_h = self.scale(NAV_BAR_H);
        let pad = self.scale(PAD_X);

        // タブバーレイアウト（固定タブは左端にコンパクト幅・×非表示、通常タブは残り幅を均等割り）
        let new_btn_w = self.scale(28);
        let tab_top = self.scale(4);
        let close_w = self.scale(20);
        let pinned_w = self.scale(PINNED_TAB_W);
        let pinned_count = self.tabs.iter().filter(|t| t.pinned).count() as i32;
        let normal_count = (self.tabs.len() as i32 - pinned_count).max(1);
        let avail_normal_w =
            (rc.right - pad * 2 - new_btn_w - self.scale(4) - pinned_count * pinned_w)
                .max(self.scale(80));
        let normal_w = (avail_normal_w / normal_count).clamp(self.scale(68), self.scale(210));

        self.tab_rects.clear();
        self.tab_close_rects.clear();
        let mut tx = pad;
        for tab in &self.tabs {
            let w = if tab.pinned { pinned_w } else { normal_w };
            let tab_rc = RECT {
                left: tx,
                top: tab_top,
                right: tx + w - self.scale(2),
                bottom: tab_h,
            };
            let close_rc = if tab.pinned {
                RECT::default()
            } else {
                RECT {
                    left: tab_rc.right - close_w - self.scale(3),
                    top: tab_top + self.scale(4),
                    right: tab_rc.right - self.scale(3),
                    bottom: tab_h - self.scale(4),
                }
            };
            self.tab_rects.push(tab_rc);
            self.tab_close_rects.push(close_rc);
            tx += w;
        }
        self.new_tab_rect = RECT {
            left: tx + self.scale(2),
            top: tab_top + self.scale(1),
            right: tx + self.scale(2) + new_btn_w,
            bottom: tab_h - self.scale(2),
        };

        // ナビバーレイアウト: [◧][←][→][↻] [ オムニボックス ] [↓?][◈][☆][≡]
        let btn_w = self.scale(BTN_W);
        let btn_h = self.scale(26);
        let gap = self.scale(BTN_GAP);
        let nav_top = tab_h;
        let btn_y = nav_top + (nav_h - btn_h) / 2;

        let mut x = pad;
        self.sidebar_btn_rect = RECT {
            left: x,
            top: btn_y,
            right: x + btn_w,
            bottom: btn_y + btn_h,
        };
        x += btn_w + gap;
        self.back_rect = RECT {
            left: x,
            top: btn_y,
            right: x + btn_w,
            bottom: btn_y + btn_h,
        };
        x += btn_w + gap;
        self.forward_rect = RECT {
            left: x,
            top: btn_y,
            right: x + btn_w,
            bottom: btn_y + btn_h,
        };
        x += btn_w + gap;
        self.reload_rect = RECT {
            left: x,
            top: btn_y,
            right: x + btn_w,
            bottom: btn_y + btn_h,
        };
        x += btn_w + gap * 2;

        // 右端の [◈][☆][🔑][≡]
        let menu_left = (rc.right - pad - btn_w).max(x + 80);
        self.menu_rect = RECT {
            left: menu_left,
            top: btn_y,
            right: menu_left + btn_w,
            bottom: btn_y + btn_h,
        };
        let pwv_left = menu_left - gap - btn_w;
        self.pwv_rect = RECT {
            left: pwv_left,
            top: btn_y,
            right: pwv_left + btn_w,
            bottom: btn_y + btn_h,
        };
        let bm_left = pwv_left - gap - btn_w;
        self.bookmark_rect = RECT {
            left: bm_left,
            top: btn_y,
            right: bm_left + btn_w,
            bottom: btn_y + btn_h,
        };
        let shield_left = bm_left - gap - btn_w;
        self.shield_rect = RECT {
            left: shield_left,
            top: btn_y,
            right: shield_left + btn_w,
            bottom: btn_y + btn_h,
        };
        let split_left = shield_left - gap - btn_w;
        self.split_btn_rect = RECT {
            left: split_left,
            top: btn_y,
            right: split_left + btn_w,
            bottom: btn_y + btn_h,
        };

        let right_edge_for_omni = if self.download_status != DownloadStatus::None {
            let dl_left = split_left - gap - btn_w;
            self.download_rect = RECT {
                left: dl_left,
                top: btn_y,
                right: dl_left + btn_w,
                bottom: btn_y + btn_h,
            };
            dl_left
        } else {
            self.download_rect = RECT::default();
            split_left
        };

        let omni_h = self.scale(24);
        let omni_y = nav_top + (nav_h - omni_h) / 2;
        let omni_w = (right_edge_for_omni - gap * 2 - x).max(80);
        self.omni_rect = RECT {
            left: x,
            top: omni_y,
            right: x + omni_w,
            bottom: omni_y + omni_h,
        };

        if !self.omni_hwnd.is_invalid() {
            unsafe {
                let _ = SetWindowPos(
                    self.omni_hwnd,
                    None,
                    x,
                    omni_y,
                    omni_w,
                    omni_h,
                    SWP_NOZORDER,
                );
            }
        }

        // Phase 5: ページ内検索バーレイアウト（ボックス右端に 1/5 件数表記を配置）
        if self.find_visible {
            let find_top = tab_h + nav_h;
            let find_h = self.scale(FIND_BAR_H);
            let f_edit_h = self.scale(22);
            let f_edit_y = find_top + (find_h - f_edit_h) / 2;
            let f_btn_h = self.scale(24);
            let f_btn_y = find_top + (find_h - f_btn_h) / 2;
            let f_box_w = self
                .scale(300)
                .min((rc.right - pad * 2 - btn_w * 3 - gap * 4).max(120));
            let count_w = self.scale(56).min(f_box_w / 3);
            let fx = pad;
            self.find_edit_rect = RECT {
                left: fx,
                top: f_edit_y,
                right: fx + f_box_w,
                bottom: f_edit_y + f_edit_h,
            };
            self.find_count_rect = RECT {
                left: fx + f_box_w - count_w,
                top: f_edit_y,
                right: fx + f_box_w - self.scale(4),
                bottom: f_edit_y + f_edit_h,
            };
            let edit_inner_w = (f_box_w - count_w - self.scale(4)).max(40);
            let mut bx = fx + f_box_w + gap * 2;
            self.find_prev_rect = RECT {
                left: bx,
                top: f_btn_y,
                right: bx + btn_w,
                bottom: f_btn_y + f_btn_h,
            };
            bx += btn_w + gap;
            self.find_next_rect = RECT {
                left: bx,
                top: f_btn_y,
                right: bx + btn_w,
                bottom: f_btn_y + f_btn_h,
            };
            bx += btn_w + gap;
            self.find_close_rect = RECT {
                left: bx,
                top: f_btn_y,
                right: bx + btn_w,
                bottom: f_btn_y + f_btn_h,
            };
            if !self.find_hwnd.is_invalid() {
                unsafe {
                    let _ = SetWindowPos(
                        self.find_hwnd,
                        None,
                        fx,
                        f_edit_y,
                        edit_inner_w,
                        f_edit_h,
                        SWP_NOZORDER,
                    );
                }
            }
        } else {
            self.find_edit_rect = RECT::default();
            self.find_count_rect = RECT::default();
            self.find_prev_rect = RECT::default();
            self.find_next_rect = RECT::default();
            self.find_close_rect = RECT::default();
        }

        if self.suggest_visible {
            self.position_suggest_popup();
        }

        // 表示中WebView（通常1枚、分割時は左右2枚）だけ即時リサイズ
        self.sync_visible_webviews();
    }

    #[inline]
    fn split_tab_index(&self) -> Option<usize> {
        let sid = self.split_tab_id?;
        self.tabs
            .iter()
            .position(|t| t.id == sid)
            .filter(|&i| i != self.active_index)
    }

    fn pane_bounds_for_tab(&self, idx: usize) -> RECT {
        let full = self.webview_bounds();
        let Some(split_idx) = self.split_tab_index() else {
            return full;
        };
        let (left_rc, _, right_rc) = compute_split_bounds(
            full,
            self.split_ratio,
            self.scale(SPLIT_DIVIDER_W).max(4),
            self.scale(SPLIT_TOP_BAR_H).max(2),
        );
        if idx == self.active_index {
            if self.split_active_right {
                right_rc
            } else {
                left_rc
            }
        } else if idx == split_idx {
            if self.split_active_right {
                left_rc
            } else {
                right_rc
            }
        } else {
            full
        }
    }

    fn sync_visible_webviews(&mut self) {
        let full = self.webview_bounds();
        if let Some(split_idx) = self.split_tab_index() {
            let (left_rc, div_rc, right_rc) = compute_split_bounds(
                full,
                self.split_ratio,
                self.scale(SPLIT_DIVIDER_W).max(4),
                self.scale(SPLIT_TOP_BAR_H).max(2),
            );
            self.split_divider_rect = div_rc;
            let (active_rc, other_rc) = if self.split_active_right {
                (right_rc, left_rc)
            } else {
                (left_rc, right_rc)
            };
            for (idx, bounds) in [(self.active_index, active_rc), (split_idx, other_rc)] {
                if let Some(tab) = self.tabs.get_mut(idx) {
                    tab.on_visible();
                    if let Some(wv) = &tab.webview {
                        unsafe {
                            if tab.last_bounds != bounds {
                                tab.last_bounds = bounds;
                                let _ = wv.controller.SetBounds(bounds);
                            }
                            let _ = wv.controller.SetIsVisible(true);
                        }
                        if tab.needs_nav {
                            tab.needs_nav = false;
                            navigate(&wv.webview, &tab.url);
                        }
                    }
                }
            }
        } else {
            self.split_divider_rect = RECT::default();
            if let Some(tab) = self.tabs.get_mut(self.active_index) {
                if let Some(wv) = &tab.webview {
                    if tab.last_bounds != full {
                        tab.last_bounds = full;
                        unsafe {
                            let _ = wv.controller.SetBounds(full);
                        }
                    }
                }
            }
        }
    }

    fn invalidate_split_area(&self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let left = self.sidebar_width();
        let inv = RECT {
            left,
            top: self.chrome_height(),
            right: rc.right,
            bottom: rc.bottom,
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&inv), false);
        }
    }

    fn toggle_split(&mut self) {
        if self.split_tab_index().is_some() {
            self.close_split();
            return;
        }
        if self.tabs.len() >= 2 {
            let other_idx = if self.active_index + 1 < self.tabs.len() {
                self.active_index + 1
            } else {
                self.active_index - 1
            };
            self.open_tab_in_split(other_idx);
        } else {
            // タブが1枚だけのときは新規タブを右ペインへ開いて分割開始
            let left_id = match self.tabs.get(self.active_index) {
                Some(t) => t.id,
                None => return,
            };
            self.hide_suggest();
            let id = self.alloc_tab_id();
            self.active_seq += 1;
            let mut tab = Tab::new(id, "about:blank".to_string(), String::new());
            tab.last_active_seq = self.active_seq;
            self.tabs.push(tab);
            self.active_index = self.tabs.len() - 1;
            self.split_tab_id = Some(left_id);
            self.split_active_right = true;
            self.layout();
            self.ensure_active_tab_webview();
            self.sync_window_chrome_for_active();
            self.invalidate_split_area();
            self.focus_omnibox();
        }
    }

    fn open_tab_in_split(&mut self, target_idx: usize) {
        if target_idx >= self.tabs.len() {
            return;
        }
        if target_idx == self.active_index {
            self.toggle_split();
            return;
        }
        let target_id = self.tabs[target_idx].id;
        if self.split_tab_id == Some(target_id) {
            self.close_split();
            return;
        }
        // 既存の別相手ペインが表示中なら隠す
        if let Some(old_split_idx) = self.split_tab_index() {
            if let Some(wv) = &self.tabs[old_split_idx].webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }
        self.split_tab_id = Some(target_id);
        self.split_active_right = false; // アクティブを左、選択タブを右に配置
        self.layout();
        self.ensure_tab_webview_at(target_idx);
        self.invalidate_chrome();
        self.invalidate_split_area();
    }

    fn close_split(&mut self) {
        if let Some(split_idx) = self.split_tab_index() {
            if let Some(wv) = &self.tabs[split_idx].webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }
        self.split_tab_id = None;
        self.split_active_right = false;
        self.split_dragging = false;
        self.layout();
        self.invalidate_chrome();
        self.invalidate_split_area();
    }

    /// 分割ビュー中に反対側ペインをクリックしたとき、左右配置を変えずにアクティブ権だけ切り替える
    fn focus_split_tab(&mut self, tab_id: u64) {
        let Some(split_id) = self.split_tab_id else {
            return;
        };
        if tab_id != split_id {
            return;
        }
        let Some(new_active) = self.tabs.iter().position(|t| t.id == split_id) else {
            return;
        };
        let Some(old_active_id) = self.tabs.get(self.active_index).map(|t| t.id) else {
            return;
        };
        self.active_index = new_active;
        self.split_tab_id = Some(old_active_id);
        self.split_active_right = !self.split_active_right;
        self.active_seq += 1;
        self.tabs[new_active].last_active_seq = self.active_seq;
        self.forget_all_openers();
        self.sync_window_chrome_for_active();
        self.invalidate_split_area();
        if self.find_visible {
            self.start_find_from_bar();
        }
    }

    fn alloc_tab_id(&mut self) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        id
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active_index)
    }

    fn set_omnibox_text(&mut self, text: &str) {
        if !self.omni_hwnd.is_invalid() {
            self.suggest_pending = false;
            self.suppress_omni_change = true;
            let wide = HSTRING::from(text);
            unsafe {
                let _ = SetWindowTextW(self.omni_hwnd, &wide);
            }
            self.suppress_omni_change = false;
        }
    }

    fn get_omnibox_text(&self) -> String {
        if self.omni_hwnd.is_invalid() {
            return String::new();
        }
        unsafe {
            let len = GetWindowTextLengthW(self.omni_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let copied = GetWindowTextW(self.omni_hwnd, &mut buf);
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }

    fn focus_omnibox(&self) {
        if !self.omni_hwnd.is_invalid() {
            unsafe {
                let _ = SetFocus(Some(self.omni_hwnd));
                SendMessageW(
                    self.omni_hwnd,
                    EM_SETSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(-1)),
                );
            }
        }
    }

    fn focus_active_webview(&self) {
        if let Some(tab) = self.active_tab() {
            if let Some(wv) = &tab.webview {
                unsafe {
                    let _ = wv
                        .controller
                        .MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
        }
    }

    fn sync_window_chrome_for_active(&mut self) {
        if let Some(tab) = self.tabs.get(self.active_index) {
            let url = tab.url.clone();
            self.set_omnibox_text(&url);
            self.sync_window_title();
        }
        self.invalidate_chrome();
    }

    fn sync_window_title(&self) {
        if let Some(tab) = self.active_tab() {
            let title = &tab.title;
            let win_title = if title.is_empty() {
                HSTRING::from("WolfB")
            } else {
                HSTRING::from(format!("{title} - WolfB"))
            };
            unsafe {
                let _ = SetWindowTextW(self.hwnd, &win_title);
            }
        }
    }

    fn invalidate_chrome(&self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        rc.bottom = self.chrome_height();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&rc), false);
        }
    }

    // === サジェストポップアップ ===
    fn update_suggestions(&mut self) {
        if self.suppress_omni_change {
            return;
        }
        self.start_storage_and_session_workers_once();
        let q = self.get_omnibox_text();
        if q.trim().is_empty()
            || q.contains(' ')
            || q.contains('\u{3000}')
        {
            self.hide_suggest();
            return;
        }
        if self.suggest_index.len() == 0 {
            self.hide_suggest();
            self.suggest_pending = true;
            return;
        }
        let items = self.suggest_index.query(&q, SUGGEST_LIMIT);
        if items.is_empty() {
            self.hide_suggest();
            return;
        }
        for (row, item) in self.suggest_display_w.iter_mut().zip(&items) {
            write_display_line(row, item);
        }
        self.suggest_items = items;
        self.suggest_selected = Some(0);
        self.show_suggest();
    }

    fn ensure_suggest_hwnd(&mut self) {
        if !self.suggest_hwnd.is_invalid() || self.hwnd.is_invalid() {
            return;
        }
        static REG: std::sync::Once = std::sync::Once::new();
        register_popup_class_once(&REG, w!("WolfBSuggestPopup"), suggest_wnd_proc, false);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let state_addr = self.self_weak.as_ptr() as usize;
            if let Ok(sug) = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("WolfBSuggestPopup"),
                PCWSTR::null(),
                WS_POPUP | WS_BORDER,
                0,
                0,
                300,
                100,
                Some(self.hwnd),
                None,
                Some(hinst.into()),
                Some(state_addr as *const std::ffi::c_void),
            ) {
                self.suggest_hwnd = sug;
            }
        }
    }

    fn show_suggest(&mut self) {
        self.ensure_suggest_hwnd();
        if self.suggest_hwnd.is_invalid() {
            return;
        }
        self.suggest_visible = true;
        self.position_suggest_popup();
        unsafe {
            let _ = ShowWindow(self.suggest_hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.suggest_hwnd), None, false);
        }
    }

    fn hide_suggest(&mut self) {
        self.suggest_pending = false;
        if !self.suggest_visible {
            return;
        }
        self.suggest_visible = false;
        self.suggest_selected = None;
        if !self.suggest_hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.suggest_hwnd, SW_HIDE);
            }
        }
    }

    // === ダウンロード完了・進行中 軽量右上トースト（初回DL時のみ遅延生成・フォーカス非奪取） ===
    fn ensure_dl_toast_hwnd(&mut self) {
        if !self.dl_toast_hwnd.is_invalid() || self.hwnd.is_invalid() {
            return;
        }
        static REG: std::sync::Once = std::sync::Once::new();
        register_popup_class_once(&REG, w!("WolfBDownloadToast"), dl_toast_wnd_proc, false);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let state_addr = self.self_weak.as_ptr() as usize;
            if let Ok(toast) = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("WolfBDownloadToast"),
                PCWSTR::null(),
                WS_POPUP | WS_BORDER,
                0,
                0,
                280,
                54,
                Some(self.hwnd),
                None,
                Some(hinst.into()),
                Some(state_addr as *const std::ffi::c_void),
            ) {
                self.dl_toast_hwnd = toast;
            }
        }
    }

    fn position_dl_toast(&self) {
        if self.dl_toast_hwnd.is_invalid() || self.hwnd.is_invalid() {
            return;
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let pad = self.scale(10);
        let w = self.scale(284).min((rc.right - pad * 2).max(self.scale(180)));
        let h = self.scale(54);
        let mut pt = POINT {
            x: (rc.right - w - pad).max(pad),
            y: self.chrome_height() + pad,
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let _ = SetWindowPos(
                self.dl_toast_hwnd,
                Some(HWND_TOPMOST),
                pt.x,
                pt.y,
                w,
                h,
                SWP_NOACTIVATE,
            );
        }
    }

    fn show_dl_toast(&mut self, status: DownloadStatus, file_path: Option<PathBuf>) {
        if status == DownloadStatus::None {
            self.hide_dl_toast();
            return;
        }
        if let Some(p) = file_path {
            self.dl_toast_filename = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            self.dl_toast_path = Some(p);
        }
        self.ensure_dl_toast_hwnd();
        if self.dl_toast_hwnd.is_invalid() {
            return;
        }
        self.dl_toast_visible = true;
        self.position_dl_toast();
        unsafe {
            let _ = ShowWindow(self.dl_toast_hwnd, SW_SHOWNOACTIVATE);
            let _ = InvalidateRect(Some(self.dl_toast_hwnd), None, false);
            if status == DownloadStatus::InProgress {
                let _ = KillTimer(Some(self.hwnd), DL_TOAST_TIMER_ID);
            } else {
                let _ = SetTimer(Some(self.hwnd), DL_TOAST_TIMER_ID, DL_TOAST_HIDE_MS, None);
            }
        }
    }

    fn hide_dl_toast(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), DL_TOAST_TIMER_ID);
        }
        if self.dl_toast_visible {
            self.dl_toast_visible = false;
            if !self.dl_toast_hwnd.is_invalid() {
                unsafe {
                    let _ = ShowWindow(self.dl_toast_hwnd, SW_HIDE);
                }
            }
        }
        if self.download_status != DownloadStatus::InProgress
            && self.download_status != DownloadStatus::None
        {
            self.download_status = DownloadStatus::None;
            self.layout();
            self.invalidate_chrome();
        }
    }

    fn paint_dl_toast(&self, hwnd: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);

            let bg_br = if self.download_status == DownloadStatus::Completed {
                self.gdi.br_pwv_unlocked_bg
            } else {
                self.gdi.br_navbar_bg
            };
            FillRect(hdc, &rc, bg_br);

            let old_font = SelectObject(hdc, self.ui_font.into());
            SetBkMode(hdc, TRANSPARENT);

            let pad_x = self.scale(10);
            let pad_y = self.scale(7);
            let line_h = self.scale(20);

            let (title_text, title_col) = match self.download_status {
                DownloadStatus::Completed => ("✓ ダウンロード完了", COL_PWV_GREEN),
                DownloadStatus::Failed => ("✕ ダウンロード失敗", COL_DL_FAIL),
                DownloadStatus::InProgress => ("↓ ダウンロード中...", COL_DL_PROGRESS),
                DownloadStatus::None => ("", COL_TEXT_MUTED),
            };
            SetTextColor(hdc, COLORREF(title_col));
            let mut title_rc = RECT {
                left: pad_x,
                top: pad_y,
                right: rc.right - pad_x,
                bottom: pad_y + line_h,
            };
            let mut wbuf = [0u16; 64];
            let mut wn = 0usize;
            for u in title_text.encode_utf16() {
                if wn >= wbuf.len() {
                    break;
                }
                wbuf[wn] = u;
                wn += 1;
            }
            DrawTextW(
                hdc,
                &mut wbuf[..wn],
                &mut title_rc,
                DT_LEFT | DT_VCENTER | DT_SINGLELINE,
            );

            // 完了時は右上に小さくクリックヒントを表示
            if self.download_status == DownloadStatus::Completed && self.dl_toast_path.is_some() {
                SetTextColor(hdc, COLORREF(COL_TEXT_MUTED));
                let mut hint_rc = title_rc;
                let mut hbuf = [0u16; 24];
                let mut hn = 0usize;
                for u in "クリックで開く".encode_utf16() {
                    if hn >= hbuf.len() {
                        break;
                    }
                    hbuf[hn] = u;
                    hn += 1;
                }
                DrawTextW(
                    hdc,
                    &mut hbuf[..hn],
                    &mut hint_rc,
                    DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                );
            }

            // 2行目: ファイル名
            if !self.dl_toast_filename.is_empty() {
                SetTextColor(hdc, COLORREF(COL_TEXT));
                let mut name_rc = RECT {
                    left: pad_x,
                    top: pad_y + line_h,
                    right: rc.right - pad_x,
                    bottom: rc.bottom - self.scale(4),
                };
                let mut nbuf = [0u16; 128];
                let mut nn = 0usize;
                for u in self.dl_toast_filename.encode_utf16() {
                    if nn >= nbuf.len() {
                        break;
                    }
                    nbuf[nn] = u;
                    nn += 1;
                }
                DrawTextW(
                    hdc,
                    &mut nbuf[..nn],
                    &mut name_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }

            SelectObject(hdc, old_font);
            let _ = EndPaint(hwnd, &ps);
        }
    }

    fn position_suggest_popup(&self) {
        if self.suggest_hwnd.is_invalid() || self.suggest_items.is_empty() {
            return;
        }
        let mut pt = POINT {
            x: self.omni_rect.left - 2,
            y: self.omni_rect.bottom + 2,
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
        }
        let row_h = self.scale(28);
        let w = (self.omni_rect.right - self.omni_rect.left + 4).max(self.scale(240));
        let h = row_h * self.suggest_items.len() as i32 + 2;
        unsafe {
            let _ = SetWindowPos(
                self.suggest_hwnd,
                Some(HWND_TOPMOST),
                pt.x,
                pt.y,
                w,
                h,
                SWP_NOACTIVATE,
            );
        }
    }

    fn move_suggest_selection(&mut self, delta: i32) {
        if !self.suggest_visible || self.suggest_items.is_empty() {
            return;
        }
        let len = self.suggest_items.len();
        let next = match self.suggest_selected {
            None => {
                if delta > 0 {
                    0
                } else {
                    len - 1
                }
            }
            Some(cur) => {
                if delta > 0 {
                    (cur + 1) % len
                } else {
                    (cur + len - 1) % len
                }
            }
        };
        self.suggest_selected = Some(next);
        let url = self.suggest_items[next].url.clone();
        let end = url.encode_utf16().count();
        self.set_omnibox_text(&url);
        unsafe {
            SendMessageW(
                self.omni_hwnd,
                EM_SETSEL,
                Some(WPARAM(end)),
                Some(LPARAM(end as isize)),
            );
            let _ = InvalidateRect(Some(self.suggest_hwnd), None, false);
        }
    }

    fn paint_suggest(&mut self, hwnd: HWND) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);

            FillRect(hdc, &rc, self.gdi.br_navbar_bg);

            let old_font = SelectObject(hdc, self.ui_font.into());
            SetBkMode(hdc, TRANSPARENT);
            let row_h = self.scale(28);

            let padding = self.scale(8);
            let visible = &mut self.suggest_display_w[..self.suggest_items.len()];
            for (i, display_w) in visible.iter_mut().enumerate() {
                let row_rc = RECT {
                    left: 0,
                    top: i as i32 * row_h,
                    right: rc.right,
                    bottom: (i as i32 + 1) * row_h,
                };
                if self.suggest_selected == Some(i) {
                    FillRect(hdc, &row_rc, self.gdi.br_suggest_sel);
                }

                let mut text_rc = RECT {
                    left: padding,
                    top: row_rc.top,
                    right: rc.right - padding,
                    bottom: row_rc.bottom,
                };
                SetTextColor(hdc, COLORREF(COL_TEXT));
                DrawTextW(
                    hdc,
                    display_w,
                    &mut text_rc,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }

            SelectObject(hdc, old_font);
            let _ = EndPaint(hwnd, &ps);
        }
    }

    // === 履歴 / ブックマークパネル (Ctrl+H / ≡メニュー) ===
    fn layout_history_panel(&self) {
        if self.history_hwnd.is_invalid() {
            return;
        }
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.history_hwnd, &mut rc);
            let pad = self.scale(6);
            let edit_h = self.scale(26);
            let top_h = edit_h + pad * 2;
            if !self.history_search_hwnd.is_invalid() {
                let _ = SetWindowPos(
                    self.history_search_hwnd,
                    None,
                    pad,
                    pad,
                    (rc.right - pad * 2).max(80),
                    edit_h,
                    SWP_NOZORDER,
                );
            }
            if !self.history_list_hwnd.is_invalid() {
                let _ = SetWindowPos(
                    self.history_list_hwnd,
                    None,
                    0,
                    top_h,
                    rc.right,
                    (rc.bottom - top_h).max(0),
                    SWP_NOZORDER,
                );
            }
        }
    }

    fn refresh_history_list(&mut self, query: &str) {
        self.history_panel_items =
            self.suggest_index
                .search_panel_items(query, self.history_bookmarks_only, 200);

        if self.history_list_hwnd.is_invalid() {
            return;
        }
        unsafe {
            let lb = self.history_list_hwnd;
            SendMessageW(lb, WM_SETREDRAW, Some(WPARAM(0)), Some(LPARAM(0)));
            SendMessageW(lb, LB_RESETCONTENT, None, None);
            let count = self.history_panel_items.len();
            SendMessageW(
                lb,
                LB_INITSTORAGE,
                Some(WPARAM(count)),
                Some(LPARAM((count * 128) as isize)),
            );
            // LB_ADDSTRING は同期的に文字列をコピーするので 1 行分で足りる。
            let mut wide = Vec::new();
            for item in &self.history_panel_items {
                write_display_line(&mut wide, item);
                wide.push(0);
                SendMessageW(
                    lb,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(wide.as_ptr() as isize)),
                );
            }
            if count > 0 {
                SendMessageW(lb, LB_SETCURSEL, Some(WPARAM(0)), Some(LPARAM(0)));
            }
            SendMessageW(lb, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0)));
            let _ = InvalidateRect(Some(lb), None, true);
        }
    }

    fn open_selected_history_item(&mut self) {
        if self.history_list_hwnd.is_invalid() || self.history_panel_items.is_empty() {
            return;
        }
        let sel = unsafe { SendMessageW(self.history_list_hwnd, LB_GETCURSEL, None, None).0 };
        let idx = if sel >= 0 { sel as usize } else { 0 };
        let Some(item) = self.history_panel_items.get(idx).cloned() else {
            return;
        };
        if !self.history_hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.history_hwnd, SW_HIDE);
            }
        }
        if item.is_bookmark && self.active_tab().is_some_and(|t| t.pinned) {
            self.open_new_tab(item.url, false);
        } else {
            self.navigate_active_to(&item.url);
            self.focus_active_webview();
        }
    }

    fn move_history_selection(&self, delta: isize) {
        if self.history_list_hwnd.is_invalid() || self.history_panel_items.is_empty() {
            return;
        }
        let len = self.history_panel_items.len() as isize;
        unsafe {
            let cur = SendMessageW(self.history_list_hwnd, LB_GETCURSEL, None, None).0;
            let next = if cur < 0 {
                0
            } else {
                (cur + delta).clamp(0, len - 1)
            };
            SendMessageW(
                self.history_list_hwnd,
                LB_SETCURSEL,
                Some(WPARAM(next as usize)),
                Some(LPARAM(0)),
            );
        }
    }

    fn open_list_panel(&mut self, bookmarks_only: bool) {
        self.start_storage_and_session_workers_once();
        self.hide_suggest();
        self.history_bookmarks_only = bookmarks_only;

        if self.history_hwnd.is_invalid() {
            static REG: std::sync::Once = std::sync::Once::new();
            register_popup_class_once(&REG, w!("WolfBHistoryPanel"), history_wnd_proc, false);
            let hinst = unsafe { GetModuleHandleW(None).unwrap_or_default() };
            let state_addr = self.self_weak.as_ptr() as usize;
            let title = if bookmarks_only {
                w!("ブックマーク - WolfB")
            } else {
                w!("履歴 - WolfB")
            };
            let wnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOOLWINDOW,
                    w!("WolfBHistoryPanel"),
                    title,
                    WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_THICKFRAME | WS_CLIPCHILDREN,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    self.scale(680),
                    self.scale(480),
                    Some(self.hwnd),
                    None,
                    Some(hinst.into()),
                    Some(state_addr as *const std::ffi::c_void),
                )
            };
            if let Ok(h) = wnd {
                self.history_hwnd = h;
                unsafe {
                    if let Ok(edit_hwnd) = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("EDIT"),
                        PCWSTR::null(),
                        WS_CHILD
                            | WS_VISIBLE
                            | WS_BORDER
                            | WS_TABSTOP
                            | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                        0,
                        0,
                        100,
                        24,
                        Some(h),
                        Some(HMENU(HIST_SEARCH_ID as *mut _)),
                        Some(hinst.into()),
                        None,
                    ) {
                        self.history_search_hwnd = edit_hwnd;
                        SendMessageW(
                            edit_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(self.ui_font.0 as usize)),
                            Some(LPARAM(1)),
                        );
                        let _ = SetWindowSubclass(
                            edit_hwnd,
                            Some(history_search_subclass_proc),
                            24,
                            state_addr,
                        );
                    }
                    if let Ok(lb_hwnd) = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("LISTBOX"),
                        PCWSTR::null(),
                        WS_CHILD | WS_VISIBLE | WS_VSCROLL | WINDOW_STYLE(LBS_NOTIFY as u32),
                        0,
                        0,
                        100,
                        100,
                        Some(h),
                        Some(HMENU(HIST_LIST_ID as *mut _)),
                        Some(hinst.into()),
                        None,
                    ) {
                        self.history_list_hwnd = lb_hwnd;
                        SendMessageW(
                            lb_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(self.ui_font.0 as usize)),
                            Some(LPARAM(1)),
                        );
                    }
                }
            } else {
                return;
            }
        } else {
            let title = HSTRING::from(if bookmarks_only {
                "ブックマーク - WolfB"
            } else {
                "履歴 - WolfB"
            });
            unsafe {
                let _ = SetWindowTextW(self.history_hwnd, &title);
            }
        }

        if !self.history_search_hwnd.is_invalid() {
            let cue = HSTRING::from(if bookmarks_only {
                "ブックマークを検索... (空白区切りAND・Enterで開く)"
            } else {
                "履歴を検索... (空白区切りAND・Enterで開く・↓で選択)"
            });
            self.suppress_hist_search = true;
            unsafe {
                let _ = SetWindowTextW(self.history_search_hwnd, w!(""));
                SendMessageW(
                    self.history_search_hwnd,
                    EM_SETCUEBANNER_MSG,
                    Some(WPARAM(1)),
                    Some(LPARAM(cue.as_ptr() as isize)),
                );
            }
            self.suppress_hist_search = false;
        }

        self.layout_history_panel();
        self.refresh_history_list("");
        unsafe {
            let _ = ShowWindow(self.history_hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.history_hwnd);
            if !self.history_search_hwnd.is_invalid() {
                let _ = SetFocus(Some(self.history_search_hwnd));
            } else if !self.history_list_hwnd.is_invalid() {
                let _ = SetFocus(Some(self.history_list_hwnd));
            }
        }
    }

    fn toggle_bookmark_active(&mut self) {
        self.start_storage_and_session_workers_once();
        let Some((url, title)) = self
            .active_tab()
            .map(|t| (t.url.clone(), t.title.clone()))
        else {
            return;
        };
        if url.is_empty() || url == "about:blank" || url.starts_with("data:") {
            return;
        }
        let now_bm = !self.suggest_index.is_bookmarked(&url);
        let ts = now_unix();
        self.suggest_index.set_bookmark(&url, &title, now_bm, ts);
        if let Some(st) = &mut self.storage {
            st.set_bookmark(url, title, now_bm, ts);
        }
        self.sidebar_tree_dirty = true;
        if self.sidebar_open {
            self.rebuild_sidebar_tree();
        }
        self.invalidate_chrome();
    }

    // === 左ペイン 仮想ブックマークツリー（comctl32不使用・817件構築 <0.5ms） ===
    fn invalidate_sidebar(&self) {
        let sb_w = self.sidebar_width();
        if sb_w <= 0 {
            return;
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let sb_rc = RECT {
            left: 0,
            top: self.chrome_height(),
            right: sb_w,
            bottom: rc.bottom,
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), Some(&sb_rc), false);
        }
    }

    fn clamp_sidebar_scroll(&mut self) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let pane_h = (rc.bottom - self.chrome_height()).max(0);
        let row_h = self.scale(SIDEBAR_ROW_H).max(1);
        let content_h = self.sidebar_tree.visible.len() as i32 * row_h;
        let max_scroll = (content_h - pane_h).max(0);
        self.sidebar_scroll_y = self.sidebar_scroll_y.clamp(0, max_scroll);
    }

    fn rebuild_sidebar_tree(&mut self) {
        if !self.sidebar_open {
            return;
        }
        let t0 = if perf::is_enabled() {
            Some(Instant::now())
        } else {
            None
        };
        self.sidebar_tree_dirty = false;
        let entries = self.suggest_index.bookmark_entries();
        self.sidebar_tree
            .rebuild(entries, self.config.expanded_folders.as_deref());
        let count = entries.len();
        let total = self.sidebar_tree.visible.len();
        if let Some(sel) = self.sidebar_selected {
            if total == 0 {
                self.sidebar_selected = None;
            } else if sel >= total {
                self.sidebar_selected = Some(total - 1);
            }
        }
        self.clamp_sidebar_scroll();
        self.invalidate_sidebar();

        if let Some(start) = t0 {
            perf::record_sidebar_build(start.elapsed().as_secs_f64() * 1000.0, count);
        }
    }

    fn ensure_sidebar_row_visible(&mut self, row: usize) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let pane_h = (rc.bottom - self.chrome_height()).max(0);
        let row_h = self.scale(SIDEBAR_ROW_H).max(1);
        let top_y = row as i32 * row_h;
        let bot_y = top_y + row_h;
        if top_y < self.sidebar_scroll_y {
            self.sidebar_scroll_y = top_y;
        } else if bot_y > self.sidebar_scroll_y + pane_h {
            self.sidebar_scroll_y = (bot_y - pane_h).max(0);
        }
        self.clamp_sidebar_scroll();
    }

    fn move_sidebar_selection(&mut self, delta: isize) {
        let total = self.sidebar_tree.visible.len();
        if !self.sidebar_open || total == 0 {
            return;
        }
        let next = match self.sidebar_selected {
            Some(cur) => (cur as isize + delta).clamp(0, (total - 1) as isize) as usize,
            None => 0,
        };
        if self.sidebar_selected != Some(next) {
            self.sidebar_selected = Some(next);
            self.ensure_sidebar_row_visible(next);
            self.invalidate_sidebar();
        }
    }

    fn delete_bookmark_by_url(&mut self, url: String) {
        let ts = now_unix();
        self.suggest_index.set_bookmark(&url, "", false, ts);
        if let Some(storage) = &mut self.storage {
            storage.set_bookmark(url, String::new(), false, ts);
        }
        self.sidebar_tree_dirty = true;
        if self.sidebar_open {
            self.rebuild_sidebar_tree();
        }
        self.invalidate_chrome();
    }

    fn execute_delete_sidebar_folder(&mut self, folder_path: String) {
        if folder_path.is_empty() {
            return;
        }
        self.suggest_index.delete_folder(&folder_path);
        if let Some(storage) = &self.storage {
            storage.delete_folder(folder_path.clone());
        }
        let prefix = format!("{folder_path}/");
        let mut exp = self.sidebar_tree.expanded_paths();
        exp.retain(|p| p != &folder_path && !p.starts_with(&prefix));
        self.config.expanded_folders = Some(exp);
        self.config.save_async(self.paths.config.clone());
        self.sidebar_tree_dirty = true;
        if self.sidebar_open {
            self.rebuild_sidebar_tree();
        }
        self.invalidate_chrome();
    }

    fn toggle_sidebar(&mut self) {
        self.sidebar_open = !self.sidebar_open;
        if self.sidebar_open {
            self.start_storage_and_session_workers_once();
        } else {
            self.sidebar_selected = None;
        }
        self.config.sidebar_open = self.sidebar_open;
        self.config.save_async(self.paths.config.clone());

        if self.sidebar_open && self.sidebar_tree_dirty {
            self.rebuild_sidebar_tree();
        }
        self.layout();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn scroll_sidebar(&mut self, wheel_delta: i16) {
        if !self.sidebar_open {
            return;
        }
        let step = self.scale(SIDEBAR_ROW_H) * 3;
        let dy = -(wheel_delta as i32) * step / 120;
        let prev = self.sidebar_scroll_y;
        self.sidebar_scroll_y += dy;
        self.clamp_sidebar_scroll();
        if self.sidebar_scroll_y != prev {
            self.invalidate_sidebar();
        }
    }

    fn click_sidebar_row(&mut self, row_idx: usize, new_tab: bool) {
        let Some(&(node_idx, _)) = self.sidebar_tree.visible.get(row_idx) else {
            return;
        };
        self.sidebar_selected = Some(row_idx);
        unsafe {
            let _ = SetFocus(Some(self.hwnd));
        }
        if let Some(url) = self.sidebar_tree.nodes[node_idx].url.clone() {
            let active_pinned = self.active_tab().is_some_and(|t| t.pinned);
            if new_tab {
                self.open_new_tab_next_to_active(url);
            } else if active_pinned {
                self.open_new_tab(url, false);
            } else {
                self.navigate_active_to(&url);
            }
            self.invalidate_sidebar();
        } else {
            // フォルダ行：1クリックで即開閉（ゼロクローン＆UTF-16先頭1文字のみ書換）＋展開状態を非同期保存
            self.sidebar_tree.toggle_folder(node_idx);
            self.config.expanded_folders = Some(self.sidebar_tree.expanded_paths());
            self.config.save_async(self.paths.config.clone());
            self.clamp_sidebar_scroll();
            self.invalidate_sidebar();
        }
    }

    // === 左ペイン 超軽量ドラッグ＆ドロップ並び替え（OLE/comctl32不使用・非ドラッグ時ゼロコスト） ===
    fn begin_sidebar_drag(&mut self, row: usize, x: i32, y: i32) {
        self.hide_suggest();
        self.sidebar_drag = Some(SidebarDrag {
            src_row: row,
            start_x: x,
            start_y: y,
            active: false,
            drop: None,
        });
        unsafe {
            SetCapture(self.hwnd);
        }
    }

    fn compute_sidebar_drop(&self, x: i32, y: i32) -> Option<SidebarDropPos> {
        let sb_w = self.sidebar_width();
        let top = self.chrome_height();
        let total = self.sidebar_tree.visible.len();
        if sb_w <= 0 || total == 0 || x < -self.scale(24) || x > sb_w + self.scale(24) {
            return None;
        }
        let row_h = self.scale(SIDEBAR_ROW_H).max(1);
        let rel_y = y - top + self.sidebar_scroll_y;
        if rel_y < 0 {
            return Some(SidebarDropPos::Before(0));
        }
        let row = (rel_y / row_h) as usize;
        if row >= total {
            return Some(SidebarDropPos::After(total - 1));
        }
        let in_row = rel_y - (row as i32) * row_h;
        let (node_idx, _) = self.sidebar_tree.visible[row];
        let is_folder = self.sidebar_tree.nodes[node_idx].url.is_none();
        if is_folder {
            let q = (row_h / 4).max(4);
            if in_row < q {
                Some(SidebarDropPos::Before(row))
            } else if in_row >= row_h - q {
                Some(SidebarDropPos::After(row))
            } else {
                Some(SidebarDropPos::Into(row))
            }
        } else if in_row < row_h / 2 {
            Some(SidebarDropPos::Before(row))
        } else {
            Some(SidebarDropPos::After(row))
        }
    }

    fn update_sidebar_drag(&mut self, x: i32, y: i32) {
        let threshold = self.scale(4).max(4);
        let Some(ref mut drag) = self.sidebar_drag else {
            return;
        };
        if !drag.active {
            if (x - drag.start_x).abs() < threshold && (y - drag.start_y).abs() < threshold {
                return;
            }
            drag.active = true;
        }

        // 上下端付近での自動スクロール（タイマー不要・マウス移動時のみ）
        let top = self.chrome_height();
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let edge = self.scale(14);
        let row_h = self.scale(SIDEBAR_ROW_H).max(1);
        let prev_scroll = self.sidebar_scroll_y;
        if y < top + edge {
            self.sidebar_scroll_y -= row_h / 2;
            self.clamp_sidebar_scroll();
        } else if y > rc.bottom - edge {
            self.sidebar_scroll_y += row_h / 2;
            self.clamp_sidebar_scroll();
        }

        let new_drop = self.compute_sidebar_drop(x, y);
        let changed = self
            .sidebar_drag
            .as_ref()
            .is_some_and(|d| d.drop != new_drop)
            || self.sidebar_scroll_y != prev_scroll;
        if let Some(ref mut d) = self.sidebar_drag {
            d.drop = new_drop;
        }
        if changed {
            self.invalidate_sidebar();
        }
    }

    fn finish_sidebar_drag(&mut self) {
        let Some(drag) = self.sidebar_drag.take() else {
            return;
        };
        unsafe {
            let _ = ReleaseCapture();
        }
        if drag.active {
            if let Some(drop_pos) = drag.drop {
                self.commit_sidebar_drop(drag.src_row, drop_pos);
            }
            self.invalidate_sidebar();
        } else {
            let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
            self.click_sidebar_row(drag.src_row, ctrl);
        }
    }

    fn cancel_sidebar_drag(&mut self) {
        if self.sidebar_drag.take().is_some() {
            self.invalidate_sidebar();
        }
    }

    fn drag_item_at_row(&self, row: usize) -> Option<DragItem> {
        let &(node_idx, _) = self.sidebar_tree.visible.get(row)?;
        let node = &self.sidebar_tree.nodes[node_idx];
        if let Some(ref url) = node.url {
            Some(DragItem::Bookmark(url.clone()))
        } else if !node.folder_path.is_empty() {
            Some(DragItem::Folder(node.folder_path.clone()))
        } else {
            None
        }
    }

    fn commit_sidebar_drop(&mut self, src_row: usize, drop_pos: SidebarDropPos) {
        let (dst_row, kind) = match drop_pos {
            SidebarDropPos::Before(r) => (r, DropKind::Before),
            SidebarDropPos::After(r) => (r, DropKind::After),
            SidebarDropPos::Into(r) => (r, DropKind::Into),
        };
        if src_row == dst_row {
            return;
        }
        let (Some(src), Some(dst)) = (self.drag_item_at_row(src_row), self.drag_item_at_row(dst_row))
        else {
            return;
        };
        let Some((new_entries, renamed_folder)) =
            reorder_bookmark_entries(self.suggest_index.bookmark_entries(), &src, &dst, kind)
        else {
            return;
        };

        let updates = self.suggest_index.apply_bookmark_tree_order(new_entries);
        if let Some(st) = &self.storage {
            st.reorder_bookmarks(updates);
        }

        // フォルダ階層が変わった場合は展開状態リストも自動追従
        if let Some((old_path, new_path)) = renamed_folder {
            let old_prefix = format!("{old_path}/");
            let mut exp = self.sidebar_tree.expanded_paths();
            for p in &mut exp {
                if *p == old_path {
                    *p = new_path.clone();
                } else if let Some(rest) = p.strip_prefix(&old_prefix) {
                    *p = format!("{new_path}/{rest}");
                }
            }
            self.config.expanded_folders = Some(exp);
            self.config.save_async(self.paths.config.clone());
        } else if kind == DropKind::Into {
            // フォルダ内へドロップした時は中身が見えるように対象フォルダを展開
            if let DragItem::Folder(ref target_f) = dst {
                let mut exp = self.sidebar_tree.expanded_paths();
                if !exp.iter().any(|p| p == target_f) {
                    exp.push(target_f.clone());
                    self.config.expanded_folders = Some(exp);
                    self.config.save_async(self.paths.config.clone());
                }
            }
        }

        self.sidebar_tree_dirty = true;
        if self.sidebar_open {
            self.rebuild_sidebar_tree();
        }
    }

    fn ensure_rename_popup(&mut self) {
        if !self.rename_ui.hwnd.is_invalid() || self.hwnd.is_invalid() {
            return;
        }
        static REG: std::sync::Once = std::sync::Once::new();
        register_popup_class_once(&REG, w!("WolfBRenamePopup"), rename_wnd_proc, true);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let state_addr = self.self_weak.as_ptr() as usize;
            let w = self.scale(320);
            let h = self.scale(132);
            let Ok(popup) = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("WolfBRenamePopup"),
                w!("名前を変更"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                Some(self.hwnd),
                None,
                Some(hinst.into()),
                Some(state_addr as *const std::ffi::c_void),
            ) else {
                return;
            };
            self.rename_ui.hwnd = popup;
            let font = self.ui_font;
            let mk = |class: PCWSTR, text: PCWSTR, style: WINDOW_STYLE, id: isize| -> HWND {
                let hw = CreateWindowExW(
                    Default::default(),
                    class,
                    text,
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    10,
                    10,
                    Some(popup),
                    Some(HMENU(id as *mut _)),
                    Some(hinst.into()),
                    None,
                )
                .unwrap_or_default();
                if !hw.is_invalid() {
                    SendMessageW(
                        hw,
                        WM_SETFONT,
                        Some(WPARAM(font.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
                hw
            };
            self.rename_ui.label = mk(w!("STATIC"), w!("新しい名前:"), WINDOW_STYLE(0), 0);
            self.rename_ui.edit = mk(
                w!("EDIT"),
                PCWSTR::null(),
                WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                RENAME_EDIT_ID,
            );
            self.rename_ui.ok_btn = mk(
                w!("BUTTON"),
                w!("OK"),
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                RENAME_OK_ID,
            );
            self.rename_ui.cancel_btn = mk(
                w!("BUTTON"),
                w!("キャンセル"),
                WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                RENAME_CANCEL_ID,
            );
            if !self.rename_ui.edit.is_invalid() {
                let _ = SetWindowSubclass(
                    self.rename_ui.edit,
                    Some(rename_edit_subclass_proc),
                    21,
                    state_addr,
                );
            }
        }
        self.layout_rename_popup();
    }

    fn layout_rename_popup(&self) {
        if self.rename_ui.hwnd.is_invalid() {
            return;
        }
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.rename_ui.hwnd, &mut rc);
            let m = self.scale(10);
            let gap = self.scale(6);
            let w = (rc.right - m * 2).max(120);
            let lbl_h = self.scale(18);
            let edit_h = self.scale(24);
            let btn_h = self.scale(26);
            let btn_w = self.scale(86);

            let mv = |hw: HWND, x: i32, y: i32, cw: i32, ch: i32| {
                if !hw.is_invalid() {
                    let _ = SetWindowPos(hw, None, x, y, cw, ch, SWP_NOZORDER);
                }
            };
            let mut y = m;
            mv(self.rename_ui.label, m, y, w, lbl_h);
            y += lbl_h + self.scale(4);
            mv(self.rename_ui.edit, m, y, w, edit_h);
            y += edit_h + gap * 2;
            let cancel_x = m + w - btn_w;
            let ok_x = cancel_x - gap - btn_w;
            mv(self.rename_ui.ok_btn, ok_x, y, btn_w, btn_h);
            mv(self.rename_ui.cancel_btn, cancel_x, y, btn_w, btn_h);
        }
    }

    fn open_rename_popup(
        &mut self,
        target: RenameTarget,
        caption: &str,
        initial: &str,
        client_x: i32,
        client_y: i32,
    ) {
        self.ensure_rename_popup();
        if self.rename_ui.hwnd.is_invalid() {
            return;
        }
        self.rename_ui.target = target;
        let cap_w = HSTRING::from(caption);
        let init_w = HSTRING::from(initial);
        let mut pt = POINT {
            x: client_x.max(8),
            y: client_y.max(8),
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let _ = SetWindowTextW(self.rename_ui.hwnd, &cap_w);
            let _ = SetWindowTextW(self.rename_ui.edit, &init_w);
            let w = self.scale(320);
            let h = self.scale(132);
            let _ = SetWindowPos(
                self.rename_ui.hwnd,
                None,
                pt.x,
                pt.y,
                w,
                h,
                SWP_NOZORDER,
            );
            self.layout_rename_popup();
            let _ = ShowWindow(self.rename_ui.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.rename_ui.hwnd);
            let _ = SetFocus(Some(self.rename_ui.edit));
            SendMessageW(
                self.rename_ui.edit,
                EM_SETSEL,
                Some(WPARAM(0)),
                Some(LPARAM(-1)),
            );
        }
    }

    fn close_rename_popup(&mut self) {
        self.rename_ui.target = RenameTarget::None;
        if !self.rename_ui.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.rename_ui.hwnd, SW_HIDE);
            }
        }
    }

    fn commit_rename(&mut self) {
        let raw = get_hwnd_text(self.rename_ui.edit);
        let new_name = raw.trim().to_string();
        let target = std::mem::take(&mut self.rename_ui.target);
        if !self.rename_ui.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.rename_ui.hwnd, SW_HIDE);
            }
        }
        if new_name.is_empty() {
            return;
        }
        match target {
            RenameTarget::Bookmark { url } => {
                self.suggest_index.rename_bookmark(&url, &new_name);
                if let Some(st) = &self.storage {
                    st.rename_bookmark(url, new_name);
                }
                self.sidebar_tree_dirty = true;
                if self.sidebar_open {
                    self.rebuild_sidebar_tree();
                }
            }
            RenameTarget::Folder { old_path } => {
                // '/' は階層区切りのため安全な文字へ置換
                let safe_seg = new_name.replace('/', "／");
                let new_path = match old_path.rsplit_once('/') {
                    Some((parent, _)) => format!("{parent}/{safe_seg}"),
                    None => safe_seg,
                };
                if new_path != old_path {
                    self.suggest_index.rename_folder(&old_path, &new_path);
                    if let Some(st) = &self.storage {
                        st.rename_folder(old_path.clone(), new_path.clone());
                    }
                    // 展開状態保存リストのパスも自動追従
                    let old_prefix = format!("{old_path}/");
                    let mut exp = self.sidebar_tree.expanded_paths();
                    for p in &mut exp {
                        if *p == old_path {
                            *p = new_path.clone();
                        } else if let Some(rest) = p.strip_prefix(&old_prefix) {
                            *p = format!("{new_path}/{rest}");
                        }
                    }
                    self.config.expanded_folders = Some(exp);
                    self.config.save_async(self.paths.config.clone());
                    self.sidebar_tree_dirty = true;
                    if self.sidebar_open {
                        self.rebuild_sidebar_tree();
                    }
                }
            }
            RenameTarget::None => {}
        }
    }

    /// 複数URLをまとめて新しいタブで開く（1回レイアウト＋先頭を即表示・残りは裏で非同期先行ロード）
    fn open_urls_in_new_tabs(&mut self, urls: Vec<String>) {
        if urls.is_empty() {
            return;
        }
        self.hide_suggest();

        if let Some(old_tab) = self.tabs.get(self.active_index) {
            if let Some(wv) = &old_tab.webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }

        let first_new_idx = self.tabs.len();
        self.forget_all_openers();
        for (offset, url) in urls.into_iter().enumerate() {
            let id = self.alloc_tab_id();
            let mut tab = Tab::new(id, url, String::new());
            if offset == 0 {
                self.active_seq += 1;
                tab.last_active_seq = self.active_seq;
            }
            self.tabs.push(tab);
            if offset > 0 {
                self.preload_queue.push_back(id);
            }
        }

        self.active_index = first_new_idx;
        self.layout();
        // 先頭タブを即表示（予備WebViewがあれば~2msで割当）
        self.ensure_active_tab_webview();
        // 残りの全タブを並行上限 MAX_CONCURRENT_PRELOAD で順次バックグラウンド先行ロード
        self.pump_preload_queue();

        self.sync_window_chrome_for_active();
        self.save_session_async();
    }

    /// 並行数を抑えつつキュー内の全タブを自動で裏ロード完了させる
    fn pump_preload_queue(&mut self) {
        if self.closing || self.preload_queue.is_empty() {
            return;
        }
        let (Some(env), Some(state_rc)) = (self.env.clone(), self.self_weak.upgrade()) else {
            return;
        };
        let bounds = self.webview_bounds();
        let hwnd = self.hwnd;

        let mut in_flight = self.tabs.iter().filter(|t| t.bg_preloading).count();
        let mut live_or_creating = self
            .tabs
            .iter()
            .filter(|t| t.webview.is_some() || t.creating)
            .count();

        let limit = self.preload_limit();
        if limit == 0 {
            // Recheck only while a queue is stalled by memory pressure.
            unsafe { let _ = SetTimer(Some(hwnd), resources::RETRY, 3000, None); }
            return;
        }
        while in_flight < limit && live_or_creating < MAX_LIVE_WEBVIEWS {
            let Some(tab_id) = self.preload_queue.pop_front() else {
                break;
            };
            let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
                continue;
            };
            if self.tabs[pos].webview.is_some() || self.tabs[pos].creating {
                continue;
            }
            self.tabs[pos].creating = true;
            self.tabs[pos].bg_preloading = true;
            in_flight += 1;
            live_or_creating += 1;

            let st_cb = state_rc.clone();
            let blocker = self.adblocker.clone();
            let dl_dir = self.download_dir.clone();
            create_controller_async(
                &env,
                hwnd,
                bounds,
                false,
                tab_id,
                blocker,
                dl_dir,
                None,
                move |ev| {
                    handle_webview_event(&st_cb, ev);
                },
            );
        }
    }

    /// SPEC §6.2: サイト単位の広告ブロック無効化トグル（ホワイトリストを config.toml へ保存）
    fn toggle_shield_active(&mut self) {
        let Some(url) = self.active_tab().map(|t| t.url.clone()) else {
            return;
        };
        let host = extract_host_lower(&url);
        if host.is_empty() {
            return;
        }
        let (_now_whitelisted, new_list) = self.adblocker.toggle_site_whitelist(&host);
        self.config.block_whitelist = new_list;
        self.config.save_async(self.paths.config.clone());
        self.invalidate_chrome();
        // 設定変更を即反映するため現在ページをリロード
        if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
            unsafe {
                let _ = wv.webview.Reload();
            }
        }
    }

    /// 広告ブロックリスト読込のみ初回 Navigate() 直後に開始（初回ページの広告遮断を維持）
    fn start_adblock_worker_once(&mut self) {
        if self.adblock_started {
            return;
        }
        self.adblock_started = true;
        self.adblocker
            .start_background_load(self.paths.blocklist.clone());
    }

    /// SQLite（履歴30日整理・インデックス読込・サイドバー構築）とセッション保存は初回ナビ完了後に起動し、
    /// 初回ページ表示とのディスクI/O・UIスレッド競合を完全排除する
    fn start_storage_and_session_workers_once(&mut self) {
        if self.bg_workers_started {
            return;
        }
        self.bg_workers_started = true;
        if !self.launch.no_session && self.session_saver.is_none() {
            self.session_saver = Some(SessionSaver::spawn(self.paths.session.clone()));
        }
        let db_path = self.paths.db.clone();
        self.storage = Some(StorageHandle::spawn(db_path, self.hwnd.0 as isize));
    }

    // === SPEC §7.5: ページ内検索バー（初回 Ctrl+F 時に遅延生成） ===
    fn ensure_find_hwnd(&mut self) {
        if !self.find_hwnd.is_invalid() || self.hwnd.is_invalid() {
            return;
        }
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let state_addr = self.self_weak.as_ptr() as usize;
            if let Ok(find_e) = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                PCWSTR::null(),
                WS_CHILD | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                0,
                0,
                200,
                22,
                Some(self.hwnd),
                Some(HMENU(FIND_EDIT_ID as *mut _)),
                Some(hinst.into()),
                None,
            ) {
                self.find_hwnd = find_e;
                SendMessageW(
                    find_e,
                    WM_SETFONT,
                    Some(WPARAM(self.ui_font.0 as usize)),
                    Some(LPARAM(1)),
                );
                let _ = SetWindowSubclass(find_e, Some(find_subclass_proc), 2, state_addr);
            }
        }
    }

    fn open_find_bar(&mut self) {
        self.hide_suggest();
        self.ensure_find_hwnd();
        if !self.find_visible {
            self.find_visible = true;
            self.layout();
            if !self.find_hwnd.is_invalid() {
                unsafe {
                    let _ = ShowWindow(self.find_hwnd, SW_SHOW);
                }
            }
            self.invalidate_chrome();
        }
        if !self.find_hwnd.is_invalid() {
            unsafe {
                let _ = SetFocus(Some(self.find_hwnd));
                SendMessageW(
                    self.find_hwnd,
                    EM_SETSEL,
                    Some(WPARAM(0)),
                    Some(LPARAM(-1)),
                );
            }
        }
        if !self.get_find_text().is_empty() {
            self.start_find_from_bar();
        }
    }

    fn stop_active_find_session(&mut self) {
        let prev_tid = self.find_active_tab_id;
        if prev_tid != 0 {
            if let Some(wv) = self
                .tabs
                .iter()
                .find(|t| t.id == prev_tid)
                .and_then(|t| t.webview.as_ref())
            {
                stop_find_in_page(wv);
            }
        }
        if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
            stop_find_in_page(wv);
        }
        self.find_active_query.clear();
        self.find_active_tab_id = 0;
        self.find_match_active = -1;
        self.find_match_total = 0;
    }

    fn close_find_bar(&mut self) {
        if !self.find_visible {
            return;
        }
        self.find_visible = false;
        self.stop_active_find_session();
        if !self.find_hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.find_hwnd, SW_HIDE);
            }
        }
        self.layout();
        self.invalidate_chrome();
        self.focus_active_webview();
    }

    fn get_find_text(&self) -> String {
        if self.find_hwnd.is_invalid() {
            return String::new();
        }
        unsafe {
            let len = GetWindowTextLengthW(self.find_hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let copied = GetWindowTextW(self.find_hwnd, &mut buf);
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }

    /// 検索ボックス入力内容でアクティブタブのネイティブ検索を開始（インクリメンタル検索対応）
    fn start_find_from_bar(&mut self) {
        if !self.find_visible {
            return;
        }
        let q = self.get_find_text();
        if q.is_empty() {
            self.stop_active_find_session();
            self.invalidate_chrome();
            return;
        }
        let Some(cur_tid) = self.active_tab().map(|t| t.id) else {
            return;
        };
        if self.find_active_tab_id != 0 && self.find_active_tab_id != cur_tid {
            let prev_tid = self.find_active_tab_id;
            if let Some(wv) = self
                .tabs
                .iter()
                .find(|t| t.id == prev_tid)
                .and_then(|t| t.webview.as_ref())
            {
                stop_find_in_page(wv);
            }
        }
        let Some(state_rc) = self.self_weak.upgrade() else {
            return;
        };
        let env = self.env.as_ref();
        let started_native = if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
            let st_cb = state_rc;
            start_find_in_page(env, wv, &q, move |tab_id, active, total| {
                handle_webview_event(
                    &st_cb,
                    WebViewEvent::FindMatchesUpdated {
                        tab_id,
                        active,
                        total,
                    },
                );
            })
        } else {
            false
        };
        self.find_active_query = q;
        self.find_active_tab_id = cur_tid;
        if !started_native {
            self.find_match_active = -1;
            self.find_match_total = 0;
        }
        self.invalidate_chrome();
    }

    fn execute_find(&mut self, backwards: bool) {
        let q = self.get_find_text();
        if q.is_empty() {
            self.stop_active_find_session();
            self.invalidate_chrome();
            return;
        }
        let cur_tid = self.active_tab().map(|t| t.id).unwrap_or(0);
        if self.find_active_query == q && self.find_active_tab_id == cur_tid && cur_tid != 0 {
            if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
                step_find_in_page(wv, &q, backwards);
            }
        } else {
            self.start_find_from_bar();
        }
    }

    // === PW Vault ネイティブポップアップ（初回クリック時に遅延生成） ===
    fn pwv_controls(&self) -> impl Fn(PCWSTR, PCWSTR, WINDOW_STYLE, isize) -> HWND + use<> {
        let popup = self.pwv_ui.hwnd;
        let font = self.ui_font;
        let hinst = unsafe { GetModuleHandleW(None) }.unwrap_or_default();
        move |class, text, style, id| unsafe {
            let hw = CreateWindowExW(
                Default::default(), class, text, WS_CHILD | style, 0, 0, 10, 10,
                Some(popup), Some(HMENU(id as *mut _)), Some(hinst.into()), None,
            ).unwrap_or_default();
            if !hw.is_invalid() {
                SendMessageW(hw, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            }
            hw
        }
    }

    fn ensure_pwv_popup(&mut self) {
        if !self.pwv_ui.hwnd.is_invalid() || self.hwnd.is_invalid() {
            return;
        }
        static REG: std::sync::Once = std::sync::Once::new();
        register_popup_class_once(&REG, w!("WolfBPwVaultPopup"), pwv_wnd_proc, true);
        unsafe {
            let hinst = GetModuleHandleW(None).unwrap_or_default();
            let state_addr = self.self_weak.as_ptr() as usize;
            let w = self.scale(350);
            let h = self.scale(340);
            let Ok(popup) = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("WolfBPwVaultPopup"),
                w!("PW Vault"),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                w,
                h,
                Some(self.hwnd),
                None,
                Some(hinst.into()),
                Some(state_addr as *const std::ffi::c_void),
            ) else {
                return;
            };
            self.pwv_ui.hwnd = popup;

            let mk = self.pwv_controls();

            self.pwv_ui.code_label = mk(w!("STATIC"), w!("セットアップコード (PWV1....):"), WINDOW_STYLE(0), 0);
            self.pwv_ui.code_edit = mk(
                w!("EDIT"),
                PCWSTR::null(),
                WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                PWV_CODE_EDIT_ID,
            );
            self.pwv_ui.pw_label = mk(w!("STATIC"), w!("マスターパスワード:"), WINDOW_STYLE(0), 0);
            self.pwv_ui.pw_edit = mk(
                w!("EDIT"),
                PCWSTR::null(),
                WS_BORDER
                    | WS_TABSTOP
                    | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | ES_PASSWORD as u32),
                PWV_PW_EDIT_ID,
            );
            self.pwv_ui.submit_btn = mk(
                w!("BUTTON"),
                w!("ロック解除"),
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                PWV_SUBMIT_BTN_ID,
            );
            self.pwv_ui.alt_btn = mk(
                w!("BUTTON"),
                w!("再設定"),
                WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                PWV_ALT_BTN_ID,
            );

            self.pwv_ui.search_edit = mk(
                w!("EDIT"),
                PCWSTR::null(),
                WS_BORDER | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                PWV_SEARCH_EDIT_ID,
            );
            self.pwv_ui.sync_btn = mk(
                w!("BUTTON"),
                w!("同期"),
                WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                PWV_SYNC_BTN_ID,
            );
            self.pwv_ui.lock_btn = mk(
                w!("BUTTON"),
                w!("ロック"),
                WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                PWV_LOCK_BTN_ID,
            );
            self.pwv_ui.list_box = mk(
                w!("LISTBOX"),
                PCWSTR::null(),
                WS_BORDER
                    | WS_VSCROLL
                    | WS_TABSTOP
                    | WINDOW_STYLE(LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32),
                PWV_LIST_ID,
            );
            self.pwv_ui.fill_btn = mk(
                w!("BUTTON"),
                w!("入力"),
                WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                PWV_FILL_BTN_ID,
            );
            self.pwv_ui.copy_id_btn = mk(
                w!("BUTTON"),
                w!("IDコピー"),
                WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                PWV_COPY_ID_BTN_ID,
            );
            self.pwv_ui.copy_pw_btn = mk(
                w!("BUTTON"),
                w!("PWコピー"),
                WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                PWV_COPY_PW_BTN_ID,
            );
            self.pwv_ui.change_btn = mk(
                w!("BUTTON"), w!("PW変更"), WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                PWV_CHANGE_BTN_ID,
            );
            self.pwv_ui.status_label = mk(w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0), PWV_STATUS_ID);

            if !self.pwv_ui.code_edit.is_invalid() {
                let _ = SetWindowSubclass(self.pwv_ui.code_edit, Some(pwv_edit_subclass_proc), 11, state_addr);
            }
            if !self.pwv_ui.pw_edit.is_invalid() {
                let _ = SetWindowSubclass(self.pwv_ui.pw_edit, Some(pwv_edit_subclass_proc), 12, state_addr);
            }
            if !self.pwv_ui.search_edit.is_invalid() {
                let _ = SetWindowSubclass(self.pwv_ui.search_edit, Some(pwv_edit_subclass_proc), 13, state_addr);
            }
        }
        self.layout_pwv_popup();
    }

    fn layout_pwv_popup(&self) {
        if self.pwv_ui.hwnd.is_invalid() {
            return;
        }
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(self.pwv_ui.hwnd, &mut rc);
            let m = self.scale(10);
            let gap = self.scale(6);
            let w = (rc.right - m * 2).max(120);
            let lbl_h = self.scale(18);
            let edit_h = self.scale(24);
            let btn_h = self.scale(26);
            let status_h = self.scale(20);
            let status_y = (rc.bottom - m - status_h).max(m);

            let mv = |hw: HWND, x: i32, y: i32, cw: i32, ch: i32| {
                if !hw.is_invalid() {
                    let _ = SetWindowPos(hw, None, x, y, cw, ch, SWP_NOZORDER);
                }
            };

            // Setup / Locked レイアウト
            let mut y = m;
            let editing = self.pwv_ui.editing.is_some();
            if editing {
                mv(self.pwv_ui.target_label, m, y, w, lbl_h * 3 + gap);
                y += lbl_h * 3 + gap * 2;
            } else if self.pwv_ui.setup_mode {
                mv(self.pwv_ui.code_label, m, y, w, lbl_h);
                y += lbl_h + self.scale(2);
                mv(self.pwv_ui.code_edit, m, y, w, edit_h);
                y += edit_h + gap * 2;
            }
            mv(self.pwv_ui.pw_label, m, y, w, lbl_h);
            y += lbl_h + self.scale(2);
            mv(self.pwv_ui.pw_edit, m, y, w, edit_h);
            y += edit_h + gap * 2;
            if editing {
                mv(self.pwv_ui.code_label, m, y, w, lbl_h);
                y += lbl_h + self.scale(2);
                mv(self.pwv_ui.confirm_edit, m, y, w, edit_h);
                y += edit_h + gap * 2;
            }
            let alt_w = self.scale(90);
            let sub_w = (w - alt_w - gap).max(80);
            mv(self.pwv_ui.submit_btn, m, y, sub_w, btn_h);
            mv(self.pwv_ui.alt_btn, m + sub_w + gap, y, alt_w, btn_h);

            // Unlocked レイアウト
            let top_btn_w = self.scale(54);
            let search_w = (w - top_btn_w * 2 - gap * 2).max(80);
            mv(self.pwv_ui.search_edit, m, m, search_w, edit_h);
            mv(self.pwv_ui.sync_btn, m + search_w + gap, m, top_btn_w, edit_h);
            mv(
                self.pwv_ui.lock_btn,
                m + search_w + gap * 2 + top_btn_w,
                m,
                top_btn_w,
                edit_h,
            );

            let btn_row_y = (status_y - gap - btn_h).max(m + edit_h + gap);
            let list_y = m + edit_h + gap;
            let list_h = (btn_row_y - gap - list_y).max(60);
            mv(self.pwv_ui.list_box, m, list_y, w, list_h);

            let act_w = (w - gap * 3) / 4;
            mv(self.pwv_ui.fill_btn, m, btn_row_y, act_w, btn_h);
            mv(
                self.pwv_ui.copy_id_btn,
                m + act_w + gap,
                btn_row_y,
                act_w,
                btn_h,
            );
            mv(
                self.pwv_ui.copy_pw_btn,
                m + (act_w + gap) * 2,
                btn_row_y,
                act_w,
                btn_h,
            );
            mv(
                self.pwv_ui.change_btn,
                m + (act_w + gap) * 3,
                btn_row_y,
                w - (act_w + gap) * 3,
                btn_h,
            );

            mv(self.pwv_ui.status_label, m, status_y, w, status_h);
        }
    }

    fn toggle_pwv_popup(&mut self) {
        self.ensure_pwv_popup();
        if self.pwv_ui.hwnd.is_invalid() {
            return;
        }
        unsafe {
            if IsWindowVisible(self.pwv_ui.hwnd).as_bool() {
                self.hide_pwv_popup();
                self.focus_active_webview();
                return;
            }
        }
        if !self.pwv.is_unlocked() {
            self.pwv_ui.setup_mode = !self.pwv.has_config();
        } else {
            self.pwv_ui.setup_mode = false;
        }
        self.pwv_ui.candidates.clear();
        self.apply_pwv_popup_mode();
        if self.pwv_ui.pending_status {
            self.pwv_ui.pending_status = false;
        } else if self.pwv.is_unlocked() && self.pwv_ui.editing.is_none() {
            let m = self.pwv_ui.candidates.iter().filter(|r| r.is_matched).count();
            self.pwv_set_status(&format!(
                "このページ一致: {m}件 / 全{}件",
                self.pwv.item_count()
            ));
        }

        // キーボタン直下に配置
        let mut pt = POINT {
            x: self.pwv_rect.right,
            y: self.pwv_rect.bottom + self.scale(4),
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
            let w = self.scale(350);
            let h = self.scale(if self.pwv.is_unlocked() {
                340
            } else if self.pwv_ui.setup_mode {
                235
            } else {
                175
            });
            let x = (pt.x - w).max(8);
            let _ = SetWindowPos(self.pwv_ui.hwnd, None, x, pt.y, w, h, SWP_NOZORDER);
            self.layout_pwv_popup();
            let _ = ShowWindow(self.pwv_ui.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.pwv_ui.hwnd);
            if self.pwv_ui.editing.is_some() {
                let _ = SetFocus(Some(self.pwv_ui.hwnd));
            } else if self.pwv.is_unlocked() {
                let _ = SetFocus(Some(self.pwv_ui.search_edit));
            } else if self.pwv_ui.setup_mode {
                let _ = SetFocus(Some(self.pwv_ui.code_edit));
            } else {
                let _ = SetFocus(Some(self.pwv_ui.pw_edit));
            }
        }
    }

    fn hide_pwv_popup(&mut self) {
        if self.pwv_ui.editing.is_some() && !self.pwv.is_busy() {
            self.finish_pwv_change("");
        }
        if !self.pwv_ui.hwnd.is_invalid() {
            unsafe {
                let _ = SetWindowTextW(self.pwv_ui.pw_edit, w!(""));
                let _ = SetWindowTextW(self.pwv_ui.confirm_edit, w!(""));
                let _ = SetWindowTextW(self.pwv_ui.code_edit, w!(""));
                let _ = ShowWindow(self.pwv_ui.hwnd, SW_HIDE);
            }
        }
    }

    fn begin_pwv_change(&mut self) {
        if self.pwv.is_busy() || self.pwv_ui.editing.is_some() {
            self.pwv_set_status("同期完了後に変更できます");
            return;
        }
        let sel = unsafe { SendMessageW(self.pwv_ui.list_box, LB_GETCURSEL, None, None).0 };
        let Some(&CandidateRow { idx, .. }) = self.pwv_ui.candidates.get(sel as usize) else {
            self.pwv_set_status("変更する項目を選択してください");
            return;
        };
        let Some(item) = self.pwv.get_item(idx) else { return };
        let host = item.urls.first().map(|u| crate::pwvault::host_of(&u.url)).unwrap_or_default();
        let target = HSTRING::from(format!("{}\r\n{}\r\nID  {}", item.name, host, item.username));
        unsafe {
            let mk = self.pwv_controls();
            if self.pwv_ui.target_label.is_invalid() {
                // SS_NOPREFIX | SS_ENDELLIPSIS。ID中の & をそのまま表示する。
                self.pwv_ui.target_label = mk(w!("STATIC"), PCWSTR::null(), WINDOW_STYLE(0x4080), 0);
            }
            if self.pwv_ui.confirm_edit.is_invalid() {
                let confirm = mk(
                    w!("EDIT"), PCWSTR::null(), WS_BORDER | WS_TABSTOP
                        | WINDOW_STYLE((ES_AUTOHSCROLL | ES_PASSWORD) as u32), PWV_CONFIRM_EDIT_ID,
                );
                if !confirm.is_invalid() {
                    let _ = SetWindowSubclass(confirm, Some(pwv_edit_subclass_proc), 14,
                                              self.self_weak.as_ptr() as usize);
                }
                self.pwv_ui.confirm_edit = confirm;
            }
            if self.pwv_ui.target_label.is_invalid() || self.pwv_ui.confirm_edit.is_invalid()
                || self.pwv_ui.pw_edit.is_invalid() {
                self.pwv_set_status("変更画面を開けませんでした");
                return;
            }
            let _ = SetWindowTextW(self.pwv_ui.target_label, &target);
            let _ = SetWindowTextW(self.pwv_ui.pw_edit, w!(""));
            self.pwv_ui.editing = Some(idx);
            self.apply_pwv_popup_mode();
            self.pwv_set_status("Vaultの保存内容のみ変更します");
            let _ = SetFocus(Some(self.pwv_ui.pw_edit));
        }
    }

    fn finish_pwv_change(&mut self, status: &str) {
        self.pwv_ui.editing = None;
        unsafe {
            let _ = SetWindowTextW(self.pwv_ui.pw_edit, w!(""));
            let _ = SetWindowTextW(self.pwv_ui.confirm_edit, w!(""));
            let _ = SetWindowTextW(self.pwv_ui.target_label, w!(""));
            self.apply_pwv_popup_mode();
            self.pwv_set_status(status);
            if IsWindowVisible(self.pwv_ui.hwnd).as_bool() {
                let _ = SetFocus(Some(self.pwv_ui.list_box));
            } else {
                self.pwv_ui.pending_status = !status.is_empty();
            }
        }
    }

    fn submit_pwv_change(&mut self, idx: usize, pw: Sensitive<String>) {
        if pw.is_empty() {
            self.pwv_set_status("新しいパスワードを入力してください");
            return;
        }
        if pw != Sensitive(get_hwnd_text(self.pwv_ui.confirm_edit)) {
            self.pwv_set_status("確認用パスワードが一致しません");
            unsafe {
                let _ = SetWindowTextW(self.pwv_ui.confirm_edit, w!(""));
                let _ = SetFocus(Some(self.pwv_ui.confirm_edit));
            }
            return;
        }
        if let Err(msg) = self.pwv.start_password_change(self.hwnd, idx, pw) {
            self.pwv_set_status(msg);
            return;
        }
        unsafe {
            let _ = SetWindowTextW(self.pwv_ui.pw_edit, w!(""));
            let _ = SetWindowTextW(self.pwv_ui.confirm_edit, w!(""));
        }
        self.apply_pwv_popup_mode();
        self.pwv_set_status("保存中…");
    }

    fn apply_pwv_popup_mode(&mut self) {
        if self.pwv_ui.hwnd.is_invalid() {
            return;
        }
        let unlocked = self.pwv.is_unlocked();
        let editing = self.pwv_ui.editing.is_some();
        let listing = unlocked && !editing;
        let setup = !unlocked && self.pwv_ui.setup_mode;
        let has_cfg = self.pwv.has_config();
        let busy = self.pwv.is_busy();

        let show = |hw: HWND, vis: bool| unsafe {
            if !hw.is_invalid() {
                let _ = ShowWindow(hw, if vis { SW_SHOW } else { SW_HIDE });
            }
        };

        show(self.pwv_ui.target_label, editing);
        show(self.pwv_ui.confirm_edit, editing);
        show(self.pwv_ui.code_label, setup || editing);
        show(self.pwv_ui.code_edit, setup);
        show(self.pwv_ui.pw_label, !listing);
        show(self.pwv_ui.pw_edit, !listing);
        show(self.pwv_ui.submit_btn, !listing);
        show(self.pwv_ui.alt_btn, editing || (!unlocked && has_cfg));

        show(self.pwv_ui.search_edit, listing);
        show(self.pwv_ui.sync_btn, listing);
        show(self.pwv_ui.lock_btn, listing);
        show(self.pwv_ui.list_box, listing);
        show(self.pwv_ui.fill_btn, listing);
        show(self.pwv_ui.copy_id_btn, listing);
        show(self.pwv_ui.copy_pw_btn, listing);
        show(self.pwv_ui.change_btn, listing);
        show(self.pwv_ui.status_label, true);

        unsafe {
            if editing {
                let _ = SetWindowTextW(self.pwv_ui.pw_label, w!("新しいパスワード"));
                let _ = SetWindowTextW(self.pwv_ui.code_label, w!("新しいパスワード（確認）"));
                let _ = SetWindowTextW(self.pwv_ui.submit_btn, w!("保存"));
                let _ = SetWindowTextW(self.pwv_ui.alt_btn, w!("キャンセル"));
            } else {
                let _ = SetWindowTextW(self.pwv_ui.pw_label, w!("マスターパスワード:"));
                let _ = SetWindowTextW(self.pwv_ui.code_label, w!("セットアップコード (PWV1....):"));
            }
            if setup {
                let _ = SetWindowTextW(self.pwv_ui.submit_btn, w!("接続してロック解除"));
                let _ = SetWindowTextW(self.pwv_ui.alt_btn, w!("戻る"));
            } else if !unlocked {
                let _ = SetWindowTextW(self.pwv_ui.submit_btn, w!("ロック解除"));
                let _ = SetWindowTextW(self.pwv_ui.alt_btn, w!("再設定"));
            }
            for btn in [
                self.pwv_ui.submit_btn,
                self.pwv_ui.alt_btn,
                self.pwv_ui.pw_edit,
                self.pwv_ui.confirm_edit,
                self.pwv_ui.sync_btn,
            ] {
                if !btn.is_invalid() {
                    let _ = EnableWindow(btn, !busy);
                }
            }
        }

        if listing && self.pwv_ui.candidates.is_empty() {
            self.pwv_ui.suppress_search = true;
            unsafe {
                let _ = SetWindowTextW(self.pwv_ui.search_edit, w!(""));
            }
            self.pwv_ui.suppress_search = false;
            self.refresh_pwv_candidates();
        }
        self.layout_pwv_popup();
    }

    fn pwv_set_status(&self, msg: &str) {
        if !self.pwv_ui.status_label.is_invalid() {
            let wide = HSTRING::from(msg);
            unsafe {
                let _ = SetWindowTextW(self.pwv_ui.status_label, &wide);
            }
        }
    }

    fn refresh_pwv_candidates(&mut self) {
        if self.pwv_ui.list_box.is_invalid() || !self.pwv.is_unlocked() {
            return;
        }
        let page_url = self
            .active_tab()
            .map(|t| t.url.clone())
            .unwrap_or_default();
        let query = get_hwnd_text(self.pwv_ui.search_edit);
        let rows = self.pwv.list_for_popup(&page_url, &query);
        self.pwv_ui.candidates = rows;

        unsafe {
            let lb = self.pwv_ui.list_box;
            SendMessageW(lb, WM_SETREDRAW, Some(WPARAM(0)), Some(LPARAM(0)));
            SendMessageW(lb, LB_RESETCONTENT, None, None);
            let count = self.pwv_ui.candidates.len();
            SendMessageW(
                lb,
                LB_INITSTORAGE,
                Some(WPARAM(count)),
                Some(LPARAM((count * 96) as isize)),
            );
            for row in &self.pwv_ui.candidates {
                let Some(item) = self.pwv.get_item(row.idx) else {
                    continue;
                };
                let tag = if row.is_matched { "★ " } else { "   " };
                let label = if item.username.is_empty() {
                    format!("{tag}{}", item.name)
                } else {
                    format!("{tag}{}  ({})", item.name, item.username)
                };
                let wide = HSTRING::from(label);
                SendMessageW(
                    lb,
                    LB_ADDSTRING,
                    None,
                    Some(LPARAM(wide.as_ptr() as isize)),
                );
            }
            if !self.pwv_ui.candidates.is_empty() {
                SendMessageW(lb, LB_SETCURSEL, Some(WPARAM(0)), None);
            }
            SendMessageW(lb, WM_SETREDRAW, Some(WPARAM(1)), Some(LPARAM(0)));
            let _ = InvalidateRect(Some(lb), None, true);
        }
    }

    fn pwv_submit(&mut self) {
        if self.pwv.is_busy() {
            return;
        }
        let pw = Sensitive(get_hwnd_text(self.pwv_ui.pw_edit));
        if let Some(idx) = self.pwv_ui.editing {
            self.submit_pwv_change(idx, pw);
            return;
        }
        if pw.is_empty() {
            self.pwv_set_status("マスターパスワードを入力してください");
            return;
        }
        // メモリ衛生: 読取り直後にEDIT内のパスワードを消去
        unsafe {
            let _ = SetWindowTextW(self.pwv_ui.pw_edit, w!(""));
        }

        if self.pwv_ui.setup_mode {
            let code = Sensitive(get_hwnd_text(self.pwv_ui.code_edit));
            if code.trim().is_empty() {
                self.pwv_set_status("セットアップコードを入力してください");
                return;
            }
            self.pwv_set_status("接続・復号中...");
            self.pwv.start_join(self.hwnd, code, pw);
        } else {
            self.pwv_set_status("復号中...");
            self.pwv.start_unlock(self.hwnd, pw);
        }
        self.apply_pwv_popup_mode();
    }

    fn pwv_selected_candidate(&self) -> Option<&CandidateRow> {
        if self.pwv_ui.list_box.is_invalid() {
            return None;
        }
        let sel = unsafe { SendMessageW(self.pwv_ui.list_box, LB_GETCURSEL, None, None).0 };
        if sel >= 0 {
            self.pwv_ui.candidates.get(sel as usize)
        } else {
            self.pwv_ui.candidates.first()
        }
    }

    fn pwv_fill_selected(&mut self) {
        let Some(row) = self.pwv_selected_candidate().copied() else {
            self.pwv_set_status("候補がありません");
            return;
        };
        let Some(item) = self.pwv.get_item(row.idx) else {
            self.pwv_set_status("候補がありません");
            return;
        };
        let name = item.name.clone();
        if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
            fill_credentials(&wv.webview, &item.username, &item.password, false);
            self.pwv_set_status(&format!("入力しました: {name}"));
            self.hide_pwv_popup();
            self.focus_active_webview();
        }
    }

    fn pwv_copy_selected(&mut self, copy_password: bool) {
        let Some(row) = self.pwv_selected_candidate().copied() else {
            self.pwv_set_status("候補がありません");
            return;
        };
        let Some(item) = self.pwv.get_item(row.idx) else {
            self.pwv_set_status("候補がありません");
            return;
        };
        let name = item.name.clone();
        if copy_password {
            copy_text_to_clipboard(self.hwnd, &item.password);
            self.pwv_set_status(&format!("PWをコピー: {name}"));
        } else {
            copy_text_to_clipboard(self.hwnd, &item.username);
            self.pwv_set_status(&format!("IDをコピー: {name}"));
        }
    }

    fn pwv_lock_now(&mut self) {
        self.pwv.lock();
        self.pwv_ui.candidates.clear();
        self.pwv_ui.setup_mode = !self.pwv.has_config();
        self.pwv_set_status("ロックしました");
        self.apply_pwv_popup_mode();
        self.invalidate_chrome();
    }

    fn handle_pwv_done(&mut self) {
        let Some(res) = self.pwv.poll_result() else {
            return;
        };
        match res {
            PwVaultDone::Unlocked {
                msg,
                trigger_bg_sync,
            } => {
                self.pwv_ui.setup_mode = false;
                if !self.pwv_ui.hwnd.is_invalid() {
                    unsafe { let _ = SetWindowTextW(self.pwv_ui.code_edit, w!("")); }
                    let w = self.scale(350);
                    let h = self.scale(340);
                    unsafe {
                        let _ = SetWindowPos(
                            self.pwv_ui.hwnd,
                            None,
                            0,
                            0,
                            w,
                            h,
                            SWP_NOZORDER | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
                        );
                    }
                }
                self.apply_pwv_popup_mode();
                self.pwv_set_status(&msg);
                self.invalidate_chrome();
                if !self.pwv_ui.hwnd.is_invalid()
                    && unsafe { IsWindowVisible(self.pwv_ui.hwnd).as_bool() }
                {
                    unsafe {
                        let _ = SetFocus(Some(self.pwv_ui.search_edit));
                    }
                }
                // ローカルキャッシュで即ロック解除した後、裏でサイレント同期を試みる（オフラインでもブロックしない）
                if trigger_bg_sync {
                    let main_hwnd = self.hwnd;
                    self.pwv.start_sync(main_hwnd, true);
                    if !self.pwv_ui.sync_btn.is_invalid() {
                        unsafe {
                            let _ = EnableWindow(self.pwv_ui.sync_btn, false);
                        }
                    }
                }
            }
            PwVaultDone::Synced(msg) => {
                if !self.pwv_ui.sync_btn.is_invalid() {
                    unsafe {
                        let _ = EnableWindow(self.pwv_ui.sync_btn, true);
                    }
                }
                if self.pwv.is_unlocked() {
                    self.refresh_pwv_candidates();
                    self.pwv_set_status(&msg);
                }
            }
            PwVaultDone::PasswordChanged(msg) => self.finish_pwv_change(&msg),
            PwVaultDone::Error(err) if self.pwv_ui.editing.is_some() => self.finish_pwv_change(&err),
            PwVaultDone::Error(err) => {
                if self.pwv.is_unlocked() {
                    if !self.pwv_ui.sync_btn.is_invalid() {
                        unsafe {
                            let _ = EnableWindow(self.pwv_ui.sync_btn, true);
                        }
                    }
                    self.pwv_set_status(&err);
                } else {
                    self.apply_pwv_popup_mode();
                    self.pwv_set_status(&err);
                    if !self.pwv_ui.hwnd.is_invalid()
                        && unsafe { IsWindowVisible(self.pwv_ui.hwnd).as_bool() }
                    {
                        unsafe {
                            let _ = SetFocus(Some(self.pwv_ui.pw_edit));
                        }
                    }
                }
            }
        }
    }

    fn snapshot_session(&self) -> SessionData {
        let mut pinned_tabs = Vec::new();
        let mut active_pinned_idx = 0usize;
        for (i, t) in self.tabs.iter().enumerate() {
            if !t.pinned {
                continue;
            }
            if i == self.active_index {
                active_pinned_idx = pinned_tabs.len();
            }
            pinned_tabs.push(SavedTab {
                url: t.url.clone(),
                title: t.title.clone(),
                pinned: true,
            });
        }
        SessionData {
            active_index: active_pinned_idx,
            tabs: pinned_tabs,
        }
    }

    fn toggle_pin_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        let active_id = self.tabs.get(self.active_index).map(|t| t.id);
        let mut tab = self.tabs.remove(idx);
        tab.pinned = !tab.pinned;
        if tab.pinned { tab.on_visible(); }
        let pinned_boundary = self.tabs.iter().filter(|t| t.pinned).count();
        // 固定時は固定ゾーン末尾へ、解除時は通常タブ先頭へ移動
        self.tabs.insert(pinned_boundary, tab);

        if let Some(aid) = active_id {
            if let Some(new_active) = self.tabs.iter().position(|t| t.id == aid) {
                self.active_index = new_active;
            }
        }
        self.layout();
        self.invalidate_chrome();
        self.save_session_async();
    }

    fn toggle_tab_mute(&mut self, idx: usize) {
        let tab = &mut self.tabs[idx];
        let muted = !tab.muted;
        if let Some(wv) = &tab.webview {
            if page::set_muted(&wv.webview, muted).is_err() {
                return;
            }
        }
        tab.muted = muted;
        self.invalidate_chrome();
    }

    fn copy_page(&self, idx: usize, cmd: u32) {
        let tab = &self.tabs[idx];
        if cmd == MENU_COPY_CLEAN {
            copy_text_to_clipboard(self.hwnd, &page::clean_url(&tab.url));
        } else {
            let text = page::titled_url(&tab.title, &tab.url, cmd == MENU_COPY_MARKDOWN);
            copy_text_to_clipboard(self.hwnd, &text);
        }
    }

    fn copy_all_urls(&self) {
        let mut lines = String::new();
        for tab in &self.tabs {
            if !tab.url.is_empty() {
                if !lines.is_empty() {
                    lines.push_str("\r\n");
                }
                lines.push_str(&tab.url);
            }
        }
        if !lines.is_empty() {
            copy_text_to_clipboard(self.hwnd, &lines);
        }
    }

    fn search_site(&mut self, idx: usize, selection: Option<&str>) {
        let Some((host, _)) = extract_http_host_port(&self.tabs[idx].url) else {
            return;
        };
        let words = selection.unwrap_or("").trim();
        let query = format!("site:{host} {words}");
        if words.is_empty() {
            self.hide_suggest();
            self.set_omnibox_text(&query);
            self.focus_omnibox();
            let end = query.encode_utf16().count();
            unsafe {
                SendMessageW(self.omni_hwnd, EM_SETSEL, Some(WPARAM(end)), Some(LPARAM(end as isize)));
            }
        } else {
            let url = resolve_omnibox_input(&query, &self.config.search_url);
            self.open_new_tab_next_to_active(url);
        }
    }

    fn close_surrounding_tabs(&mut self, keep_idx: usize, right_only: bool) {
        if keep_idx >= self.tabs.len() {
            return;
        }
        self.hide_suggest();
        let keep_id = self.tabs[keep_idx].id;
        let active_id = self.tabs.get(self.active_index).map(|t| t.id);
        let mut kept = Vec::with_capacity(self.tabs.len());
        for (orig_idx, tab) in self.tabs.drain(..).enumerate() {
            if retain_tab(orig_idx, keep_idx, tab.pinned, right_only) {
                kept.push(tab);
            } else {
                push_closed_tab(
                    &mut self.closed_tabs,
                    ClosedTab {
                        url: tab.url,
                        title: tab.title,
                        orig_index: orig_idx,
                    },
                );
                if let Some(wv) = tab.webview {
                    wv.close();
                }
            }
        }
        self.tabs = kept;
        self.active_index = active_id
            .and_then(|aid| self.tabs.iter().position(|t| t.id == aid))
            .or_else(|| self.split_tab_id.and_then(|id| self.tabs.iter().position(|t| t.id == id)))
            .or_else(|| self.tabs.iter().position(|t| t.id == keep_id))
            .unwrap_or(0);
        if self.split_tab_index().is_none() {
            self.split_tab_id = None;
            self.split_active_right = false;
        }

        let bounds = self.pane_bounds_for_tab(self.active_index);
        if let Some(tab) = self.tabs.get_mut(self.active_index) {
            tab.on_visible();
            if let Some(wv) = &tab.webview {
                unsafe {
                    if tab.last_bounds != bounds {
                        tab.last_bounds = bounds;
                        let _ = wv.controller.SetBounds(bounds);
                    }
                    let _ = wv.controller.SetIsVisible(true);
                }
            } else {
                self.ensure_active_tab_webview();
            }
        }
        self.layout();
        self.sync_window_chrome_for_active();
        self.invalidate_split_area();
        self.pump_preload_queue();
        self.save_session_async();
    }

    fn save_session_async(&mut self) {
        let Some(saver) = &self.session_saver else { return };
        if saver.last_sent().is_some_and(|last| session_matches(last, &self.tabs, self.active_index)) {
            return;
        }
        let snapshot = self.snapshot_session();
        if let Some(saver) = &mut self.session_saver {
            saver.save_async(snapshot);
        }
    }

    fn ensure_active_tab_webview(&mut self) -> bool {
        self.ensure_tab_webview_at(self.active_index)
    }

    fn ensure_tab_webview_at(&mut self, idx: usize) -> bool {
        let Some(tab) = self.tabs.get(idx) else {
            return false;
        };
        if tab.webview.is_some() || tab.creating {
            return true;
        }

        let tab_id = tab.id;
        let bounds = self.pane_bounds_for_tab(idx);

        if let Some(spare) = self.spare.take() {
            spare.owner.set_id(tab_id);
            if self.tabs[idx].muted {
                let _ = page::set_muted(&spare.webview, true);
            }
            unsafe {
                let _ = spare.controller.SetBounds(bounds);
                let _ = spare.controller.SetIsVisible(true);
            }
            let url_to_nav = {
                let t = &mut self.tabs[idx];
                let should_nav = t.needs_nav && t.url != "about:blank";
                t.needs_nav = false;
                t.last_bounds = bounds;
                let u = t.url.clone();
                t.loading = should_nav;
                t.webview = Some(spare);
                if should_nav {
                    Some(u)
                } else {
                    None
                }
            };
            if let Some(u) = url_to_nav {
                if let Some(wv) = &self.tabs[idx].webview {
                    if !navigate(&wv.webview, &u) {
                        let tab = &mut self.tabs[idx];
                        if let Some(wv) = tab.webview.take() { wv.close(); }
                        tab.release_creation();
                        return false;
                    }
                }
            }
            self.evict_excess_tabs();
            self.maybe_spawn_spare();
            return true;
        }

        let Some(env) = self.env.clone() else {
            return false;
        };
        let Some(state_rc) = self.self_weak.upgrade() else {
            return false;
        };
        self.tabs[idx].creating = true;
        let hwnd = self.hwnd;
        let blocker = self.adblocker.clone();
        let dl_dir = self.download_dir.clone();
        create_controller_async(
            &env,
            hwnd,
            bounds,
            true,
            tab_id,
            blocker,
            dl_dir,
            None,
            move |ev| {
                handle_webview_event(&state_rc, ev);
            },
        );
        false
    }

    fn maybe_spawn_spare(&mut self) {
        if !self.first_nav_done || self.closing || self.spare.is_some() || self.spare_creating {
            return;
        }
        let Some(env) = self.env.clone() else {
            return;
        };
        let Some(state_rc) = self.self_weak.upgrade() else {
            return;
        };
        self.spare_creating = true;
        let hwnd = self.hwnd;
        let bounds = self.webview_bounds();
        let blocker = self.adblocker.clone();
        let dl_dir = self.download_dir.clone();
        create_controller_async(
            &env,
            hwnd,
            bounds,
            false,
            0,
            blocker,
            dl_dir,
            None,
            move |ev| {
                handle_webview_event(&state_rc, ev);
            },
        );
    }

    fn evict_excess_tabs(&mut self) {
        let live_count = self.tabs.iter().filter(|t| t.webview.is_some()).count();
        if live_count <= MAX_LIVE_WEBVIEWS {
            return;
        }
        // 非固定タブを優先して破棄（固定タブはできるだけ維持）
        let mut victim: Option<(usize, bool, u64)> = None;
        for (idx, t) in self.tabs.iter().enumerate() {
            if idx == self.active_index || self.split_tab_id == Some(t.id) || t.webview.is_none() {
                continue;
            }
            let cand = (idx, t.pinned, t.last_active_seq);
            let is_better = match victim {
                None => true,
                Some((_, v_pinned, v_seq)) => {
                    (!cand.1 && v_pinned) || (cand.1 == v_pinned && cand.2 < v_seq)
                }
            };
            if is_better {
                victim = Some(cand);
            }
        }
        if let Some((idx, _, _)) = victim {
            if let Some(wv) = self.tabs[idx].webview.take() {
                wv.close();
            }
            self.tabs[idx].release_creation();
        }
    }

    fn switch_to_tab(&mut self, new_idx: usize) {
        if new_idx >= self.tabs.len() || new_idx == self.active_index {
            return;
        }
        self.hide_suggest();
        // 分割中の反対ペインに表示されているタブを選んだら、配置を維持したままフォーカス移動
        if self.split_tab_index() == Some(new_idx) {
            let tid = self.tabs[new_idx].id;
            self.focus_split_tab(tid);
            self.focus_active_webview();
            return;
        }
        let t0 = if perf::is_enabled() {
            Some(Instant::now())
        } else {
            None
        };

        if let Some(old_tab) = self.tabs.get(self.active_index) {
            if let Some(wv) = &old_tab.webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }

        self.active_index = new_idx;
        self.forget_all_openers();
        self.active_seq += 1;
        let seq = self.active_seq;
        self.tabs[new_idx].last_active_seq = seq;

        let bounds = self.pane_bounds_for_tab(new_idx);
        let tab = &mut self.tabs[new_idx];
        tab.on_visible();
        if let Some(wv) = &tab.webview {
            unsafe {
                if tab.last_bounds != bounds {
                    tab.last_bounds = bounds;
                    let _ = wv.controller.SetBounds(bounds);
                }
                let _ = wv.controller.SetIsVisible(true);
            }
            if tab.needs_nav {
                tab.needs_nav = false;
                navigate(&wv.webview, &tab.url);
            }
        } else {
            self.ensure_active_tab_webview();
        }

        self.sync_window_chrome_for_active();
        if self.find_visible {
            self.start_find_from_bar();
        }
        if let Some(start) = t0 {
            perf::record_tab_switch(start.elapsed().as_secs_f64() * 1000.0);
        }
        self.save_session_async();
    }

    fn open_new_tab(&mut self, url: String, focus_omni_if_blank: bool) {
        self.hide_suggest();
        let t0 = if perf::is_enabled() {
            Some(Instant::now())
        } else {
            None
        };
        let used_pool = self.spare.is_some();

        if let Some(old_tab) = self.tabs.get(self.active_index) {
            if let Some(wv) = &old_tab.webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }

        let parent_id = self.active_tab().map(|t| t.id);
        let id = self.alloc_tab_id();
        self.forget_all_openers();
        self.active_seq += 1;
        let mut tab = Tab::new(id, url.clone(), String::new());
        tab.last_active_seq = self.active_seq;
        tab.return_tab_id = parent_id;
        self.tabs.push(tab);
        self.active_index = self.tabs.len() - 1;

        self.layout();
        self.ensure_active_tab_webview();
        self.sync_window_chrome_for_active();

        if focus_omni_if_blank && url == "about:blank" {
            self.focus_omnibox();
        }
        if let Some(start) = t0 {
            perf::record_new_tab(start.elapsed().as_secs_f64() * 1000.0, used_pool);
        }
        self.save_session_async();
    }

    fn forget_all_openers(&mut self) {
        for t in &mut self.tabs {
            t.opener_id = None;
        }
    }

    fn next_right_insert_index(&self) -> usize {
        compute_next_right_insert_index(&self.tabs, self.active_index)
    }

    fn open_new_tab_next_to_active(&mut self, url: String) {
        let insert_idx = self.next_right_insert_index();
        self.open_tab_at(url, insert_idx, self.active_tab().map(|t| t.id));
    }

    fn duplicate_tab(&mut self, idx: usize) {
        let tab = &self.tabs[idx];
        let insert_idx = (idx + 1).max(self.tabs.iter().take_while(|t| t.pinned).count());
        self.open_tab_at(tab.url.clone(), insert_idx, Some(tab.id));
    }

    fn open_tab_at(&mut self, url: String, insert_idx: usize, parent_id: Option<u64>) {
        self.hide_suggest();
        if let Some(old_tab) = self.tabs.get(self.active_index) {
            if let Some(wv) = &old_tab.webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }
        let id = self.alloc_tab_id();
        self.active_seq += 1;
        let mut tab = Tab::new(id, url, String::new());
        tab.last_active_seq = self.active_seq;
        tab.return_tab_id = parent_id;
        self.forget_all_openers();
        self.tabs.insert(insert_idx, tab);
        self.active_index = insert_idx;

        self.layout();
        self.ensure_active_tab_webview();
        self.sync_window_chrome_for_active();
        self.save_session_async();
    }

    /// Ctrl+クリック等でアクティブタブを変えずにすぐ右（同一親タブから連続オープンしたタブ群の末尾の右）へ裏タブとして開き、即座にバックグラウンド読込を開始
    fn open_background_tab(&mut self, url: String, gmail_popup: Option<GmailPopup>) {
        let id = self.alloc_tab_id();
        let mut tab = Tab::new(id, url.clone(), String::new());
        tab.opener_id = self.active_tab().map(|t| t.id);
        let bounds = self.webview_bounds();

        if let Some(popup) = gmail_popup {
            // Gmail の window.open には未遷移の新規 WebView が必要。予備タブの補充や
            // 通常のプリロード待ちで opener を止めず、この要求だけ非同期で生成する。
            let (Some(env), Some(state)) = (self.env.clone(), self.self_weak.upgrade()) else {
                return;
            };
            tab.creating = true;
            let pos = self.next_right_insert_index();
            self.tabs.insert(pos, tab);
            self.layout();
            self.invalidate_chrome();
            create_controller_async(
                &env,
                self.hwnd,
                bounds,
                false,
                id,
                self.adblocker.clone(),
                self.download_dir.clone(),
                Some(popup),
                move |ev| handle_webview_event(&state, ev),
            );
            return;
        }

        let spare = if self.spare.is_some()
            && self.tabs.iter().filter(|t| t.bg_preloading).count() < self.preload_limit()
            && self.tabs.iter().filter(|t| t.webview.is_some() || t.creating).count() < MAX_LIVE_WEBVIEWS {
            self.spare.take()
        } else { None };
        let immediate_wv = if let Some(spare) = spare {
            tab.bg_preloading = true;
            spare.owner.set_id(id);
            unsafe {
                let _ = spare.controller.SetBounds(bounds);
                let _ = spare.controller.SetIsVisible(false);
            }
            let wv_clone = spare.webview.clone();
            tab.needs_nav = false;
            tab.last_bounds = bounds;
            tab.webview = Some(spare);
            Some(wv_clone)
        } else {
            None
        };

        let insert_idx = self.next_right_insert_index();
        self.tabs.insert(insert_idx, tab);
        self.layout();
        self.invalidate_chrome();

        if let Some(wv) = immediate_wv {
            self.evict_excess_tabs();
            if !navigate(&wv, &url) {
                let tab = &mut self.tabs[insert_idx];
                if let Some(wv) = tab.webview.take() { wv.close(); }
                tab.release_creation();
                self.pump_preload_queue();
            }
            self.maybe_spawn_spare();
        } else {
            self.preload_queue.push_back(id);
            self.pump_preload_queue();
        }
    }

    fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.hide_suggest();
        let mut removed = self.tabs.remove(idx);
        push_closed_tab(
            &mut self.closed_tabs,
            ClosedTab {
                url: removed.url.clone(),
                title: removed.title.clone(),
                orig_index: idx,
            },
        );
        if let Some(wv) = removed.webview.take() {
            wv.close();
        }

        if self.tabs.is_empty() {
            let was_new_tab = removed.url.is_empty() || removed.url == "about:blank";
            if was_new_tab {
                // WM_DESTROY は同じ状態を借り直すため、今の操作を抜けてから閉じる。
                unsafe {
                    let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            } else {
                self.open_new_tab("about:blank".to_string(), true);
            }
            return;
        }

        let removed_id = removed.id;
        if self.split_tab_id == Some(removed_id) {
            self.split_tab_id = None;
            self.split_active_right = false;
        }

        if idx < self.active_index {
            self.active_index -= 1;
        } else if idx == self.active_index {
            self.forget_all_openers();
            let split_id = self.split_tab_id.take();
            if split_id.is_some() {
                self.split_active_right = false;
            }
            self.active_index = resolve_next_active_after_close(
                &self.tabs,
                idx,
                split_id,
                removed.return_tab_id,
            );
            self.active_seq += 1;
            let seq = self.active_seq;
            let bounds = self.pane_bounds_for_tab(self.active_index);
            let tab = &mut self.tabs[self.active_index];
            tab.last_active_seq = seq;
            tab.on_visible();
            if let Some(wv) = &tab.webview {
                unsafe {
                    if tab.last_bounds != bounds {
                        tab.last_bounds = bounds;
                        let _ = wv.controller.SetBounds(bounds);
                    }
                    let _ = wv.controller.SetIsVisible(true);
                }
                if tab.needs_nav {
                    tab.needs_nav = false;
                    navigate(&wv.webview, &tab.url);
                }
            } else {
                self.ensure_active_tab_webview();
            }
        }

        self.layout();
        self.sync_window_chrome_for_active();
        self.invalidate_split_area();
        self.pump_preload_queue();
        self.save_session_async();
    }

    /// Ctrl+Shift+T: 直前に閉じたタブを元の位置へ再表示（最大 MAX_CLOSED_TABS 件まで遡及可能）
    fn reopen_closed_tab(&mut self) {
        let Some(closed) = self.closed_tabs.pop_back() else {
            return;
        };
        self.hide_suggest();
        if let Some(old_tab) = self.tabs.get(self.active_index) {
            if let Some(wv) = &old_tab.webview {
                unsafe {
                    let _ = wv.controller.SetIsVisible(false);
                }
            }
        }
        let id = self.alloc_tab_id();
        self.forget_all_openers();
        self.active_seq += 1;
        let pinned_end = self.tabs.iter().filter(|t| t.pinned).count();
        let insert_idx = closed.orig_index.max(pinned_end).min(self.tabs.len());
        let mut tab = Tab::new(id, closed.url, closed.title);
        tab.last_active_seq = self.active_seq;
        self.tabs.insert(insert_idx, tab);
        self.active_index = insert_idx;

        self.layout();
        self.ensure_active_tab_webview();
        self.sync_window_chrome_for_active();
        self.invalidate_split_area();
        self.save_session_async();
    }

    fn navigate_from_omnibox(&mut self) {
        let chosen_url = if self.suggest_visible {
            let idx = self.suggest_selected.unwrap_or(0);
            self.suggest_items.get(idx).map(|it| it.url.clone())
        } else {
            None
        };
        self.hide_suggest();

        let url = match chosen_url {
            Some(u) => u,
            None => {
                let raw = self.get_omnibox_text();
                resolve_omnibox_input(&raw, &self.config.search_url)
            }
        };
        self.navigate_active_to(&url);
        self.focus_active_webview();
    }

    fn navigate_active_to(&mut self, url: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active_index) {
            tab.url = url.to_string();
            tab.needs_nav = false;
            if let Some(wv) = &tab.webview {
                navigate(&wv.webview, url);
            } else {
                tab.needs_nav = true;
            }
        }
        self.set_omnibox_text(url);
        self.invalidate_chrome();
        self.save_session_async();
    }

    fn handle_shortcut(&mut self, vk: u32, ctrl: bool, shift: bool, alt: bool) {
        const VK_F3: u32 = 0x72;
        const VK_F5: u32 = 0x74;
        const VK_LEFT: u32 = 0x25;
        const VK_RIGHT: u32 = 0x27;
        const VK_TAB: u32 = 0x09;
        const VK_OEM_PLUS: u32 = 0xBB;
        const VK_OEM_MINUS: u32 = 0xBD;
        const VK_ADD: u32 = 0x6B;
        const VK_SUBTRACT: u32 = 0x6D;

        if vk == VK_F3 && !alt {
            if self.find_visible {
                self.execute_find(shift);
            } else {
                self.open_find_bar();
            }
            return;
        }
        if ctrl && !alt && vk == 0x46 {
            // Ctrl+F: ページ内検索
            self.open_find_bar();
            return;
        }
        if ctrl && !shift && !alt && vk == 0x53 {
            if let Some(tab) = self.active_tab() {
                page::request_save(self.hwnd, tab.id);
            }
            return;
        }
        if ctrl && shift && !alt && vk == 0x43 {
            if !self.tabs.is_empty() {
                self.copy_page(self.active_index, MENU_COPY_TITLE);
            }
            return;
        }
        if ctrl && shift && !alt && vk == 0x53 {
            // Ctrl+Shift+S: 分割ビュー ON/OFF
            self.toggle_split();
            return;
        }

        if ctrl && !alt && vk == 0x54 {
            if shift {
                self.reopen_closed_tab();
            } else {
                self.open_new_tab("about:blank".to_string(), true);
            }
            return;
        }
        if ctrl && !alt && vk == 0x57 {
            // Ctrl+W: 固定タブは誤閉防止のため 800ms 以内の 2 連続押しで閉じる
            if let Some(tab) = self.tabs.get(self.active_index) {
                if tab.pinned {
                    let now = Instant::now();
                    let double_hit = self.last_ctrl_w.is_some_and(|(prev_id, prev_t)| {
                        prev_id == tab.id && now.duration_since(prev_t).as_millis() <= DOUBLE_CTRL_W_MS
                    });
                    if double_hit {
                        self.last_ctrl_w = None;
                        self.close_tab(self.active_index);
                    } else {
                        self.last_ctrl_w = Some((tab.id, now));
                    }
                    return;
                }
            }
            self.last_ctrl_w = None;
            self.close_tab(self.active_index);
            return;
        }
        if ctrl && !alt && vk == VK_TAB {
            let len = self.tabs.len();
            if len > 1 {
                let next = if shift {
                    (self.active_index + len - 1) % len
                } else {
                    (self.active_index + 1) % len
                };
                self.switch_to_tab(next);
            }
            return;
        }
        if ctrl && !alt && (0x31..=0x39).contains(&vk) {
            let n = (vk - 0x31) as usize;
            let target = if vk == 0x39 {
                self.tabs.len().saturating_sub(1)
            } else {
                n
            };
            if target < self.tabs.len() {
                self.switch_to_tab(target);
            }
            return;
        }
        if ctrl && !alt && vk == 0x4C {
            self.focus_omnibox();
            return;
        }
        if ctrl && !alt && vk == 0x44 {
            // Ctrl+D: ブックマーク追加/解除
            self.toggle_bookmark_active();
            return;
        }
        if ctrl && !alt && vk == 0x48 {
            // Ctrl+H: 履歴パネル
            self.open_list_panel(false);
            return;
        }
        if (ctrl && !alt && vk == 0x52) || vk == VK_F5 {
            if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
                unsafe {
                    if shift {
                        let _ = wv.webview.ExecuteScript(w!("location.reload(true)"), None);
                    } else {
                        let _ = wv.webview.Reload();
                    }
                }
            } else {
                self.ensure_active_tab_webview();
            }
            return;
        }
        if alt && !ctrl && vk == VK_LEFT {
            if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
                unsafe {
                    let _ = wv.webview.GoBack();
                }
            }
            return;
        }
        if alt && !ctrl && vk == VK_RIGHT {
            if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
                unsafe {
                    let _ = wv.webview.GoForward();
                }
            }
            return;
        }
        if ctrl && !alt && (vk == VK_OEM_PLUS || vk == VK_ADD) {
            if let Some(tab) = self.tabs.get_mut(self.active_index) {
                tab.zoom_factor = (tab.zoom_factor + 0.1).min(3.0);
                if let Some(wv) = &tab.webview {
                    unsafe {
                        let _ = wv.controller.SetZoomFactor(tab.zoom_factor);
                    }
                }
            }
            return;
        }
        if ctrl && !alt && (vk == VK_OEM_MINUS || vk == VK_SUBTRACT) {
            if let Some(tab) = self.tabs.get_mut(self.active_index) {
                tab.zoom_factor = (tab.zoom_factor - 0.1).max(0.25);
                if let Some(wv) = &tab.webview {
                    unsafe {
                        let _ = wv.controller.SetZoomFactor(tab.zoom_factor);
                    }
                }
            }
            return;
        }
        if ctrl && !alt && vk == 0x30 {
            if let Some(tab) = self.tabs.get_mut(self.active_index) {
                tab.zoom_factor = 1.0;
                if let Some(wv) = &tab.webview {
                    unsafe {
                        let _ = wv.controller.SetZoomFactor(1.0);
                    }
                }
            }
        }
    }

    fn hit_test(&self, x: i32, y: i32) -> HitTarget {
        if pt_in_rect(x, y, &self.sidebar_btn_rect) {
            return HitTarget::SidebarToggle;
        }
        if pt_in_rect(x, y, &self.back_rect) {
            return HitTarget::Back;
        }
        if pt_in_rect(x, y, &self.forward_rect) {
            return HitTarget::Forward;
        }
        if pt_in_rect(x, y, &self.reload_rect) {
            return HitTarget::Reload;
        }
        if self.download_status != DownloadStatus::None && pt_in_rect(x, y, &self.download_rect) {
            return HitTarget::Download;
        }
        if pt_in_rect(x, y, &self.split_btn_rect) {
            return HitTarget::SplitToggle;
        }
        if pt_in_rect(x, y, &self.shield_rect) {
            return HitTarget::Shield;
        }
        if pt_in_rect(x, y, &self.bookmark_rect) {
            return HitTarget::Bookmark;
        }
        if pt_in_rect(x, y, &self.pwv_rect) {
            return HitTarget::PwVault;
        }
        if pt_in_rect(x, y, &self.menu_rect) {
            return HitTarget::Menu;
        }
        if self.find_visible {
            if pt_in_rect(x, y, &self.find_prev_rect) {
                return HitTarget::FindPrev;
            }
            if pt_in_rect(x, y, &self.find_next_rect) {
                return HitTarget::FindNext;
            }
            if pt_in_rect(x, y, &self.find_close_rect) {
                return HitTarget::FindClose;
            }
        }
        if pt_in_rect(x, y, &self.new_tab_rect) {
            return HitTarget::NewTab;
        }
        for (i, rc) in self.tab_close_rects.iter().enumerate() {
            if pt_in_rect(x, y, rc) {
                return HitTarget::TabClose(i);
            }
        }
        for (i, rc) in self.tab_rects.iter().enumerate() {
            if pt_in_rect(x, y, rc) {
                return HitTarget::Tab(i);
            }
        }
        let sb_w = self.sidebar_width();
        let top = self.chrome_height();
        if self.split_tab_index().is_some() && pt_in_rect(x, y, &self.split_divider_rect) {
            return HitTarget::SplitDivider;
        }
        if sb_w > 0 && x >= 0 && x < sb_w && y >= top {
            let row_h = self.scale(SIDEBAR_ROW_H).max(1);
            let row = ((y - top + self.sidebar_scroll_y) / row_h) as usize;
            if row < self.sidebar_tree.visible.len() {
                return HitTarget::SidebarRow(row);
            }
        }
        HitTarget::None
    }

    fn handle_click(&mut self, hit: HitTarget) {
        self.hide_suggest();
        match hit {
            HitTarget::SidebarToggle => self.toggle_sidebar(),
            HitTarget::SidebarRow(row) => {
                let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
                self.click_sidebar_row(row, ctrl);
            }
            HitTarget::Back => {
                if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
                    unsafe {
                        let _ = wv.webview.GoBack();
                    }
                }
            }
            HitTarget::Forward => {
                if let Some(wv) = self.active_tab().and_then(|t| t.webview.as_ref()) {
                    unsafe {
                        let _ = wv.webview.GoForward();
                    }
                }
            }
            HitTarget::Reload => {
                self.handle_shortcut(0x74, false, false, false);
            }
            HitTarget::Download => {
                if let Some(p) = self.dl_toast_path.clone() {
                    reveal_in_explorer(&p);
                }
                if self.download_status != DownloadStatus::InProgress {
                    self.hide_dl_toast();
                }
            }
            HitTarget::SplitToggle => self.toggle_split(),
            HitTarget::SplitDivider => {}
            HitTarget::Shield => self.toggle_shield_active(),
            HitTarget::Bookmark => self.toggle_bookmark_active(),
            HitTarget::PwVault => self.toggle_pwv_popup(),
            HitTarget::Menu => {} // WM_LBUTTONDOWN で RefCell 解放後に run_hamburger_menu を呼ぶ
            HitTarget::FindPrev => self.execute_find(true),
            HitTarget::FindNext => self.execute_find(false),
            HitTarget::FindClose => self.close_find_bar(),
            HitTarget::NewTab => self.open_new_tab("about:blank".to_string(), true),
            HitTarget::Tab(i) => self.switch_to_tab(i),
            HitTarget::TabClose(i) => self.close_tab(i),
            HitTarget::None => {}
        }
    }

    fn paint(&self) {
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(self.hwnd, &mut ps);

            let mut client = RECT::default();
            let _ = GetClientRect(self.hwnd, &mut client);
            let tab_h = self.scale(TAB_BAR_H);
            let nav_h = self.scale(NAV_BAR_H);
            let chrome_h = self.chrome_height();
            let sb_w = self.sidebar_width();

            let old_font = SelectObject(hdc, self.ui_font.into());
            SetBkMode(hdc, TRANSPARENT);

            // 部分再描画判定: 左ペイン更新時はクロームをスキップ、クローム更新時は左ペインをスキップ
            let split_idx = self.split_tab_index();
            let paint_chrome = ps.rcPaint.top < chrome_h;
            let paint_sidebar = sb_w > 0 && ps.rcPaint.left < sb_w && ps.rcPaint.bottom > chrome_h;
            let paint_split = split_idx.is_some() && ps.rcPaint.bottom > chrome_h && ps.rcPaint.right > sb_w;

            if paint_chrome {
                // タブバー背景
                let tab_bar_rc = RECT {
                    left: 0,
                    top: 0,
                    right: client.right,
                    bottom: tab_h,
                };
                FillRect(hdc, &tab_bar_rc, self.gdi.br_tabbar_bg);

                // 各タブ描画
                for (i, tab) in self.tabs.iter().enumerate() {
                    let Some(&tab_rc) = self.tab_rects.get(i) else {
                        continue;
                    };
                    let is_active = i == self.active_index;
                    let is_hovered =
                        self.hover == HitTarget::Tab(i) || self.hover == HitTarget::TabClose(i);
                    if is_active {
                        FillRect(hdc, &tab_rc, self.gdi.br_tab_active);
                    } else if is_hovered {
                        FillRect(hdc, &tab_rc, self.gdi.br_tab_hover);
                    }
                    // 分割表示中の相手側タブは下端に2px青ラインで識別表示
                    if split_idx == Some(i) {
                        let ind_rc = RECT {
                            left: tab_rc.left,
                            top: tab_rc.bottom - self.scale(2).max(2),
                            right: tab_rc.right,
                            bottom: tab_rc.bottom,
                        };
                        FillRect(hdc, &ind_rc, self.gdi.br_drop_line);
                    }

                    let close_rc = self.tab_close_rects[i];
                    let label = if !tab.title.is_empty() {
                        tab.title.as_str()
                    } else if tab.url.is_empty() || tab.url == "about:blank" {
                        "New Tab"
                    } else {
                        tab.url.as_str()
                    };
                    SetTextColor(
                        hdc,
                        COLORREF(if is_active { COL_TEXT } else { COL_TEXT_MUTED }),
                    );
                    if tab.pinned {
                        // 固定タブ: 上端に細い2pxアクセントライン＋中央寄せコンパクト表示（×なし・スタック確保ゼロアロケ）
                        let bar_rc = RECT {
                            left: tab_rc.left,
                            top: tab_rc.top,
                            right: tab_rc.right,
                            bottom: tab_rc.top + self.scale(2).max(2),
                        };
                        FillRect(hdc, &bar_rc, self.gdi.br_border);
                        let mut title_rc = RECT {
                            left: tab_rc.left + self.scale(4),
                            top: tab_rc.top + self.scale(2),
                            right: tab_rc.right - self.scale(4),
                            bottom: tab_rc.bottom,
                        };
                        let mut wbuf = [0u16; 8];
                        let mut wn = 0usize;
                        if tab.muted {
                            wbuf[..2].copy_from_slice(&[0xD83D, 0xDD07]); // 🔇
                            wn = 2;
                        }
                        for ch in label.chars().take(if tab.muted { 2 } else { 3 }) {
                            let mut tmp = [0u16; 2];
                            let enc = ch.encode_utf16(&mut tmp);
                            if wn + enc.len() <= wbuf.len() {
                                wbuf[wn..wn + enc.len()].copy_from_slice(enc);
                                wn += enc.len();
                            }
                        }
                        DrawTextW(
                            hdc,
                            &mut wbuf[..wn],
                            &mut title_rc,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                        );
                    } else {
                        let mut title_rc = RECT {
                            left: tab_rc.left + self.scale(8),
                            top: tab_rc.top,
                            right: close_rc.left - self.scale(2),
                            bottom: tab_rc.bottom,
                        };
                        let mut wbuf = [0u16; 128];
                        let mut wn = 0usize;
                        if tab.muted {
                            wbuf[..3].copy_from_slice(&[0xD83D, 0xDD07, 32]); // 🔇
                            wn = 3;
                        }
                        for u in label.encode_utf16() {
                            if wn >= wbuf.len() {
                                break;
                            }
                            wbuf[wn] = u;
                            wn += 1;
                        }
                        DrawTextW(
                            hdc,
                            &mut wbuf[..wn],
                            &mut title_rc,
                            DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                        );
                        draw_small_btn(
                            hdc,
                            &self.gdi,
                            &close_rc,
                            "×",
                            self.hover == HitTarget::TabClose(i),
                            None,
                        );
                    }

                    // タブ間の区切り（固定タブ・通常タブ共通：上辺アクセントと同じグレーで明瞭に分離）
                    let sep_right = self
                        .tab_rects
                        .get(i + 1)
                        .map(|n| n.left)
                        .unwrap_or(tab_rc.right + self.scale(2).max(1));
                    if sep_right > tab_rc.right {
                        let sep_rc = RECT {
                            left: tab_rc.right,
                            top: tab_rc.top,
                            right: sep_right,
                            bottom: tab_rc.bottom,
                        };
                        FillRect(hdc, &sep_rc, self.gdi.br_border);
                    }
                }

                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.new_tab_rect,
                    "+",
                    self.hover == HitTarget::NewTab,
                    None,
                );

                // ナビバー（＋検索バー）背景
                let nav_rc = RECT {
                    left: 0,
                    top: tab_h,
                    right: client.right,
                    bottom: chrome_h,
                };
                FillRect(hdc, &nav_rc, self.gdi.br_navbar_bg);

                // 境界線
                let old_pen = SelectObject(hdc, self.gdi.pen_border.into());
                let _ = MoveToEx(hdc, 0, chrome_h - 1, None);
                let _ = LineTo(hdc, client.right, chrome_h - 1);
                if self.find_visible {
                    let _ = MoveToEx(hdc, 0, tab_h + nav_h - 1, None);
                    let _ = LineTo(hdc, client.right, tab_h + nav_h - 1);
                }
                SelectObject(hdc, old_pen);

                // ナビボタン描画
                draw_sidebar_icon(
                    hdc,
                    &self.gdi,
                    &self.sidebar_btn_rect,
                    self.sidebar_open,
                    self.hover == HitTarget::SidebarToggle,
                );
                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.back_rect,
                    "←",
                    self.hover == HitTarget::Back,
                    None,
                );
                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.forward_rect,
                    "→",
                    self.hover == HitTarget::Forward,
                    None,
                );
                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.reload_rect,
                    "↻",
                    self.hover == HitTarget::Reload,
                    None,
                );

                // ダウンロードインジケータ（SPEC §7.6: 完了・失敗を小さく通知）
                if self.download_status != DownloadStatus::None {
                    let (sym, col) = match self.download_status {
                        DownloadStatus::InProgress => ("↓", COL_DL_PROGRESS),
                        DownloadStatus::Completed => ("✓", COL_SHIELD_ON),
                        DownloadStatus::Failed => ("✕", COL_DL_FAIL),
                        DownloadStatus::None => ("", COL_TEXT_MUTED),
                    };
                    draw_small_btn(
                        hdc,
                        &self.gdi,
                        &self.download_rect,
                        sym,
                        self.hover == HitTarget::Download,
                        Some(col),
                    );
                }

                // 右端 [◫][◈][☆/★][鍵][≡]
                draw_split_icon(
                    hdc,
                    &self.gdi,
                    &self.split_btn_rect,
                    split_idx.is_some(),
                    self.hover == HitTarget::SplitToggle,
                );
                let shield_active = self.adblocker.is_globally_enabled()
                    && !self
                        .active_tab()
                        .is_some_and(|t| self.adblocker.is_site_whitelisted_url(&t.url));
                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.shield_rect,
                    if shield_active { "◈" } else { "◇" },
                    self.hover == HitTarget::Shield,
                    Some(if shield_active {
                        COL_SHIELD_ON
                    } else {
                        COL_SHIELD_OFF
                    }),
                );
                let is_bm = self
                    .active_tab()
                    .is_some_and(|t| self.suggest_index.is_bookmarked(&t.url));
                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.bookmark_rect,
                    if is_bm { "★" } else { "☆" },
                    self.hover == HitTarget::Bookmark,
                    if is_bm { Some(COL_STAR_ACTIVE) } else { None },
                );
                draw_key_icon(
                    hdc,
                    &self.gdi,
                    &self.pwv_rect,
                    self.pwv.is_unlocked(),
                    self.hover == HitTarget::PwVault,
                );
                draw_small_btn(
                    hdc,
                    &self.gdi,
                    &self.menu_rect,
                    "≡",
                    self.hover == HitTarget::Menu,
                    None,
                );

                // オムニボックス枠線
                if !self.omni_hwnd.is_invalid() {
                    draw_rect_border(hdc, &self.gdi, &self.omni_rect, 2);
                }

                // ページ内検索バー描画（ボックス右端に 1/5 件数表記を描画）
                if self.find_visible {
                    FillRect(hdc, &self.find_edit_rect, self.gdi.br_navbar_bg);
                    draw_rect_border(hdc, &self.gdi, &self.find_edit_rect, 2);
                    if self.find_match_active >= 0 {
                        let count_str =
                            format_find_count(self.find_match_active, self.find_match_total);
                        let mut wbuf = [0u16; 24];
                        let mut wn = 0usize;
                        for u in count_str.encode_utf16() {
                            if wn >= wbuf.len() {
                                break;
                            }
                            wbuf[wn] = u;
                            wn += 1;
                        }
                        let col = if self.find_match_total == 0 {
                            COL_DL_FAIL
                        } else {
                            COL_TEXT_MUTED
                        };
                        SetTextColor(hdc, COLORREF(col));
                        let mut cnt_rc = self.find_count_rect;
                        DrawTextW(
                            hdc,
                            &mut wbuf[..wn],
                            &mut cnt_rc,
                            DT_RIGHT | DT_VCENTER | DT_SINGLELINE,
                        );
                    }
                    draw_small_btn(
                        hdc,
                        &self.gdi,
                        &self.find_prev_rect,
                        "▲",
                        self.hover == HitTarget::FindPrev,
                        None,
                    );
                    draw_small_btn(
                        hdc,
                        &self.gdi,
                        &self.find_next_rect,
                        "▼",
                        self.hover == HitTarget::FindNext,
                        None,
                    );
                    draw_small_btn(
                        hdc,
                        &self.gdi,
                        &self.find_close_rect,
                        "×",
                        self.hover == HitTarget::FindClose,
                        None,
                    );
                }
            }

            // 左ペイン（仮想リスト描画：画面に見えている~30行のみ・ヒープ確保ゼロ・GDI生成ゼロ）
            if paint_sidebar && client.bottom > chrome_h {
                let pane_h = client.bottom - chrome_h;
                let sb_bg_rc = RECT {
                    left: 0,
                    top: chrome_h,
                    right: sb_w - 1,
                    bottom: client.bottom,
                };
                FillRect(hdc, &sb_bg_rc, self.gdi.br_sidebar_bg);

                let row_h = self.scale(SIDEBAR_ROW_H).max(1);
                let total_rows = self.sidebar_tree.visible.len();
                let first_row = (self.sidebar_scroll_y / row_h).max(0) as usize;
                let last_row =
                    (((self.sidebar_scroll_y + pane_h) / row_h) as usize + 1).min(total_rows);
                let indent_step = self.scale(14);
                let base_pad = self.scale(8);

                let drag_active = self.sidebar_drag.as_ref().filter(|d| d.active);
                for row_idx in first_row..last_row {
                    let y = chrome_h + row_idx as i32 * row_h - self.sidebar_scroll_y;
                    if y + row_h <= chrome_h || y >= client.bottom {
                        continue;
                    }
                    let is_drop_into = drag_active
                        .and_then(|d| d.drop)
                        == Some(SidebarDropPos::Into(row_idx));
                    let is_selected = drag_active.is_none() && self.sidebar_selected == Some(row_idx);
                    if is_drop_into || is_selected {
                        let row_rc = RECT {
                            left: 0,
                            top: y.max(chrome_h),
                            right: sb_w - 5,
                            bottom: (y + row_h).min(client.bottom),
                        };
                        FillRect(hdc, &row_rc, self.gdi.br_suggest_sel);
                    } else if drag_active.is_none() && self.hover == HitTarget::SidebarRow(row_idx) {
                        let row_rc = RECT {
                            left: 0,
                            top: y.max(chrome_h),
                            right: sb_w - 5,
                            bottom: (y + row_h).min(client.bottom),
                        };
                        FillRect(hdc, &row_rc, self.gdi.br_btn_hover);
                    }
                    let (node_idx, depth) = self.sidebar_tree.visible[row_idx];
                    let node = &self.sidebar_tree.nodes[node_idx];
                    let left_x = base_pad + depth as i32 * indent_step;
                    let mut text_rc = RECT {
                        left: left_x,
                        top: y,
                        right: sb_w - self.scale(8),
                        bottom: y + row_h,
                    };
                    SetTextColor(
                        hdc,
                        COLORREF(if node.url.is_none() {
                            COL_TEXT
                        } else {
                            COL_TEXT_MUTED
                        }),
                    );
                    // キャッシュ済みUTF-16を直接渡す（DT_END_ELLIPSISはDT_MODIFYSTRING無指定なので不変安全）
                    let slice = std::slice::from_raw_parts_mut(
                        node.display_w.as_ptr() as *mut u16,
                        node.display_w.len(),
                    );
                    DrawTextW(
                        hdc,
                        slice,
                        &mut text_rc,
                        DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                    );
                }

                // ドラッグ中の2px水平挿入ライン（キャッシュ済みブラシ1回のみ・ゼロアロケ）
                if let Some(drop_pos) = drag_active.and_then(|d| d.drop) {
                    let line_y = match drop_pos {
                        SidebarDropPos::Before(r) => {
                            Some(chrome_h + r as i32 * row_h - self.sidebar_scroll_y)
                        }
                        SidebarDropPos::After(r) => {
                            Some(chrome_h + (r as i32 + 1) * row_h - self.sidebar_scroll_y - 2)
                        }
                        SidebarDropPos::Into(_) => None,
                    };
                    if let Some(ly) = line_y {
                        if ly + 2 > chrome_h && ly < client.bottom {
                            let line_rc = RECT {
                                left: self.scale(6),
                                top: ly.max(chrome_h),
                                right: sb_w - self.scale(6),
                                bottom: (ly + 2).min(client.bottom),
                            };
                            FillRect(hdc, &line_rc, self.gdi.br_drop_line);
                        }
                    }
                }

                // スクロール位置インジケータ（極細3px）
                let content_h = total_rows as i32 * row_h;
                if content_h > pane_h && pane_h > 0 {
                    let thumb_h = ((pane_h as i64 * pane_h as i64 / content_h as i64) as i32)
                        .clamp(self.scale(24), pane_h);
                    let max_scroll = (content_h - pane_h).max(1);
                    let thumb_y = chrome_h
                        + ((self.sidebar_scroll_y as i64 * (pane_h - thumb_h) as i64)
                            / max_scroll as i64) as i32;
                    let thumb_rc = RECT {
                        left: sb_w - 4,
                        top: thumb_y,
                        right: sb_w - 1,
                        bottom: thumb_y + thumb_h,
                    };
                    FillRect(hdc, &thumb_rc, self.gdi.br_border);
                }

                // 右端1px仕切り線
                let old_psb = SelectObject(hdc, self.gdi.pen_border.into());
                let _ = MoveToEx(hdc, sb_w - 1, chrome_h, None);
                let _ = LineTo(hdc, sb_w - 1, client.bottom);
                SelectObject(hdc, old_psb);
            }

            // 分割ビュー時: 左右ペイン上端のアクティブ識別バー(3px)＋中央ドラッグ境界線(6px)
            if paint_split && client.bottom > chrome_h {
                let full = RECT {
                    left: sb_w,
                    top: chrome_h,
                    right: client.right.max(sb_w),
                    bottom: client.bottom,
                };
                let bar_h = self.scale(SPLIT_TOP_BAR_H).max(2);
                let (left_wv, div_rc, right_wv) = compute_split_bounds(
                    full,
                    self.split_ratio,
                    self.scale(SPLIT_DIVIDER_W).max(4),
                    bar_h,
                );
                let left_bar = RECT {
                    left: left_wv.left,
                    top: chrome_h,
                    right: left_wv.right,
                    bottom: (chrome_h + bar_h).min(client.bottom),
                };
                let right_bar = RECT {
                    left: right_wv.left,
                    top: chrome_h,
                    right: right_wv.right,
                    bottom: (chrome_h + bar_h).min(client.bottom),
                };
                let (left_br, right_br) = if self.split_active_right {
                    (self.gdi.br_border, self.gdi.br_drop_line)
                } else {
                    (self.gdi.br_drop_line, self.gdi.br_border)
                };
                FillRect(hdc, &left_bar, left_br);
                FillRect(hdc, &right_bar, right_br);

                let div_br = if self.split_dragging || self.hover == HitTarget::SplitDivider {
                    self.gdi.br_border
                } else {
                    self.gdi.br_tabbar_bg
                };
                FillRect(hdc, &div_rc, div_br);
                let mid_x = (div_rc.left + div_rc.right) / 2;
                let old_pd = SelectObject(hdc, self.gdi.pen_border.into());
                let _ = MoveToEx(hdc, mid_x, div_rc.top, None);
                let _ = LineTo(hdc, mid_x, div_rc.bottom);
                SelectObject(hdc, old_pd);
            }

            // WebView未準備中の余白
            let has_active_wv = self.active_tab().is_some_and(|t| t.webview.is_some());
            if !has_active_wv && client.bottom > chrome_h && ps.rcPaint.right > sb_w {
                let body_rc = RECT {
                    left: sb_w,
                    top: chrome_h,
                    right: client.right,
                    bottom: client.bottom,
                };
                FillRect(hdc, &body_rc, self.gdi.br_navbar_bg);
            }

            SelectObject(hdc, old_font);
            let _ = EndPaint(self.hwnd, &ps);
        }
    }
}

/// フォント依存ゼロ・極軽量のGDIサイドバーアイコン（□の中に左縦線、GDIオブジェクト再利用）
unsafe fn draw_sidebar_icon(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    gdi: &GdiCache,
    rc: &RECT,
    open: bool,
    hovered: bool,
) {
    unsafe {
        if hovered || open {
            FillRect(
                hdc,
                rc,
                if hovered {
                    gdi.br_btn_hover
                } else {
                    gdi.br_tabbar_bg
                },
            );
        }
        let cx = (rc.left + rc.right) / 2;
        let cy = (rc.top + rc.bottom) / 2;
        let half_w = ((rc.right - rc.left) / 4).max(6);
        let half_h = ((rc.bottom - rc.top) / 4).max(5);
        let l = cx - half_w;
        let t = cy - half_h;
        let r = cx + half_w;
        let b = cy + half_h;
        let split_x = l + (r - l) / 3;

        if open {
            let pane_rc = RECT {
                left: l + 1,
                top: t + 1,
                right: split_x,
                bottom: b,
            };
            FillRect(hdc, &pane_rc, gdi.br_border);
        }

        let pen = if hovered || open {
            gdi.pen_text
        } else {
            gdi.pen_muted
        };
        let old = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, l, t, None);
        let _ = LineTo(hdc, r, t);
        let _ = LineTo(hdc, r, b);
        let _ = LineTo(hdc, l, b);
        let _ = LineTo(hdc, l, t);
        let _ = MoveToEx(hdc, split_x, t, None);
        let _ = LineTo(hdc, split_x, b);
        SelectObject(hdc, old);
    }
}

/// フォント依存ゼロ・極軽量のGDI分割ビューアイコン（□を中央縦線で左右2分割、分割中はアクセント表示）
unsafe fn draw_split_icon(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    gdi: &GdiCache,
    rc: &RECT,
    active: bool,
    hovered: bool,
) {
    unsafe {
        if active {
            FillRect(hdc, rc, gdi.br_suggest_sel);
        } else if hovered {
            FillRect(hdc, rc, gdi.br_btn_hover);
        }
        let cx = (rc.left + rc.right) / 2;
        let cy = (rc.top + rc.bottom) / 2;
        let half_w = ((rc.right - rc.left) / 4).max(6);
        let half_h = ((rc.bottom - rc.top) / 4).max(5);
        let l = cx - half_w;
        let t = cy - half_h;
        let r = cx + half_w;
        let b = cy + half_h;

        if active {
            let right_half = RECT {
                left: cx + 1,
                top: t + 1,
                right: r,
                bottom: b,
            };
            FillRect(hdc, &right_half, gdi.br_drop_line);
        }

        let pen = if hovered || active {
            gdi.pen_text
        } else {
            gdi.pen_muted
        };
        let old = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, l, t, None);
        let _ = LineTo(hdc, r, t);
        let _ = LineTo(hdc, r, b);
        let _ = LineTo(hdc, l, b);
        let _ = LineTo(hdc, l, t);
        let _ = MoveToEx(hdc, cx, t, None);
        let _ = LineTo(hdc, cx, b);
        SelectObject(hdc, old);
    }
}

/// フォント依存ゼロ・極軽量のGDI鍵アイコン（ロック時はグレー、解除時ははっきり緑＋淡緑背景）
unsafe fn draw_key_icon(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    gdi: &GdiCache,
    rc: &RECT,
    unlocked: bool,
    hovered: bool,
) {
    unsafe {
        if unlocked {
            FillRect(hdc, rc, gdi.br_pwv_unlocked_bg);
        } else if hovered {
            FillRect(hdc, rc, gdi.br_btn_hover);
        }
        let cx = (rc.left + rc.right) / 2;
        let cy = (rc.top + rc.bottom) / 2;
        let unit = ((rc.bottom - rc.top) / 8).max(2);
        let pen = if unlocked {
            gdi.pen_pwv_unlocked
        } else if hovered {
            gdi.pen_text
        } else {
            gdi.pen_muted
        };
        let old = SelectObject(hdc, pen.into());
        // 左側：鍵の持ち手（正方形リング）
        let hl = cx - unit * 3;
        let hr = cx - unit;
        let ht = cy - unit;
        let hb = cy + unit;
        let _ = MoveToEx(hdc, hl, ht, None);
        let _ = LineTo(hdc, hr, ht);
        let _ = LineTo(hdc, hr, hb);
        let _ = LineTo(hdc, hl, hb);
        let _ = LineTo(hdc, hl, ht);
        // 右側：軸と2本の歯
        let shaft_end = cx + unit * 3;
        let _ = MoveToEx(hdc, hr, cy, None);
        let _ = LineTo(hdc, shaft_end, cy);
        let _ = MoveToEx(hdc, cx + unit, cy, None);
        let _ = LineTo(hdc, cx + unit, cy + unit + 1);
        let _ = MoveToEx(hdc, shaft_end, cy, None);
        let _ = LineTo(hdc, shaft_end, cy + unit + 1);
        SelectObject(hdc, old);
    }
}

fn get_hwnd_text(hwnd: HWND) -> String {
    if hwnd.is_invalid() {
        return String::new();
    }
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = Sensitive(vec![0u16; (len + 1) as usize]);
        let copied = GetWindowTextW(hwnd, &mut buf.0);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

unsafe fn draw_rect_border(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    gdi: &GdiCache,
    rc: &RECT,
    pad: i32,
) {
    unsafe {
        let old = SelectObject(hdc, gdi.pen_border.into());
        let l = rc.left - pad;
        let t = rc.top - pad;
        let r = rc.right + pad;
        let b = rc.bottom + pad;
        let _ = MoveToEx(hdc, l, t, None);
        let _ = LineTo(hdc, r, t);
        let _ = LineTo(hdc, r, b);
        let _ = LineTo(hdc, l, b);
        let _ = LineTo(hdc, l, t);
        SelectObject(hdc, old);
    }
}

fn copy_text_to_clipboard(hwnd: HWND, text: &str) {
    let wide = Sensitive(text.encode_utf16().chain([0]).collect::<Vec<_>>());
    let bytes = wide.len() * 2;
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(
                    CF_UNICODETEXT_FMT,
                    Some(windows::Win32::Foundation::HANDLE(hmem.0)),
                );
            }
        }
        let _ = CloseClipboard();
    }
}

unsafe fn draw_small_btn(
    hdc: windows::Win32::Graphics::Gdi::HDC,
    gdi: &GdiCache,
    rc: &RECT,
    label: &str,
    hovered: bool,
    color_override: Option<u32>,
) {
    unsafe {
        if hovered {
            FillRect(hdc, rc, gdi.br_btn_hover);
        }
        let col = color_override.unwrap_or(if hovered { COL_TEXT } else { COL_TEXT_MUTED });
        SetTextColor(hdc, COLORREF(col));
        let mut r = *rc;
        let mut buf = [0u16; 8];
        let mut n = 0;
        for u in label.encode_utf16() {
            if n < buf.len() {
                buf[n] = u;
                n += 1;
            }
        }
        DrawTextW(
            hdc,
            &mut buf[..n],
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE,
        );
    }
}

fn pt_in_rect(x: i32, y: i32, rc: &RECT) -> bool {
    x >= rc.left && x < rc.right && y >= rc.top && y < rc.bottom
}

fn create_ui_font(dpi: u32) -> HFONT {
    let height = -((14 * dpi as i32 + 48) / 96);
    unsafe {
        CreateFontW(
            height,
            0,
            0,
            0,
            FW_NORMAL.0 as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            (DEFAULT_PITCH.0 | FF_SWISS.0) as u32,
            w!("Yu Gothic UI"),
        )
    }
}

/// 単一インスタンス対応: 既に起動中の WolfB があれば WM_COPYDATA で URL を即転送して終了（~5ms）
pub fn try_forward_to_existing_instance(url: Option<&str>) -> bool {
    unsafe {
        let Ok(existing) = FindWindowW(w!("WolfBMainWindow"), PCWSTR::null()) else {
            return false;
        };
        if existing.is_invalid() {
            return false;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(existing, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let (dw_data, bytes): (usize, &[u8]) = match url {
            Some(u) if !u.trim().is_empty() => (COPYDATA_OPEN_URL, u.as_bytes()),
            _ => (COPYDATA_ACTIVATE, &[]),
        };
        let cds = COPYDATASTRUCT {
            dwData: dw_data,
            cbData: bytes.len() as u32,
            lpData: if bytes.is_empty() {
                std::ptr::null_mut()
            } else {
                bytes.as_ptr() as *mut std::ffi::c_void
            },
        };
        let res = SendMessageW(
            existing,
            WM_COPYDATA,
            Some(WPARAM(0)),
            Some(LPARAM(&cds as *const COPYDATASTRUCT as isize)),
        );
        res.0 != 0
    }
}

pub fn show_error_dialog(title: &str, message: &str) {
    let t = HSTRING::from(title);
    let m = HSTRING::from(message);
    unsafe {
        MessageBoxW(None, &m, &t, MB_OK | MB_ICONERROR);
    }
}

/// RefCell<BrowserState> の借用を完全に解放した状態で TrackPopupMenu を実行する（再入 BorrowMutError 防止）
fn confirm_and_delete_sidebar_folder(state_cell: &RefCell<BrowserState>, folder_path: String) {
    if folder_path.is_empty() {
        return;
    }
    let (hwnd, count) = {
        let st = state_cell.borrow();
        (st.hwnd, st.suggest_index.count_folder_bookmarks(&folder_path))
    };
    if count > 0 {
        let leaf = folder_path.rsplit('/').next().unwrap_or(&folder_path);
        let msg = HSTRING::from(format!(
            "フォルダ「{leaf}」（{count}件のブックマークを含む）を削除しますか？\n中のブックマークもすべて削除されます。"
        ));
        let title = w!("フォルダを削除 - WolfB");
        let ans = unsafe {
            MessageBoxW(
                Some(hwnd),
                &msg,
                title,
                MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
            )
        };
        if ans != IDYES {
            return;
        }
    }
    if let Ok(mut st) = state_cell.try_borrow_mut() {
        if !st.closing {
            st.execute_delete_sidebar_folder(folder_path);
        }
    }
}

fn delete_selected_sidebar_item(state_cell: &RefCell<BrowserState>) {
    enum SelItem {
        None,
        Bookmark(String),
        Folder(String),
    }
    let item = {
        let st = state_cell.borrow();
        if !st.sidebar_open {
            SelItem::None
        } else if let Some(row) = st.sidebar_selected {
            if let Some(&(node_idx, _)) = st.sidebar_tree.visible.get(row) {
                let node = &st.sidebar_tree.nodes[node_idx];
                if let Some(ref url) = node.url {
                    SelItem::Bookmark(url.clone())
                } else if !node.folder_path.is_empty() {
                    SelItem::Folder(node.folder_path.clone())
                } else {
                    SelItem::None
                }
            } else {
                SelItem::None
            }
        } else {
            SelItem::None
        }
    };
    match item {
        SelItem::None => {}
        SelItem::Bookmark(u) => {
            if let Ok(mut st) = state_cell.try_borrow_mut() {
                if !st.closing {
                    st.delete_bookmark_by_url(u);
                }
            }
        }
        SelItem::Folder(folder_path) => {
            confirm_and_delete_sidebar_folder(state_cell, folder_path);
        }
    }
}

fn run_sidebar_context_menu(
    state_cell: &RefCell<BrowserState>,
    row_idx: usize,
    x: i32,
    y: i32,
) {
    let (hwnd, url_opt, folder_path, folder_urls) = {
        let mut st = state_cell.borrow_mut();
        let Some(&(node_idx, _)) = st.sidebar_tree.visible.get(row_idx) else {
            return;
        };
        st.sidebar_selected = Some(row_idx);
        st.invalidate_sidebar();
        unsafe {
            let _ = SetFocus(Some(st.hwnd));
        }
        let url_opt = st.sidebar_tree.nodes[node_idx].url.clone();
        let folder_path = st.sidebar_tree.nodes[node_idx].folder_path.clone();
        let folder_urls = if url_opt.is_none() {
            st.sidebar_tree.collect_folder_urls(node_idx)
        } else {
            Vec::new()
        };
        st.hide_suggest();
        (st.hwnd, url_opt, folder_path, folder_urls)
    };

    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        if url_opt.is_some() {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                SB_MENU_OPEN_TAB as usize,
                w!("新しいタブで開く(&N)"),
            );
            let _ = AppendMenuW(menu, MF_STRING, SB_MENU_RENAME as usize, w!("名前を変更(&R)"));
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                SB_MENU_COPY_URL as usize,
                w!("URLをコピー(&L)"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, SB_MENU_DELETE as usize, w!("削除(&D)"));
        } else {
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                SB_MENU_OPEN_FOLDER_ALL as usize,
                w!("すべて新しいタブで開く(&A)"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                SB_MENU_RENAME_FOLDER as usize,
                w!("フォルダ名を変更(&R)"),
            );
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                SB_MENU_DELETE_FOLDER as usize,
                w!("フォルダを削除(&D)"),
            );
        }

        let mut pt = POINT { x, y };
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };

    if cmd == 0 {
        return;
    }

    if cmd == SB_MENU_DELETE_FOLDER {
        confirm_and_delete_sidebar_folder(state_cell, folder_path);
        return;
    }

    let mut st = state_cell.borrow_mut();
    if st.closing {
        return;
    }
    match cmd {
        SB_MENU_OPEN_TAB => {
            if let Some(u) = url_opt {
                st.open_new_tab_next_to_active(u);
            }
        }
        SB_MENU_RENAME => {
            if let Some(u) = url_opt {
                let cur = st
                    .suggest_index
                    .bookmark_title(&u)
                    .unwrap_or(&u)
                    .to_string();
                st.open_rename_popup(
                    RenameTarget::Bookmark { url: u },
                    "ブックマークの名前を変更",
                    &cur,
                    x,
                    y,
                );
            }
        }
        SB_MENU_COPY_URL => {
            if let Some(u) = url_opt {
                copy_text_to_clipboard(st.hwnd, &u);
            }
        }
        SB_MENU_DELETE => {
            if let Some(u) = url_opt {
                st.delete_bookmark_by_url(u);
            }
        }
        SB_MENU_OPEN_FOLDER_ALL => {
            if !folder_urls.is_empty() {
                st.open_urls_in_new_tabs(folder_urls);
            }
        }
        SB_MENU_RENAME_FOLDER => {
            if !folder_path.is_empty() {
                let cur = folder_path
                    .rsplit('/')
                    .next()
                    .unwrap_or(&folder_path)
                    .to_string();
                st.open_rename_popup(
                    RenameTarget::Folder {
                        old_path: folder_path,
                    },
                    "フォルダ名を変更",
                    &cur,
                    x,
                    y,
                );
            }
        }
        _ => {}
    }
}

// 選択文字列の & はアクセスキー、タブはショートカット列として解釈させない。
fn selection_search_label(selection: &str) -> String {
    let mut label = String::with_capacity(96);
    label.push('「');
    for ch in selection.trim().chars().take(24) {
        match ch {
            '&' => label.push_str("&&"),
            '\t' | '\r' | '\n' => label.push(' '),
            _ => label.push(ch),
        }
    }
    label.push_str("」を検索(&G)");
    label
}

fn append_copy_menu(menu: HMENU) {
    unsafe {
        let _ = AppendMenuW(menu, MF_STRING, MENU_COPY_TITLE as usize, w!("タイトルとURLをコピー(&T)\tCtrl+Shift+C"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_COPY_MARKDOWN as usize, w!("Markdownリンクをコピー(&K)"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_COPY_CLEAN as usize, w!("追跡パラメータを除いてURLをコピー(&U)"));
    }
}

/// SPEC §7.4: WebView コンテキストメニュー（RefCell 非借用状態で TrackPopupMenu を実行）
fn run_webview_context_menu(state_cell: &RefCell<BrowserState>, req: ContextMenuRequest) {
    let (hwnd, origin_x, origin_y, can_search) = {
        let mut st = state_cell.borrow_mut();
        st.hide_suggest();
        let Some(tab) = st.tabs.iter().find(|t| t.id == req.tab_id) else {
            return;
        };
        let bounds = tab.last_bounds;
        (st.hwnd, bounds.left, bounds.top, extract_http_host_port(&tab.url).is_some())
    };

    let translate = req.selection.as_deref()
        .filter(|_| req.translation_allowed)
        .and_then(translation::selection);
    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, CTX_BACK as usize, w!("戻る(&B)"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_FORWARD as usize, w!("進む(&F)"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_RELOAD as usize, w!("再読み込み(&R)"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            CTX_OPEN_IN_CHROME as usize,
            w!("Chromeで開く(&C)"),
        );

        let _ = AppendMenuW(menu, MF_STRING, MENU_SAVE_PAGE as usize, w!("名前を付けて保存…(&S)\tCtrl+S"));
        if can_search {
            let label = if req.selection.as_ref().is_some_and(|s| !s.trim().is_empty()) {
                w!("選択した文字でサイト内検索(&H)")
            } else {
                w!("このサイト内を検索…(&H)")
            };
            let _ = AppendMenuW(menu, MF_STRING, MENU_SEARCH_SITE as usize, label);
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_copy_menu(menu);
        let _ = AppendMenuW(menu, MF_STRING, CTX_BODY_MD as usize, w!("ページ本文をMarkdownでコピー(&M)"));
        let _ = AppendMenuW(menu, MF_STRING, CTX_BODY_TEXT as usize, w!("ページ本文をテキストでコピー(&P)"));

        if req.link_uri.is_some() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CTX_OPEN_LINK_TAB as usize,
                w!("リンクを新しいタブで開く(&N)"),
            );
            let _ = AppendMenuW(
                menu,
                MF_STRING,
                CTX_COPY_LINK as usize,
                w!("リンクURLをコピー(&L)"),
            );
        }
        if req.image_uri.is_some() {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CTX_SAVE_IMAGE as usize, w!("画像を保存(&I)"));
        }
        if let Some(ref sel) = req.selection {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, CTX_COPY_SEL as usize, w!("コピー(&Y)"));
            let search_label = HSTRING::from(selection_search_label(sel));
            let _ = AppendMenuW(menu, MF_STRING, CTX_SEARCH_SEL as usize, &search_label);
            if req.translation_allowed {
                let _ = AppendMenuW(menu, MF_STRING, CTX_SELECTION_MD as usize, w!("選択範囲をMarkdownでコピー(&D)"));
            }
            if let Some(kind) = &translate {
                let label = match kind {
                    translation::Selection::Word(_) => w!("選択語を翻訳（英和辞書＋DeepL）(&E)"),
                    translation::Selection::Passage => w!("選択範囲をDeepLで翻訳 (&E)"),
                };
                let _ = AppendMenuW(menu, MF_STRING, CTX_TRANSLATE_SEL as usize, label);
            }
        }

        let mut pt = POINT {
            x: req.x + origin_x,
            y: req.y + origin_y,
        };
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };

    if cmd == 0 {
        return;
    }

    let mut st = state_cell.borrow_mut();
    if st.closing {
        return;
    }
    let Some(idx) = st.tabs.iter().position(|t| t.id == req.tab_id) else {
        return;
    };
    unsafe {
        match cmd {
            MENU_SAVE_PAGE => page::request_save(st.hwnd, req.tab_id),
            MENU_SEARCH_SITE => st.search_site(idx, req.selection.as_deref()),
            MENU_COPY_TITLE | MENU_COPY_MARKDOWN | MENU_COPY_CLEAN => st.copy_page(idx, cmd),
            CTX_BACK => {
                if let Some(wv) = st.active_tab().and_then(|t| t.webview.as_ref()) {
                    let _ = wv.webview.GoBack();
                }
            }
            CTX_FORWARD => {
                if let Some(wv) = st.active_tab().and_then(|t| t.webview.as_ref()) {
                    let _ = wv.webview.GoForward();
                }
            }
            CTX_RELOAD => {
                if let Some(wv) = st.active_tab().and_then(|t| t.webview.as_ref()) {
                    let _ = wv.webview.Reload();
                }
            }
            CTX_OPEN_IN_CHROME => {
                let url = st
                    .tabs
                    .iter()
                    .find(|t| t.id == req.tab_id)
                    .or_else(|| st.active_tab())
                    .map(|t| t.url.clone())
                    .unwrap_or_default();
                open_url_in_chrome(&url);
            }
            CTX_OPEN_LINK_TAB => {
                if let Some(u) = req.link_uri {
                    st.open_new_tab_next_to_active(u);
                }
            }
            CTX_COPY_LINK => {
                if let Some(u) = req.link_uri {
                    copy_text_to_clipboard(st.hwnd, &u);
                }
            }
            CTX_SAVE_IMAGE => {
                if let Some(img) = req.image_uri {
                    if let Some(wv) = st.active_tab().and_then(|t| t.webview.as_ref()) {
                        trigger_image_download(&wv.webview, &img);
                    }
                }
            }
            CTX_BODY_MD | CTX_SELECTION_MD | CTX_BODY_TEXT => {
                let mode = match cmd {
                    CTX_SELECTION_MD => "selection",
                    CTX_BODY_TEXT => "text",
                    _ => "markdown",
                };
                let Some(wv) = &st.tabs[idx].webview else { return };
                let target = wv.webview.clone();
                let hwnd = st.hwnd;
                let weak = st.self_weak.clone();
                let url = st.tabs[idx].url.clone();
                let id = req.tab_id;
                drop(st);
                let script = HSTRING::from(format!("{}('{}')", include_str!("extract.js"), mode));
                let done = webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |result, json| {
                    let Some(state) = weak.upgrade() else { return Ok(()) };
                    let Ok(st) = state.try_borrow() else { return Ok(()) };
                    if st.closing || !st.tabs.iter().any(|t| t.id == id && t.url == url) { return Ok(()) }
                    drop(st);
                    let value = result.ok().and_then(|_| serde_json::from_str::<String>(&json).ok());
                    if let Some(text) = value.filter(|s| !s.trim().is_empty()) {
                        copy_text_to_clipboard(hwnd, &text);
                    } else {
                        let _ = PostMessageW(Some(hwnd), WM_COPY_FAILED, WPARAM(0), LPARAM(0));
                    }
                    Ok(())
                }));
                if target.ExecuteScript(&script, &done).is_err() {
                    let _ = PostMessageW(Some(hwnd), WM_COPY_FAILED, WPARAM(0), LPARAM(0));
                }
            }
            CTX_COPY_SEL => {
                if let Some(sel) = req.selection {
                    copy_text_to_clipboard(st.hwnd, &sel);
                }
            }
            CTX_TRANSLATE_SEL => {
                if let Some(kind) = translate {
                    let term = match kind {
                        translation::Selection::Word(word) => word,
                        translation::Selection::Passage => {
                            let Some(text) = req.selection else { return };
                            text
                        }
                    };
                    // Do not show a modal dialog from the WebView2 callback.
                    st.pending_translation = Some((req.tab_id, term));
                    if PostMessageW(Some(st.hwnd), translation::WM_TRANSLATE_SELECTION, WPARAM(0), LPARAM(0)).is_err() {
                        st.pending_translation = None;
                    }
                }
            }
            CTX_SEARCH_SEL => {
                if let Some(sel) = req.selection {
                    let url = resolve_omnibox_input(sel.trim(), &st.config.search_url);
                    st.open_new_tab_next_to_active(url);
                }
            }
            _ => {}
        }
    }
}

/// ハンバーガーメニュー（RefCell 非借用状態で TrackPopupMenu を実行）
fn run_hamburger_menu(state_cell: &RefCell<BrowserState>) {
    let (hwnd, menu_rect, can_search) = {
        let mut st = state_cell.borrow_mut();
        st.hide_suggest();
        let can_search = st.active_tab().is_some_and(|t| extract_http_host_port(&t.url).is_some());
        (st.hwnd, st.menu_rect, can_search)
    };

    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_NEW_TAB as usize,
            w!("新しいタブ (Ctrl+T)"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, MENU_SAVE_PAGE as usize, w!("名前を付けて保存…\tCtrl+S"));
        if can_search {
            let _ = AppendMenuW(menu, MF_STRING, MENU_SEARCH_SITE as usize, w!("このサイト内を検索…"));
        }
        let _ = AppendMenuW(menu, MF_STRING, MENU_COPY_ALL as usize, w!("全タブのURLをコピー"));
        let _ = AppendMenuW(menu, MF_STRING, MENU_HISTORY as usize, w!("履歴 (Ctrl+H)"));
        let flags = if state_cell.borrow().config.memory_saver {
            MF_STRING | windows::Win32::UI::WindowsAndMessaging::MF_CHECKED
        } else { MF_STRING };
        let _ = AppendMenuW(menu, flags, MENU_MEMORY_SAVER as usize, w!("メモリ不足時に待機タブを省メモリ化(&M)"));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_BOOKMARKS as usize,
            w!("ブックマーク一覧"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            MENU_ZOOM_RESET as usize,
            w!("ズームをリセット (Ctrl+0)"),
        );

        let mut pt = POINT {
            x: menu_rect.left,
            y: menu_rect.bottom,
        };
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };

    if cmd == 0 {
        return;
    }

    let mut st = state_cell.borrow_mut();
    if st.closing {
        return;
    }
    match cmd {
        MENU_MEMORY_SAVER => {
            st.config.memory_saver = !st.config.memory_saver;
            st.config.save_async(st.paths.config.clone());
            unsafe {
                if st.config.memory_saver {
                    let _ = SetTimer(Some(hwnd), resources::TRIM, 60_000, None);
                } else {
                    let _ = KillTimer(Some(hwnd), resources::TRIM);
                    for tab in &mut st.tabs { tab.on_visible(); }
                }
            }
        }
        MENU_NEW_TAB => st.open_new_tab("about:blank".to_string(), true),
        MENU_SAVE_PAGE => st.handle_shortcut(0x53, true, false, false),
        MENU_SEARCH_SITE => {
            let idx = st.active_index;
            st.search_site(idx, None);
        }
        MENU_COPY_ALL => st.copy_all_urls(),
        MENU_HISTORY => st.open_list_panel(false),
        MENU_BOOKMARKS => st.open_list_panel(true),
        MENU_ZOOM_RESET => st.handle_shortcut(0x30, true, false, false),
        _ => {}
    }
}

/// タブ右クリックメニュー（RefCell 非借用状態で TrackPopupMenu を実行、tab_id で安全に再解決）
fn run_tab_context_menu(state_cell: &RefCell<BrowserState>, idx: usize, x: i32, y: i32) {
    let (hwnd, tab_id, is_pinned, is_split_target, is_active_split, muted) = {
        let mut st = state_cell.borrow_mut();
        let Some(tab) = st.tabs.get(idx) else {
            return;
        };
        let is_split_target = st.split_tab_id == Some(tab.id);
        let is_active_split = idx == st.active_index && st.split_tab_index().is_some();
        let info = (st.hwnd, tab.id, tab.pinned, is_split_target, is_active_split, tab.muted);
        st.hide_suggest();
        info
    };

    let cmd = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let split_label = if is_split_target || is_active_split {
            w!("分割表示を解除(&S)")
        } else {
            w!("右に分割表示(&S)")
        };
        let _ = AppendMenuW(menu, MF_STRING, TAB_MENU_DUPLICATE as usize, w!("タブを複製(&D)"));
        let mute = if muted { w!("ミュートを解除(&M)") } else { w!("タブをミュート(&M)") };
        let _ = AppendMenuW(menu, MF_STRING, TAB_MENU_MUTE as usize, mute);
        let _ = AppendMenuW(menu, MF_STRING, TAB_MENU_SPLIT as usize, split_label);
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TAB_MENU_OPEN_IN_CHROME as usize,
            w!("Chromeで開く(&C)"),
        );
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        append_copy_menu(menu);
        let _ = AppendMenuW(menu, MF_STRING, MENU_COPY_ALL as usize, w!("全タブのURLをコピー(&A)"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let pin_label = if is_pinned {
            w!("タブの固定を解除(&P)")
        } else {
            w!("タブを固定(&P)")
        };
        let _ = AppendMenuW(menu, MF_STRING, TAB_MENU_PIN as usize, pin_label);
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, TAB_MENU_CLOSE_RIGHT as usize, w!("右側のタブを閉じる(&R)"));
        let _ = AppendMenuW(menu, MF_STRING, TAB_MENU_CLOSE as usize, w!("タブを閉じる(&W)"));
        let _ = AppendMenuW(
            menu,
            MF_STRING,
            TAB_MENU_CLOSE_OTHERS as usize,
            w!("他のタブを閉じる(&O)"),
        );

        let mut pt = POINT { x, y };
        let _ = ClientToScreen(hwnd, &mut pt);
        let cmd = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RETURNCMD,
            pt.x,
            pt.y,
            Some(0),
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
        cmd.0 as u32
    };

    if cmd == 0 {
        return;
    }

    let mut st = state_cell.borrow_mut();
    if st.closing {
        return;
    }
    let Some(cur_idx) = st.tabs.iter().position(|t| t.id == tab_id) else {
        return;
    };
    match cmd {
        TAB_MENU_SPLIT => st.open_tab_in_split(cur_idx),
        TAB_MENU_OPEN_IN_CHROME => {
            let url = st.tabs[cur_idx].url.clone();
            open_url_in_chrome(&url);
        }
        TAB_MENU_PIN => st.toggle_pin_tab(cur_idx),
        TAB_MENU_CLOSE => st.close_tab(cur_idx),
        TAB_MENU_CLOSE_OTHERS => st.close_surrounding_tabs(cur_idx, false),
        TAB_MENU_CLOSE_RIGHT => st.close_surrounding_tabs(cur_idx, true),
        TAB_MENU_DUPLICATE => st.duplicate_tab(cur_idx),
        TAB_MENU_MUTE => st.toggle_tab_mute(cur_idx),
        MENU_COPY_TITLE | MENU_COPY_MARKDOWN | MENU_COPY_CLEAN => st.copy_page(cur_idx, cmd),
        MENU_COPY_ALL => st.copy_all_urls(),
        _ => {}
    }
}

pub fn run(paths: AppPaths, config: Config, launch: LaunchOptions) -> Result<(), String> {
    let mut tabs: Vec<Tab> = Vec::new();
    let mut next_id = 1u64;
    let mut active_index = 0usize;

    if !launch.no_session {
        if let Some(sess) = load_session_fast(&paths.session) {
            for saved in sess.tabs.into_iter().filter(|t| t.pinned) {
                let mut tab = Tab::new(next_id, saved.url, saved.title);
                tab.pinned = true;
                tabs.push(tab);
                next_id += 1;
            }
            if !tabs.is_empty() {
                active_index = sess.active_index.min(tabs.len() - 1);
            }
        }
    }
    if let Some(url) = launch.initial_url.as_deref() {
        let resolved = resolve_omnibox_input(url, &config.search_url);
        tabs.push(Tab::new(next_id, resolved, String::new()));
        active_index = tabs.len() - 1;
        next_id += 1;
    }
    if tabs.is_empty() {
        tabs.push(Tab::new(next_id, config.home_url.clone(), String::new()));
        next_id += 1;
    }

    // Zero is reserved for tabs that have never been shown.
    tabs[active_index].last_active_seq = 1;
    let user_data_dir = paths.webview2_data.clone();
    let pwvault_path = paths.pwvault.clone();
    let adblocker = AdBlocker::new(!launch.no_adblock, &config.block_whitelist);
    let initial_sidebar_open = config.sidebar_open;
    let download_dir: Arc<str> = Arc::from(config.download_dir.as_str());

    let state = Rc::new(RefCell::new(BrowserState {
        touchpad: touchpad::Touchpad::default(),
        self_weak: Weak::new(),
        hwnd: HWND::default(),
        omni_hwnd: HWND::default(),
        find_hwnd: HWND::default(),
        suggest_hwnd: HWND::default(),
        history_hwnd: HWND::default(),
        history_search_hwnd: HWND::default(),
        history_list_hwnd: HWND::default(),
        ui_font: HFONT::default(),
        gdi: GdiCache::default(),
        dpi: 96,
        paths,
        config,
        launch,
        session_saver: None,
        storage: None,
        adblock_started: false,
        bg_workers_started: false,
        suggest_index: SuggestIndex::new(),
        suggest_items: Vec::new(),
        suggest_display_w: Default::default(),
        suggest_selected: None,
        suggest_visible: false,
        suppress_omni_change: false,
        suggest_pending: false,
        omni_select_all_on_up: false,
        history_panel_items: Vec::new(),
        history_bookmarks_only: false,
        suppress_hist_search: false,
        sidebar_open: initial_sidebar_open,
        sidebar_tree_dirty: true,
        sidebar_tree: BookmarkTree::default(),
        sidebar_scroll_y: 0,
        sidebar_selected: None,
        sidebar_drag: None,
        adblocker,
        download_dir,
        download_status: DownloadStatus::None,
        dl_toast_hwnd: HWND::default(),
        dl_toast_visible: false,
        dl_toast_path: None,
        dl_toast_filename: String::new(),
        find_visible: false,
        find_active_query: String::new(),
        find_active_tab_id: 0,
        find_match_active: -1,
        find_match_total: 0,
        pwv: PwVaultState::new(pwvault_path),
        pwv_ui: PwVaultUi::default(),
        rename_ui: RenameUi::default(),
        env: None,
        tabs,
        active_index,
        next_tab_id: next_id,
        active_seq: 1,
        split_tab_id: None,
        split_active_right: false,
        split_ratio: 0.5,
        split_dragging: false,
        spare: None,
        spare_creating: false,
        preload_queue: VecDeque::new(),
        closed_tabs: VecDeque::with_capacity(MAX_CLOSED_TABS),
        first_nav_done: false,
        bench_tabs_done: false,
        closing: false,
        pending_translation: None,
        last_ctrl_w: None,
        hover: HitTarget::None,
        sidebar_btn_rect: RECT::default(),
        back_rect: RECT::default(),
        forward_rect: RECT::default(),
        reload_rect: RECT::default(),
        omni_rect: RECT::default(),
        download_rect: RECT::default(),
        split_btn_rect: RECT::default(),
        split_divider_rect: RECT::default(),
        shield_rect: RECT::default(),
        bookmark_rect: RECT::default(),
        pwv_rect: RECT::default(),
        menu_rect: RECT::default(),
        find_edit_rect: RECT::default(),
        find_count_rect: RECT::default(),
        find_prev_rect: RECT::default(),
        find_next_rect: RECT::default(),
        find_close_rect: RECT::default(),
        tab_rects: Vec::new(),
        tab_close_rects: Vec::new(),
        new_tab_rect: RECT::default(),
    }));
    state.borrow_mut().self_weak = Rc::downgrade(&state);

    // 候補B: WebView2 初期化待ち(~300ms)の裏で初回URLのOS DNSキャッシュだけ先行ウォームアップ
    if let Some(first_url) = state
        .borrow()
        .active_tab()
        .map(|t| t.url.clone())
    {
        warmup_initial_dns_async(&first_url);
    }

    // ウィンドウ生成と並列に WebView2 環境生成を先行発射
    let state_for_wv = state.clone();
    create_environment_async(&user_data_dir, move |ev| {
        handle_webview_event(&state_for_wv, ev);
    }).map_err(|e| format!("WebView2環境の初期化を開始できませんでした: {e}"))?;

    unsafe {
        let hinstance = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        // A benchmark window must never receive URLs forwarded by normal launches.
        let main_class = if state.borrow().launch.bench_profile || state.borrow().launch.bench_tabs {
            w!("WolfBBenchWindow")
        } else {
            w!("WolfBMainWindow")
        };

        // PE埋め込みリソース(ID=1)から超軽量🐺アイコンを即時ロード（ファイルI/Oゼロ）
        let icon_big = LoadImageW(
            Some(hinstance.into()),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            32,
            32,
            LR_DEFAULTCOLOR,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default();
        let icon_small = LoadImageW(
            Some(hinstance.into()),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            16,
            16,
            LR_DEFAULTCOLOR,
        )
        .map(|h| HICON(h.0))
        .unwrap_or_default();

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hIcon: icon_big,
            hIconSm: icon_small,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: main_class,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW(main) failed".to_string());
        }

        let raw_ptr = Rc::into_raw(state.clone());

        let hwnd = CreateWindowExW(
            Default::default(),
            main_class,
            w!("WolfB"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN | WS_MAXIMIZE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1280,
            820,
            None,
            None,
            Some(hinstance.into()),
            Some(raw_ptr as *const std::ffi::c_void),
        )
        .map_err(|e| format!("CreateWindowExW failed: {e}"))?;

        // SPEC §4.1: ウィンドウを即座に最大化表示（最優先）
        let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        perf::mark_window_shown();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            if msg.message == WM_KEYDOWN {
                if translation::deepl::dialog_key(&msg) {
                    continue;
                }
                // EDIT のサブクラスで処理する Ctrl ショートカットは WM_KEYDOWN だけ渡す。
                // 先に TranslateMessage すると Ctrl+T/W 等の制御文字が後から届き、警告音が鳴る。
                let in_edit = {
                    let st = state.borrow();
                    msg.hwnd == st.omni_hwnd || msg.hwnd == st.find_hwnd
                };
                if in_edit && GetKeyState(VK_CONTROL.0 as i32) < 0 {
                    let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                    let alt = GetKeyState(VK_MENU.0 as i32) < 0;
                    if is_browser_shortcut(msg.wParam.0 as u32, true, shift, alt) {
                        DispatchMessageW(&msg);
                        continue;
                    }
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if let Some(storage) = state.borrow_mut().storage.take() {
            storage.finish();
        }
        crate::config::flush_config();
        let _ = Rc::from_raw(raw_ptr);
        Ok(())
    }
}

fn handle_webview_event(state: &Rc<RefCell<BrowserState>>, ev: WebViewEvent) {
    match ev {
        WebViewEvent::EnvReady(env) => {
            let mut st = state.borrow_mut();
            st.env = Some(env);
            if !st.hwnd.is_invalid() {
                st.ensure_active_tab_webview();
            }
        }
        WebViewEvent::ControllerReady {
            target_tab_id,
            instance,
            initial_bounds,
            initial_visible,
            popup_bound,
        } => {
            if target_tab_id == 0 {
                let run_bench = {
                    let mut st = state.borrow_mut();
                    st.spare_creating = false;
                    if st.closing {
                        instance.close();
                        false
                    } else {
                        st.spare = Some(instance);
                        st.launch.bench_tabs && !st.bench_tabs_done && st.first_nav_done
                    }
                };
                if run_bench {
                    run_tab_benchmark(state);
                }
                return;
            }

            let nav_info = {
                let mut st = state.borrow_mut();
                if st.closing {
                    instance.close();
                    return;
                }
                let is_first = !st.first_nav_done;
                if is_first {
                    perf::mark_webview_ready();
                }

                if let Some(pos) = st.tabs.iter().position(|t| t.id == target_tab_id) {
                    let is_active = pos == st.active_index;
                    let is_split = st.split_tab_id == Some(target_tab_id) && !is_active;
                    let is_visible = is_active || is_split;
                    let bounds = st.pane_bounds_for_tab(pos);
                    // 生成時に設定した bounds/visible と一致する通常起動時は重複 COM 呼び出しを省く
                    unsafe {
                        if bounds != initial_bounds {
                            let _ = instance.controller.SetBounds(bounds);
                        }
                        if is_visible != initial_visible {
                            let _ = instance.controller.SetIsVisible(is_visible);
                        }
                    }
                    let url = st.tabs[pos].url.clone();
                    if st.tabs[pos].muted {
                        let _ = page::set_muted(&instance.webview, true);
                    }
                    let wv_clone = instance.webview.clone();
                    st.tabs[pos].creating = false;
                    st.tabs[pos].needs_nav = false;
                    st.tabs[pos].last_bounds = bounds;
                    st.tabs[pos].webview = Some(instance);
                    st.evict_excess_tabs();
                    // SetNewWindow 後の遷移は Gmail に任せ、Navigate で上書きしない。
                    (!popup_bound).then_some((wv_clone, url, is_active, is_first))
                } else {
                    if !popup_bound && st.spare.is_none() {
                        instance.owner.set_id(0);
                        if initial_visible {
                            unsafe {
                                let _ = instance.controller.SetIsVisible(false);
                            }
                        }
                        st.spare = Some(instance);
                    } else {
                        instance.close();
                    }
                    None
                }
            };

            if let Some((wv, url, is_active, is_first)) = nav_info {
                if is_first {
                    perf::mark_first_nav_start();
                }
                // 最初の Navigate() をワーカー生成より先に発行し、直後に広告リストのみ並行読込
                if !navigate(&wv, &url) {
                    handle_creation_failure(state, Some(target_tab_id), "ページの読み込みを開始できませんでした");
                    return;
                }
                if is_first {
                    state.borrow_mut().start_adblock_worker_once();
                }
                if is_active && url == "about:blank" {
                    state.borrow().focus_omnibox();
                }
            }
        }
        WebViewEvent::GotFocus { tab_id } => {
            if let Ok(mut st) = state.try_borrow_mut() {
                if st.sidebar_selected.take().is_some() {
                    st.invalidate_sidebar();
                }
                st.focus_split_tab(tab_id);
            }
        }
        WebViewEvent::FindMatchesUpdated {
            tab_id,
            active,
            total,
        } => {
            if let Ok(mut st) = state.try_borrow_mut() {
                if st.find_visible && st.active_tab().is_some_and(|t| t.id == tab_id) {
                    if st.find_match_active != active || st.find_match_total != total {
                        st.find_match_active = active;
                        st.find_match_total = total;
                        st.invalidate_chrome();
                    }
                }
            }
        }
        WebViewEvent::UrlChanged { tab_id, url } => {
            let mut st = state.borrow_mut();
            if let Some(pos) = st.tabs.iter().position(|t| t.id == tab_id) {
                if st.tabs[pos].url == url {
                    return;
                }
                st.tabs[pos].url = url.clone();
                if pos == st.active_index {
                    st.set_omnibox_text(&url);
                    st.invalidate_chrome();
                }
                if st.tabs[pos].pinned {
                    st.save_session_async();
                }
            }
        }
        WebViewEvent::TitleChanged { tab_id, title } => {
            let mut st = state.borrow_mut();
            if st.launch.bench_tabs { bench::frame(tab_id, &title); }
            if let Some(pos) = st.tabs.iter().position(|t| t.id == tab_id) {
                st.tabs[pos].title_current = true;
                if st.tabs[pos].title == title {
                    return;
                }
                let url = st.tabs[pos].url.clone();
                st.tabs[pos].title = title.clone();
                if !title.is_empty() {
                    st.suggest_index.update_title(&url, &title);
                    if let Some(storage) = &mut st.storage {
                        storage.update_title(url, title);
                    }
                }
                if pos == st.active_index {
                    // タイトルだけの変更で編集中のアドレスを上書きしない。
                    st.sync_window_title();
                }
                st.invalidate_chrome();
                if st.tabs[pos].pinned {
                    st.save_session_async();
                }
            }
        }
        WebViewEvent::NavigationStarted { tab_id, url } => {
            let mut st = state.borrow_mut();
            if let Some(pos) = st.tabs.iter().position(|t| t.id == tab_id) {
                st.tabs[pos].loading = true;
                st.tabs[pos].title_current = false;
                if st.tabs[pos].url != url {
                    if pos == st.active_index {
                        st.set_omnibox_text(&url);
                        st.invalidate_chrome();
                    }
                    st.tabs[pos].url = url;
                    if st.tabs[pos].pinned {
                        st.save_session_async();
                    }
                }
            }
        }
        WebViewEvent::NavigationCompleted {
            tab_id,
            success,
            error_code,
            show_error_page,
        } => {
            let (should_exit, need_spare, run_bench, err_page_info, pump_queue, autofill_info) = {
                let mut st = state.borrow_mut();
                let mut err_info = None;
                let mut af_info = None;
                let mut finished_preload = false;
                if let Some(tab) = st.tabs.iter_mut().find(|t| t.id == tab_id) {
                    tab.loading = false;
                    if tab.bg_preloading {
                        tab.bg_preloading = false;
                        finished_preload = true;
                    }
                }
                if success {
                    if let Some(tab) = st.tabs.iter().find(|t| t.id == tab_id) {
                        let url = tab.url.clone();
                        // PW Vault: アンロック済みかつURL一致時のみ自動入力（非一致ページではJS実行ゼロ）
                        if st.pwv.is_unlocked() {
                            if let Some(wv) = &tab.webview {
                                if let Some(item) = st.pwv.pick_autofill_for_url(&url) {
                                    af_info = Some((
                                        wv.webview.clone(),
                                        item.username.clone(),
                                        item.password.clone(),
                                    ));
                                }
                            }
                        }
                        let title = if tab.title_current { tab.title.clone() } else { String::new() };
                        let ts = now_unix();
                        if !st.launch.exit_after_nav || st.launch.bench_tabs {
                            st.start_storage_and_session_workers_once();
                        }
                        st.suggest_index.record_visit(&url, &title, ts);
                        if let Some(storage) = &mut st.storage {
                            storage.record_visit(url, title, ts);
                        }
                    }
                } else if show_error_page {
                    if let Some(tab) = st.tabs.iter().find(|t| t.id == tab_id) {
                        if !tab.url.is_empty()
                            && tab.url != "about:blank"
                            && !tab.url.starts_with("data:")
                        {
                            if let Some(wv) = &tab.webview {
                                err_info = Some((wv.webview.clone(), tab.url.clone(), error_code));
                            }
                        }
                    }
                }
                let is_active = st.active_tab().is_some_and(|t| t.id == tab_id);
                let has_more_queue = (finished_preload || is_active) && !st.preload_queue.is_empty();
                if is_active && !st.first_nav_done {
                    st.first_nav_done = true;
                    if st.config.memory_saver {
                        unsafe { let _ = SetTimer(Some(st.hwnd), resources::TRIM, 60_000, None); }
                    }
                    let url = st
                        .active_tab()
                        .map(|t| t.url.clone())
                        .unwrap_or_default();
                    perf::mark_first_nav_complete(&url);
                    let (blocked, checked, avg_us) = st.adblocker.stats();
                    perf::record_adblock_stats(blocked, checked, avg_us);
                    let exit = st.launch.exit_after_nav && !st.launch.bench_tabs;
                    if !exit {
                        st.start_storage_and_session_workers_once();
                    }
                    let bench = st.launch.bench_tabs && st.spare.is_some();
                    (exit, !exit, bench, err_info, has_more_queue, af_info)
                } else {
                    (false, is_active && st.spare.is_none() && !st.spare_creating, false, err_info, has_more_queue, af_info)
                }
            };
            if let Some((wv, u, p)) = autofill_info {
                fill_credentials(&wv, &u, &p, true);
            }
            if let Some((wv, failed_url, code)) = err_page_info {
                show_lightweight_error_page(&wv, &failed_url, code);
            }
            if pump_queue {
                state.borrow_mut().pump_preload_queue();
            }
            if need_spare {
                state.borrow_mut().maybe_spawn_spare();
            }
            if run_bench {
                run_tab_benchmark(state);
            }
            if should_exit {
                let hwnd = state.borrow().hwnd;
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
        WebViewEvent::NewWindowRequested { url, background, gmail_popup } => {
            if background {
                state.borrow_mut().open_background_tab(url, gmail_popup);
            } else {
                state.borrow_mut().open_new_tab_next_to_active(url);
            }
        }
        WebViewEvent::ContextMenuRequested { req } => {
            run_webview_context_menu(state, req);
        }
        WebViewEvent::DownloadStateChanged { status, file_path } => {
            let mut st = state.borrow_mut();
            let layout_changed = (st.download_status == DownloadStatus::None)
                != (status == DownloadStatus::None);
            st.download_status = status;
            if layout_changed {
                st.layout();
            }
            st.invalidate_chrome();
            st.show_dl_toast(status, file_path);
        }
        WebViewEvent::Accelerator {
            vk,
            ctrl,
            shift,
            alt,
        } => {
            state.borrow_mut().handle_shortcut(vk, ctrl, shift, alt);
        }
        WebViewEvent::Error { target_tab_id, msg } => {
            handle_creation_failure(state, target_tab_id, &msg);
        }
    }
}

fn handle_creation_failure(cell: &RefCell<BrowserState>, target: Option<u64>, msg: &str) {
    let (hwnd, exit, report) = {
        let mut st = cell.borrow_mut();
        if st.closing { return; }
        let report = match target {
            None => true, // environment initialization
            Some(0) => {
                st.spare_creating = false;
                false // retry on demand, never loop on resource exhaustion
            }
            Some(id) => {
                let Some(idx) = st.tabs.iter().position(|t| t.id == id) else {return};
                let tab = &mut st.tabs[idx];
                if let Some(wv) = tab.webview.take() { wv.close(); }
                tab.release_creation();
                let visible = idx == st.active_index || st.split_tab_id == Some(id);
                st.pump_preload_queue();
                visible
            }
        };
        (st.hwnd, st.launch.exit_after_nav, report)
    };
    perf::record_error(msg);
    if exit {
        unsafe { let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)); }
    } else if report {
        show_error_dialog("WolfB - WebView2 エラー", msg);
    }
}

fn run_tab_benchmark(state: &Rc<RefCell<BrowserState>>) {
    {
        let mut st = state.borrow_mut();
        if st.bench_tabs_done {
            return;
        }
        st.bench_tabs_done = true;
        if bench::begin(&mut st) { return; }
        st.open_new_tab("about:blank".to_string(), false);
        for i in 0..10 {
            st.switch_to_tab(i % 2);
        }
    }
    if state.borrow().launch.exit_after_nav {
        let hwnd = state.borrow().hwnd;
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

/// 初回 http(s) URL から DNS 先行解決用の (host, port) を抽出（about:blank / file:// / localhost 等は対象外）
fn extract_http_host_port(url: &str) -> Option<(String, u16)> {
    let (default_port, rest) = if let Some(r) = url.strip_prefix("https://") {
        (443u16, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (80u16, r)
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if host_port.is_empty() {
        return None;
    }
    let (host, port) = if let Some(after_open) = host_port.strip_prefix('[') {
        let close = after_open.find(']')?;
        let h = &after_open[..close];
        let p = after_open[close + 1..]
            .strip_prefix(':')
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(default_port);
        (h, p)
    } else if let Some((h, p_str)) = host_port.rsplit_once(':') {
        let p = p_str.parse::<u16>().unwrap_or(default_port);
        (h, p)
    } else {
        (host_port, default_port)
    };
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    Some((host.to_string(), port))
}

/// WebView2 コールド起動の空き時間に初回URLホストの OS DNS キャッシュを裏スレッドで温める（UIスレッド0ms）
fn warmup_initial_dns_async(url: &str) {
    let Some((host, port)) = extract_http_host_port(url) else {
        return;
    };
    let _ = std::thread::Builder::new()
        .name("wolfb-dns-warm".to_string())
        .spawn(move || {
            use std::net::ToSocketAddrs;
            let _ = (host.as_str(), port).to_socket_addrs();
        });
}

fn register_popup_class_once(
    once: &std::sync::Once,
    class_name: PCWSTR,
    wnd_proc: extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
    with_btnface_bg: bool,
) {
    once.call_once(|| unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: if with_btnface_bg {
                windows::Win32::Graphics::Gdi::HBRUSH(
                    (windows::Win32::Graphics::Gdi::COLOR_BTNFACE.0 + 1) as *mut std::ffi::c_void,
                )
            } else {
                HBRUSH::default()
            },
            lpszClassName: class_name,
            ..Default::default()
        };
        let _ = RegisterClassExW(&wc);
    });
}

unsafe fn get_state<'a>(hwnd: HWND) -> Option<&'a RefCell<BrowserState>> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<BrowserState>;
        ptr.as_ref()
    }
}

extern "system" fn find_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    ref_data: usize,
) -> LRESULT {
    unsafe {
        let state_ptr = ref_data as *const RefCell<BrowserState>;
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;

                if vk == VK_RETURN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        st.borrow_mut().execute_find(shift);
                    }
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        st.borrow_mut().close_find_bar();
                    }
                    return LRESULT(0);
                }
                if ctrl && !alt && vk == 0x41 {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if is_browser_shortcut(vk, ctrl, shift, alt) {
                    if let Some(st) = state_ptr.as_ref() {
                        st.borrow_mut().handle_shortcut(vk, ctrl, shift, alt);
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if wparam.0 == VK_RETURN.0 as usize || wparam.0 == VK_ESCAPE.0 as usize {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

extern "system" fn omni_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    ref_data: usize,
) -> LRESULT {
    unsafe {
        let state_ptr = ref_data as *const RefCell<BrowserState>;
        match msg {
            WM_LBUTTONDOWN => {
                // フォーカス無しからの初回クリック時のみ、ボタン離上時に全選択する（ドラッグ範囲選択は維持）
                let was_focused = GetFocus() == hwnd;
                if !was_focused {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(mut b) = st.try_borrow_mut() {
                            b.omni_select_all_on_up = true;
                        }
                    }
                }
                return DefSubclassProc(hwnd, msg, wparam, lparam);
            }
            WM_LBUTTONUP => {
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let do_select_all = if let Some(st) = state_ptr.as_ref() {
                    st.try_borrow_mut()
                        .map(|mut b| std::mem::replace(&mut b.omni_select_all_on_up, false))
                        .unwrap_or(false)
                } else {
                    false
                };
                if do_select_all {
                    let mut start = 0u32;
                    let mut end = 0u32;
                    SendMessageW(
                        hwnd,
                        EM_GETSEL,
                        Some(WPARAM(&mut start as *mut u32 as usize)),
                        Some(LPARAM(&mut end as *mut u32 as isize)),
                    );
                    if start == end {
                        SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    }
                }
                return res;
            }
            WM_KILLFOCUS => {
                if let Some(st) = state_ptr.as_ref() {
                    if let Ok(mut b) = st.try_borrow_mut() {
                        b.omni_select_all_on_up = false;
                    }
                }
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;

                if vk == VK_DOWN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        let mut b = st.borrow_mut();
                        if b.suggest_visible {
                            b.move_suggest_selection(1);
                            return LRESULT(0);
                        }
                    }
                }
                if vk == VK_UP.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        let mut b = st.borrow_mut();
                        if b.suggest_visible {
                            b.move_suggest_selection(-1);
                            return LRESULT(0);
                        }
                    }
                }
                if vk == VK_RETURN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        st.borrow_mut().navigate_from_omnibox();
                    }
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        let mut b = st.borrow_mut();
                        if b.suggest_visible {
                            b.hide_suggest();
                        } else {
                            let url = b.active_tab().map(|t| t.url.clone()).unwrap_or_default();
                            b.set_omnibox_text(&url);
                            b.focus_active_webview();
                        }
                    }
                    return LRESULT(0);
                }
                if ctrl && !alt && vk == 0x41 {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if is_browser_shortcut(vk, ctrl, shift, alt) {
                    if let Some(st) = state_ptr.as_ref() {
                        st.borrow_mut().handle_shortcut(vk, ctrl, shift, alt);
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if wparam.0 == VK_RETURN.0 as usize || wparam.0 == VK_ESCAPE.0 as usize {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

fn open_url_in_chrome(url: &str) {
    let u = url.trim();
    if u.is_empty() || u == "about:blank" {
        return;
    }
    let candidates = [
        std::env::var_os("ProgramFiles")
            .map(|p| PathBuf::from(p).join(r"Google\Chrome\Application\chrome.exe")),
        std::env::var_os("ProgramFiles(x86)")
            .map(|p| PathBuf::from(p).join(r"Google\Chrome\Application\chrome.exe")),
        std::env::var_os("LOCALAPPDATA")
            .map(|p| PathBuf::from(p).join(r"Google\Chrome\Application\chrome.exe")),
    ];
    for cand in candidates.into_iter().flatten() {
        if cand.is_file() {
            let _ = std::process::Command::new(cand).arg(u).spawn();
            return;
        }
    }
    let _ = std::process::Command::new("chrome").arg(u).spawn();
}

fn build_explorer_select_raw_arg(path: &std::path::Path) -> String {
    let norm = path.to_string_lossy().replace('/', "\\").replace('"', "");
    format!("/select,\"{norm}\"")
}

fn reveal_in_explorer(path: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    if path.exists() {
        // Rust の Command::arg は空白を含むと "/select,..." 全体を引用符で囲み explorer.exe が解釈失敗するため raw_arg で渡す
        let raw = build_explorer_select_raw_arg(path);
        let _ = std::process::Command::new("explorer.exe")
            .raw_arg(raw)
            .spawn();
    } else if let Some(parent) = path.parent() {
        if parent.exists() {
            let _ = std::process::Command::new("explorer.exe")
                .arg(parent)
                .spawn();
        }
    }
}

extern "system" fn dl_toast_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        st.paint_dl_toast(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let path_opt = if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        let p = st.dl_toast_path.clone();
                        st.hide_dl_toast();
                        p
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(p) = path_opt {
                    reveal_in_explorer(&p);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn suggest_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        st.paint_suggest(hwnd);
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                if let Some(state_cell) = get_state(hwnd) {
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        let row_h = st.scale(28).max(1);
                        let new_sel = if y >= 0 {
                            let idx = (y / row_h) as usize;
                            if idx < st.suggest_items.len() {
                                Some(idx)
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if new_sel != st.suggest_selected {
                            st.suggest_selected = new_sel;
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                if let Some(state_cell) = get_state(hwnd) {
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    if y >= 0 {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            let row_h = st.scale(28).max(1);
                            let idx = (y / row_h) as usize;
                            if let Some(item) = st.suggest_items.get(idx).cloned() {
                                st.hide_suggest();
                                st.navigate_active_to(&item.url);
                                st.focus_active_webview();
                            }
                        }
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn history_search_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    ref_data: usize,
) -> LRESULT {
    unsafe {
        let state_ptr = ref_data as *const RefCell<BrowserState>;
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                if ctrl && !alt && vk == 0x41 {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(mut b) = st.try_borrow_mut() {
                            b.open_selected_history_item();
                        }
                    }
                    return LRESULT(0);
                }
                if vk == VK_DOWN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(b) = st.try_borrow() {
                            b.move_history_selection(1);
                        }
                    }
                    return LRESULT(0);
                }
                if vk == VK_UP.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(b) = st.try_borrow() {
                            b.move_history_selection(-1);
                        }
                    }
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(b) = st.try_borrow() {
                            if !b.history_hwnd.is_invalid() {
                                let _ = ShowWindow(b.history_hwnd, SW_HIDE);
                            }
                            b.focus_active_webview();
                        }
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if wparam.0 == VK_RETURN.0 as usize || wparam.0 == VK_ESCAPE.0 as usize {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

extern "system" fn history_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CREATE => LRESULT(0),
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        FillRect(hdc, &rc, st.gdi.br_sidebar_bg);
                    }
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        st.layout_history_panel();
                    }
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as isize;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if id == HIST_SEARCH_ID && code == EN_CHANGE {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            if !st.suppress_hist_search {
                                let q = get_hwnd_text(st.history_search_hwnd);
                                st.refresh_history_list(&q);
                            }
                        }
                    }
                } else if id == HIST_LIST_ID && code == LBN_DBLCLK {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            st.open_selected_history_item();
                        }
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 as u32 == VK_ESCAPE.0 as u32 {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                let _ = ShowWindow(hwnd, SW_HIDE);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn pwv_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    uid: usize,
    ref_data: usize,
) -> LRESULT {
    unsafe {
        let state_ptr = ref_data as *const RefCell<BrowserState>;
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                if ctrl && !alt && vk == 0x41 {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(mut b) = st.try_borrow_mut() {
                            if b.pwv_ui.editing.is_some() && !b.pwv.is_busy() {
                                b.finish_pwv_change("");
                                return LRESULT(0);
                            }
                            b.hide_pwv_popup();
                            b.focus_active_webview();
                        }
                    }
                    return LRESULT(0);
                }
                if (vk == VK_RETURN.0 as u32 || vk == 9) && (uid == 12 || uid == 14) {
                    if let Some(st) = state_ptr.as_ref().and_then(|s| s.try_borrow().ok()) {
                        if st.pwv_ui.editing.is_some() && (uid == 12 || vk == 9) {
                            let _ = SetFocus(Some(if uid == 12 { st.pwv_ui.confirm_edit } else {
                                st.pwv_ui.pw_edit
                            }));
                            return LRESULT(0);
                        }
                    }
                }
                if vk == VK_RETURN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(mut b) = st.try_borrow_mut() {
                            if uid == 13 {
                                b.pwv_fill_selected();
                            } else {
                                b.pwv_submit();
                            }
                        }
                    }
                    return LRESULT(0);
                }
                if uid == 13 && (vk == VK_DOWN.0 as u32 || vk == VK_UP.0 as u32) {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(b) = st.try_borrow() {
                            let len = b.pwv_ui.candidates.len() as isize;
                            if len > 0 && !b.pwv_ui.list_box.is_invalid() {
                                let cur =
                                    SendMessageW(b.pwv_ui.list_box, LB_GETCURSEL, None, None).0;
                                let next = if vk == VK_DOWN.0 as u32 {
                                    (cur + 1).min(len - 1)
                                } else {
                                    (cur - 1).max(0)
                                };
                                SendMessageW(
                                    b.pwv_ui.list_box,
                                    LB_SETCURSEL,
                                    Some(WPARAM(next as usize)),
                                    None,
                                );
                            }
                        }
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if wparam.0 == VK_RETURN.0 as usize || wparam.0 == VK_ESCAPE.0 as usize {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

extern "system" fn pwv_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CREATE => LRESULT(0),
            WM_SIZE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        st.layout_pwv_popup();
                    }
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as isize;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        match (id, code) {
                            (PWV_SUBMIT_BTN_ID, BN_CLICKED) => st.pwv_submit(),
                            (PWV_ALT_BTN_ID, BN_CLICKED) if st.pwv_ui.editing.is_some() && !st.pwv.is_busy() => {
                                st.finish_pwv_change("");
                            }
                            _ if st.pwv_ui.editing.is_some() => {}
                            (PWV_CHANGE_BTN_ID, BN_CLICKED) => st.begin_pwv_change(),
                            (PWV_ALT_BTN_ID, BN_CLICKED) => {
                                st.pwv_ui.setup_mode = !st.pwv_ui.setup_mode;
                                let w = st.scale(350);
                                let h = st.scale(if st.pwv_ui.setup_mode { 235 } else { 175 });
                                let _ = SetWindowPos(
                                    hwnd,
                                    None,
                                    0,
                                    0,
                                    w,
                                    h,
                                    SWP_NOZORDER
                                        | windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE,
                                );
                                st.apply_pwv_popup_mode();
                            }
                            (PWV_SEARCH_EDIT_ID, EN_CHANGE) => {
                                if !st.pwv_ui.suppress_search {
                                    st.refresh_pwv_candidates();
                                }
                            }
                            (PWV_SYNC_BTN_ID, BN_CLICKED) => {
                                st.pwv_set_status("同期中...");
                                let main_hwnd = st.hwnd;
                                st.pwv.start_sync(main_hwnd, false);
                                if !st.pwv_ui.sync_btn.is_invalid() {
                                    let _ = EnableWindow(st.pwv_ui.sync_btn, false);
                                }
                            }
                            (PWV_LOCK_BTN_ID, BN_CLICKED) => st.pwv_lock_now(),
                            (PWV_LIST_ID, LBN_DBLCLK) | (PWV_FILL_BTN_ID, BN_CLICKED) => {
                                st.pwv_fill_selected();
                            }
                            (PWV_COPY_ID_BTN_ID, BN_CLICKED) => st.pwv_copy_selected(false),
                            (PWV_COPY_PW_BTN_ID, BN_CLICKED) => st.pwv_copy_selected(true),
                            _ => {}
                        }
                    }
                }
                LRESULT(0)
            }
            WM_CLOSE | WM_KEYDOWN if msg == WM_CLOSE || wparam.0 == VK_ESCAPE.0 as usize => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        st.hide_pwv_popup();
                    }
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn rename_edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid: usize,
    ref_data: usize,
) -> LRESULT {
    unsafe {
        let state_ptr = ref_data as *const RefCell<BrowserState>;
        match msg {
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                if ctrl && !alt && vk == 0x41 {
                    SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
                    return LRESULT(0);
                }
                if vk == VK_RETURN.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(mut b) = st.try_borrow_mut() {
                            b.commit_rename();
                        }
                    }
                    return LRESULT(0);
                }
                if vk == VK_ESCAPE.0 as u32 {
                    if let Some(st) = state_ptr.as_ref() {
                        if let Ok(mut b) = st.try_borrow_mut() {
                            b.close_rename_popup();
                        }
                    }
                    return LRESULT(0);
                }
            }
            WM_CHAR => {
                if wparam.0 == VK_RETURN.0 as usize || wparam.0 == VK_ESCAPE.0 as usize {
                    return LRESULT(0);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }
}

extern "system" fn rename_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, (*cs).lpCreateParams as isize);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CREATE => LRESULT(0),
            WM_SIZE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        st.layout_rename_popup();
                    }
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as isize;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        match (id, code) {
                            (RENAME_OK_ID, BN_CLICKED) => st.commit_rename(),
                            (RENAME_CANCEL_ID, BN_CLICKED) => st.close_rename_popup(),
                            _ => {}
                        }
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                if wparam.0 as u32 == VK_ESCAPE.0 as u32 {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            st.close_rename_popup();
                        }
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CLOSE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        st.close_rename_popup();
                    }
                } else {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                if !cs.is_null() {
                    let user_ptr = (*cs).lpCreateParams as isize;
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, user_ptr);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_ACTIVATE | WM_INPUT_DEVICE_CHANGE => {
                if msg == WM_ACTIVATE {
                    touchpad::Touchpad::activate(hwnd, wparam.0 & 0xffff != 0);
                }
                if let Some(cell) = get_state(hwnd) {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        st.touchpad = touchpad::Touchpad::default();
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_INPUT => {
                if let Some(cell) = get_state(hwnd) {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        let target = st
                            .active_tab()
                            .filter(|t| !t.pinned && !st.closing)
                            .map(|t| (t.id, st.active_seq));
                        if let Some(target) = target {
                            if st.touchpad.input(hwnd, lparam, target) {
                                let idx = st.active_index;
                                st.close_tab(idx);
                            }
                        } else {
                            st.touchpad.cancel();
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_CREATE => {
                if let Some(state_cell) = get_state(hwnd) {
                    let mut st = state_cell.borrow_mut();
                    st.hwnd = hwnd;
                    let dpi = GetDpiForWindow(hwnd);
                    st.dpi = if dpi == 0 { 96 } else { dpi };
                    st.ui_font = create_ui_font(st.dpi);
                    st.gdi = GdiCache::create();

                    let hinst = GetModuleHandleW(None).unwrap_or_default();
                    let state_addr = state_cell as *const RefCell<BrowserState> as usize;

                    // 起動パスではオムニボックスのみ生成（検索バー・サジェスト枠は初回使用時に遅延生成）
                    let omni = CreateWindowExW(
                        Default::default(),
                        w!("EDIT"),
                        PCWSTR::null(),
                        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                        0,
                        0,
                        200,
                        24,
                        Some(hwnd),
                        Some(HMENU(OMNI_ID as *mut _)),
                        Some(hinst.into()),
                        None,
                    );
                    if let Ok(omni_hwnd) = omni {
                        st.omni_hwnd = omni_hwnd;
                        SendMessageW(
                            omni_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(st.ui_font.0 as usize)),
                            Some(LPARAM(1)),
                        );
                        let _ = SetWindowSubclass(omni_hwnd, Some(omni_subclass_proc), 1, state_addr);
                        if let Some(t) = st.active_tab() {
                            let url = t.url.clone();
                            st.set_omnibox_text(&url);
                        }
                    }

                    st.layout();
                    if st.env.is_some() {
                        st.ensure_active_tab_webview();
                    }
                }
                LRESULT(0)
            }
            WM_COPYDATA => {
                let cds = lparam.0 as *const COPYDATASTRUCT;
                if !cds.is_null() {
                    if let Some(state_cell) = get_state(hwnd) {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        }
                        let _ = SetForegroundWindow(hwnd);
                        let dw = (*cds).dwData;
                        if dw == COPYDATA_OPEN_URL && !(*cds).lpData.is_null() && (*cds).cbData > 0
                        {
                            let slice = std::slice::from_raw_parts(
                                (*cds).lpData as *const u8,
                                (*cds).cbData as usize,
                            );
                            if let Ok(raw_url) = std::str::from_utf8(slice) {
                                let mut st = state_cell.borrow_mut();
                                let resolved =
                                    resolve_omnibox_input(raw_url, &st.config.search_url);
                                st.open_new_tab(resolved, false);
                            }
                        }
                        return LRESULT(1);
                    }
                }
                LRESULT(0)
            }
            translation::WM_TRANSLATE_SELECTION => {
                let lookup = get_state(hwnd).and_then(|cell| {
                    let mut st = cell.try_borrow_mut().ok()?;
                    let (tab_id, term) = st.pending_translation.take()?;
                    if st.closing || !st.tabs.iter().any(|tab| tab.id == tab_id) {
                        return None;
                    }
                    Some((term, st.paths.root.clone()))
                });
                if let Some((selection, root)) = lookup {
                    translation::deepl::show(hwnd, selection, root);
                }
                LRESULT(0)
            }
            page::WM_SAVE_PAGE => {
                let webview = get_state(hwnd).and_then(|cell| {
                    let st = cell.try_borrow().ok()?;
                    let tab = st.tabs.iter().find(|t| t.id == wparam.0 as u64)?;
                    Some(tab.webview.as_ref()?.webview.clone())
                });
                if let Some(wv) = webview {
                    if page::show_save_dialog(hwnd, &wv).is_err() {
                        show_error_dialog("WolfB", "保存画面を開けません。WebView2 のバージョンをご確認ください。");
                    }
                } else {
                    show_error_dialog("WolfB", "ページの読み込み後にもう一度お試しください。");
                }
                LRESULT(0)
            }
            WM_COPY_FAILED => {
                show_error_dialog("WolfB", "本文または選択範囲を取得できませんでした。");
                LRESULT(0)
            }
            page::WM_SAVE_ERROR => {
                show_error_dialog("WolfB", "ページを保存できませんでした。保存先とファイル形式をご確認ください。");
                LRESULT(0)
            }
            crate::webview::WM_CONTROLLER_FAILED => {
                if let Some(cell) = get_state(hwnd) {
                    let id = wparam.0 as u64 | ((lparam.0 as u64) << 32);
                    handle_creation_failure(cell, Some(id), "WebView2 の生成を開始できませんでした");
                }
                LRESULT(0)
            }
            WM_APP_INDEX_READY => {
                if let Some(state_cell) = get_state(hwnd) {
                    let mut st = state_cell.borrow_mut();
                    if let Some(new_idx) = st.storage.as_mut().and_then(|s| s.try_take_index()) {
                        st.suggest_index = new_idx;
                        if !st.history_hwnd.is_invalid() && IsWindowVisible(st.history_hwnd).as_bool() {
                            let query = get_hwnd_text(st.history_search_hwnd);
                            st.refresh_history_list(&query);
                        }
                        if GetFocus() == st.omni_hwnd && (st.suggest_pending || st.suggest_visible) {
                            st.update_suggestions();
                        }
                        st.sidebar_tree_dirty = true;
                        if st.sidebar_open {
                            st.rebuild_sidebar_tree();
                        }
                        st.invalidate_chrome();
                    }
                }
                LRESULT(0)
            }
            WM_APP_PWV_DONE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        st.handle_pwv_done();
                    }
                }
                LRESULT(0)
            }
            WM_SIZE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        st.layout();
                        st.clamp_sidebar_scroll();
                        if st.dl_toast_visible {
                            st.position_dl_toast();
                        }
                        st.invalidate_chrome();
                        st.invalidate_sidebar();
                    }
                }
                LRESULT(0)
            }
            WM_MOVE => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        if st.suggest_visible {
                            st.position_suggest_popup();
                        }
                        if st.dl_toast_visible {
                            st.position_dl_toast();
                        }
                    }
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == resources::RETRY || wparam.0 == resources::TRIM => {
                if let Some(cell) = get_state(hwnd) {
                    if let Ok(mut st) = cell.try_borrow_mut() {
                        if wparam.0 == resources::RETRY {
                            let _ = KillTimer(Some(hwnd), resources::RETRY);
                            st.pump_preload_queue();
                        } else if !st.closing && st.config.memory_saver {
                            st.trim_cold_tabs(false);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == bench::TIMER => {
                if let Some(cell) = get_state(hwnd) {
                    if let Ok(mut st) = cell.try_borrow_mut() { bench::tick(&mut st); }
                }
                LRESULT(0)
            }
            WM_TIMER => {
                if wparam.0 == DL_TOAST_TIMER_ID {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            st.hide_dl_toast();
                        }
                    }
                    return LRESULT(0);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DPICHANGED => {
                if let Some(state_cell) = get_state(hwnd) {
                    let new_dpi = (wparam.0 & 0xFFFF) as u32;
                    let mut st = state_cell.borrow_mut();
                    st.dpi = if new_dpi == 0 { 96 } else { new_dpi };
                    if !st.ui_font.is_invalid() {
                        let _ = DeleteObject(st.ui_font.into());
                    }
                    st.ui_font = create_ui_font(st.dpi);
                    if !st.omni_hwnd.is_invalid() {
                        SendMessageW(
                            st.omni_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(st.ui_font.0 as usize)),
                            Some(LPARAM(1)),
                        );
                    }
                    if !st.find_hwnd.is_invalid() {
                        SendMessageW(
                            st.find_hwnd,
                            WM_SETFONT,
                            Some(WPARAM(st.ui_font.0 as usize)),
                            Some(LPARAM(1)),
                        );
                    }
                    let suggested = *(lparam.0 as *const RECT);
                    let _ = SetWindowPos(
                        hwnd,
                        None,
                        suggested.left,
                        suggested.top,
                        suggested.right - suggested.left,
                        suggested.bottom - suggested.top,
                        SWP_NOZORDER,
                    );
                    st.layout();
                    st.invalidate_chrome();
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(st) = state_cell.try_borrow() {
                        st.paint();
                    }
                }
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) == 1 {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(st) = state_cell.try_borrow() {
                            if st.split_dragging || st.hover == HitTarget::SplitDivider {
                                if let Ok(cur) = LoadCursorW(None, IDC_SIZEWE) {
                                    SetCursor(Some(cur));
                                    return LRESULT(1);
                                }
                            }
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_MOUSEMOVE => {
                if let Some(state_cell) = get_state(hwnd) {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let mut st = state_cell.borrow_mut();
                    if st.split_dragging {
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        let sb_w = st.sidebar_width();
                        let total_w = (rc.right - sb_w).max(1) as f32;
                        let ratio = ((x - sb_w) as f32 / total_w).clamp(0.20, 0.80);
                        if (ratio - st.split_ratio).abs() > 0.001 {
                            st.split_ratio = ratio;
                            st.layout();
                            st.invalidate_split_area();
                        }
                        return LRESULT(0);
                    }
                    if st.sidebar_drag.is_some() {
                        st.update_sidebar_drag(x, y);
                        return LRESULT(0);
                    }
                    let hit = st.hit_test(x, y);
                    if hit != st.hover {
                        let prev = st.hover;
                        st.hover = hit;
                        let sb_affected = matches!(prev, HitTarget::SidebarRow(_))
                            || matches!(hit, HitTarget::SidebarRow(_));
                        let split_affected = prev == HitTarget::SplitDivider
                            || hit == HitTarget::SplitDivider;
                        let chrome_affected = (!matches!(prev, HitTarget::SidebarRow(_))
                            && prev != HitTarget::SplitDivider)
                            || (!matches!(hit, HitTarget::SidebarRow(_))
                                && hit != HitTarget::SplitDivider);
                        if sb_affected {
                            st.invalidate_sidebar();
                        }
                        if split_affected {
                            st.invalidate_split_area();
                        }
                        if chrome_affected {
                            st.invalidate_chrome();
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                if let Some(state_cell) = get_state(hwnd) {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() && ScreenToClient(hwnd, &mut pt).as_bool() {
                        let mut st = state_cell.borrow_mut();
                        if st.sidebar_open
                            && pt.x >= 0
                            && pt.x < st.sidebar_width()
                            && pt.y >= st.chrome_height()
                        {
                            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
                            st.scroll_sidebar(delta);
                            return LRESULT(0);
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_LBUTTONDOWN => {
                if let Some(state_cell) = get_state(hwnd) {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let open_menu = {
                        let mut st = state_cell.borrow_mut();
                        let hit = st.hit_test(x, y);
                        match hit {
                            HitTarget::SidebarRow(row) => {
                                st.begin_sidebar_drag(row, x, y);
                                false
                            }
                            HitTarget::SplitDivider => {
                                st.split_dragging = true;
                                SetCapture(hwnd);
                                st.invalidate_split_area();
                                false
                            }
                            HitTarget::Menu => true,
                            HitTarget::None => {
                                st.hide_suggest();
                                false
                            }
                            other => {
                                st.handle_click(other);
                                false
                            }
                        }
                    };
                    if open_menu {
                        run_hamburger_menu(state_cell);
                    }
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if let Some(state_cell) = get_state(hwnd) {
                    let mut st = state_cell.borrow_mut();
                    if st.split_dragging {
                        st.split_dragging = false;
                        let _ = ReleaseCapture();
                        st.invalidate_split_area();
                    }
                    if st.sidebar_drag.is_some() {
                        st.finish_sidebar_drag();
                    }
                }
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                if let Some(state_cell) = get_state(hwnd) {
                    if let Ok(mut st) = state_cell.try_borrow_mut() {
                        if st.split_dragging {
                            st.split_dragging = false;
                            st.invalidate_split_area();
                        }
                        st.cancel_sidebar_drag();
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                if let Some(state_cell) = get_state(hwnd) {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let hit = state_cell.borrow().hit_test(x, y);
                    match hit {
                        HitTarget::Tab(i) | HitTarget::TabClose(i) => {
                            run_tab_context_menu(state_cell, i, x, y);
                        }
                        HitTarget::SidebarRow(row) => {
                            run_sidebar_context_menu(state_cell, row, x, y);
                        }
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_MBUTTONDOWN => {
                if let Some(state_cell) = get_state(hwnd) {
                    let x = (lparam.0 & 0xFFFF) as i16 as i32;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let mut st = state_cell.borrow_mut();
                    match st.hit_test(x, y) {
                        HitTarget::Tab(i) | HitTarget::TabClose(i) => {
                            if !st.tabs.get(i).is_some_and(|t| t.pinned) {
                                st.close_tab(i);
                            }
                        }
                        HitTarget::SidebarRow(row) => st.click_sidebar_row(row, true),
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_KEYDOWN => {
                let vk = wparam.0 as u32;
                let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
                if let Some(state_cell) = get_state(hwnd) {
                    if vk == VK_ESCAPE.0 as u32 {
                        let had_drag = state_cell.borrow().sidebar_drag.is_some();
                        if had_drag {
                            let _ = ReleaseCapture();
                            state_cell.borrow_mut().cancel_sidebar_drag();
                            return LRESULT(0);
                        }
                        if state_cell.borrow().sidebar_selected.is_some() {
                            let mut st = state_cell.borrow_mut();
                            st.sidebar_selected = None;
                            st.invalidate_sidebar();
                            st.focus_active_webview();
                            return LRESULT(0);
                        }
                    }
                    if !ctrl && !alt && state_cell.borrow().sidebar_open {
                        if vk == VK_DELETE.0 as u32 && state_cell.borrow().sidebar_selected.is_some() {
                            delete_selected_sidebar_item(state_cell);
                            return LRESULT(0);
                        }
                        if vk == VK_DOWN.0 as u32 && state_cell.borrow().sidebar_selected.is_some() {
                            state_cell.borrow_mut().move_sidebar_selection(1);
                            return LRESULT(0);
                        }
                        if vk == VK_UP.0 as u32 && state_cell.borrow().sidebar_selected.is_some() {
                            state_cell.borrow_mut().move_sidebar_selection(-1);
                            return LRESULT(0);
                        }
                        if vk == VK_RETURN.0 as u32 {
                            let sel = state_cell.borrow().sidebar_selected;
                            if let Some(row) = sel {
                                state_cell.borrow_mut().click_sidebar_row(row, shift);
                                return LRESULT(0);
                            }
                        }
                    }
                    if is_browser_shortcut(vk, ctrl, shift, alt) {
                        state_cell.borrow_mut().handle_shortcut(vk, ctrl, shift, alt);
                        return LRESULT(0);
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as isize;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if id == OMNI_ID {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            if code == EN_CHANGE {
                                st.update_suggestions();
                            } else if code == EN_KILLFOCUS {
                                st.hide_suggest();
                            }
                        }
                    }
                } else if id == FIND_EDIT_ID && code == EN_CHANGE {
                    if let Some(state_cell) = get_state(hwnd) {
                        if let Ok(mut st) = state_cell.try_borrow_mut() {
                            st.start_find_from_bar();
                        }
                    }
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_DESTROY => {
                if let Some(state_cell) = get_state(hwnd) {
                    let mut st = state_cell.borrow_mut();
                    st.closing = true;
                    if !st.launch.no_session {
                        let snap = st.snapshot_session();
                        if let Some(saver) = st.session_saver.take() {
                            saver.finish(&snap);
                        } else {
                            save_session_sync(&st.paths.session, &snap);
                        }
                    }
                    if !st.suggest_hwnd.is_invalid() {
                        let _ = DestroyWindow(st.suggest_hwnd);
                    }
                    if !st.history_hwnd.is_invalid() {
                        let _ = DestroyWindow(st.history_hwnd);
                    }
                    if !st.pwv_ui.hwnd.is_invalid() {
                        let _ = DestroyWindow(st.pwv_ui.hwnd);
                    }
                    if !st.rename_ui.hwnd.is_invalid() {
                        let _ = DestroyWindow(st.rename_ui.hwnd);
                    }
                    st.pwv.lock();
                    if let Some(spare) = st.spare.take() {
                        spare.close();
                    }
                    for tab in st.tabs.drain(..) {
                        if let Some(wv) = tab.webview {
                            wv.close();
                        }
                    }
                    st.env = None;
                    st.gdi.destroy();
                    if !st.ui_font.is_invalid() {
                        let _ = DeleteObject(st.ui_font.into());
                        st.ui_font = HFONT::default();
                    }
                }
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// 固定タブの状態が同じならURL・タイトルの複製も行わない。
fn session_matches(last: &SessionData, tabs: &[Tab], active: usize) -> bool {
    let mut count = 0;
    let mut selected = 0;
    for (i, tab) in tabs.iter().enumerate().filter(|(_, tab)| tab.pinned) {
        let Some(saved) = last.tabs.get(count) else { return false };
        if tab.url != saved.url || tab.title != saved.title {
            return false;
        }
        if i == active {
            selected = count;
        }
        count += 1;
    }
    count == last.tabs.len() && selected == last.active_index
}

fn in_folder_subtree(folder: &str, root: &str) -> bool {
    folder == root
        || (folder.len() > root.len()
            && folder.as_bytes()[root.len()] == b'/'
            && folder.starts_with(root))
}

fn parent_folder(path: &str) -> &str {
    path.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

/// 左ペイン D&D 用の純粋並び替えロジック（同一フォルダ内・別フォルダ移動・フォルダ順序／階層移動すべて対応）
fn reorder_bookmark_entries(
    entries: &[crate::storage::BookmarkEntry],
    src: &DragItem,
    dst: &DragItem,
    kind: DropKind,
) -> Option<(Vec<crate::storage::BookmarkEntry>, Option<(String, String)>)> {
    let dest_parent: String = match (dst, kind) {
        (DragItem::Folder(f), DropKind::Into) => f.clone(),
        (DragItem::Folder(f), DropKind::Before | DropKind::After) => parent_folder(f).to_string(),
        (DragItem::Bookmark(u), _) => entries.iter().find(|b| &b.url == u)?.folder.clone(),
    };

    let mut moved: Vec<crate::storage::BookmarkEntry> = Vec::new();
    let mut remaining: Vec<crate::storage::BookmarkEntry> = Vec::with_capacity(entries.len());
    let mut renamed_folder: Option<(String, String)> = None;

    match src {
        DragItem::Bookmark(src_url) => {
            if matches!(dst, DragItem::Bookmark(du) if du == src_url) {
                return None;
            }
            for b in entries {
                if &b.url == src_url {
                    let mut m = b.clone();
                    m.folder = dest_parent.clone();
                    moved.push(m);
                } else {
                    remaining.push(b.clone());
                }
            }
            if moved.is_empty() {
                return None;
            }
        }
        DragItem::Folder(src_f) => {
            if matches!(dst, DragItem::Folder(df) if df == src_f) {
                return None;
            }
            // 自分自身・配下サブフォルダへの移動は禁止
            if !dest_parent.is_empty() && in_folder_subtree(&dest_parent, src_f) {
                return None;
            }
            let seg = src_f.rsplit('/').next().unwrap_or(src_f.as_str());
            let new_path = if dest_parent.is_empty() {
                seg.to_string()
            } else {
                format!("{dest_parent}/{seg}")
            };
            let path_changed = &new_path != src_f;
            for b in entries {
                if in_folder_subtree(&b.folder, src_f) {
                    let mut m = b.clone();
                    if path_changed {
                        if m.folder == *src_f {
                            m.folder = new_path.clone();
                        } else {
                            m.folder = format!("{new_path}{}", &m.folder[src_f.len()..]);
                        }
                    }
                    moved.push(m);
                } else {
                    remaining.push(b.clone());
                }
            }
            if moved.is_empty() {
                return None;
            }
            if path_changed {
                renamed_folder = Some((src_f.clone(), new_path));
            }
        }
    }

    let insert_at = match dst {
        DragItem::Bookmark(dst_url) => {
            let pos = remaining.iter().position(|b| &b.url == dst_url)?;
            match kind {
                DropKind::Before => pos,
                DropKind::After | DropKind::Into => pos + 1,
            }
        }
        DragItem::Folder(dst_f) => match kind {
            DropKind::Before => remaining
                .iter()
                .position(|b| in_folder_subtree(&b.folder, dst_f))
                .unwrap_or(remaining.len()),
            DropKind::After | DropKind::Into => remaining
                .iter()
                .rposition(|b| in_folder_subtree(&b.folder, dst_f))
                .map(|p| p + 1)
                .unwrap_or(remaining.len()),
        },
    };

    remaining.splice(insert_at..insert_at, moved);
    Some((remaining, renamed_folder))
}

/// 検索ボックス右端に表示する件数文字列（例: "1/5", "0/0"）を生成
fn format_find_count(active: i32, total: i32) -> String {
    if total <= 0 {
        return "0/0".to_string();
    }
    let idx = active.clamp(0, total);
    format!("{idx}/{total}")
}

/// 履歴とサジェスト共通。終端 NUL は必要な呼び出し側だけで付加する。
fn write_display_line(out: &mut Vec<u16>, item: &SuggestItem) {
    out.clear();
    // UTF-8 のバイト数が UTF-16 の要素数の上限。星・区切り・終端用に最大 8 要素。
    out.reserve(item.title.len() + item.url.len() + 8);
    if item.is_bookmark {
        out.extend_from_slice(&['★' as u16, ' ' as u16]);
    }
    if !item.title.is_empty() {
        out.extend(item.title.encode_utf16());
        out.extend_from_slice(&[' ' as u16, ' ' as u16, '—' as u16, ' ' as u16, ' ' as u16]);
    }
    out.extend(item.url.encode_utf16());
}

/// 閉じたタブをリング的に保持（空/about:blankは除外、最大 MAX_CLOSED_TABS 件）
fn push_closed_tab(history: &mut VecDeque<ClosedTab>, entry: ClosedTab) {
    if entry.url.is_empty() || entry.url == "about:blank" {
        return;
    }
    if history.len() >= MAX_CLOSED_TABS {
        history.pop_front();
    }
    history.push_back(entry);
}

/// 分割ビューの左WebView・中央境界線・右WebViewの矩形を算出（比率は 0.20..=0.80 にクランプ）
fn compute_split_bounds(total: RECT, ratio: f32, divider_w: i32, top_bar_h: i32) -> (RECT, RECT, RECT) {
    let total_w = (total.right - total.left).max(0);
    let div_w = divider_w.min(total_w).max(0);
    let usable_w = (total_w - div_w).max(0);
    let r = ratio.clamp(0.20, 0.80);
    let left_w = ((usable_w as f32) * r).round() as i32;
    let left_w = left_w.clamp(0, usable_w);
    let div_left = total.left + left_w;
    let div_right = div_left + div_w;
    let wv_top = (total.top + top_bar_h).min(total.bottom);

    let left_rc = RECT {
        left: total.left,
        top: wv_top,
        right: div_left,
        bottom: total.bottom,
    };
    let div_rc = RECT {
        left: div_left,
        top: total.top,
        right: div_right,
        bottom: total.bottom,
    };
    let right_rc = RECT {
        left: div_right,
        top: wv_top,
        right: total.right,
        bottom: total.bottom,
    };
    (left_rc, div_rc, right_rc)
}

/// アクティブタブを閉じた直後に選択すべき次のアクティブタブ index を決定
/// 優先順位: (1) 分割ビューの反対側ペイン → (2) 元タブ(return_tab_id) → (3) 元の位置/末尾
fn resolve_next_active_after_close(
    tabs: &[Tab],
    closed_idx: usize,
    split_id: Option<u64>,
    return_tab_id: Option<u64>,
) -> usize {
    if let Some(sid) = split_id {
        if let Some(pos) = tabs.iter().position(|t| t.id == sid) {
            return pos;
        }
    }
    if let Some(rid) = return_tab_id {
        if let Some(pos) = tabs.iter().position(|t| t.id == rid) {
            return pos;
        }
    }
    closed_idx.min(tabs.len().saturating_sub(1))
}

fn retain_tab(idx: usize, keep_idx: usize, pinned: bool, right_only: bool) -> bool {
    pinned || idx == keep_idx || (right_only && idx < keep_idx)
}

/// アクティブタブから連続して開いたタブ群（同一 opener_id）の末尾の右を挿入位置として返す
fn compute_next_right_insert_index(tabs: &[Tab], active_index: usize) -> usize {
    let pinned_end = tabs.iter().filter(|t| t.pinned).count();
    let base = (active_index + 1).max(pinned_end).min(tabs.len());
    let Some(active_id) = tabs.get(active_index).map(|t| t.id) else {
        return base;
    };
    let mut idx = base;
    while idx < tabs.len() && tabs[idx].opener_id == Some(active_id) {
        idx += 1;
    }
    idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::BookmarkEntry;

    #[test]
    fn session_comparison_tracks_pinned_edits_and_selection() {
        let mut tabs = vec![Tab::new(1, "a".into(), "A".into()), Tab::new(2, "b".into(), "B".into())];
        tabs[0].pinned = true;
        let mut last = SessionData {
            active_index: 0,
            tabs: vec![SavedTab { url: "a".into(), title: "A".into(), pinned: true }],
        };
        assert!(session_matches(&last, &tabs, 1));
        tabs[1].pinned = true;
        assert!(!session_matches(&last, &tabs, 1));
        last.tabs.push(SavedTab { url: "b".into(), title: "B".into(), pinned: true });
        assert!(!session_matches(&last, &tabs, 1));
        last.active_index = 1;
        assert!(session_matches(&last, &tabs, 1));
        tabs[0].title = "changed".into();
        assert!(!session_matches(&last, &tabs, 1));
    }

    #[test]
    fn failed_preload_can_be_requested_again() {
        let mut tab = Tab::new(7, "https://example.org/".into(), String::new());
        tab.creating = true;
        tab.bg_preloading = true;
        tab.needs_nav = false;
        tab.release_creation();
        assert!(tab.needs_nav && !tab.creating && !tab.bg_preloading);
    }

    fn bm(url: &str, folder: &str, ord: i64) -> BookmarkEntry {
        BookmarkEntry {
            url: url.to_string(),
            title: url.to_string(),
            folder: folder.to_string(),
            sort_order: ord,
            entry_idx: 0,
        }
    }

    #[test]
    fn display_line_reuses_utf16_without_stale_text() {
        let mut item = SuggestItem {
            url: "https://example.test/日本語".into(),
            title: "記事 🦀".into(),
            is_bookmark: true,
            score: 0.0,
        };
        let mut row = Vec::new();
        write_display_line(&mut row, &item);
        assert_eq!(
            String::from_utf16(&row).unwrap(),
            "★ 記事 🦀  —  https://example.test/日本語"
        );
        let ptr = row.as_ptr();
        row.push(0);
        item.title.clear();
        item.is_bookmark = false;
        write_display_line(&mut row, &item);
        assert_eq!(row.as_ptr(), ptr);
        assert_eq!(String::from_utf16(&row).unwrap(), item.url);
    }

    #[test]
    fn test_sidebar_reorder_full_cases() {
        let base = vec![
            bm("a1", "A", 0),
            bm("a2", "A", 1),
            bm("sub1", "A/Sub", 2),
            bm("b1", "B", 3),
            bm("b2", "B", 4),
        ];

        // 1. 同一フォルダ内順序入れ替え (a2 を a1 の前へ)
        let (out, ren) = reorder_bookmark_entries(
            &base,
            &DragItem::Bookmark("a2".into()),
            &DragItem::Bookmark("a1".into()),
            DropKind::Before,
        )
        .unwrap();
        assert!(ren.is_none());
        assert_eq!(out[0].url, "a2");
        assert_eq!(out[1].url, "a1");
        assert_eq!(out[0].folder, "A");

        // 2. 別フォルダへドロップ (a1 を B フォルダ内へ)
        let (out, _) = reorder_bookmark_entries(
            &base,
            &DragItem::Bookmark("a1".into()),
            &DragItem::Folder("B".into()),
            DropKind::Into,
        )
        .unwrap();
        let moved = out.iter().find(|b| b.url == "a1").unwrap();
        assert_eq!(moved.folder, "B");
        assert_eq!(out.last().unwrap().url, "a1");

        // 3. フォルダ同士の順序入れ替え (B を A の前へ)
        let (out, ren) = reorder_bookmark_entries(
            &base,
            &DragItem::Folder("B".into()),
            &DragItem::Folder("A".into()),
            DropKind::Before,
        )
        .unwrap();
        assert!(ren.is_none());
        let urls: Vec<&str> = out.iter().map(|b| b.url.as_str()).collect();
        assert_eq!(urls, vec!["b1", "b2", "a1", "a2", "sub1"]);

        // 4. フォルダを別フォルダ配下へ移動 (A を B の中へ → B/A, B/A/Sub)
        let (out, ren) = reorder_bookmark_entries(
            &base,
            &DragItem::Folder("A".into()),
            &DragItem::Folder("B".into()),
            DropKind::Into,
        )
        .unwrap();
        assert_eq!(ren, Some(("A".to_string(), "B/A".to_string())));
        assert_eq!(out.iter().find(|b| b.url == "a1").unwrap().folder, "B/A");
        assert_eq!(
            out.iter().find(|b| b.url == "sub1").unwrap().folder,
            "B/A/Sub"
        );

        // 5. 自分の配下サブフォルダへの移動は安全に拒否されること
        assert!(reorder_bookmark_entries(
            &base,
            &DragItem::Folder("A".into()),
            &DragItem::Folder("A/Sub".into()),
            DropKind::Into,
        )
        .is_none());
    }

    #[test]
    fn close_right_keeps_left_side_target_and_pinned_tabs() {
        let kept = |right| {
            (0..6).filter(|&i| retain_tab(i, 2, i == 0 || i == 4, right)).collect::<Vec<_>>()
        };
        assert_eq!(kept(true), [0, 1, 2, 4]);
        assert_eq!(kept(false), [0, 2, 4]);
    }

    #[test]
    fn selection_cannot_add_menu_access_keys() {
        assert_eq!(selection_search_label(" A&B\t(&C) "), "「A&&B (&&C)」を検索(&G)");
        assert_eq!(selection_search_label("日".repeat(25).as_str()), format!("「{}」を検索(&G)", "日".repeat(24)));
    }

    #[test]
    fn edit_tab_shortcuts_preserve_text_editing_keys() {
        for vk in [0x09, 0x31, 0x39, 0x54, 0x57, 0x46] {
            assert!(is_browser_shortcut(vk, true, false, false));
            assert!(!is_browser_shortcut(vk, true, false, true));
            assert!(!is_browser_shortcut(vk, false, false, false));
        }
        assert!(is_browser_shortcut(0x09, true, true, false));
        for vk in [0x41, 0x43, 0x56, 0x58, 0x5a] {
            assert!(!is_browser_shortcut(vk, true, false, false));
        }
    }

    #[test]
    fn save_and_copy_shortcuts_do_not_steal_regular_copy() {
        assert!(is_browser_shortcut(0x53, true, false, false));
        assert!(is_browser_shortcut(0x53, true, true, false));
        assert!(is_browser_shortcut(0x43, true, true, false));
        assert!(!is_browser_shortcut(0x43, true, false, false));
        assert!(!is_browser_shortcut(0x53, true, false, true));
    }

    #[test]
    fn test_bg_tab_opener_grouping_order() {
        let mk = |id: u64, title: &str, pinned: bool, opener_id: Option<u64>| {
            let mut t = Tab::new(id, String::new(), title.to_string());
            t.pinned = pinned;
            t.opener_id = opener_id;
            t
        };

        // 1. A, B があり、A から C, D, E を連続オープン -> A, C, D, E, B
        let mut tabs = vec![mk(1, "A", false, None), mk(2, "B", false, None)];
        let active = 0;

        let idx = compute_next_right_insert_index(&tabs, active);
        assert_eq!(idx, 1);
        tabs.insert(idx, mk(3, "C", false, Some(1)));

        let idx = compute_next_right_insert_index(&tabs, active);
        assert_eq!(idx, 2);
        tabs.insert(idx, mk(4, "D", false, Some(1)));

        let idx = compute_next_right_insert_index(&tabs, active);
        assert_eq!(idx, 3);
        tabs.insert(idx, mk(5, "E", false, Some(1)));

        let titles: Vec<&str> = tabs.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "C", "D", "E", "B"]);

        // 2. 途中で C を閉じたあと A から F を開く -> A, D, E, F, B
        tabs.remove(1);
        let idx = compute_next_right_insert_index(&tabs, active);
        tabs.insert(idx, mk(6, "F", false, Some(1)));
        let titles: Vec<&str> = tabs.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "D", "E", "F", "B"]);

        // 3. タブ切替で opener リセット後、A から G を開く -> A のすぐ右 (A, G, D, E, F, B)
        for t in &mut tabs {
            t.opener_id = None;
        }
        let idx = compute_next_right_insert_index(&tabs, active);
        tabs.insert(idx, mk(7, "G", false, Some(1)));
        let titles: Vec<&str> = tabs.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "G", "D", "E", "F", "B"]);

        // 4. 固定タブ P1 から連続オープン -> P1, P2, C, D, B
        let mut pinned_tabs = vec![
            mk(10, "P1", true, None),
            mk(11, "P2", true, None),
            mk(12, "B", false, None),
        ];
        let idx = compute_next_right_insert_index(&pinned_tabs, 0);
        pinned_tabs.insert(idx, mk(13, "C", false, Some(10)));
        let idx = compute_next_right_insert_index(&pinned_tabs, 0);
        pinned_tabs.insert(idx, mk(14, "D", false, Some(10)));
        let titles: Vec<&str> = pinned_tabs.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["P1", "P2", "C", "D", "B"]);

        // 5. ブックマーク一括オープンで A(active), B(未アクセス), C(未アクセス) が並んだ状態で
        //    A から D, E を開くと B/C の手前（A のすぐ右）に入る -> A, D, E, B, C
        let mut bm_tabs = vec![
            mk(20, "A", false, None),
            mk(21, "B", false, None),
            mk(22, "C", false, None),
        ];
        let idx = compute_next_right_insert_index(&bm_tabs, 0);
        assert_eq!(idx, 1);
        bm_tabs.insert(idx, mk(23, "D", false, Some(20)));
        let idx = compute_next_right_insert_index(&bm_tabs, 0);
        assert_eq!(idx, 2);
        bm_tabs.insert(idx, mk(24, "E", false, Some(20)));
        let titles: Vec<&str> = bm_tabs.iter().map(|t| t.title.as_str()).collect();
        assert_eq!(titles, vec!["A", "D", "E", "B", "C"]);
    }

    #[test]
    fn test_split_view_bounds_and_clamp() {
        let total = RECT {
            left: 240,
            top: 68,
            right: 1246,
            bottom: 868,
        };
        // 50:50 分割（幅1006 - 境界6 = 1000 -> 左500・右500）
        let (l, d, r) = compute_split_bounds(total, 0.5, 6, 3);
        assert_eq!((l.left, l.top, l.right, l.bottom), (240, 71, 740, 868));
        assert_eq!((d.left, d.top, d.right, d.bottom), (740, 68, 746, 868));
        assert_eq!((r.left, r.top, r.right, r.bottom), (746, 71, 1246, 868));

        // 比率クランプ確認（極端値でも 20%..80% に収まる）
        let (l_min, _, r_min) = compute_split_bounds(total, 0.01, 6, 3);
        assert_eq!(l_min.right - l_min.left, 200);
        assert_eq!(r_min.right - r_min.left, 800);

        let (l_max, _, r_max) = compute_split_bounds(total, 0.99, 6, 3);
        assert_eq!(l_max.right - l_max.left, 800);
        assert_eq!(r_max.right - r_max.left, 200);
    }

    #[test]
    fn test_closed_tabs_lifo_and_limit_5() {
        let mut hist = VecDeque::with_capacity(MAX_CLOSED_TABS);
        // 空や about:blank は記録されない
        push_closed_tab(
            &mut hist,
            ClosedTab {
                url: String::new(),
                title: String::new(),
                orig_index: 0,
            },
        );
        push_closed_tab(
            &mut hist,
            ClosedTab {
                url: "about:blank".into(),
                title: String::new(),
                orig_index: 0,
            },
        );
        assert!(hist.is_empty());

        // 6件閉じると古い1件目が押し出され、直近5件が LIFO 順で戻る
        for i in 1..=6 {
            push_closed_tab(
                &mut hist,
                ClosedTab {
                    url: format!("https://example.com/{i}"),
                    title: format!("Page {i}"),
                    orig_index: i,
                },
            );
        }
        assert_eq!(hist.len(), 5);
        let reopened: Vec<String> = (0..5).filter_map(|_| hist.pop_back().map(|c| c.url)).collect();
        assert_eq!(
            reopened,
            vec![
                "https://example.com/6",
                "https://example.com/5",
                "https://example.com/4",
                "https://example.com/3",
                "https://example.com/2",
            ]
        );
        assert!(hist.pop_back().is_none());
    }

    #[test]
    fn test_format_find_count() {
        assert_eq!(format_find_count(0, 0), "0/0");
        assert_eq!(format_find_count(-1, 0), "0/0");
        assert_eq!(format_find_count(1, 5), "1/5");
        assert_eq!(format_find_count(5, 5), "5/5");
        assert_eq!(format_find_count(9, 5), "5/5");
        assert_eq!(format_find_count(0, 5), "0/5");
    }

    #[test]
    fn test_bookmark_tree_folder_counts() {
        let entries = vec![
            bm("a1", "A", 0),
            bm("a2", "A", 1),
            bm("sub1", "A/Sub", 2),
            bm("b1", "B", 3),
            bm("b2", "B", 4),
            bm("b3", "B", 5),
        ];
        let mut tree = BookmarkTree::default();
        tree.rebuild(&entries, None);

        let folder_label = |path: &str| {
            let n = tree
                .nodes
                .iter()
                .find(|n| n.url.is_none() && n.folder_path == path)
                .unwrap();
            String::from_utf16_lossy(&n.display_w)
        };
        assert_eq!(folder_label("A"), "▾ A (3)");
        assert_eq!(folder_label("A/Sub"), "▸ Sub (1)");
        assert_eq!(folder_label("B"), "▸ B (3)");
    }

    #[test]
    fn test_close_active_tab_returns_to_parent() {
        let mk = |id: u64, title: &str, pinned: bool, ret: Option<u64>| {
            let mut t = Tab::new(id, String::new(), title.to_string());
            t.pinned = pinned;
            t.return_tab_id = ret;
            t
        };

        // 1. A から開いた D を閉じたら（右に B があっても）元タブ A へ戻る
        let tabs_after_close_d = vec![
            mk(1, "A", false, None),
            mk(2, "B", false, None),
            mk(3, "C", false, None),
        ];
        assert_eq!(
            resolve_next_active_after_close(&tabs_after_close_d, 1, None, Some(1)),
            0
        );

        // 2. 固定タブ P1 から開いた D（P2 の右に入っていた）を閉じたら P1 へ戻る
        let pinned_after_close = vec![
            mk(10, "P1", true, None),
            mk(11, "P2", true, None),
            mk(12, "B", false, None),
        ];
        assert_eq!(
            resolve_next_active_after_close(&pinned_after_close, 2, None, Some(10)),
            0
        );

        // 3. チェーン A -> D -> E: E を閉じたら D、D を閉じたら A
        let after_close_e = vec![
            mk(1, "A", false, None),
            mk(4, "D", false, Some(1)),
            mk(2, "B", false, None),
        ];
        let next = resolve_next_active_after_close(&after_close_e, 2, None, Some(4));
        assert_eq!(next, 1); // D
        let after_close_d = vec![mk(1, "A", false, None), mk(2, "B", false, None)];
        let next2 = resolve_next_active_after_close(&after_close_d, 1, None, Some(1));
        assert_eq!(next2, 0); // A

        // 4. 元タブがすでに閉じられていれば通常の隣接タブへフォールバック
        let without_parent = vec![mk(2, "B", false, None), mk(3, "C", false, None)];
        assert_eq!(
            resolve_next_active_after_close(&without_parent, 1, None, Some(999)),
            1
        );

        // 5. 分割ビュー中は反対側ペインを優先
        let split_tabs = vec![
            mk(1, "A", false, None),
            mk(2, "B", false, None),
            mk(3, "C", false, None),
        ];
        assert_eq!(
            resolve_next_active_after_close(&split_tabs, 1, Some(3), Some(1)),
            2
        );
    }

    #[test]
    fn test_extract_http_host_port() {
        assert_eq!(
            extract_http_host_port("https://example.com/path?a=1"),
            Some(("example.com".to_string(), 443))
        );
        assert_eq!(
            extract_http_host_port("http://news.ycombinator.com:8080/newest"),
            Some(("news.ycombinator.com".to_string(), 8080))
        );
        assert_eq!(
            extract_http_host_port("https://[2606:2800:220:1:248:1893:25c8:1946]/"),
            Some(("2606:2800:220:1:248:1893:25c8:1946".to_string(), 443))
        );
        assert_eq!(extract_http_host_port("about:blank"), None);
        assert_eq!(extract_http_host_port("file:///C:/test.html"), None);
        assert_eq!(extract_http_host_port("http://localhost:3000/"), None);
    }

    #[test]
    fn test_explorer_select_raw_arg() {
        let p = std::path::Path::new(r"C:\Users\Example\Documents\デスクトップ\report (1).pdf");
        assert_eq!(
            build_explorer_select_raw_arg(p),
            r#"/select,"C:\Users\Example\Documents\デスクトップ\report (1).pdf""#
        );
        let p2 = std::path::Path::new("C:/Users/Example/Documents/デスクトップ/a b.png");
        assert_eq!(
            build_explorer_select_raw_arg(p2),
            r#"/select,"C:\Users\Example\Documents\デスクトップ\a b.png""#
        );
    }
}
