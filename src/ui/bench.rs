//! Only used by tools/bench_browser.py. No timers or scripts in a browsing session.
use super::*;
use std::time::Duration;
pub(super) const TIMER: usize = 90;
const SWITCHES: usize = 20;

struct Run {
    start: Instant,
    phase: Instant,
    steps: usize,
    frame: Option<(u64, Instant)>,
    ready: bool,
    closed: bool,
}
thread_local! {
    static RUN: RefCell<Option<Run>> = const { RefCell::new(None) };
}

pub(super) fn begin(st: &mut BrowserState) -> bool {
    let Some(count) = std::env::var("WOLFB_BENCH_TABS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| (2..=40).contains(n))
    else {
        return false;
    };
    if !st.launch.no_session || !st.launch.exit_after_nav || !perf::is_enabled() {
        return false;
    }
    let url = st.tabs[0].url.clone();
    if !url.starts_with("file:///") {
        return false;
    }
    let start = Instant::now();
    RUN.with(|v| {
        *v.borrow_mut() = Some(Run {
            start,
            phase: start,
            steps: 0,
            frame: None,
            ready: false,
            closed: false,
        })
    });
    st.open_urls_in_new_tabs((1..count).map(|i| format!("{url}?tab={i}")).collect());
    unsafe {
        let _ = SetTimer(Some(st.hwnd), TIMER, 40, None);
    }
    true
}

pub(super) fn frame(id: u64, title: &str) {
    if !title.starts_with("shown-") {
        return;
    }
    RUN.with(|v| {
        if let Some(run) = v.borrow_mut().as_mut() {
            if let Some((target, t)) = run.frame {
                if target == id {
                    perf::sample("switch_frame", t.elapsed().as_secs_f64() * 1000.0, "ms");
                    run.frame = None;
                }
            }
        }
    });
}

pub(super) fn tick(st: &mut BrowserState) {
    RUN.with(|v| {
        let mut slot = v.borrow_mut();
        let Some(run) = slot.as_mut() else { return };
        let end = |h| unsafe {
            let _ = KillTimer(Some(h), TIMER);
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        };
        if run.start.elapsed() > Duration::from_secs(55) {
            perf::record_error("workload timeout");
            end(st.hwnd);
        } else if !run.ready {
            if st.tabs.iter().any(|t| {
                t.webview.is_none()
                    || t.bg_preloading
                    || !(t.title == "ready" || t.title.starts_with("shown-"))
            }) {
                return;
            }
            perf::sample(
                "all_loaded",
                run.start.elapsed().as_secs_f64() * 1000.0,
                "ms",
            );
            if std::env::var("WOLFB_BENCH_LOW").as_deref() == Ok("1") {
                let count = st.trim_cold_tabs(true);
                perf::sample("low_tabs", count as f64, "count");
            }
            run.ready = true;
            run.phase = Instant::now();
        } else if run.closed {
            if run.phase.elapsed() > Duration::from_millis(900) {
                perf::sample("workload_done", 1.0, "count");
                end(st.hwnd);
            }
        } else if run.frame.is_none() && run.phase.elapsed() > Duration::from_millis(600) {
            if run.steps == SWITCHES {
                while st.tabs.len() > 1 {
                    st.close_tab(st.tabs.len() - 1);
                }
                perf::sample("tabs_closed", 1.0, "count");
                run.closed = true;
                run.phase = Instant::now();
                return;
            }
            // Visit distinct tabs before revisiting a tab. Never time a no-op.
            let n = st.tabs.len();
            let idx = if run.steps == 0 {
                0
            } else {
                (st.active_index + 1) % n
            };
            run.frame = Some((st.tabs[idx].id, Instant::now()));
            run.steps += 1;
            st.switch_to_tab(idx);
        }
    });
}
