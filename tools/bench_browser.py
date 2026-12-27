"""Windows: python tools/bench_browser.py target/release/WolfB.exe [--base older.exe]
Both binaries must support --bench-profile and the workload. Requires psutil.
MiB values are private commit except sum_rss, which can double count shared pages. Use on a visible unlocked desktop.
"""
import argparse
import csv
import json
import math
import os
from pathlib import Path
import statistics as stats
import subprocess
import tempfile
import time

import psutil

PAGE = """<!doctype html><meta charset=utf-8><title>ready</title><h1>WolfB</h1>
<div id=content></div><script>
document.getElementById('content').innerHTML='<p>Example <b>article</b> about browsers</p>'.repeat(400);
let serial=0;
function notify(){
 if(document.hidden)return;
 requestAnimationFrame(()=>requestAnimationFrame(()=>{
   if(!document.hidden)document.title='shown-'+(++serial);
 }));
}
document.addEventListener('visibilitychange',notify);notify();
</script>"""


def measure(exe, root, tabs, slots, low):
    log = root / "perf.csv"
    log.unlink(missing_ok=True)
    page = root / "test.html"
    page.write_text(PAGE, encoding="utf8")
    env = dict(os.environ, WOLFB_BENCH_TABS=str(tabs),
               WOLFB_BENCH_SLOTS=str(slots), WOLFB_BENCH_LOW=str(int(low)))
    args = [exe, "--bench-profile", root / "profile", "--no-adblock", "--bench-tabs",
            "--perf-log", log, "--exit-after-nav", "--url", page.as_uri()]
    start = time.monotonic()
    p = subprocess.Popen(args, env=env)
    proc = psutil.Process(p.pid)
    samples, cpu = [], {}
    idle, closed = [], []
    switching = False
    try:
        while p.poll() is None:
            if time.monotonic() - start > 70:
                raise TimeoutError("WolfB workload")
            try:
                processes = [proc] + proc.children(recursive=True)
            except psutil.NoSuchProcess:
                break
            private = working = 0
            for item in processes:
                try:
                    with item.oneshot():
                        t = item.cpu_times()
                        cpu[item.pid] = t.user + t.system
                        mem = item.memory_info()
                        private += mem.private
                        working += mem.rss
                except (psutil.NoSuchProcess, psutil.AccessDenied):
                    continue
            if private:
                samples.append(private / 2**20)
                if log.is_file():
                    events = log.read_bytes()
                    switching = switching or b'tab_switch,' in events
                    if not switching and b'all_loaded,' in events:
                        idle.append((private / 2**20, working / 2**20))
                    if b'tabs_closed,' in events and b'workload_done,' not in events:
                        closed.append(private / 2**20)
            time.sleep(.05)
        if p.wait(timeout=4):
            raise RuntimeError(f"WolfB exited with {p.returncode}")
    finally:
        if p.poll() is None:
            p.terminate()
            p.wait()
    rows = list(csv.DictReader(log.read_text(encoding="utf8").splitlines()))

    def values(name):
        return [float(row["value"]) for row in rows if row["event"] == name]

    frames = values("switch_frame")
    if len(frames) != 20 or not values("workload_done") or not idle or not closed:
        raise RuntimeError(f"Invalid workload ({len(frames)} frames). Last events: {rows[-4:]}")
    result = {name: stats.median(values(name)) for name in
              ("window_shown", "first_nav_from_start", "all_loaded", "tab_switch")}
    result.update(frame_ms=stats.median(frames), frame_p95_ms=sorted(frames)[math.ceil(.95*len(frames))-1],
                  cpu_s=sum(cpu.values()), peak_MiB=max(samples),
                  idle_MiB=stats.median(x[0] for x in idle[-4:]),
                  idle_sum_rss_MiB=stats.median(x[1] for x in idle[-4:]),
                  after_close_MiB=stats.median(closed[-5:]), low_tabs=sum(values("low_tabs")))
    return result


def main():
    a = argparse.ArgumentParser(description=__doc__)
    a.add_argument("exe", type=Path)
    a.add_argument("--base", type=Path)
    a.add_argument("--tabs", type=int, nargs="+", default=[10, 20, 40])
    a.add_argument("--runs", type=int, default=5)
    a.add_argument("--slots", type=int, choices=range(6), default=0)
    a.add_argument("--low", action="store_true", help="simulate idle tabs under memory pressure")
    a.add_argument("--out", type=Path)
    args = a.parse_args()
    if args.runs < 1 or not all(2 <= n <= 40 for n in args.tabs):
        a.error("specify at least one run and 2..40 tabs")
    variants = {"new": args.exe.resolve(strict=True)}
    if args.base:
        variants["base"] = args.base.resolve(strict=True)
    report = {}
    for tabs in args.tabs:
        with tempfile.TemporaryDirectory(prefix="WolfB-bench-", ignore_cleanup_errors=True) as d:
            rows = {k: [] for k in variants}
            for i in range(args.runs + 1):
                for k in list(variants)[::1 if i % 2 else -1]:
                    result = measure(variants[k], Path(d), tabs,
                                     args.slots if k == "new" else 0, k == "new" and args.low)
                    if i:
                        rows[k].append(result)
                    time.sleep(.5)
            report[tabs] = rows
            for k, runs in rows.items():
                print(tabs, k, {m: round(stats.median(r[m] for r in runs), 3) for m in runs[0]}, flush=True)
            if "base" in rows:
                print(tabs, "median paired delta", {m: round(stats.median(
                    x[m]-y[m] for x, y in zip(rows["new"], rows["base"])), 3) for m in rows["new"][0]}, flush=True)
            if args.out:
                args.out.write_text(json.dumps(report, indent=2), encoding="utf8")


if __name__ == "__main__":
    main()
