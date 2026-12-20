#requires -Version 7.6
param([switch]$PreviewOnly)
$ErrorActionPreference='Stop'
$root=Split-Path -Parent $PSScriptRoot
[void][IO.Directory]::CreateDirectory((Join-Path $root 'design'))
$cs=Join-Path $root 'recorder'
$fx=Join-Path $env:SystemRoot 'Microsoft.NET/Framework64/v4.0.30319'
$build=Join-Path $root ('.sotto-tools/temp/takes-'+[Guid]::NewGuid().ToString('N'))
$null=New-Item -ItemType Directory -Path $build
Copy-Item -LiteralPath "$root/Skydive/resources.json" -Destination "$build/resources-default.json"
$common=@('/nologo','/platform:x64','/codepage:65001','/optimize+','/warnaserror+',
    "/r:$fx\WPF\PresentationCore.dll","/r:$fx\WPF\PresentationFramework.dll","/r:$fx\WPF\WindowsBase.dll",
    '/r:System.Xaml.dll','/r:System.Web.Extensions.dll',"/resource:$cs\TakeWindow.xaml,TakeWindow.xaml",
    "$cs\Recorder.cs","$cs\TakeStore.cs","$cs\WaveCapture.cs")
& "$fx\csc.exe" '/target:exe' "/out:$build\Test.exe" '/main:SottoTakes.Tests' @common "$cs\TestWave.cs" "$cs\Tests.cs"
if($LASTEXITCODE){throw 'Test compilation failed'}
& "$build\Test.exe" $build "$root/design"
if($LASTEXITCODE){throw 'Fixture test failed'}
if($PreviewOnly){return}
& "$fx\csc.exe" '/target:winexe' "/out:$build\SottoTakes.exe" '/main:SottoTakes.Recorder' @common
if($LASTEXITCODE){throw 'Recorder compilation failed'}
$exe=Join-Path $root '.sotto-tools/SottoTakes.exe'
[IO.File]::Copy("$build\SottoTakes.exe",$exe,$true)
[PSCustomObject]@{Build=$build;Binary=$exe;Sha256=(Get-FileHash -LiteralPath $exe).Hash}
