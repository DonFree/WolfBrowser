use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Environment, ICoreWebView2Environment15, ICoreWebView2EnvironmentOptions,
    ICoreWebView2Deferral, ICoreWebView2Find, ICoreWebView2NavigationCompletedEventArgs2,
    ICoreWebView2NewWindowRequestedEventArgs, ICoreWebView2NewWindowRequestedEventArgs3,
    ICoreWebView2Settings3,
    ICoreWebView2Settings4, ICoreWebView2_11, ICoreWebView2_28, ICoreWebView2_4,
    COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE, COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED,
    COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED, COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS,
    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    COREWEBVIEW2_WEB_ERROR_STATUS, COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT,
    COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED, COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID,
    COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED,
    COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS,
    COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED, COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN,
    COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED,
    COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED,
    COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT,
};
use webview2_com::{
    AcceleratorKeyPressedEventHandler, AddScriptToExecuteOnDocumentCreatedCompletedHandler,
    ContextMenuRequestedEventHandler,
    CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler,
    DocumentTitleChangedEventHandler, DownloadStartingEventHandler,
    FindActiveMatchIndexChangedEventHandler, FindMatchCountChangedEventHandler,
    FindStartCompletedHandler, FocusChangedEventHandler, NavigationCompletedEventHandler,
    NavigationStartingEventHandler, NewWindowRequestedEventHandler, SourceChangedEventHandler,
    StateChangedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::core::{w, Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE,
    KEY_READ,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, VK_CONTROL, VK_MBUTTON, VK_MENU, VK_SHIFT,
};

use crate::adblock::AdBlocker;
use crate::perf;

pub const WEBVIEW2_DOWNLOAD_URL: &str =
    "https://developer.microsoft.com/en-us/microsoft-edge/webview2/";

/// SPEC §2: 起動時の WebView2 Runtime 存在確認（レジストリ高速チェック）
pub fn is_webview2_runtime_installed() -> bool {
    const SUBKEY_WOW64: &str =
        r"SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
    const SUBKEY_USER: &str =
        r"Software\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";

    check_reg_pv(HKEY_LOCAL_MACHINE, SUBKEY_WOW64) || check_reg_pv(HKEY_CURRENT_USER, SUBKEY_USER)
}

fn check_reg_pv(root: HKEY, subkey: &str) -> bool {
    unsafe {
        let mut hkey = HKEY::default();
        let wide_subkey = HSTRING::from(subkey);
        if RegOpenKeyExW(root, &wide_subkey, Some(0), KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let val_name = HSTRING::from("pv");
        let mut buf = [0u16; 64];
        let mut len = (buf.len() * 2) as u32;
        let ok = RegQueryValueExW(
            hkey,
            &val_name,
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut len),
        )
        .is_ok()
            && len > 2;
        let _ = RegCloseKey(hkey);
        ok
    }
}

#[derive(Clone)]
pub struct WebViewOwner(Rc<Cell<u64>>);

impl WebViewOwner {
    pub fn new(tab_id: u64) -> Self {
        Self(Rc::new(Cell::new(tab_id)))
    }

    #[inline]
    pub fn id(&self) -> u64 {
        self.0.get()
    }

    #[inline]
    pub fn set_id(&self, tab_id: u64) {
        self.0.set(tab_id);
    }
}

pub struct WebViewInstance {
    pub controller: ICoreWebView2Controller,
    pub webview: ICoreWebView2,
    pub owner: WebViewOwner,
    /// 初回 Ctrl+F 時にのみ遅延取得されるネイティブ Chromium Find-in-Page インターフェース
    pub find: RefCell<Option<ICoreWebView2Find>>,
}

impl WebViewInstance {
    pub fn close(self) {
        self.owner.set_id(0);
        unsafe {
            let _ = self.controller.Close();
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStatus {
    None,
    InProgress,
    Completed,
    Failed,
}

#[derive(Debug, Clone)]
pub struct ContextMenuRequest {
    pub tab_id: u64,
    pub x: i32,
    pub y: i32,
    pub link_uri: Option<String>,
    pub image_uri: Option<String>,
    pub selection: Option<String>,
    pub translation_allowed: bool,
}

// Gmail は window.open の戻り値で開いた窓を確認し、後から遷移先を指定することもある。
// 非同期生成が中断されたときも、呼び出し元を保留したままにしない。
pub struct GmailPopup {
    args: ICoreWebView2NewWindowRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

impl Drop for GmailPopup {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}

fn gmail_mail_url(url: &str) -> bool {
    url.starts_with("https://mail.google.com/mail/")
}

fn gmail_popup_target(url: &str) -> bool {
    matches!(url, "" | "about:blank") || gmail_mail_url(url)
}

fn defer_gmail_popup(
    source: &ICoreWebView2,
    args: &ICoreWebView2NewWindowRequestedEventArgs,
    url: &str,
) -> Option<GmailPopup> {
    if !gmail_popup_target(url) {
        return None;
    }
    unsafe {
        let mut user = windows_core::BOOL(0);
        args.IsUserInitiated(&mut user).ok()?;
        if !user.as_bool() {
            return None;
        }
        // 外部ページや埋め込みフレームに Gmail の opener を渡さない。
        let mut raw = windows::core::PWSTR::null();
        source.Source(&mut raw).ok()?;
        if !gmail_mail_url(&take_pwstr(raw)) {
            return None;
        }
        let frame = args.cast::<ICoreWebView2NewWindowRequestedEventArgs3>().ok()?
            .OriginalSourceFrameInfo().ok()?;
        let mut raw = windows::core::PWSTR::null();
        frame.Source(&mut raw).ok()?;
        if !gmail_mail_url(&take_pwstr(raw)) {
            return None;
        }
        Some(GmailPopup { args: args.clone(), deferral: args.GetDeferral().ok()? })
    }
}

pub const WM_CONTROLLER_FAILED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 8;

pub enum WebViewEvent {
    EnvReady(ICoreWebView2Environment),
    ControllerReady {
        target_tab_id: u64,
        instance: WebViewInstance,
        initial_bounds: RECT,
        initial_visible: bool,
        popup_bound: bool,
    },
    GotFocus {
        tab_id: u64,
    },
    FindMatchesUpdated {
        tab_id: u64,
        active: i32,
        total: i32,
    },
    UrlChanged {
        tab_id: u64,
        url: String,
    },
    TitleChanged {
        tab_id: u64,
        title: String,
    },
    NavigationStarted {
        tab_id: u64,
        url: String,
    },
    NavigationCompleted {
        tab_id: u64,
        success: bool,
        error_code: i32,
        show_error_page: bool,
    },
    NewWindowRequested {
        url: String,
        background: bool,
        gmail_popup: Option<GmailPopup>,
    },
    ContextMenuRequested {
        req: ContextMenuRequest,
    },
    DownloadStateChanged {
        status: DownloadStatus,
        file_path: Option<PathBuf>,
    },
    Accelerator {
        vk: u32,
        ctrl: bool,
        shift: bool,
        alt: bool,
    },
    Error {
        target_tab_id: Option<u64>,
        msg: String,
    },
}

pub fn create_environment_async<F>(user_data_dir: &Path, on_event: F) -> windows::core::Result<()>
where
    F: Fn(WebViewEvent) + 'static,
{
    if !user_data_dir.exists() {
        let _ = std::fs::create_dir_all(user_data_dir);
    }
    let user_data_hstring = HSTRING::from(user_data_dir.as_os_str());
    let t_env = if perf::is_enabled() {
        Some(std::time::Instant::now())
    } else {
        None
    };

    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |res, env| {
            if let Some(t0) = t_env {
                perf::record_wv_env_create(t0.elapsed().as_secs_f64() * 1000.0);
            }
            if let Err(e) = res {
                on_event(WebViewEvent::Error {
                    target_tab_id: None,
                    msg: format!("WebView2環境の初期化に失敗しました: {e}"),
                });
                return Ok(());
            }
            if let Some(env) = env {
                on_event(WebViewEvent::EnvReady(env));
            } else {
                on_event(WebViewEvent::Error {
                    target_tab_id: None,
                    msg: "WebView2環境オブジェクトを取得できませんでした".to_string(),
                });
            }
            Ok(())
        },
    ));

    unsafe {
        // 起動時不要な Edge/Chromium バックグラウンド機能と重複トラッキング防止を無効化
        let opts = CoreWebView2EnvironmentOptions::default();
        opts.set_additional_browser_arguments(
            "--disable-background-networking --disable-component-update --disable-default-apps --disable-domain-reliability --no-first-run --disable-features=msSmartScreenProtection,Translate,OptimizationHints,MediaRouter"
                .to_string(),
        );
        opts.set_enable_tracking_prevention(false);
        let opts_iface: ICoreWebView2EnvironmentOptions = opts.into();
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(user_data_hstring.as_ptr()),
            &opts_iface,
            &handler,
        )
    }
}

pub fn create_controller_async<F>(
    env: &ICoreWebView2Environment,
    parent_hwnd: HWND,
    initial_bounds: RECT,
    visible: bool,
    target_tab_id: u64,
    adblocker: Arc<AdBlocker>,
    download_dir: Arc<str>,
    gmail_popup: Option<GmailPopup>,
    on_event: F,
) where
    F: Fn(WebViewEvent) + Clone + 'static,
{
    let cb = on_event.clone();
    let env_for_block = env.clone();
    let t_req = if perf::is_enabled() {
        Some(std::time::Instant::now())
    } else {
        None
    };
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
        move |res, controller| {
            if let Some(t0) = t_req {
                perf::record_wv_ctrl_create(t0.elapsed().as_secs_f64() * 1000.0, target_tab_id);
            }
            let t_setup = if perf::is_enabled() {
                Some(std::time::Instant::now())
            } else {
                None
            };
            if let Err(e) = res {
                cb(WebViewEvent::Error {
                    target_tab_id: Some(target_tab_id),
                    msg: format!("WebView2コントローラ生成に失敗しました: {e}"),
                });
                return Ok(());
            }
            let Some(controller) = controller else {
                cb(WebViewEvent::Error {
                    target_tab_id: Some(target_tab_id),
                    msg: "WebView2コントローラを取得できませんでした".to_string(),
                });
                return Ok(());
            };

            unsafe {
                let _ = controller.SetBounds(initial_bounds);
                let _ = controller.SetIsVisible(visible);
            }

            let Ok(webview) = (unsafe { controller.CoreWebView2() }) else {
                cb(WebViewEvent::Error {
                    target_tab_id: Some(target_tab_id),
                    msg: "CoreWebView2の取得に失敗しました".to_string(),
                });
                return Ok(());
            };

            let owner = WebViewOwner::new(target_tab_id);
            apply_spec_settings(&webview);
            let path_key = new_path_key();
            let script = link_new_tab_script(path_key);
            let wait_for_script = gmail_popup.is_some();
            let script_error = cb.clone();
            let finish = move |webview: ICoreWebView2| {
                // 新しい窓の差し替え後にイベントを登録し、登録完了まで deferral を保持する。
                let popup_bound = gmail_popup.as_ref().is_some_and(|popup| unsafe {
                    popup.args.SetNewWindow(&webview).is_ok()
                });
                attach_events(
                    &env_for_block,
                    &controller,
                    &webview,
                    owner.clone(),
                    path_key,
                    adblocker.clone(),
                    download_dir.clone(),
                    cb.clone(),
                );

                if let Some(t1) = t_setup {
                    perf::record_wv_ctrl_setup(t1.elapsed().as_secs_f64() * 1000.0, target_tab_id);
                }

                cb(WebViewEvent::ControllerReady {
                    target_tab_id,
                    instance: WebViewInstance {
                        controller,
                        webview,
                        owner,
                        find: RefCell::new(None),
                    },
                    initial_bounds,
                    initial_visible: visible,
                    popup_bound,
                });
                drop(gmail_popup);
            };
            if wait_for_script {
                // SetNewWindow はスクリプトの登録完了後、最初の Navigate より前に行う。
                let target = webview.clone();
                let done = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(
                    move |result, _| {
                        if result.is_err() {
                            script_error(WebViewEvent::Error {
                                target_tab_id: Some(target_tab_id),
                                msg: "タブの初期設定に失敗しました".into(),
                            });
                        } else {
                            finish(target);
                        }
                        Ok(())
                    },
                ));
                if unsafe { webview.AddScriptToExecuteOnDocumentCreated(&script, &done) }.is_err() {
                    on_event(WebViewEvent::Error {
                        target_tab_id: Some(target_tab_id),
                        msg: "タブの初期設定を開始できませんでした".into(),
                    });
                }
            } else {
                unsafe {
                    let _ = webview.AddScriptToExecuteOnDocumentCreated(&script, None);
                }
                finish(webview);
            }
            Ok(())
        },
    ));

    unsafe {
        if env.CreateCoreWebView2Controller(parent_hwnd, &handler).is_err() {
            // The caller still holds BrowserState mutably on synchronous failure.
            use windows::Win32::Foundation::{LPARAM, WPARAM};
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                Some(parent_hwnd), WM_CONTROLLER_FAILED,
                WPARAM(target_tab_id as usize), LPARAM((target_tab_id >> 32) as isize),
            );
        }
    }
}

