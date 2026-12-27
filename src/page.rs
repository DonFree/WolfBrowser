use std::borrow::Cow;

use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_SAVE_AS_UI_RESULT_CANCELLED, COREWEBVIEW2_SAVE_AS_UI_RESULT_SUCCESS,
    ICoreWebView2, ICoreWebView2_8, ICoreWebView2_25,
};
use webview2_com::ShowSaveAsUICompletedHandler;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::Interface;

pub const WM_SAVE_PAGE: u32 = WM_APP + 3;
pub const WM_SAVE_ERROR: u32 = WM_APP + 4;

// AcceleratorKeyPressed の同期コールバックを抜けてからダイアログを開く。
pub fn request_save(hwnd: HWND, id: u64) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_SAVE_PAGE, WPARAM(id as usize), LPARAM(0));
    }
}

pub fn show_save_dialog(hwnd: HWND, webview: &ICoreWebView2) -> windows::core::Result<()> {
    let save = webview.cast::<ICoreWebView2_25>()?;
    let done = ShowSaveAsUICompletedHandler::create(Box::new(move |status, result| {
        if result != COREWEBVIEW2_SAVE_AS_UI_RESULT_CANCELLED
            && (status.is_err() || result != COREWEBVIEW2_SAVE_AS_UI_RESULT_SUCCESS)
        {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_SAVE_ERROR, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }));
    unsafe { save.ShowSaveAsUI(&done) }
}

pub fn set_muted(webview: &ICoreWebView2, muted: bool) -> windows::core::Result<()> {
    unsafe { webview.cast::<ICoreWebView2_8>()?.SetIsMuted(muted) }
}

fn tracking_key(pair: &str) -> bool {
    let key = pair.split_once('=').map_or(pair, |(key, _)| key);
    key.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("utm_"))
        || [
            "fbclid", "gclid", "dclid", "msclkid", "twclid", "ttclid", "gbraid", "wbraid",
            "mc_cid", "mc_eid", "igshid", "yclid",
        ]
        .iter()
        .any(|k| key.eq_ignore_ascii_case(k))
}

// 再エンコードせずに元のパラメータ順・重複・フラグメントを維持する。
pub fn clean_url(url: &str) -> Cow<'_, str> {
    let (base, fragment) = url.split_at(url.find('#').unwrap_or(url.len()));
    let Some((path, query)) = base.split_once('?') else {
        return Cow::Borrowed(url);
    };
    if !(path.starts_with("https://") || path.starts_with("http://"))
        || !query.split('&').any(tracking_key)
    {
        return Cow::Borrowed(url);
    }
    let mut out = String::with_capacity(url.len());
    out.push_str(path);
    let mut sep = '?';
    for pair in query
        .split('&')
        .filter(|p| !p.is_empty() && !tracking_key(p))
    {
        out.push(sep);
        out.push_str(pair);
        sep = '&';
    }
    out.push_str(fragment);
    Cow::Owned(out)
}

pub fn titled_url(title: &str, url: &str, markdown: bool) -> String {
    let title = title.trim().replace(['\r', '\n'], " ");
    if markdown {
        let label = if title.is_empty() { url } else { &title };
        let label = label
            .replace('\\', "\\\\")
            .replace('[', "\\[")
            .replace(']', "\\]");
        let target = url
            .replace('(', "%28")
            .replace(')', "%29")
            .replace(' ', "%20");
        format!("[{label}]({target})")
    } else if title.is_empty() {
        url.to_owned()
    } else {
        format!("{title}\r\n{url}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracking_cleanup_preserves_functional_parameters() {
        assert_eq!(
            clean_url("https://a.jp/?UTM_Source=x&q=%2B+%20&fbclid=y&q=2&ref=p#v?utm_x=y"),
            "https://a.jp/?q=%2B+%20&q=2&ref=p#v?utm_x=y"
        );
        assert_eq!(clean_url("https://a.jp/?gclid=x#v"), "https://a.jp/#v");
        for url in [
            "https://a.jp/#?utm_x=y",
            "https://a.jp/?id=gclid&src=1",
            "file:///a?utm_x=1",
        ] {
            assert!(matches!(clean_url(url), Cow::Borrowed(_)));
        }
    }

    #[test]
    fn title_formats() {
        assert_eq!(
            titled_url("記事", "https://a.jp", false),
            "記事\r\nhttps://a.jp"
        );
        assert_eq!(titled_url("", "https://a.jp", false), "https://a.jp");
        assert_eq!(
            titled_url("a[b]", "https://a.jp/(x)", true),
            r"[a\[b\]](https://a.jp/%28x%29)"
        );
    }
}
