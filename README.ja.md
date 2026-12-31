# WolfB

[English](README.md) · [設計](docs/architecture.md) · [セキュリティ](SECURITY.md)

WolfB は日本語の画面と WebView2 を備えた Windows 用ブラウザです。

![WolfB でサンプルの英文を開いた画面](docs/wolfb.png)

- 起動時にタブを復元し、履歴やブックマークからページを探せます。
- 対応する高精度タッチパッドでは、2本指で下へ動かし、そのまま右へ曲がって指を離すと、表示中のタブを閉じられます。固定タブは閉じません。
- 英単語を選択し、右クリックして **E** を押すと、付属の英和辞書をオフラインで引けます。気になる単語は単語帳に保存できます。
- DeepL のキーを設定すると、翻訳の実行時に選択した単語や文章を DeepL に送信します。[翻訳とデータの扱い](docs/translation.md)をご覧ください。

## ビルド

Windows x64、WebView2 Evergreen Runtime、Rust stable（MSVC）、Windows SDK を含む Visual Studio C++ Build Tools、Python 3.10 以上を使用します。リポジトリ直下で次のコマンドを実行してください。最初の行で固定版の辞書データを取得し、SHA-256 を照合してテスト用の辞書を生成します。

```powershell
.\scripts\prepare_dictionary.ps1
cargo test --locked
.\scripts\build_release.ps1
Copy-Item assets\ejdict.sqlite3,assets\ejdict-LICENSE.txt target\release\
.\target\release\WolfB.exe
```

## 配布版

[最新のリリース](https://github.com/WolfDevJP/WolfBrowser/releases/latest)から `WolfB-windows-x64.zip` と `SHA256SUMS` を取得し、`Get-FileHash .\WolfB-windows-x64.zip` の結果を `SHA256SUMS` と照合してから展開します。辞書と同梱ライセンスは WolfB.exe と同じ場所に置いてください。実行ファイルは未署名のため SmartScreen が警告を表示することがあります。

既定のブラウザの候補に追加するには、展開先または開発用の `scripts` にある `register_default_browser.ps1` を実行し、Windows の「既定のアプリ」で選択します。登録の解除には `unregister_default_browser.ps1` を使います。

設定や閲覧データは `%LOCALAPPDATA%\WolfB` に保存されます。このフォルダを共有しないでください。 旧形式の保管庫は起動時に Windows DPAPI で保護されます。旧版では開けなくなります。別の PC や Windows アカウントでの再設定に備え、セットアップコードとマスターパスワードを安全に保管してください。

[MIT ライセンス](LICENSE) · [英和辞書のライセンス](https://github.com/WolfDevJP/WolfBrowser/blob/main/assets/ejdict-LICENSE.txt)
