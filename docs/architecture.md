# WolfB architecture

`main.rs` selects a profile, handles command-line options and starts the Win32 UI. `ui.rs` owns the window, tabs and keyboard commands. `webview.rs` connects each tab to WebView2 and forwards navigation events. `adblock.rs` filters requests.

## Profile

`config.rs` resolves `%LOCALAPPDATA%\WolfB`. A test launch with `--bench-profile <directory>` uses a separate profile. Close all WolfB windows before making a profile backup.

| File | Owner | Contents |
| --- | --- | --- |
| config.toml | config.rs | Preferences and download directory |
| data.db | storage.rs | Bookmarks and history (SQLite, WAL mode) |
| session.json | session.rs | Tabs to restore |
| webview2/ | WebView2 | Cookies, site data and cache |
| pwvault.json | pwvault.rs | Current-user DPAPI envelope around the vault cache and connection settings |
| deepl.key | translation/deepl.rs | Windows-protected API key |
| vocabulary.sqlite3 | translation.rs | Words saved by the user |

By default, new profiles use the Windows download directory. The dictionary lives beside the executable. See [translation](translation.md).

## Local paths

WolfB links drive paths such as `C:\Reports\today.html` and `D:/Notes/` in web and local page text, including dynamically added messages. Use quotes to delimit ambiguous names. Existing links and editable text are skipped. A user click opens a file URL in a new tab. No per-folder configuration is required. Network shares are excluded.

## Legacy report links

Local report shortcuts are disabled by default. Set the desired directories in config.toml while WolfB is closed. Use trusted local folders because any page can initiate navigation. Dates accept only ASCII digits.

- `daily_report_dir = 'C:\DailyReports'` maps `https://daily.wolfb.invalid/YYYYMMDD` to `YYYY-MM-DD\index.html`.
- `weekly_report_dir = 'C:\Reports'` maps `https://weekly.wolfb.invalid/YYMMDD` to `週１定点チェック_YYMMDD.html`.
- `x_weekly_report_dir = 'C:\XReports'` maps `https://weekly.wolfb.invalid/x/YYYYMMDD` to `x_weekly_YYYY-MM-DD.html` using the week start date.
