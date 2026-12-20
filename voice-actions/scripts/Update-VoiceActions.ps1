#requires -Version 7.6
# Offline installer for a local, previously reviewed Sotto build. Never launches the application.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^B(?:[7-9]|[1-9][0-9]+)$')][string]$Version,
    [Parameter(Mandatory)][ValidatePattern('^[a-fA-F0-9]{64}$')][string]$ExpectedSha256,
    [switch]$WakeDisabled,
    [switch]$CheckOnly
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot '../portable'))
$target = Join-Path $root 'SottoVoiceActions'
$previous = Join-Path $root 'SottoVoiceActions-B6'
$version = $Version.ToUpperInvariant()
$zipPath = Join-Path $root "SottoVoiceActions-$Version-win-x64.zip"
$unique = (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [Guid]::NewGuid().ToString('N').Substring(0,8)
$stage = Join-Path $root ".stage-$unique"
$archives = Join-Path $root 'ProfileBackups'
$backup = Join-Path $archives "before-$Version-$unique"
$legacyNames = @('SottoVoiceActions.exe','SottoSkydiveMic.exe','sherpa-onnx-c-api.dll','sherpa-onnx-cxx-api.dll',
 'onnxruntime.dll','onnxruntime_providers_shared.dll','sotto-gigaam-runtime.dll','portable.flag',
 'LICENSE.txt','GIGAAM-RUNTIME-LICENSE.txt','RUSSIAN-DICTIONARY-LICENSE.txt','README.txt','SHA256SUMS.txt')
$names = $legacyNames + @('SottoTakes.exe','resources-default.json','FL-Studio.md','Skydive.txt')
function Assert-LocalItem([string]$Path, [bool]$Directory) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer -ne $Directory -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected item type or link in installation.'
    }
}
function Assert-SottoClosed {
    $apps = @(Get-Process -Name Sotto,SottoVoiceActions,SottoSkydiveMic,SottoTakes -ErrorAction SilentlyContinue)
    if ($apps.Count) { throw 'Exit Sotto from the tray and wait for its microphone module to exit.' }
}
function Copy-SottoTree([string]$From, [string]$To) {
    Assert-LocalItem $From $true
    if (Test-Path -LiteralPath $To) { throw 'Backup target exists.' }
    [void][IO.Directory]::CreateDirectory($To)
    foreach ($f in Get-ChildItem -LiteralPath $From -Force) {
        if ($f.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Link in profile.' }
        $dest = Join-Path $To $f.Name
        if ($f.PSIsContainer) { Copy-SottoTree $f.FullName $dest }
        else { [IO.File]::Copy($f.FullName,$dest) }
    }
}
function Test-ReleaseTree([string]$Path,[string[]]$Files=$names) {
    Assert-LocalItem $Path $true
    foreach ($name in $Files) { Assert-LocalItem (Join-Path $Path $name) $false }
    $seen = @{}
    foreach ($line in [IO.File]::ReadAllLines((Join-Path $Path 'SHA256SUMS.txt'))) {
        if ($line -cnotmatch '^([0-9a-fA-F]{64})  ([a-zA-Z0-9_.-]+)$') { throw 'Invalid manifest.' }
        $name = $Matches[2]
        $expected = $Matches[1]
        if ($name -cnotin $Files -or $name -eq 'SHA256SUMS.txt' -or $seen.ContainsKey($name)) { throw 'Unknown or duplicate file.' }
        if ((Get-FileHash -LiteralPath (Join-Path $Path $name)).Hash -ne $expected) { throw "Checksum failed for $name" }
        $seen[$name] = $true
    }
    if ($seen.Count -ne $Files.Count-1) { throw 'Incomplete manifest.' }
    $mic = (Get-FileHash -LiteralPath (Join-Path $Path 'SottoSkydiveMic.exe')).Hash
    $binary = [IO.File]::ReadAllBytes((Join-Path $Path 'SottoVoiceActions.exe'))
    if (![Text.Encoding]::ASCII.GetString($binary).Contains($mic)) { throw 'Helper and main application mismatch.' }
    if ($Files -contains 'SottoTakes.exe') {
        $recorder=(Get-FileHash -LiteralPath (Join-Path $Path 'SottoTakes.exe')).Hash
        if (![Text.Encoding]::ASCII.GetString($binary).Contains($recorder)) { throw 'Recorder and main application mismatch.' }
    }
}
Assert-LocalItem $root $true
Assert-LocalItem $zipPath $false
if ((Get-FileHash -LiteralPath $zipPath).Hash -ne $ExpectedSha256) { throw 'ZIP digest does not match the trusted release.' }
$lock = [IO.File]::Open((Join-Path $root '.sotto-update.lock'),[IO.FileMode]::OpenOrCreate,[IO.FileAccess]::ReadWrite,[IO.FileShare]::None)
try {
    $first = !(Test-Path -LiteralPath $target)
    $source = if ($first) { $previous } else { $target }
    $sourceFiles = if ($first) { $legacyNames } else { $names }
    if (!$CheckOnly) {
        Assert-SottoClosed
        if (!$first -and $WakeDisabled) { throw 'WakeDisabled is valid only on initial migration.' }
        Test-ReleaseTree $source $sourceFiles
        Assert-LocalItem "$source/data" $true
    }
    $inputStream = [IO.File]::OpenRead($zipPath)
    try {
        if ((Get-FileHash -InputStream $inputStream).Hash -ne $ExpectedSha256) { throw 'ZIP changed.' }
        $inputStream.Position=0
        $zip = [IO.Compression.ZipArchive]::new($inputStream,[IO.Compression.ZipArchiveMode]::Read,$true)
        try {
            if ($zip.Entries.Count -ne $names.Count) { throw 'Unexpected ZIP contents.' }
            [void][IO.Directory]::CreateDirectory($stage)
            foreach ($name in $names) {
                $entry=$zip.GetEntry("SottoVoiceActions/$name")
                if (!$entry -or $entry.Length -gt 160MB) { throw "Missing or oversized $name" }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,(Join-Path $stage $name),$false)
            }
        } finally { $zip.Dispose() }
    } finally { $inputStream.Dispose() }
    Test-ReleaseTree $stage
    $heading = [IO.File]::ReadAllLines("$stage/README.txt")[0]
    if (!$heading.Contains("· $Version ·")) { throw 'Wrong version in README.' }
    if ($CheckOnly) { return [pscustomobject]@{Version=$Version;Files=$names.Count;Verified=$true} }
    Assert-SottoClosed
    if (!(Test-Path -LiteralPath $archives)) { [void][IO.Directory]::CreateDirectory($archives) }
    Assert-LocalItem $archives $true
    [void][IO.Directory]::CreateDirectory($backup)
    foreach ($name in $sourceFiles) { [IO.File]::Copy((Join-Path $source $name),(Join-Path $backup $name)) }
    Test-ReleaseTree $backup $sourceFiles
    Copy-SottoTree "$source/data" "$backup/data"
    $verification = & "$PSScriptRoot/Test-PortableProfile.ps1" -Source "$source/data" -Copy "$backup/data"
    if ($first) {
        Copy-SottoTree "$backup/data" "$stage/data"
        if ($WakeDisabled -and (Test-Path -LiteralPath "$stage/data/wake.json")) {
            $wake=Get-Content -LiteralPath "$stage/data/wake.json" -Raw | ConvertFrom-Json -AsHashtable -DateKind String
            $wake.enabled=$false
            [IO.File]::WriteAllText("$stage/data/wake.json",($wake | ConvertTo-Json -Depth 64),[Text.UTF8Encoding]::new($false))
        }
        $null=& "$PSScriptRoot/Test-PortableProfile.ps1" -Source "$source/data" -Copy "$stage/data" -WakeDisabled:$WakeDisabled
        Assert-SottoClosed
        [IO.Directory]::Move($stage,$target)
    } else {
        # Replace only the known program files. Keep data, models and unrelated files in place.
        $replaced = [Collections.Generic.List[string]]::new()
        Assert-SottoClosed
        try {
            foreach ($name in $names) {
                [IO.File]::Replace((Join-Path $stage $name),(Join-Path $target $name),(Join-Path $stage ("old-"+$name)))
                $replaced.Add($name)
            }
            Test-ReleaseTree $target
            $null=& "$PSScriptRoot/Test-PortableProfile.ps1" -Source "$target/data" -Copy "$backup/data"
        } catch {
            foreach ($name in $replaced) {
                [IO.File]::Move((Join-Path $stage ("old-"+$name)),(Join-Path $target $name),$true)
            }
            throw
        }
        foreach ($name in $replaced) { [IO.File]::Delete((Join-Path $stage ("old-"+$name))) }
    }
    [pscustomobject]@{Version=$Version;FirstMigration=$first;Backup=$backup;Target=$target;ProfileFiles=$verification.FileCount}
} finally {
    $lock.Dispose()
    # A failed migration with a profile is retained for diagnosis. Never remove a data folder.
    if ([IO.Directory]::Exists($stage) -and !(Test-Path -LiteralPath "$stage/data")) {
        foreach ($name in $names) { [IO.File]::Delete((Join-Path $stage $name)) }
        if ([IO.Directory]::GetFileSystemEntries($stage).Length -eq 0) { [IO.Directory]::Delete($stage) }
    }
}
