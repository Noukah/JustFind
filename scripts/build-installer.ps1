$ErrorActionPreference = "Stop"
$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"

$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
    Write-Host "[1/3] Compilando ntfs-index-service y desktop-search-ui (--release)..."
    cargo build --workspace --release

    Write-Host "[2/3] Empaquetando FileSearch-Setup.exe..."
    cargo build --manifest-path "crates\installer\Cargo.toml" --release

    $dist = Join-Path $root "dist"
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $out = Join-Path $dist "FileSearch-Setup.exe"
    Copy-Item "crates\installer\target\release\FileSearch-Setup.exe" $out -Force

    $hash = (Get-FileHash $out -Algorithm SHA256).Hash.ToLowerInvariant()
    $shaPath = "$out.sha256"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($shaPath, "$hash  FileSearch-Setup.exe`n", $utf8NoBom)

    $sizeMb = [Math]::Round((Get-Item $out).Length / 1MB, 2)
    Write-Host "[3/3] Listo: $out ($sizeMb MB) | SHA-256: $hash"
} finally {
    Pop-Location
}
