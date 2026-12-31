# WolfB

[日本語](README.ja.md) · [Architecture](docs/architecture.md) · [Security](SECURITY.md)

WolfB is a Windows browser with a native Rust interface and Microsoft Edge WebView2 rendering. The interface is in Japanese.

![Reading a sample article in WolfB](docs/wolfb.png)

- Restore tabs on launch and search bookmarks and browsing history.
- On supported Precision Touchpads, swipe down and then right with two fingers and lift to close the active tab. Pinned tabs stay open.
- Select an English word, right-click and press **E** for an offline English–Japanese lookup. Save words to a personal vocabulary list.
- Optionally configure a DeepL key. When you request a translation with a key configured, WolfB sends the selected word or passage to DeepL.

## Build from source

Use Windows x64, the WebView2 Evergreen Runtime, stable Rust (MSVC), Visual Studio C++ Build Tools with a Windows SDK, and Python 3.10+. Run in PowerShell at the repository root. The first command downloads a pinned EJDict archive, verifies its SHA-256 hash and builds the database used by the tests.

```powershell
.\scripts\prepare_dictionary.ps1
cargo test --locked
.\scripts\build_release.ps1
Copy-Item assets\ejdict.sqlite3,assets\ejdict-LICENSE.txt target\release\
.\target\release\WolfB.exe
```

## Windows packages

Download `WolfB-windows-x64.zip` and `SHA256SUMS` from the [latest release](https://github.com/WolfDevJP/WolfBrowser/releases/latest), compare `Get-FileHash .\WolfB-windows-x64.zip` with `SHA256SUMS`, then extract. Keep the dictionary and its license beside WolfB.exe. Builds are unsigned and Windows SmartScreen may show a warning.

To add WolfB to Windows Default Apps, run `register_default_browser.ps1` from the extracted directory (or `scripts` in a source checkout), then choose the browser in Windows Settings. Run `unregister_default_browser.ps1` to remove the registration.

WolfB stores personal data under `%LOCALAPPDATA%\WolfB`. Keep that directory private. WolfB migrates legacy vault caches to current-user Windows DPAPI on startup. Older builds cannot open them. Keep your setup code and master password safe for [recovery](SECURITY.md). See the [translation guide](docs/translation.md) for dictionary attribution and DeepL data handling.

[MIT](LICENSE) · [EJDict license](https://github.com/WolfDevJP/WolfBrowser/blob/main/assets/ejdict-LICENSE.txt)