fn apply_spec_settings(webview: &ICoreWebView2) {
    unsafe {
        let Ok(settings) = webview.Settings() else {
            return;
        };
        // Pages do not need a native messaging bridge or access to host objects.
        let _ = settings.SetIsWebMessageEnabled(false);
        let _ = settings.SetAreHostObjectsAllowed(false);
        let _ = settings.SetIsStatusBarEnabled(false);
        let _ = settings.SetAreDefaultContextMenusEnabled(true);
        let _ = settings.SetAreDevToolsEnabled(cfg!(debug_assertions));
        let _ = settings.SetIsZoomControlEnabled(false);
        let _ = settings.SetIsBuiltInErrorPageEnabled(false);

        if let Ok(settings3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = settings3.SetAreBrowserAcceleratorKeysEnabled(false);
        }
        if let Ok(settings4) = settings.cast::<ICoreWebView2Settings4>() {
            let _ = settings4.SetIsGeneralAutofillEnabled(false);
            let _ = settings4.SetIsPasswordAutosaveEnabled(false);
        }
    }
}

// No local path handler is installed if the system RNG fails.
fn new_path_key() -> Option<windows::core::GUID> {
    use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 16];
    unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().ok()?;
    Some(windows::core::GUID::from_u128(u128::from_be_bytes(bytes)))
}

