$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$previous = $env:CARGO_ENCODED_RUSTFLAGS
Push-Location -LiteralPath $root
try {
    $cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
    # Pass each flag as a single argument even if the checkout or profile contains spaces.
    $flags = @()
    if ($previous) { $flags += $previous }
    elseif ($env:RUSTFLAGS) { $flags += $env:RUSTFLAGS -split '\s+' }
    $flags += "--remap-path-prefix=$env:USERPROFILE=/user"
    $flags += "--remap-path-prefix=$cargoHome=/cargo"
    $flags += "--remap-path-prefix=$root=/wolfb"
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    cargo build --release --locked
    if ($LASTEXITCODE) { throw "Release build failed" }

    $bytes = [IO.File]::ReadAllBytes((Join-Path $root "target\release\WolfB.exe"))
    foreach ($encoding in @([Text.Encoding]::UTF8, [Text.Encoding]::Unicode)) {
        $binary = $encoding.GetString($bytes)
        foreach ($path in @($env:USERPROFILE, $cargoHome, $root)) {
            if ($binary.IndexOf($path, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "Local path found in release executable"
            }
        }
    }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previous
    Pop-Location
}
