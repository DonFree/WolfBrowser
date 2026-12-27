#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adblock;
mod config;
mod dpapi;
mod page;
mod perf;
mod pwvault;
mod session;
mod storage;
mod translation;
mod ui;
mod webview;

use std::path::PathBuf;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};

use config::{AppPaths, Config};
use ui::LaunchOptions;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut paths = AppPaths::resolve();

    let mut perf_enabled = false;
    let mut perf_path = paths.perf_log.clone();
    let mut initial_url: Option<String> = None;
    let mut exit_after_nav = false;
    let mut bench_tabs = false;
    let mut no_session = false;
    let mut no_adblock = false;
    let mut new_window = false;
    let mut bench_profile = false;
    let mut bench_suggest: Option<(usize, PathBuf)> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--bench-profile" if i + 1 < args.len() => {
                i += 1;
                paths = AppPaths::at(PathBuf::from(&args[i]));
                bench_profile = true;
                no_session = true;
                new_window = true;
            }
            "--perf-log" => {
                perf_enabled = true;
                if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                    perf_path = PathBuf::from(&args[i + 1]);
                    i += 1;
                }
            }
            "--url" => {
                if i + 1 < args.len() {
                    initial_url = Some(args[i + 1].clone());
                    i += 1;
                }
            }
            "--db" => {
                if i + 1 < args.len() {
                    paths.db = PathBuf::from(&args[i + 1]);
                    i += 1;
                }
            }
            "--exit-after-nav" => {
                exit_after_nav = true;
            }
            "--bench-tabs" => {
                bench_tabs = true;
            }
            "--no-session" => {
                no_session = true;
            }
            "--no-adblock" => {
                no_adblock = true;
            }
            "--new-window" => {
                new_window = true;
            }
            "--bench-suggest" => {
                let count = args
                    .get(i + 1)
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(10_000);
                let out = args
                    .get(i + 2)
                    .map(PathBuf::from)
                    .unwrap_or_else(|| paths.root.join("bench_suggest.txt"));
                bench_suggest = Some((count, out));
                i += 2;
            }
            other if !other.starts_with("--") && initial_url.is_none() => {
                initial_url = Some(other.to_string());
            }
            _ => {}
        }
        i += 1;
    }

    if let Some((count, out_path)) = bench_suggest {
        let report = storage::run_suggest_benchmark(&paths.db, count);
        let _ = std::fs::write(&out_path, report);
        return;
    }

    // 通常起動時: 既存の WolfB ウィンドウがあれば即座に URL を転送して終了（~5ms）
    if !new_window && !perf_enabled && !bench_tabs && !no_session && !no_adblock {
        if ui::try_forward_to_existing_instance(initial_url.as_deref()) {
            return;
        }
    }

    perf::init(perf_enabled, perf_path);

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    // SPEC §2: 起動時 WebView2 Runtime 存在確認
    if !webview::is_webview2_runtime_installed() {
        ui::show_error_dialog(
            "WolfB - WebView2 Runtime が必要です",
            &format!(
                "Microsoft Edge WebView2 Runtime が見つかりませんでした。\n\n以下の公式ページから Evergreen Standalone Installer をインストールしてから再起動してください:\n{}",
                webview::WEBVIEW2_DOWNLOAD_URL
            ),
        );
        unsafe {
            CoUninitialize();
        }
        std::process::exit(1);
    }

    if let Err(message) = pwvault::migrate_if_needed(&paths.pwvault) {
        ui::show_error_dialog("WolfB - パスワード保管庫", message);
    }

    let config = Config::load_fast(&paths.config);
    if let Some(root) = &config.weekly_report_dir {
        webview::set_weekly_report_dir(root.clone());
    }
    let launch = LaunchOptions {
        initial_url,
        exit_after_nav,
        bench_tabs,
        bench_profile,
        no_session,
        no_adblock,
    };

    if let Err(e) = ui::run(paths, config, launch) {
        ui::show_error_dialog("WolfB - 起動エラー", &e);
    }

    unsafe {
        CoUninitialize();
    }
}
