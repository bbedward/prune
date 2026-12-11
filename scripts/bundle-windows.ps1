# Builds Prune for Windows, portable, as target\dist\Prune-windows-x86_64.zip (or under
# $env:CARGO_TARGET_DIR) holding prune.exe, whose icon and version info app\build.rs embeds. Runs
# on Windows with Rust's MSVC toolchain, the version already in the root Cargo.toml
# (scripts/release-version.sh).
#
#   pwsh scripts/bundle-windows.ps1 [-Exe path\to\prune.exe]
param([string]$Exe = '')
$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$out = Join-Path $targetDir 'dist'
$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.*)"' | Select-Object -First 1).Matches[0].Groups[1].Value

if (-not $Exe) {
    Write-Host "▸ Building Prune $version for Windows x86_64"
    cargo build --release -p prune --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
    $Exe = Join-Path $targetDir 'x86_64-pc-windows-msvc\release\prune.exe'
}

$stage = Join-Path $out 'windows'
$zip = Join-Path $out 'Prune-windows-x86_64.zip'
Remove-Item $stage, $zip -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Path $stage -Force | Out-Null
Copy-Item $Exe (Join-Path $stage 'prune.exe')
Compress-Archive -Path (Join-Path $stage 'prune.exe') -DestinationPath $zip -Force
Write-Host "✓ Built $zip"
