#requires -Version 7.6
[CmdletBinding()]
param([Parameter(Mandatory)][ValidatePattern('^[0-9A-Fa-f]{64}$')][string]$ExpectedSha256)
$ErrorActionPreference='Stop'
$base=Join-Path (Split-Path -Parent $PSScriptRoot) 'portable/SottoVoiceActions'
$exe=Join-Path $base 'SottoTakes.exe'
$guide=Join-Path $base 'FL-Studio.md'
$apps=[Environment]::GetFolderPath('Programs')
$notepad=Join-Path $env:SystemRoot 'System32\notepad.exe'
if(!(Test-Path -LiteralPath $guide -PathType Leaf) -or !(Test-Path -LiteralPath $notepad -PathType Leaf) -or
   (Get-FileHash -LiteralPath $exe).Hash -ne $ExpectedSha256){throw 'Check recorder and local guide.'}
$library=Join-Path $base 'data/Skydive'
foreach($part in @($base,"$base\data",$library)){
    if(!(Test-Path -LiteralPath $part)){[void][IO.Directory]::CreateDirectory($part)}
    $item=Get-Item -LiteralPath $part -Force
    if(!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Unexpected folder.'}
}
if(!(Test-Path -LiteralPath "$library/resources.json")) {
    [IO.File]::Copy("$base/resources-default.json","$library/resources.json")
}
$card=(Get-Content -LiteralPath "$library/resources.json" -Raw|ConvertFrom-Json).resources.'fl-studio'
if($card.folder -ceq 'FL Studio' -and $card.takes -ceq 'Takes'){
    foreach($part in @("$library\FL Studio","$library\FL Studio\Takes")){
        if(!(Test-Path -LiteralPath $part)){[void][IO.Directory]::CreateDirectory($part)}
        $item=Get-Item -LiteralPath $part -Force
        if(!$item.PSIsContainer -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)){throw 'Unexpected folder.'}
    }
}
$ws=New-Object -ComObject WScript.Shell
$entries=@(
    @{Name='Записать звук для FL Studio';Target=$exe;Args='--record';Description='Один дубль с микрофона Windows после отсчёта 3 секунды. WAV до 60 секунд.'},
    @{Name='Памятка FL Studio для Skydive';Target=$notepad;Args='"'+$guide+'"';Description='Как записывать дубли, вставлять WAV и работать с примерами.'}
)
foreach($e in $entries){
    $link=Join-Path $apps ($e.Name+'.lnk')
    if(Test-Path -LiteralPath $link){
        $existing=$ws.CreateShortcut($link)
        if($existing.TargetPath -ne $e.Target -or $existing.Arguments -cne $e.Args){throw "Unrelated shortcut $link"}
    }
}
foreach($e in $entries){
    $link=Join-Path $apps ($e.Name+'.lnk')
    $sc=$ws.CreateShortcut($link)
    $sc.TargetPath=$e.Target
    $sc.Arguments=$e.Args
    $sc.WorkingDirectory=$base
    $sc.Description=$e.Description
    $sc.WindowStyle=1
    $sc.Save()
    $read=$ws.CreateShortcut($link)
    if($read.TargetPath -ne $e.Target -or $read.Arguments -cne $e.Args -or $read.WorkingDirectory -ne $base){throw 'Shortcut verification failed.'}
    "Verified $($e.Name)"
}
