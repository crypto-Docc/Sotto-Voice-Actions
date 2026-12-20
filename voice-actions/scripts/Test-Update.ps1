#requires -Version 7.6
# Offline regression check using only a release ZIP, synthetic data and a copied installer.
[CmdletBinding()]
param(
    [ValidatePattern('^B(?:[7-9]|[1-9][0-9]+)$')][string]$Version = 'B8',
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$ExpectedSha256
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$zipName = "SottoVoiceActions-$Version-win-x64.zip"
$fixture = Join-Path $root ('.sotto-tools/temp/update-' + [guid]::NewGuid().ToString('N'))
$work = Join-Path $fixture 'portable'
$tools = Join-Path $fixture 'scripts'
$null = New-Item -ItemType Directory -Path $work, $tools
$zip = Join-Path $work $zipName
Copy-Item -LiteralPath "$root/portable/$zipName" -Destination $zip
foreach ($name in 'Update-VoiceActions.ps1','Test-PortableProfile.ps1') {
    Copy-Item -LiteralPath "$PSScriptRoot/$name" -Destination $tools
}
$installer = "$tools/Update-VoiceActions.ps1"
$bad = if ($ExpectedSha256 -eq ('0' * 64)) { '1' * 64 } else { '0' * 64 }
try {
    & $installer -Version $Version -ExpectedSha256 $bad -CheckOnly
    throw 'Accepted a bad digest.'
} catch {
    if ($_.Exception.Message -ne 'ZIP digest does not match the trusted release.') { throw }
}
$null = & $installer -Version $Version -ExpectedSha256 $ExpectedSha256 -CheckOnly
$target = Join-Path $work 'SottoVoiceActions'
[IO.Compression.ZipFile]::ExtractToDirectory($zip, $work)
$data = Join-Path $target 'data'
$null = New-Item -ItemType Directory -Path "$data/Skydive/FL Studio/Takes","$data/models"
$fixtures = @{
    'wake.json' = '{"enabled":true,"blocked":false,"words":["Example"]}'
    'history.db' = 'synthetic history'
    'history.db-wal' = 'synthetic WAL'
    'models/example.bin' = 'synthetic model'
    'Skydive/FL Studio/Takes/test.wav' = 'synthetic take'
}
foreach ($item in $fixtures.GetEnumerator()) {
    [IO.File]::WriteAllText((Join-Path $data $item.Key), $item.Value)
}
# Simulate a previous release by changing its guide and matching local manifest.
$guide = Join-Path $target 'FL-Studio.md'
$original = (Get-FileHash -LiteralPath $guide).Hash
[IO.File]::WriteAllText($guide, 'previous guide')
$old = (Get-FileHash -LiteralPath $guide).Hash
$manifest = Join-Path $target 'SHA256SUMS.txt'
[IO.File]::WriteAllText($manifest, ([IO.File]::ReadAllText($manifest) -replace $original,$old))
$result = & $installer -Version $Version -ExpectedSha256 $ExpectedSha256
if ($result.Target -ne $target -or $result.FirstMigration -or $result.ProfileFiles -ne $fixtures.Count) {
    throw 'Unexpected installation result.'
}
if ((Get-FileHash -LiteralPath $guide).Hash -ne $original -or
    (Get-FileHash -LiteralPath "$($result.Backup)/FL-Studio.md").Hash -ne $old) {
    throw 'The installer did not replace and back up the guide.'
}
foreach ($folder in $target, $result.Backup) {
    foreach ($item in $fixtures.GetEnumerator()) {
        if ([IO.File]::ReadAllText((Join-Path "$folder/data" $item.Key)) -cne $item.Value) {
            throw 'Profile changed.'
        }
    }
}
Write-Output "PASS digest rejection, replacement, backup and synthetic profile. Fixture: $fixture"
