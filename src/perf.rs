use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static PERF_ENABLED: AtomicBool = AtomicBool::new(false);
static START_TIME: OnceLock<Instant> = OnceLock::new();
static WINDOW_SHOWN_TIME: OnceLock<Instant> = OnceLock::new();
/// L6: --perf-log 有効時のみ単一ファイルハンドルを BufWriter で保持（毎イベントの CreateFile/CloseHandle を排除）
static LOG_WRITER: OnceLock<Mutex<BufWriter<File>>> = OnceLock::new();

#[inline]
pub fn is_enabled() -> bool {
    PERF_ENABLED.load(Ordering::Relaxed)
}

pub fn init(enabled: bool, path: PathBuf) {
    if !enabled {
        return;
    }
    START_TIME.get_or_init(Instant::now);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let need_header = !path.exists();
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        let mut writer = BufWriter::new(file);
        if need_header {
            let _ = writeln!(writer, "event,value,unit,detail");
            let _ = writer.flush();
        }
        let _ = LOG_WRITER.set(Mutex::new(writer));
        PERF_ENABLED.store(true, Ordering::Relaxed);
    }
}

#[inline]
fn write_line(event: &str, value: f64, unit: &str, detail: &str) {
    if !is_enabled() {
        return;
    }
    if let Some(lock) = LOG_WRITER.get() {
        if let Ok(mut w) = lock.lock() {
            let _ = writeln!(w, "{event},{value:.3},{unit},{detail}");
            let _ = w.flush();
        }
    }
}

pub fn mark_window_shown() {
    if !is_enabled() {
        return;
    }
    let now = Instant::now();
    let _ = WINDOW_SHOWN_TIME.set(now);
    if let Some(start) = START_TIME.get() {
        let ms = now.duration_since(*start).as_secs_f64() * 1000.0;
        write_line("window_shown", ms, "ms", "process_start_to_window_show");
    }
}

pub fn mark_webview_ready() {
    if !is_enabled() {
        return;
    }
    if let Some(start) = START_TIME.get() {
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        write_line("webview_ready", ms, "ms", "process_start_to_webview2_ready");
    }
}

pub fn record_wv_env_create(ms: f64) {
    if !is_enabled() {
        return;
    }
    write_line("wv_env_create", ms, "ms", "env_req_to_env_ready");
}

pub fn record_wv_ctrl_create(ms: f64, tab_id: u64) {
    if !is_enabled() {
        return;
    }
    write_line(
        "wv_ctrl_create",
        ms,
        "ms",
        &format!("ctrl_req_to_callback;tab={tab_id}"),
    );
}

pub fn record_wv_ctrl_setup(ms: f64, tab_id: u64) {
    if !is_enabled() {
        return;
    }
    write_line(
        "wv_ctrl_setup",
        ms,
        "ms",
        &format!("callback_to_events_ready;tab={tab_id}"),
    );
}

pub fn mark_first_nav_start() {
    if !is_enabled() {
        return;
    }
    if let Some(start) = START_TIME.get() {
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        write_line("first_nav_start", ms, "ms", "process_start_to_first_nav_start");
    }
}

pub fn mark_first_nav_complete(url: &str) {
    if !is_enabled() {
        return;
    }
    let now = Instant::now();
    if let Some(shown) = WINDOW_SHOWN_TIME.get() {
        let ms = now.duration_since(*shown).as_secs_f64() * 1000.0;
        write_line("first_nav_from_window", ms, "ms", url);
    }
    if let Some(start) = START_TIME.get() {
        let ms = now.duration_since(*start).as_secs_f64() * 1000.0;
        write_line("first_nav_from_start", ms, "ms", url);
    }
}

pub fn record_tab_switch(ms: f64) {
    if !is_enabled() {
        return;
    }
    write_line("tab_switch", ms, "ms", "");
}

pub fn record_new_tab(ms: f64, pooled: bool) {
    if !is_enabled() {
        return;
    }
    write_line("new_tab", ms, "ms", if pooled { "pooled" } else { "cold" });
}

#[allow(dead_code)]
pub fn record_suggest(us: f64, query_len: usize) {
    if !is_enabled() {
        return;
    }
    write_line("suggest", us, "us", &format!("qlen={query_len}"));
}

pub fn record_error(msg: &str) {
    if !is_enabled() {
        return;
    }
    write_line("error", 0.0, "err", &msg.replace(',', ";"));
}

pub fn record_adblock_stats(blocked: u64, checked: u64, avg_us: f64) {
    if !is_enabled() {
        return;
    }
    write_line(
        "adblock_stats",
        avg_us,
        "us_per_check",
        &format!("blocked={blocked};checked={checked}"),
    );
}

pub fn record_sidebar_build(ms: f64, items: usize) {
    if !is_enabled() {
        return;
    }
    write_line("sidebar_build", ms, "ms", &format!("items={items}"));
}

pub fn sample(event: &str, value: f64, unit: &str) {
    write_line(event, value, unit, "");
}
