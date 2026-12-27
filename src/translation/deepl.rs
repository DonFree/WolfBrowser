//! On-demand translation of selected words and passages. No page scripts or persistent worker.
use std::cell::RefCell;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use serde::Deserialize;
use windows::Win32::Foundation::{HLOCAL, HWND, LPARAM, LocalFree, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, GetKeyState, SetFocus, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON,
    VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

const MAX_REQUEST: usize = 128 * 1024;
const TOO_LONG: &str = "選択範囲が長すぎます。範囲を短くして再度お試しください。";
const NETWORK: &str = "DeepL に接続できません。通信環境を確認して再度お試しください。";
const BAD_KEY: &str = "認証できません。DeepL API キーを確認して再入力してください。";
const NEED_KEY: &str = "初回は下の欄に DeepL API キーを入力し、「翻訳する」を押してください。";
const BAD_RESPONSE: &str = "DeepL の応答から翻訳結果を取得できませんでした。";
type Result<T> = std::result::Result<T, &'static str>;

fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    if bytes.is_empty() || bytes.len() > 8192 {
        return Err(BAD_KEY);
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if encrypt {
            CryptProtectData(
                &input,
                w!("WolfB DeepL"),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(|_| BAD_KEY)?;
        if output.pbData.is_null() {
            return Err(BAD_KEY);
        }
        let buf = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let data = buf.to_vec();
        buf.fill(0);
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(data)
    }
}

fn load_key(path: &Path) -> Result<String> {
    let blob = std::fs::read(path).map_err(|_| NEED_KEY)?;
    String::from_utf8(protect(&blob, false)?).map_err(|_| BAD_KEY)
}

fn save_key(path: &Path, key: &str) -> Result<()> {
    let blob = protect(key.as_bytes(), true)?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let write = || -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&tmp, blob)?;
        std::fs::rename(&tmp, path)
    };
    write().map_err(|_| {
        let _ = std::fs::remove_file(&tmp);
        "翻訳しましたが、API キーを保存できませんでした。"
    })
}

fn host(key: &str) -> Result<&'static str> {
    if key.is_empty() || key.len() > 256 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(BAD_KEY);
    }
    Ok(if key.ends_with(":fx") {
        "api-free.deepl.com"
    } else {
        "api.deepl.com"
    })
}

fn request_body(text: &str) -> Result<Vec<u8>> {
    if text.len() > MAX_REQUEST {
        return Err(TOO_LONG);
    }
    let body = serde_json::to_vec(&serde_json::json!({
        "text": [text], "source_lang": "EN", "target_lang": "JA"
    }))
    .map_err(|_| TOO_LONG)?;
    if body.len() > MAX_REQUEST {
        return Err(TOO_LONG);
    }
    Ok(body)
}

fn check_status(status: u32) -> Result<()> {
    match status {
        200 => Ok(()),
        401 | 403 => Err(BAD_KEY),
        413 => Err(TOO_LONG),
        429 => Err("リクエストが集中しています。少し待ってから再度お試しください。"),
        456 => Err("DeepL API の利用上限に達しました。"),
        _ => Err("DeepL で翻訳できませんでした。時間をおいて再度お試しください。"),
    }
}

fn parse_translation(data: &[u8]) -> Result<String> {
    #[derive(Deserialize)]
    struct Response {
        translations: Vec<Translation>,
    }
    #[derive(Deserialize)]
    struct Translation {
        text: String,
    }
    let result: Response = serde_json::from_slice(data).map_err(|_| BAD_RESPONSE)?;
    result
        .translations
        .into_iter()
        .next()
        .map(|t| t.text)
        .filter(|s| !s.trim().is_empty())
        .ok_or(BAD_RESPONSE)
}

struct HttpHandle(*mut c_void);
impl HttpHandle {
    fn new(ptr: *mut c_void) -> Result<Self> {
        if ptr.is_null() {
            Err(NETWORK)
        } else {
            Ok(Self(ptr))
        }
    }
}

impl Drop for HttpHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

