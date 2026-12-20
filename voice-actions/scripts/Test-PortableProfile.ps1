#requires -Version 7.6
# Read-only verification of two offline portable data directories.
# PowerShell 7.6 ships the JSON parser with duplicate-property rejection.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string]$Source,
    [Parameter(Mandatory)][ValidateNotNullOrEmpty()][string]$Copy,
    [switch]$WakeDisabled
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Get-PortableDataRoot([string]$Path) {
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    if ($full -notmatch '^[A-Za-z]:[\\/]' -or
        [IO.DriveInfo]::new([IO.Path]::GetPathRoot($full)).DriveType -eq [IO.DriveType]::Network) {
        throw 'Expected a local data directory.'
    }
    $root = [IO.DirectoryInfo]::new([IO.Path]::TrimEndingDirectorySeparator($full))
    $chain = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    for ($dir = $root; $null -ne $dir; $dir = $dir.Parent) {
        $chain.Push($dir)
    }
    # Check ancestors from the drive down before enumerating the profile.
    foreach ($dir in $chain) {
        if (($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or !$dir.Exists) {
            throw 'Missing directory or reparse point in the data path.'
        }
    }
    return $root
}

function Get-PortableFiles([IO.DirectoryInfo]$Root) {
    $files = [Collections.Generic.Dictionary[string,string]]::new([StringComparer]::Ordinal)
    $pending = [Collections.Generic.Stack[IO.DirectoryInfo]]::new()
    $pending.Push($Root)
    while ($pending.Count) {
        $dir = $pending.Pop()
        # Enumerate one level at a time, including hidden and system files.
        foreach ($entry in $dir.EnumerateFileSystemInfos()) {
            if ($entry.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                throw 'Reparse point in portable data.'
            }
            if ($entry -is [IO.DirectoryInfo]) {
                $pending.Push($entry)
            } else {
                $relative = [IO.Path]::GetRelativePath($Root.FullName, $entry.FullName)
                $files.Add($relative, $entry.FullName)
            }
        }
    }
    return $files
}

function Read-PortableWake([IO.Stream]$Stream) {
    # Never propagate parse errors that could contain a fragment of the profile.
    try {
        $Stream.Position = 0
        $options = [System.Text.Json.JsonDocumentOptions]::new()
        $options.AllowDuplicateProperties = $false
        $doc = [System.Text.Json.JsonDocument]::Parse($Stream, $options)
        try {
            $root = $doc.RootElement
            $null = $root.GetProperty('enabled').GetBoolean()
            $null = $root.GetProperty('blocked').GetBoolean()
            $words = $root.GetProperty('words')
            if ($words.GetArrayLength() -notin 1..16) { throw 'Invalid word count.' }
            foreach ($word in $words.EnumerateArray()) {
                if ([string]::IsNullOrWhiteSpace($word.GetString())) { throw 'Invalid word.' }
            }
            return $root.Clone()
        } finally {
            $doc.Dispose()
        }
    } catch {
        throw 'Invalid wake.json in portable data.'
    }
}

function Assert-PortableWake($Original, $Backup) {
    try {
        if ($Backup.GetProperty('enabled').GetBoolean()) { throw 'Still enabled.' }
        if ($Original.GetPropertyCount() -ne $Backup.GetPropertyCount()) { throw 'Field count.' }
        foreach ($field in $Original.EnumerateObject()) {
            if ([string]::Equals($field.Name, 'enabled', [StringComparison]::Ordinal)) { continue }
            $other = $Backup.GetProperty($field.Name)
            if (![System.Text.Json.JsonElement]::DeepEquals($field.Value, $other)) {
                throw 'Field changed.'
            }
        }
    } catch {
        throw 'Expected disabled wake.json with all other fields unchanged.'
    }
}

$left = Get-PortableDataRoot $Source
$right = Get-PortableDataRoot $Copy
$a = $left.FullName + '\'
$b = $right.FullName + '\'
if ($a.StartsWith($b, [StringComparison]::OrdinalIgnoreCase) -or
    $b.StartsWith($a, [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Source and copy must be independent directories.'
}

$originals = Get-PortableFiles $left
$backups = Get-PortableFiles $right
if ($originals.get_Count() -ne $backups.get_Count()) { throw 'Portable file counts differ.' }
$wakeSeen = $false
foreach ($item in $originals.GetEnumerator()) {
    if (!$backups.ContainsKey($item.Key)) { throw 'Portable file lists differ.' }
    $wake = [string]::Equals($item.Key, 'wake.json', [StringComparison]::OrdinalIgnoreCase)
    if ($wake -and $wakeSeen) { throw 'Ambiguous wake.json in portable data.' }
    $wakeSeen = $wakeSeen -or $wake
    $src = $dst = $null
    try {
        $src = [IO.File]::OpenRead($item.Value)
        $dst = [IO.File]::OpenRead($backups[$item.Key])
        $sourceHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($src))
        $copyHash = [Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($dst))
        if ($wake) {
            $sourceWake = Read-PortableWake $src
            $copyWake = Read-PortableWake $dst
            if ($WakeDisabled) {
                Assert-PortableWake $sourceWake $copyWake
                continue
            }
        }
        if ($src.Length -ne $dst.Length -or $sourceHash -cne $copyHash) {
            throw 'Portable file size or SHA-256 mismatch.'
        }
    } finally {
        if ($null -ne $dst) { $dst.Dispose() }
        if ($null -ne $src) { $src.Dispose() }
    }
}

[pscustomobject]@{ FileCount = $originals.get_Count() }
