#requires -Version 7.6
# Run in a fresh x64 MSVC developer shell. Never starts Sotto or Skydive.
[CmdletBinding()]
param([ValidatePattern('^B(?:[7-9]|[1-9][0-9]+)$')][string]$Version = 'B8')
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$repo = Split-Path -Parent $root
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Use 64-bit PowerShell on Windows.' }
if ($env:CARGO_TARGET_DIR) { throw 'Use the default Cargo target directory.' }
if (Test-Path -LiteralPath "$root/portable/SottoVoiceActions-$Version-win-x64.zip") {
    throw 'Archive already exists. Move it to a safe location first.'
}
function Assert-Step([string]$Name) {
    if ($LASTEXITCODE -ne 0) { throw "$Name failed ($LASTEXITCODE)" }
}
Push-Location -LiteralPath $repo
try {
    $conf = Get-Content desktop/src-tauri/tauri.conf.json -Raw | ConvertFrom-Json
    if ($conf.identifier -cne 'local.sotto.voiceactions' -or $conf.plugins.updater -or
        $conf.bundle.active -or $conf.bundle.createUpdaterArtifacts) {
        throw 'Review the portable profile and upstream updater settings.'
    }
    if ((bun --version) -ne (Get-Content .bun-version -Raw).Trim()) { throw 'Use the pinned Bun version.' }
    $rust = (Select-String -Path rust-toolchain.toml -Pattern '^channel\s*=\s*"([^"]+)"').Matches[0].Groups[1].Value
    if (!(rustc --version).StartsWith("rustc $rust ")) { throw 'Use the pinned Rust version.' }
    Set-Location -LiteralPath "$repo/desktop"
    bun install --frozen-lockfile
    Assert-Step 'bun install'
    bun run build
    Assert-Step 'frontend'
    bun run bundle:check
    Assert-Step 'bundle budget'
    bun run test
    Assert-Step 'frontend tests'
    & "$PSScriptRoot/Build-Takes.ps1"
    $env:SOTTO_TAKES_SHA256 = (Get-FileHash -LiteralPath "$root/.sotto-tools/SottoTakes.exe").Hash
    Set-Location -LiteralPath "$repo/desktop/src-tauri"
    $env:SHERPA_ONNX_LIB_DIR = & ../../scripts/fetch-sherpa-runtime.ps1
    & ./prepare-native-libs.ps1 -LibraryDirectory $env:SHERPA_ONNX_LIB_DIR
    $env:CARGO_PROFILE_RELEASE_LTO = 'off'
    cargo build --release --locked -p sotto-skydive-mic --bin SottoSkydiveMic
    Assert-Step 'microphone helper'
    $env:SOTTO_MIC_SHA256 = (Get-FileHash -LiteralPath './target/release/SottoSkydiveMic.exe').Hash
    cargo build --release --locked --bin Sotto
    Assert-Step 'desktop app'
    $zip = & "$PSScriptRoot/Package-VoiceActions.ps1" -Version $Version
    $digest = (Get-FileHash -LiteralPath $zip).Hash
    & "$PSScriptRoot/Update-VoiceActions.ps1" -Version $Version -ExpectedSha256 $digest -CheckOnly
    Write-Output "$digest  $zip"
} finally {
    Pop-Location
}