fn post(key: &str, body: &[u8]) -> Result<String> {
    let domain = HSTRING::from(host(key)?);
    let mut headers: Vec<u16> =
        format!("Authorization: DeepL-Auth-Key {key}\r\nContent-Type: application/json\r\n")
            .encode_utf16()
            .collect();
    unsafe {
        let session = HttpHandle::new(WinHttpOpen(
            w!("WolfB/0.1"),
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            None,
            None,
            0,
        ))?;
        WinHttpSetTimeouts(session.0, 3000, 4000, 8000, 15000).map_err(|_| NETWORK)?;
        let conn = HttpHandle::new(WinHttpConnect(session.0, &domain, 443, 0))?;
        let req = HttpHandle::new(WinHttpOpenRequest(
            conn.0,
            w!("POST"),
            w!("/v2/translate"),
            None,
            None,
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let disable = WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_COOKIES;
        WinHttpSetOption(
            Some(req.0),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&disable.to_ne_bytes()),
        )
        .map_err(|_| NETWORK)?;
        WinHttpSendRequest(
            req.0,
            Some(&headers),
            Some(body.as_ptr().cast()),
            body.len() as u32,
            body.len() as u32,
            0,
        )
        .map_err(|_| NETWORK)?;
        headers.fill(0);
        WinHttpReceiveResponse(req.0, std::ptr::null_mut()).map_err(|_| NETWORK)?;
        let mut status = 0u32;
        let mut len = size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            None,
            Some((&mut status as *mut u32).cast()),
            &mut len,
            std::ptr::null_mut(),
        )
        .map_err(|_| NETWORK)?;
        check_status(status)?;
        let mut data = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            let mut read = 0;
            WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut read)
                .map_err(|_| NETWORK)?;
            if read == 0 {
                break;
            }
            if data.len() + read as usize > 2 * 1024 * 1024 {
                return Err(BAD_RESPONSE);
            }
            data.extend_from_slice(&buf[..read as usize]);
        }
        parse_translation(&data)
    }
}

struct Reply {
    text: String,
    status: &'static str,
}

fn translate(
    path: &Path,
    selection: &str,
    entered: String,
    send: impl FnOnce(&str, &[u8]) -> Result<String>,
) -> Result<Reply> {
    let body = request_body(selection)?;
    let replacing = !entered.is_empty();
    let key = if replacing { entered } else { load_key(path)? };
    let text = send(&key, &body)?;
    let status = if replacing {
        match save_key(path, &key) {
            Ok(()) => "翻訳しました。API キーを保存しました。",
            Err(_) => "翻訳しましたが、API キーを保存できませんでした。",
        }
    } else {
        "翻訳しました。"
    };
    Ok(Reply { text, status })
}

// Dialog 201 in wolfb.rc. Only the current receiver can update this window.
const SOURCE: i32 = 101;
const OUTPUT: i32 = 102;
const STATUS: i32 = 103;
const KEY: i32 = 104;
const SOURCE_LABEL: i32 = 105;
const SAVE: i32 = 106;
const WM_RESULT: u32 = WM_APP + 6;
const DISMISS_TIMER: usize = 1;

struct Panel {
    hwnd: HWND,
    path: PathBuf,
    text: Arc<str>,
    entry: Option<super::Entry>,
    rx: Option<mpsc::Receiver<Result<Reply>>>,
}

thread_local! {
    static PANEL: RefCell<Option<Panel>> = const { RefCell::new(None) };
}

fn current() -> Option<HWND> {
    PANEL.with(|p| p.borrow().as_ref().map(|v| v.hwnd))
}

pub fn dialog_key(msg: &MSG) -> bool {
    current().is_some_and(|h| unsafe {
        (msg.hwnd == h || IsChild(h, msg.hwnd).as_bool()) && IsDialogMessageW(h, msg).as_bool()
    })
}

fn set(h: HWND, id: i32, text: &str) {
    let value = HSTRING::from(text.replace("\r\n", "\n").replace('\n', "\r\n"));
    unsafe {
        let _ = SetDlgItemTextW(h, id, &value);
    }
}

fn busy(h: HWND, running: bool) {
    unsafe {
        for id in [KEY, IDOK.0] {
            if let Ok(control) = GetDlgItem(Some(h), id) {
                let _ = EnableWindow(control, !running);
            }
        }
    }
}

fn display(h: HWND, result: Result<Reply>) {
    busy(h, false);
    match result {
        Ok(reply) => {
            set(h, OUTPUT, &reply.text);
            set(h, STATUS, reply.status);
        }
        Err(msg) => {
            set(h, STATUS, msg);
            if matches!(msg, NEED_KEY | BAD_KEY) && unsafe { GetForegroundWindow() } == h {
                if let Ok(key) = unsafe { GetDlgItem(Some(h), KEY) } {
                    unsafe {
                        let _ = SetFocus(Some(key));
                    }
                }
            }
        }
    }
}

