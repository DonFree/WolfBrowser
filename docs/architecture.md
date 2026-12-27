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

## Optional weekly reports

The local report shortcut is disabled by default. To enable it, set `weekly_report_dir = 'C:\Reports'` in config.toml while WolfB is closed. A navigation to `https://weekly.wolfb.invalid/YYMMDD` opens `週１定点チェック_YYMMDD.html` under that directory. Only six ASCII digits are accepted. Use a trusted local folder because any page can initiate navigation.