/// 通常の左クリックは同一ホスト（www. の有無は無視）なら標準遷移、外部リンクなら新規タブ。
/// （ページ内#ジャンプ・download・mailto/tel/javascript・フォーム送信・JS処理済みボタンは除外）
fn link_new_tab_script(path_key: Option<windows::core::GUID>) -> HSTRING {
    const SCRIPT: &str = r#"(()=>{
if(window.__wolfbLinkNewTab)return;
window.__wolfbLinkNewTab=1;
window.addEventListener('click',e=>{
  if(!e.isTrusted||e.defaultPrevented||e.button!==0||e.ctrlKey||e.shiftKey||e.altKey||e.metaKey)return;
  const t=e.target;
  let a=(t&&t.closest)?t.closest('a[href]'):null;
  if(!a&&e.composedPath){
    for(const n of e.composedPath()){
      if(n&&n.tagName==='A'&&n.hasAttribute&&n.hasAttribute('href')){a=n;break;}
    }
  }
  if(!a||a.hasAttribute('download'))return;
  const raw=(a.getAttribute('href')||'').trim();
  if(!raw||raw.startsWith('#'))return;
  const low=raw.toLowerCase();
  if(low.startsWith('javascript:')||low.startsWith('mailto:')||low.startsWith('tel:')||low.startsWith('blob:')||low.startsWith('data:'))return;
  const tgt=(a.getAttribute('target')||'').toLowerCase();
  if(tgt==='_blank'||(tgt&&tgt!=='_self'&&tgt!=='_top'&&tgt!=='_parent'))return;
  const hrefVal=typeof a.href==='string'?a.href:((a.href&&a.href.baseVal)||raw);
  let u;
  try{u=new URL(hrefVal,location.href);}catch(_){return;}
  if(u.protocol!=='http:'&&u.protocol!=='https:')return;
  const here=location.hostname, dest=u.hostname;
  if(dest===here||dest==='www.'+here||here==='www.'+dest)return;
  e.preventDefault();
  window.open(u.href,'_blank','noopener');
},false);
})();"#;
    let Some(key) = path_key else { return HSTRING::from(SCRIPT) };
    let paths = include_str!("path_links.js").replace("__PATH_KEY__", &format!("{key:?}"));
    HSTRING::from(format!("{SCRIPT}\n{paths}"))
}

// Only the injected click handler knows this WebView's key. Never resolve a
// page-supplied address in NavigationStarting or pass it to the shell.
const PATH_POPUP: &str = "https://local-path.wolfb.invalid/";

fn path_popup_url(url: &str, key: windows::core::GUID) -> Option<String> {
    let path = url.strip_prefix(PATH_POPUP)?.strip_prefix(&format!("#{key:?}/"))?;
    let bytes = path.as_bytes();
    if bytes.len() < 3 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":/"
        || path[2..].contains([':', '\\', '#', '?']) {
        return None;
    }
    Some(format!("file:///{path}"))
}

