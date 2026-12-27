$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$dictionary = Join-Path $root "assets\ejdict.sqlite3"
if (Test-Path -LiteralPath $dictionary) { return }
$archive = Join-Path ([IO.Path]::GetTempPath()) ("ejdict-" + [guid]::NewGuid() + ".zip")
try {
    Invoke-WebRequest -UseBasicParsing "https://codeload.github.com/kujirahand/EJDict/zip/bea8345bd7c1d094bb60f71972d2ed145c96f29f" -OutFile $archive
    if ((Get-FileHash $archive).Hash -ne "91276d277fd03166fc50174762f309f598b747fed514be3fbe3acc1961f644b4") {
        throw "EJDict archive checksum mismatch"
    }
    python "$root\tools\build_ejdict.py" $archive $dictionary
    if ($LASTEXITCODE) { throw "Dictionary build failed" }
} finally {
    Remove-Item -LiteralPath $archive -ErrorAction SilentlyContinue
}