fn start(h: HWND, key: String) {
    let (tx, rx) = mpsc::channel();
    let Some((path, text)) = PANEL.with(|p| {
        let mut state = p.borrow_mut();
        let panel = state.as_mut()?;
        if panel.rx.is_some() {
            return None;
        }
        panel.rx = Some(rx);
        Some((panel.path.clone(), panel.text.clone()))
    }) else {
        return;
    };
    busy(h, true);
    set(h, KEY, "");
    set(h, OUTPUT, "");
    set(h, STATUS, "翻訳中…");
    let addr = h.0 as usize;
    let started = std::thread::Builder::new()
        .name("wolfb-deepl".into())
        .spawn(move || {
            let result = translate(&path, &text, key, post);
            if tx.send(result).is_ok() {
                unsafe {
                    let _ =
                        PostMessageW(Some(HWND(addr as *mut _)), WM_RESULT, WPARAM(0), LPARAM(0));
                }
            }
        });
    if started.is_err() {
        PANEL.with(|p| {
            if let Some(panel) = p.borrow_mut().as_mut() {
                panel.rx = None;
            }
        });
        display(h, Err("翻訳を開始できませんでした。"));
    }
}

unsafe extern "system" fn dialog_proc(h: HWND, msg: u32, wp: WPARAM, _: LPARAM) -> isize {
    match msg {
        WM_RESULT => {
            let reply = PANEL.with(|p| {
                let mut state = p.borrow_mut();
                let panel = state.as_mut()?;
                let result = panel.rx.as_ref()?.try_recv().ok()?;
                panel.rx = None;
                Some(result)
            });
            if let Some(reply) = reply {
                display(h, reply);
            }
        }
        WM_COMMAND if wp.0 & 0xffff == SAVE as usize => {
            let result = PANEL.with(|p| {
                let state = p.borrow();
                let panel = state.as_ref()?;
                let path = panel.path.with_file_name(super::VOCABULARY_FILENAME);
                Some(super::save_word(&path, &panel.text, panel.entry.as_ref()?))
            });
            match result {
                Some(Ok(_)) => {
                    set(h, SAVE, "保存済み");
                    if let Ok(button) = unsafe { GetDlgItem(Some(h), SAVE) } {
                        unsafe {
                            let _ = EnableWindow(button, false);
                        }
                    }
                }
                Some(Err(_)) => {
                    crate::ui::show_error_dialog("単語帳", "単語帳に保存できませんでした。")
                }
                None => {}
            }
        }
        WM_COMMAND if wp.0 & 0xffff == IDOK.0 as usize => {
            let mut buf = [0u16; 259];
            let n = unsafe { GetDlgItemTextW(h, KEY, &mut buf) } as usize;
            let key = String::from_utf16_lossy(&buf[..n]).trim().to_owned();
            buf.fill(0);
            start(h, key);
        }
        WM_ACTIVATE if wp.0 & 0xffff == WA_INACTIVE as usize => {
            // Only dismiss on mouse activation, not when switching apps to copy an API key.
            if [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2]
                .iter()
                .any(|vk| unsafe {
                    let key = i32::from(vk.0);
                    GetKeyState(key) < 0 || GetAsyncKeyState(key) < 0
                })
            {
                unsafe {
                    // WM_CLOSE posted during activation can overtake WebView2's mouse-down.
                    // A one-shot timer lets the target process the click before teardown.
                    if SetTimer(Some(h), DISMISS_TIMER, 30, None) == 0 {
                        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            return 0;
        }
        WM_TIMER if wp.0 == DISMISS_TIMER => unsafe {
            let _ = KillTimer(Some(h), DISMISS_TIMER);
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        },
        WM_CLOSE | WM_COMMAND if msg == WM_CLOSE || wp.0 & 0xffff == IDCANCEL.0 as usize => unsafe {
            let _ = DestroyWindow(h);
        },
        WM_NCDESTROY => {
            PANEL.with(|p| {
                p.borrow_mut().take();
            });
            return 0;
        }
        _ => return 0,
    }
    1
}

pub fn show(parent: HWND, text: String, root: PathBuf) {
    if text.len() > MAX_REQUEST {
        crate::ui::show_error_dialog("DeepL 翻訳", TOO_LONG);
        return;
    }
    let h = match current() {
        Some(h) => h,
        None => unsafe {
            let module = GetModuleHandleW(None).unwrap_or_default();
            let Ok(h) = CreateDialogParamW(
                Some(module.into()),
                PCWSTR(201 as *const u16),
                Some(parent),
                Some(dialog_proc),
                LPARAM(0),
            ) else {
                crate::ui::show_error_dialog("DeepL 翻訳", "翻訳画面を開けませんでした。");
                return;
            };
            h
        },
    };
    // Show the local entry before scheduling any network work. Never send its gloss.
    let entry = if text.trim().contains(char::is_whitespace) {
        set(
            h,
            SOURCE_LABEL,
            "原文   選択した文章だけを DeepL に送信します",
        );
        set(h, SOURCE, &text);
        None
    } else {
        set(
            h,
            SOURCE_LABEL,
            "英和辞書  ·  EJDict   選択した単語だけを DeepL に送信します",
        );
        match super::lookup_local(&text) {
            Ok(Some(entry)) => {
                let heading = if entry.word == text {
                    text.clone()
                } else {
                    format!("{text}（見出し語  {}）", entry.word)
                };
                set(h, SOURCE, &format!("{heading}\n{}", entry.gloss));
                Some(entry)
            }
            result => {
                let msg = if result.is_err() {
                    "英和辞書を開けませんでした。"
                } else {
                    "英和辞書に見つかりませんでした。"
                };
                set(h, SOURCE, &format!("{text}\n{msg}"));
                None
            }
        }
    };
    if let Ok(button) = unsafe { GetDlgItem(Some(h), SAVE) } {
        set(h, SAVE, "単語帳に保存(&S)");
        unsafe {
            let _ = EnableWindow(button, entry.is_some());
            let _ = ShowWindow(button, if entry.is_some() { SW_SHOW } else { SW_HIDE });
        }
    }
    PANEL.with(|p| {
        *p.borrow_mut() = Some(Panel {
            hwnd: h,
            text: Arc::from(text),
            entry,
            path: root.join("deepl.key"),
            rx: None,
        });
    });
    unsafe {
        let _ = ShowWindow(h, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(h);
    }
    start(h, String::new());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepl_request_preserves_lines_and_only_sends_selection() {
        let text = "Hello, world!\r\nA second line.\n".repeat(10);
        let body = request_body(&text).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"text":[text], "source_lang":"EN", "target_lang":"JA"})
        );
        assert_eq!(request_body(&"\n".repeat(MAX_REQUEST / 2)), Err(TOO_LONG));
        assert_eq!(host("fixture:fx"), Ok("api-free.deepl.com"));
        assert_eq!(host("fixture"), Ok("api.deepl.com"));
        assert_eq!(host("fake\r\nheader"), Err(BAD_KEY));
        assert_eq!(check_status(403), Err(BAD_KEY));
        assert!(check_status(456).is_err());
        assert!(parse_translation(br#"{"translations":[]}"#).is_err());
    }

    #[test]
    fn only_validated_keys_are_persisted_and_reused() {
        let path =
            std::env::temp_dir().join(format!("wolfb-deepl-fixture-{}.key", std::process::id()));
        assert!(!path.exists());
        let send = |key: &str, _: &[u8]| {
            assert_eq!(key, "mock-secret:fx");
            parse_translation(r#"{"translations":[{"text":"青い空\n白い雲"}]}"#.as_bytes())
        };
        assert!(matches!(
            translate(&path, "blue sky", String::new(), send),
            Err(NEED_KEY)
        ));
        assert!(!path.exists());
        let r = translate(
            &path,
            "blue sky\nwhite clouds",
            "mock-secret:fx".into(),
            send,
        )
        .unwrap();
        assert_eq!(r.text, "青い空\n白い雲");
        let blob = std::fs::read(&path).unwrap();
        assert!(!blob.windows(11).any(|s| s == b"mock-secret"));
        assert!(translate(&path, "test text", "wrong".into(), |_, _| Err(BAD_KEY)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), blob);
        assert_eq!(
            translate(&path, "blue sky", String::new(), send)
                .unwrap()
                .text,
            r.text
        );
        std::fs::remove_file(path).unwrap();
    }
}