fn attach_events<F>(
    env: &ICoreWebView2Environment,
    controller: &ICoreWebView2Controller,
    webview: &ICoreWebView2,
    owner: WebViewOwner,
    path_key: Option<windows::core::GUID>,
    adblocker: Arc<AdBlocker>,
    download_dir: Arc<str>,
    cb: F,
) where
    F: Fn(WebViewEvent) + Clone + 'static,
{
    let page_host = Rc::new(RefCell::new(String::new()));

    unsafe {
        // SPEC §6.1: 広告・トラッカー遮断
        if adblocker.is_globally_enabled() {
            // 注: WebView2 は同一 URI ("*") への AddWebResourceRequestedFilter 複数回登録で
            // サブリソース遮断が欠落する実測挙動があるため、ALL を維持して先頭で DOCUMENT を即返す
            let _ = webview.AddWebResourceRequestedFilter(
                w!("*"),
                COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            );

            let blocker = adblocker.clone();
            let env_block = env.clone();
            let host_ref = page_host.clone();
            let mut token = 0i64;
            let _ = webview.add_WebResourceRequested(
                &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut ctx = Default::default();
                    let _ = args.ResourceContext(&mut ctx);
                    if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT {
                        return Ok(());
                    }
                    let Ok(req) = args.Request() else {
                        return Ok(());
                    };
                    let mut raw = windows::core::PWSTR::null();
                    if req.Uri(&mut raw).is_ok() && !raw.is_null() {
                        // UTF-16生ポインタのまま判定し、String変換のヒープ確保を完全にゼロ化
                        let blocked = {
                            let slice = raw.as_wide();
                            let cur_host = host_ref.borrow();
                            blocker.should_block_utf16(slice, &cur_host)
                        };
                        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
                        if blocked {
                            if let Ok(resp) = env_block.CreateWebResourceResponse(
                                None,
                                204,
                                w!("No Content"),
                                w!(""),
                            ) {
                                let _ = args.SetResponse(&resp);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );

            // H2: 広告ドメインの iframe 本体を遷移開始時にキャンセル（別レンダラープロセス生成と JS 実行を丸ごと抑止）
            let blocker_iframe = adblocker;
            let host_iframe = page_host.clone();
            let mut iframe_token = 0i64;
            let _ = webview.add_FrameNavigationStarting(
                &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut raw = windows::core::PWSTR::null();
                    if args.Uri(&mut raw).is_ok() && !raw.is_null() {
                        let blocked = {
                            let slice = raw.as_wide();
                            let cur_host = host_iframe.borrow();
                            blocker_iframe.should_block_utf16(slice, &cur_host)
                        };
                        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
                        if blocked {
                            let _ = args.SetCancel(true);
                        }
                    }
                    Ok(())
                })),
                &mut iframe_token,
            );
        }

        // SourceChanged
        let cb_src = cb.clone();
        let owner_src = owner.clone();
        let host_src = page_host.clone();
        let mut token = 0i64;
        let _ = webview.add_SourceChanged(
            &SourceChangedEventHandler::create(Box::new(move |sender, _| {
                let tab_id = owner_src.id();
                if tab_id == 0 {
                    return Ok(());
                }
                if let Some(wv) = sender {
                    let mut raw = windows::core::PWSTR::null();
                    if wv.Source(&mut raw).is_ok() {
                        let url = take_pwstr(raw);
                        update_page_host_in_place(&host_src, &url);
                        cb_src(WebViewEvent::UrlChanged { tab_id, url });
                    }
                }
                Ok(())
            })),
            &mut token,
        );

        // DocumentTitleChanged
        let cb_title = cb.clone();
        let owner_title = owner.clone();
        let mut token = 0i64;
        let _ = webview.add_DocumentTitleChanged(
            &DocumentTitleChangedEventHandler::create(Box::new(move |sender, _| {
                let tab_id = owner_title.id();
                if tab_id == 0 {
                    return Ok(());
                }
                if let Some(wv) = sender {
                    let mut raw = windows::core::PWSTR::null();
                    if wv.DocumentTitle(&mut raw).is_ok() {
                        let title = take_pwstr(raw);
                        cb_title(WebViewEvent::TitleChanged { tab_id, title });
                    }
                }
                Ok(())
            })),
            &mut token,
        );

        // NavigationStarting
        let cb_nav_start = cb.clone();
        let owner_nav_start = owner.clone();
        let host_nav = page_host;
        let mut token = 0i64;
        let _ = webview.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |sender, args| {
                let tab_id = owner_nav_start.id();
                if tab_id == 0 {
                    return Ok(());
                }
                if let Some(args) = args {
                    let mut raw = windows::core::PWSTR::null();
                    if args.Uri(&mut raw).is_ok() {
                        let url = take_pwstr(raw);
                        if let Some(local) = REPORT_DIRS.get().and_then(|dirs| dirs.resolve(&url)) {
                            args.SetCancel(true)?;
                            if let Some(wv) = sender {
                                navigate(&wv, &local);
                            }
                            return Ok(());
                        }
                        update_page_host_in_place(&host_nav, &url);
                        cb_nav_start(WebViewEvent::NavigationStarted { tab_id, url });
                    }
                }
                Ok(())
            })),
            &mut token,
        );

        // NavigationCompleted
        let cb_nav_done = cb.clone();
        let owner_nav_done = owner.clone();
        let mut token = 0i64;
        let _ = webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let tab_id = owner_nav_done.id();
                if tab_id == 0 {
                    return Ok(());
                }
                let mut ok = windows_core::BOOL(0);
                let mut status = Default::default();
                let mut http_status = 0i32;
                if let Some(args) = args {
                    let _ = args.IsSuccess(&mut ok);
                    let _ = args.WebErrorStatus(&mut status);
                    if let Ok(args2) = args.cast::<ICoreWebView2NavigationCompletedEventArgs2>() {
                        let _ = args2.HttpStatusCode(&mut http_status);
                    }
                }
                let is_success = ok.as_bool();
                // HTTP応答が返っている(http_status>0)場合やUNKNOWN(0)/CANCELED/認証応答は
                // サーバーが返した正規のHTML（404・確認画面・リダイレクト等）を潰さないため自前エラーページを出さない
                let show_error_page = !is_success
                    && http_status == 0
                    && status != COREWEBVIEW2_WEB_ERROR_STATUS_UNKNOWN
                    && status != COREWEBVIEW2_WEB_ERROR_STATUS_OPERATION_CANCELED
                    && status
                        != COREWEBVIEW2_WEB_ERROR_STATUS_VALID_AUTHENTICATION_CREDENTIALS_REQUIRED
                    && status
                        != COREWEBVIEW2_WEB_ERROR_STATUS_VALID_PROXY_AUTHENTICATION_REQUIRED;

                cb_nav_done(WebViewEvent::NavigationCompleted {
                    tab_id,
                    success: is_success,
                    error_code: status.0,
                    show_error_page,
                });
                Ok(())
            })),
            &mut token,
        );

        // NewWindowRequested
        let cb_newwin = cb.clone();
        let mut token = 0i64;
        let _ = webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(move |sender, args| {
                if let Some(args) = args {
                    let _ = args.SetHandled(true);
                    let mut raw = windows::core::PWSTR::null();
                    if args.Uri(&mut raw).is_ok() {
                        let mut url = take_pwstr(raw);
                        if url.starts_with(PATH_POPUP) {
                            let mut user = windows_core::BOOL(0);
                            if args.IsUserInitiated(&mut user).is_err() || !user.as_bool() {
                                return Ok(());
                            }
                            let Some(local) = path_key.and_then(|key| path_popup_url(&url, key)) else {
                                return Ok(());
                            };
                            url = local;
                        }
                        let ctrl = ((GetKeyState(VK_CONTROL.0 as i32)
                            | GetAsyncKeyState(VK_CONTROL.0 as i32))
                            as u16
                            & 0x8000)
                            != 0;
                        let shift = ((GetKeyState(VK_SHIFT.0 as i32)
                            | GetAsyncKeyState(VK_SHIFT.0 as i32))
                            as u16
                            & 0x8000)
                            != 0;
                        let mbtn = ((GetKeyState(VK_MBUTTON.0 as i32)
                            | GetAsyncKeyState(VK_MBUTTON.0 as i32))
                            as u16
                            & 0x8000)
                            != 0;
                        let background = (ctrl || mbtn) && !shift;
                        let gmail_popup = if ctrl && !shift && !mbtn {
                            sender.as_ref().and_then(|wv| defer_gmail_popup(wv, &args, &url))
                        } else {
                            None
                        };
                        cb_newwin(WebViewEvent::NewWindowRequested { url, background, gmail_popup });
                    }
                }
                Ok(())
            })),
            &mut token,
        );

        // SPEC §7.4: コンテキストメニューを最小構成の自前メニューへ置換
        if let Ok(wv11) = webview.cast::<ICoreWebView2_11>() {
            let cb_ctx = cb.clone();
            let owner_ctx = owner.clone();
            let mut token = 0i64;
            let _ = wv11.add_ContextMenuRequested(
                &ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    // 標準コンテキストメニューを抑止
                    let _ = args.SetHandled(true);

                    let mut loc = POINT::default();
                    let _ = args.Location(&mut loc);

                    let mut link_uri = None;
                    let mut image_uri = None;
                    let mut selection = None;
                    let mut translation_allowed = false;

                    if let Ok(target) = args.ContextMenuTarget() {
                        let mut has_link = windows_core::BOOL(0);
                        if target.HasLinkUri(&mut has_link).is_ok() && has_link.as_bool() {
                            let mut raw = windows::core::PWSTR::null();
                            if target.LinkUri(&mut raw).is_ok() {
                                let u = take_pwstr(raw);
                                if !u.is_empty() {
                                    link_uri = Some(u);
                                }
                            }
                        }

                        let mut kind = Default::default();
                        let _ = target.Kind(&mut kind);
                        let mut has_src = windows_core::BOOL(0);
                        if kind == COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE
                            && target.HasSourceUri(&mut has_src).is_ok()
                            && has_src.as_bool()
                        {
                            let mut raw = windows::core::PWSTR::null();
                            if target.SourceUri(&mut raw).is_ok() {
                                let u = take_pwstr(raw);
                                if !u.is_empty() {
                                    image_uri = Some(u);
                                }
                            }
                        }

                        let mut has_sel = windows_core::BOOL(0);
                        if target.HasSelection(&mut has_sel).is_ok() && has_sel.as_bool() {
                            let mut raw = windows::core::PWSTR::null();
                            if target.SelectionText(&mut raw).is_ok() {
                                let s = take_pwstr(raw);
                                if !s.trim().is_empty() {
                                    selection = Some(s);
                                    let mut editable = windows_core::BOOL(1);
                                    translation_allowed =
                                        target.IsEditable(&mut editable).is_ok() && !editable.as_bool();
                                }
                            }
                        }
                    }

                    cb_ctx(WebViewEvent::ContextMenuRequested {
                        req: ContextMenuRequest {
                            tab_id: owner_ctx.id(),
                            x: loc.x,
                            y: loc.y,
                            link_uri,
                            image_uri,
                            selection,
                            translation_allowed,
                        },
                    });
                    Ok(())
                })),
                &mut token,
            );
        }

        // SPEC §7.6: WebView2標準ダウンロードに任せ、保存先指定と軽量トースト通知のみ行う
        if let Ok(wv4) = webview.cast::<ICoreWebView2_4>() {
            let cb_dl = cb.clone();
            let dl_dir = download_dir;
            let mut token = 0i64;
            let _ = wv4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                    let Some(args) = args else {
                        return Ok(());
                    };
                    let mut raw = windows::core::PWSTR::null();
                    let default_path = if args.ResultFilePath(&mut raw).is_ok() {
                        take_pwstr(raw)
                    } else {
                        String::new()
                    };
                    let dest = crate::config::resolve_download_path(&dl_dir, &default_path);
                    if !dest.as_os_str().is_empty() {
                        let dest_w = HSTRING::from(dest.as_os_str());
                        let _ = args.SetResultFilePath(&dest_w);
                    }
                    // 標準の重いダウンロードポップアップを隠して軽量ネイティブトーストで通知
                    let _ = args.SetHandled(true);
                    let dest_opt = if dest.as_os_str().is_empty() {
                        None
                    } else {
                        Some(dest)
                    };
                    cb_dl(WebViewEvent::DownloadStateChanged {
                        status: DownloadStatus::InProgress,
                        file_path: dest_opt.clone(),
                    });

                    if let Ok(op) = args.DownloadOperation() {
                        let cb_state = cb_dl.clone();
                        let dest_for_state = dest_opt;
                        let mut st_token = 0i64;
                        let _ = op.add_StateChanged(
                            &StateChangedEventHandler::create(Box::new(move |sender, _| {
                                if let Some(op) = sender {
                                    let mut st = Default::default();
                                    if op.State(&mut st).is_ok() {
                                        let status = if st == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED
                                        {
                                            DownloadStatus::Completed
                                        } else if st == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
                                            DownloadStatus::Failed
                                        } else if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
                                            DownloadStatus::InProgress
                                        } else {
                                            DownloadStatus::None
                                        };
                                        let mut op_raw = windows::core::PWSTR::null();
                                        let actual_path = if op.ResultFilePath(&mut op_raw).is_ok() {
                                            let s = take_pwstr(op_raw);
                                            if !s.is_empty() {
                                                Some(PathBuf::from(s))
                                            } else {
                                                dest_for_state.clone()
                                            }
                                        } else {
                                            dest_for_state.clone()
                                        };
                                        cb_state(WebViewEvent::DownloadStateChanged {
                                            status,
                                            file_path: actual_path,
                                        });
                                    }
                                }
                                Ok(())
                            })),
                            &mut st_token,
                        );
                    }
                    Ok(())
                })),
                &mut token,
            );
        }

        // GotFocus（分割ビュー時のペインクリック自動アクティブ切替用・非分割時はUI側で即return）
        let cb_focus = cb.clone();
        let owner_focus = owner;
        let mut focus_token = 0i64;
        let _ = controller.add_GotFocus(
            &FocusChangedEventHandler::create(Box::new(move |_, _| {
                let tab_id = owner_focus.id();
                if tab_id != 0 {
                    cb_focus(WebViewEvent::GotFocus { tab_id });
                }
                Ok(())
            })),
            &mut focus_token,
        );

        // AcceleratorKeyPressed
        let cb_acc = cb;
        let mut token = 0i64;
        let _ = controller.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut kind = Default::default();
                    let _ = args.KeyEventKind(&mut kind);
                    if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                        || kind == COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                    {
                        let mut vk = 0u32;
                        let _ = args.VirtualKey(&mut vk);
                        let ctrl = (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
                        let shift = (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
                        let alt = (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;

                        if is_browser_shortcut(vk, ctrl, shift, alt) {
                            let _ = args.SetHandled(true);
                            cb_acc(WebViewEvent::Accelerator {
                                vk,
                                ctrl,
                                shift,
                                alt,
                            });
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

pub fn is_browser_shortcut(vk: u32, ctrl: bool, shift: bool, alt: bool) -> bool {
    const VK_F3: u32 = 0x72;
    const VK_F5: u32 = 0x74;
    const VK_LEFT: u32 = 0x25;
    const VK_RIGHT: u32 = 0x27;
    const VK_TAB: u32 = 0x09;
    const VK_OEM_PLUS: u32 = 0xBB;
    const VK_OEM_MINUS: u32 = 0xBD;
    const VK_ADD: u32 = 0x6B;
    const VK_SUBTRACT: u32 = 0x6D;

    if (vk == VK_F5 || vk == VK_F3) && !alt {
        return true;
    }
    if alt && !ctrl && (vk == VK_LEFT || vk == VK_RIGHT) {
        return true;
    }
    if ctrl && !alt {
        return matches!(
            vk,
            0x4C // L
                | 0x52 // R
                | 0x53 // S / Shift+S
                | 0x54 // T
                | 0x57 // W
                | 0x46 // F
                | 0x44 // D
                | 0x48 // H
                | 0x30..=0x39 // 0..9
                | VK_TAB
                | VK_OEM_PLUS
                | VK_OEM_MINUS
                | VK_ADD
                | VK_SUBTRACT
        ) || (shift && vk == 0x43) // Ctrl+Shift+C;
    }
    false
}

#[test]
fn local_paths_require_the_requesting_view_and_a_drive() {
    let key = new_path_key().unwrap();
    let popup = |s: &str| format!("{PATH_POPUP}#{key:?}/{s}");
    let url = popup("D:/My%20Files/a%23b.html");
    assert_eq!(path_popup_url(&url, key).as_deref(), Some("file:///D:/My%20Files/a%23b.html"));
    assert!(path_popup_url(&url, new_path_key().unwrap()).is_none());
    for path in ["//server/share", "C:relative", "C:/a:b", "C:/a?b", "https://example.org/"] {
        assert!(path_popup_url(&popup(path), key).is_none());
    }
}

struct ReportDirs {
    daily: Option<std::path::PathBuf>,
    digest: Option<std::path::PathBuf>,
    x: Option<std::path::PathBuf>,
}

static REPORT_DIRS: std::sync::OnceLock<ReportDirs> = std::sync::OnceLock::new();

pub fn set_report_dirs(config: &crate::config::Config) {
    let _ = REPORT_DIRS.set(ReportDirs {
        daily: config.daily_report_dir.clone(),
        digest: config.weekly_report_dir.clone(),
        x: config.x_weekly_report_dir.clone(),
    });
}

impl ReportDirs {
    // Each directory is opt-in. A link supplies only the report type and date.
    fn resolve(&self, url: &str) -> Option<String> {
        enum Report { Daily, Weekly, XWeekly }
        let (root, date, kind) = if let Some(date) = url.strip_prefix("https://daily.wolfb.invalid/") {
            (self.daily.as_ref()?, date, Report::Daily)
        } else if let Some(date) = url.strip_prefix("https://weekly.wolfb.invalid/x/") {
            (self.x.as_ref()?, date, Report::XWeekly)
        } else {
            (self.digest.as_ref()?, url.strip_prefix("https://weekly.wolfb.invalid/")?, Report::Weekly)
        };
        let digits = if matches!(kind, Report::Weekly) { 6 } else { 8 };
        if date.len() != digits || !date.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if !root.is_absolute() || !matches!(root.components().next(),
            Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))) {
            return None;
        }
        let file = match kind {
            Report::Weekly => root.join(format!("週１定点チェック_{date}.html")),
            Report::Daily | Report::XWeekly => {
                let day = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]);
                if matches!(kind, Report::Daily) {
                    root.join(day).join("index.html")
                } else {
                    root.join(format!("x_weekly_{day}.html"))
                }
            }
        };
        Some(crate::config::windows_path_to_file_url(file.to_str()?))
    }
}

#[test]
fn daily_report_uses_its_own_local_directory() {
    let mut dirs = ReportDirs { daily: None, digest: Some(r"C:\Weekly".into()), x: None };
    let url = "https://daily.wolfb.invalid/20261229";
    assert!(dirs.resolve(url).is_none());
    dirs.daily = Some(r"\\server\share".into());
    assert!(dirs.resolve(url).is_none());
    dirs.daily = Some(r"C:\Daily Reports".into());
    assert_eq!(dirs.resolve(url).unwrap(), "file:///C:/Daily%20Reports/2026-12-29/index.html");
    for key in ["261229", "2026/229", "20261229/..", "20261229?x", "20261229#x", "2026122a"] {
        assert!(dirs.resolve(&format!("https://daily.wolfb.invalid/{key}")).is_none());
    }
}

#[test]
fn weekly_report_requires_local_root_and_six_digits() {
    let mut dirs = ReportDirs { daily: None, digest: None, x: None };
    let url = "https://weekly.wolfb.invalid/260101";
    assert!(dirs.resolve(url).is_none());
    dirs.digest = Some(r"\\server\share".into());
    assert!(dirs.resolve(url).is_none());
    dirs.digest = Some(r"C:\Local Reports".into());
    for suffix in ["/..", "?path=x", "#fragment", "0"] {
        assert!(dirs.resolve(&format!("{url}{suffix}")).is_none());
    }
    let local = dirs.resolve(url).unwrap();
    assert!(local.starts_with("file:///C:/Local%20Reports/"));
    assert!(local.ends_with("_260101.html"));
}

#[test]
fn x_weekly_report_uses_separate_directory_and_eight_digits() {
    let mut dirs = ReportDirs { daily: None, digest: Some(r"C:\Digest".into()), x: None };
    let url = "https://weekly.wolfb.invalid/x/20261219";
    assert!(dirs.resolve(url).is_none());
    dirs.x = Some(r"C:\X Reports".into());
    assert_eq!(dirs.resolve(url).unwrap(), "file:///C:/X%20Reports/x_weekly_2026-12-19.html");
    for key in ["261219", "2026/219", "20261219/..", "20261219?other", "20261219#x"] {
        assert!(dirs.resolve(&format!("https://weekly.wolfb.invalid/x/{key}")).is_none());
    }
}

pub fn navigate(webview: &ICoreWebView2, url: &str) -> bool {
    let wide = HSTRING::from(url);
    unsafe {
        webview.Navigate(&wide).is_ok()
    }
}

/// SPEC §5: 軽量な自前エラーページ（ビルトインエラーページ無効時の表示）
pub fn show_lightweight_error_page(webview: &ICoreWebView2, failed_url: &str, error_code: i32) {
    let wide = HSTRING::from(error_page_html(failed_url, error_code));
    unsafe {
        let _ = webview.NavigateToString(&wide);
    }
}

fn error_page_html(failed_url: &str, error_code: i32) -> String {
    let retry = html_escape(failed_url);
    let is_web = failed_url.starts_with("https://") || failed_url.starts_with("http://");
    let address = if is_web {
        html_escape(failed_url.split(['?', '#']).next().unwrap_or_default())
    } else {
        retry.clone()
    };
    let warning = match COREWEBVIEW2_WEB_ERROR_STATUS(error_code) {
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_COMMON_NAME_IS_INCORRECT
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_EXPIRED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID
        | COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_REVOKED
        | COREWEBVIEW2_WEB_ERROR_STATUS_CLIENT_CERTIFICATE_CONTAINS_ERRORS =>
            "<p>証明書に問題があるため、安全な接続を確立できませんでした。</p>",
        _ => "",
    };
    // Windows の接続確認先を別タブで開き、公衆 Wi-Fi 側の HTTP リダイレクトを受ける。
    // 失敗した URL や認証パラメータは渡さず、証明書の検証も維持する。
    let wifi = if is_web {
        r#"<section><strong>公衆 Wi-Fi をお使いですか？</strong>
           <p>認証が必要な場合は、別タブで接続を済ませてから、このタブで再読み込みしてください。</p>
           <a href="http://www.msftconnecttest.com/redirect" target="_blank" rel="noopener noreferrer">Wi-Fi認証画面を開く</a></section>"#
    } else {
        ""
    };
    format!(
        "<!doctype html><meta charset=utf-8><title>読み込みエラー</title>\
         <style>body{{font-family:'Yu Gothic UI',system-ui,sans-serif;max-width:560px;margin:12vh auto;padding:0 20px;color:#222;background:#fff}}\
         h1{{font-size:20px;margin:0 0 8px}}p{{color:#555;font-size:14px;overflow-wrap:anywhere}}\
         code{{background:#f2f4f7;padding:2px 6px;border-radius:3px}}\
         section{{margin-top:24px;padding-top:20px;border-top:1px solid #ddd}}\
         button,a{{display:inline-block;padding:7px 16px;border:1px solid #ccc;border-radius:4px;background:#f7f8fa;cursor:pointer;font:inherit;font-size:14px}}\
         a{{background:#1459ab;color:white;border-color:#1459ab;text-decoration:none}}a:hover{{background:#104988}}</style>\
         <h1>ページを表示できません</h1>\
         {warning}<p>{address}</p>\
         <p>エラーコード: <code>WEB_ERROR_{error_code}</code></p>\
         <button data-url=\"{retry}\" onclick=\"location.href=this.dataset.url\">再読み込み</button>{wifi}"
    )
}

#[test]
fn wifi_login_keeps_retry_parameters_out_of_portal_link() {
    let html = error_page_html(
        "https://example.test/auth?state=a'b&next=1#private",
        COREWEBVIEW2_WEB_ERROR_STATUS_CERTIFICATE_IS_INVALID.0,
    );
    assert!(html.contains("証明書"));
    assert!(html.contains("<p>https://example.test/auth</p>"));
    assert_eq!(html.matches("state=").count(), 1);
    assert!(html.contains(r#"data-url="https://example.test/auth?state=a&#39;b&amp;next=1#private""#));
    assert!(html.contains(r#"href="http://www.msftconnecttest.com/redirect" target="_blank" rel="noopener noreferrer""#));
    let http = error_page_html("http://example.test/", 7);
    assert!(http.contains("Wi-Fi認証"));
    assert!(!http.contains("証明書"));
    assert!(!error_page_html("file:///C:/missing.html", 7).contains("Wi-Fi認証"));
}

#[inline]
fn read_find_counts(find: &ICoreWebView2Find) -> (i32, i32) {
    let mut active = 0i32;
    let mut total = 0i32;
    unsafe {
        let _ = find.ActiveMatchIndex(&mut active);
        let _ = find.MatchCount(&mut total);
    }
    (active, total)
}

/// 初回 Ctrl+F 時にだけ遅延で ICoreWebView2Find を取得し、件数・選択位置変化イベントを購読する（起動時コストゼロ）
fn ensure_native_find<F>(wv: &WebViewInstance, on_update: F) -> Option<ICoreWebView2Find>
where
    F: Fn(u64, i32, i32) + Clone + 'static,
{
    if let Some(existing) = wv.find.borrow().clone() {
        return Some(existing);
    }
    let wv28 = wv.webview.cast::<ICoreWebView2_28>().ok()?;
    let find = unsafe { wv28.Find().ok()? };

    let owner_a = wv.owner.clone();
    let cb_a = on_update.clone();
    let mut tok_a = 0i64;
    unsafe {
        let _ = find.add_ActiveMatchIndexChanged(
            &FindActiveMatchIndexChangedEventHandler::create(Box::new(move |sender, _| {
                let tid = owner_a.id();
                if tid != 0 {
                    if let Some(f) = sender {
                        let (active, total) = read_find_counts(&f);
                        cb_a(tid, active, total);
                    }
                }
                Ok(())
            })),
            &mut tok_a,
        );
    }

    let owner_m = wv.owner.clone();
    let cb_m = on_update;
    let mut tok_m = 0i64;
    unsafe {
        let _ = find.add_MatchCountChanged(
            &FindMatchCountChangedEventHandler::create(Box::new(move |sender, _| {
                let tid = owner_m.id();
                if tid != 0 {
                    if let Some(f) = sender {
                        let (active, total) = read_find_counts(&f);
                        cb_m(tid, active, total);
                    }
                }
                Ok(())
            })),
            &mut tok_m,
        );
    }

    *wv.find.borrow_mut() = Some(find.clone());
    Some(find)
}

/// SPEC §7.5: ページ内検索を開始（Chromium ネイティブ ICoreWebView2Find 優先。iframe / textarea / input も完全対応）
/// ネイティブ検索が開始できた場合は true、旧ランタイム等でフォールバックした場合は false を返す。
pub fn start_find_in_page<F>(
    env: Option<&ICoreWebView2Environment>,
    wv: &WebViewInstance,
    query: &str,
    on_update: F,
) -> bool
where
    F: Fn(u64, i32, i32) + Clone + 'static,
{
    if query.is_empty() {
        stop_find_in_page(wv);
        return true;
    }

    if let (Some(env), Some(find)) = (env, ensure_native_find(wv, on_update.clone())) {
        if let Ok(env15) = env.cast::<ICoreWebView2Environment15>() {
            if let Ok(opts) = unsafe { env15.CreateFindOptions() } {
                let term = HSTRING::from(query);
                let find_done = find.clone();
                let owner_done = wv.owner.clone();
                let cb_done = on_update;
                unsafe {
                    let _ = opts.SetFindTerm(&term);
                    let _ = opts.SetIsCaseSensitive(false);
                    let _ = opts.SetShouldHighlightAllMatches(true);
                    let _ = opts.SetSuppressDefaultFindDialog(true);
                    let handler = FindStartCompletedHandler::create(Box::new(move |_| {
                        let tid = owner_done.id();
                        if tid != 0 {
                            let (active, total) = read_find_counts(&find_done);
                            cb_done(tid, active, total);
                        }
                        Ok(())
                    }));
                    if find.Start(&opts, &handler).is_ok() {
                        return true;
                    }
                }
            }
        }
    }

    // 古い WebView2 Runtime 向けフォールバック
    find_in_page_fallback(&wv.webview, query, false);
    false
}

/// 進行中のネイティブページ内検索を次/前へ送る
pub fn step_find_in_page(wv: &WebViewInstance, query: &str, backwards: bool) {
    if let Some(find) = wv.find.borrow().clone() {
        unsafe {
            if backwards {
                let _ = find.FindPrevious();
            } else {
                let _ = find.FindNext();
            }
        }
        return;
    }
    find_in_page_fallback(&wv.webview, query, backwards);
}

/// ページ内検索を終了しハイライトを消去
pub fn stop_find_in_page(wv: &WebViewInstance) {
    if let Some(find) = wv.find.borrow().clone() {
        unsafe {
            let _ = find.Stop();
        }
        return;
    }
    let wide = HSTRING::from("if(window.__wolfbFindCleanup)window.__wolfbFindCleanup();");
    unsafe {
        let _ = wv.webview.ExecuteScript(&wide, None);
    }
}

/// 旧 WebView2 Runtime 用フォールバック（window.find + CSS Custom Highlight API）
fn find_in_page_fallback(webview: &ICoreWebView2, query: &str, backwards: bool) {
    if query.is_empty() {
        return;
    }
    let q_json = serde_json::to_string(query)
        .unwrap_or_else(|_| "\"\"".to_string())
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let dir = if backwards { "true" } else { "false" };
    let script = format!(
        "(()=>{{const id='__wolfb_find_hl';\
const cleanup=()=>{{if(window.CSS&&CSS.highlights)CSS.highlights.delete('wolfb-find');\
const e=document.getElementById(id);if(e)e.remove();}};\
if(!window.__wolfbFindCleanup){{window.__wolfbFindCleanup=cleanup;\
document.addEventListener('pointerdown',cleanup,{{passive:true}});}}\
const ok=window.find({q_json},false,{dir},true,false,true,false);\
if(!ok){{cleanup();return;}}\
const hasHL=!!(window.CSS&&CSS.highlights);\
const s=window.getSelection();\
const hasRange=hasHL&&s&&s.rangeCount>0;\
let st=document.getElementById(id);\
if(!st){{st=document.createElement('style');st.id=id;(document.head||document.documentElement).appendChild(st);}}\
if(hasRange){{\
st.textContent='::highlight(wolfb-find){{background-color:#FFF59D;color:#111;}}::selection{{background-color:transparent !important;color:#111 !important;}}';\
CSS.highlights.set('wolfb-find',new Highlight(s.getRangeAt(0).cloneRange()));\
}}else{{\
st.textContent='::selection{{background-color:#FFF59D !important;color:#111 !important;}}';\
}}\
}})();"
    );
    let wide = HSTRING::from(script);
    unsafe {
        let _ = webview.ExecuteScript(&wide, None);
    }
}

/// SPEC §7.4: コンテキストメニュー「画像を保存」-> WebView2 標準ダウンロードを起動
pub fn trigger_image_download(webview: &ICoreWebView2, image_url: &str) {
    let escaped = js_escape(image_url);
    let script = format!(
        "(()=>{{const a=document.createElement('a');a.href='{escaped}';a.download='';document.body.appendChild(a);a.click();a.remove();}})();"
    );
    let wide = HSTRING::from(script);
    unsafe {
        let _ = webview.ExecuteScript(&wide, None);
    }
}

/// PW Vault: 対象ページに一致する認証情報がある時だけ実行される最小ログイン自動入力スクリプト
pub fn fill_credentials(webview: &ICoreWebView2, username: &str, password: &str, auto: bool) {
    use crate::pwvault::Sensitive;
    fn quoted(value: &str) -> Sensitive<String> {
        let json = Sensitive(serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into()));
        if !json.contains(['\u{2028}', '\u{2029}']) {
            return json;
        }
        let escaped = Sensitive(json.replace('\u{2028}', "\\u2028"));
        Sensitive(escaped.replace('\u{2029}', "\\u2029"))
    }
    let username_json = quoted(username);
    let password_json = quoted(password);
    let (u_json, p_json) = (username_json.as_str(), password_json.as_str());
    let auto_lit = if auto { "true" } else { "false" };

    let script = Sensitive(format!(
        r#"(()=>{{
const u={u_json},p={p_json},auto={auto_lit};
const vis=e=>{{if(!e||e.disabled||e.readOnly)return false;const s=getComputedStyle(e);if(s.display==='none'||s.visibility==='hidden'||s.opacity==='0')return false;const r=e.getBoundingClientRect();return r.width>0&&r.height>0;}};
const setVal=(e,v)=>{{const d=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');if(d&&d.set)d.set.call(e,v);else e.value=v;e.dispatchEvent(new Event('input',{{bubbles:true}}));e.dispatchEvent(new Event('change',{{bubbles:true}}));}};
const tryFill=()=>{{
  const ins=[...document.querySelectorAll('input')].filter(vis);
  const pws=ins.filter(e=>e.type==='password'&&(!auto||(e.autocomplete||'').toLowerCase()!=='new-password'));
  const pw=pws[0];
  let usr=null;
  if(pw){{const idx=ins.indexOf(pw);for(let i=idx-1;i>=0;i--){{const t=(ins[i].type||'text').toLowerCase();if(t==='text'||t==='email'||t==='tel'||t===''){{usr=ins[i];break;}}}}}}
  else if(!auto){{usr=ins.find(e=>{{const t=(e.type||'text').toLowerCase();return t==='email'||t==='text';}})||null;}}
  if(auto){{if(!pw)return false;if(pw.value)return true;if(usr&&usr.value&&usr.value!==u)return true;}}
  else if(!pw&&!usr){{return false;}}
  if(usr&&u)setVal(usr,u);
  if(pw&&p)setVal(pw,p);
  return true;
}};
if(tryFill()||!auto)return;
let typed=false;
const onKey=e=>{{if(e.isTrusted)typed=true;}};
document.addEventListener('keydown',onKey,true);
const retry=()=>{{if(!typed)tryFill();}};
setTimeout(retry,700);
setTimeout(()=>{{retry();document.removeEventListener('keydown',onKey,true);}},1800);
}})();"#
    ));
    let wide = Sensitive(script.encode_utf16().chain([0]).collect::<Vec<_>>());
    unsafe {
        let _ = webview.ExecuteScript(windows::core::PCWSTR(wide.as_ptr()), None);
    }
}

fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn js_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

/// L2: ヒープ確保ゼロで URL から正規化ホスト名を抽出し、変化時のみ既存 String バッファを再利用更新
fn update_page_host_in_place(cell: &RefCell<String>, url: &str) {
    let after = url.find("://").map(|i| &url[i + 3..]).unwrap_or(url);
    let host_port = after.split(['/', '?', '#']).next().unwrap_or("");
    let raw_host = if host_port.starts_with('[') {
        host_port
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    let trimmed = raw_host.trim();
    let stripped = if trimmed.len() > 4 && trimmed[..4].eq_ignore_ascii_case("www.") {
        &trimmed[4..]
    } else {
        trimmed
    };
    let mut buf = [0u8; 256];
    let n = stripped.len().min(buf.len());
    for (i, &b) in stripped.as_bytes()[..n].iter().enumerate() {
        buf[i] = b.to_ascii_lowercase();
    }
    if let Ok(norm) = std::str::from_utf8(&buf[..n]) {
        let mut cur = cell.borrow_mut();
        if cur.as_str() != norm {
            cur.clear();
            cur.push_str(norm);
        }
    }
}

#[cfg(test)]
mod gmail_tests {
    use super::*;

    #[test]
    fn gmail_popup_scope() {
        assert!(gmail_mail_url("https://mail.google.com/mail/u/1/#inbox"));
        assert!(gmail_popup_target("https://mail.google.com/mail/u/1/?view=pt&th=123"));
        assert!(gmail_popup_target("about:blank"));
        assert!(gmail_popup_target(""));
        for url in [
            "https://mail.google.com.example.org/mail/",
            "https://mail.google.com@other.example/mail/",
            "http://mail.google.com/mail/u/0/",
            "https://mail.google.com/chat/",
            "https://example.org/?https://mail.google.com/mail/",
            "javascript:void(0)",
        ] {
            assert!(!gmail_mail_url(url));
            assert!(!gmail_popup_target(url));
        }
    }
}
