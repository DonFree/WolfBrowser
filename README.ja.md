# WolfB

[English](README.md) · [設計](docs/architecture.md) · [セキュリティ](SECURITY.md)

WolfB は Windows 用の日本語ブラウザです。Rust で画面を実装し、WebView2 でページを表示します。タブの復元、履歴とブックマークの検索、選択した英単語の辞書検索に対応しています。[DeepL 翻訳](docs/translation.md)は任意で利用できます。

## ビルド

Windows x64、WebView2 Evergreen Runtime、Rust stable（MSVC）、Windows SDK を含む Visual Studio C++ Build Tools、Python 3.10 以上を使用します。リポジトリ直下で次のコマンドを実行してください。最初の行で固定版の辞書データを取得し、SHA-256 を照合してテスト用の辞書を生成します。

```powershell
.\scripts\prepare_dictionary.ps1
cargo test --locked
cargo build --release --locked
Copy-Item assets\ejdict.sqlite3,assets\ejdict-LICENSE.txt target\release\
.\target\release\WolfB.exe
```

## 配布版

[Releases](https://github.com/WolfDevJP/WolfBrowser/releases) に配布版がある場合は、`Get-FileHash .\WolfB-windows-x64.zip` の結果を `SHA256SUMS` と照合し、展開します。辞書と同梱ライセンスは WolfB.exe と同じ場所に置いてください。実行ファイルは未署名のため SmartScreen が警告を表示することがあります。

既定のブラウザの候補に追加するには、展開先または開発用の `scripts` にある `register_default_browser.ps1` を実行し、Windows の「既定のアプリ」で選択します。登録の解除には `unregister_default_browser.ps1` を使います。

設定や閲覧データは `%LOCALAPPDATA%\WolfB` に保存されます。このフォルダを共有しないでください。

[MIT ライセンス](LICENSE) · [英和辞書のライセンス](assets/ejdict-LICENSE.txt)
