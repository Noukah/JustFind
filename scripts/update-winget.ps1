param(
    [Parameter(Mandatory = $true)][string]$Version,
    [string]$SetupPath = "dist\FileSearch-Setup.exe"
)
$ErrorActionPreference = "Stop"
$sha = (Get-FileHash -Path $SetupPath -Algorithm SHA256).Hash.ToUpper()
$url = "https://github.com/Noukah/JustFind/releases/download/v$Version/FileSearch-Setup.exe"

Get-ChildItem "packaging\winget\*.yaml" | ForEach-Object {
    $content = Get-Content $_.FullName -Raw
    $content = $content -replace "PackageVersion: .+", "PackageVersion: $Version"
    $content = $content -replace "InstallerUrl: .+", "InstallerUrl: $url"
    $content = $content -replace "InstallerSha256: .+", "InstallerSha256: $sha"
    Set-Content -Path $_.FullName -Value $content -NoNewline
}
Write-Host "Manifiestos WinGet actualizados para v$Version (SHA-256: $sha)"
Write-Host "Listos para PR en microsoft/winget-pkgs (manifests/n/Noukah/JustFind/$Version/)"
