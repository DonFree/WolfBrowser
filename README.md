# WolfB

[日本語](README.ja.md) · [Architecture](docs/architecture.md) · [Security](SECURITY.md)

WolfB is a Windows desktop browser with a native Rust interface and Microsoft Edge WebView2 rendering. It restores tabs, searches bookmarks and history, and looks up selected English words in a local English–Japanese dictionary. DeepL translation is optional. The interface is in Japanese.

## Build from source

Use Windows x64, the WebView2 Evergreen Runtime, stable Rust (MSVC), Visual Studio C++ Build Tools with a Windows SDK, and Python 3.10+. Run in PowerShell at the repository root. The first command downloads a pinned EJDict archive, verifies its SHA-256 hash and builds the database used by the tests.

```powershell
.\scripts\prepare_dictionary.ps1
cargo test --locked
cargo build --release --locked
Copy-Item assets\ejdict.sqlite3,assets\ejdict-LICENSE.txt target\release\
.\target\release\WolfB.exe
```

## Windows packages

When a [release](https://github.com/WolfDevJP/WolfBrowser/releases) is available, compare `Get-FileHash .\WolfB-windows-x64.zip` with `SHA256SUMS` before extracting. Keep the dictionary and its license beside WolfB.exe. Builds are unsigned and Windows SmartScreen may show a warning.

To add WolfB to Windows Default Apps, run `register_default_browser.ps1` from the extracted directory (or `scripts` in a source checkout), then choose the browser in Windows Settings. Run `unregister_default_browser.ps1` to remove the registration.

WolfB stores personal data under `%LOCALAPPDATA%\WolfB`. Keep that directory private. See the [translation guide](docs/translation.md) for dictionary attribution and DeepL data handling.

[MIT](LICENSE) · [EJDict license](assets/ejdict-LICENSE.txt)
