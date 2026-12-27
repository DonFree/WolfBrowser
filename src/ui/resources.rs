use super::*;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    ICoreWebView2_8, ICoreWebView2_19,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::core::Interface;

pub(super) const RETRY: usize = 91;
pub(super) const TRIM: usize = 92;

fn load() -> u32 {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    unsafe { GlobalMemoryStatusEx(&mut status) }.map_or(0, |_| status.dwMemoryLoad)
}

fn slots(cpus: usize, pressure: u32, busy: bool) -> usize {
    let limit = (cpus / 2).clamp(2, MAX_CONCURRENT_PRELOAD);
    match pressure {
        92.. => 0,
        85.. => 1,
        _ if busy => limit - 1,
        _ => limit,
    }
}

impl BrowserState {
    pub(super) fn preload_limit(&self) -> usize {
        static CORES: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let cores =
            *CORES.get_or_init(|| std::thread::available_parallelism().map_or(4, usize::from));
        if self.launch.bench_tabs {
            if let Some(n) = std::env::var("WOLFB_BENCH_SLOTS")
                .ok()
                .and_then(|s| s.parse().ok())
                .filter(|n| (1..=MAX_CONCURRENT_PRELOAD).contains(n))
            {
                return n;
            }
        }
        let busy = self.active_tab().is_some_and(|t| t.creating || t.loading);
        slots(cores, load(), busy)
    }

    pub(super) fn trim_cold_tabs(&mut self, simulate: bool) -> usize {
        let pressure = simulate || (self.tabs.len() >= 5 && load() >= 85);
        let mut changed = 0;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if idx == self.active_index || self.split_tab_id == Some(tab.id) {
                tab.on_visible();
                continue;
            }
            if tab.pinned
                || tab.creating
                || tab.bg_preloading
                || tab.loading
                || tab.webview.is_none()
            {
                tab.idle_minutes = 0;
                continue;
            }
            tab.idle_minutes = tab.idle_minutes.saturating_add(1);
            if (!pressure && !tab.low_memory)
                || self.download_status == DownloadStatus::InProgress
                || !tab.cold_enough(self.active_seq, simulate)
            {
                continue;
            }
            let wv = &tab.webview.as_ref().unwrap().webview;
            // Fail closed when this runtime cannot report audio state.
            let Ok(audio) = wv.cast::<ICoreWebView2_8>() else {
                continue;
            };
            let mut playing = windows_core::BOOL(1);
            if unsafe { audio.IsDocumentPlayingAudio(&mut playing) }.is_err() || playing.as_bool() {
                if tab.low_memory {
                    tab.on_visible();
                }
                continue;
            }
            if !tab.low_memory && tab.set_memory(true) {
                changed += 1;
            }
        }
        changed
    }
}

impl Tab {
    fn cold_enough(&self, current_seq: u64, simulate: bool) -> bool {
        // The first tick can occur immediately after hiding, so require 11 ticks.
        (simulate || self.idle_minutes >= 11)
            && (self.last_active_seq == 0 || current_seq.saturating_sub(self.last_active_seq) >= 3)
    }

    fn set_memory(&mut self, low: bool) -> bool {
        let Some(wv) = &self.webview else {
            return false;
        };
        let Ok(api) = wv.webview.cast::<ICoreWebView2_19>() else {
            return false;
        };
        let level = if low {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
        } else {
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
        };
        if unsafe { api.SetMemoryUsageTargetLevel(level) }.is_err() {
            return false;
        }
        self.low_memory = low;
        true
    }

    pub(super) fn on_visible(&mut self) {
        self.idle_minutes = 0;
        if self.low_memory {
            self.set_memory(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protects_recent_and_briefly_hidden_tabs() {
        let mut tab = Tab::new(1, String::new(), String::new());
        tab.idle_minutes = 10;
        assert!(!tab.cold_enough(5, false));
        tab.idle_minutes = 11;
        assert!(tab.cold_enough(2, false));
        tab.last_active_seq = 1;
        assert!(!tab.cold_enough(3, false));
        assert!(!tab.cold_enough(3, true));
        assert!(tab.cold_enough(4, false));
    }

    #[test]
    fn preload_budget_is_bounded_and_reserves_foreground_capacity() {
        assert_eq!(slots(1, 30, false), 2);
        assert_eq!(slots(8, 30, false), 4);
        assert_eq!(slots(16, 30, false), 5);
        assert_eq!(slots(16, 30, true), 4);
        assert_eq!(slots(4, 30, true), 1);
        assert_eq!(slots(16, 85, false), 1);
        assert_eq!(slots(16, 92, false), 0);
    }
}
