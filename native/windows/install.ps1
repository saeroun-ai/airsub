#Requires -Version 5.1
#Requires -RunAsAdministrator
<#
.SYNOPSIS
Installs "AirSub Camera" for all users of this computer.

.DESCRIPTION
Copies airsub_camera.dll to "Program Files\AirSub Camera" and registers it with regsvr32. What it registers depends on
Windows:

  Windows 11  The Media Foundation source. Windows shows the camera to programs, but only while airsub runs.
  Windows 10  The DirectShow filter, which is always in the list of cameras.

Running it again updates the files and leaves exactly what the parameters say. uninstall.ps1 undoes all of it.

.PARAMETER DirectShow
On Windows 11, also installs the DirectShow filter, for an old program that does not find the other camera. The filter
gets pictures only from `airsub --camera-output directshow`; otherwise it is a second, dark "AirSub Camera".

.PARAMETER Dll
The library for 64-bit programs and for Windows itself. Default: airsub_camera.dll next to this script.

.PARAMETER Dll32
The DirectShow filter for 32-bit programs. Default: airsub_camera32.dll next to this script, if there is one and the
DirectShow filter is installed at all.
#>
[CmdletBinding()]
param(
    [string]$Dll,
    [string]$Dll32,
    [switch]$DirectShow
)

$ErrorActionPreference = 'Stop'

# Not a default in param(): with "powershell -File", Windows PowerShell 5.1 sets $PSScriptRoot only after that.
if (-not $PSBoundParameters.ContainsKey('Dll')) { $Dll = Join-Path $PSScriptRoot 'airsub_camera.dll' }

# The processor type in the header of a DLL: 0x8664 is 64-bit x86, 0x14c is 32-bit x86.
function Get-Machine([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    if ($bytes.Length -lt 64 -or $bytes[0] -ne 0x4d -or $bytes[1] -ne 0x5a) { return 0 }
    $header = [BitConverter]::ToInt32($bytes, 60)
    if ($header -lt 0 -or $header + 6 -gt $bytes.Length) { return 0 }
    return [BitConverter]::ToUInt16($bytes, $header + 4)
}

# Each regsvr32 writes to the part of the registry for programs of its own kind.
function Get-Regsvr32([bool]$Is32Bit) {
    $folder = if ($Is32Bit) { 'SysWOW64' }
    elseif ([Environment]::Is64BitProcess) { 'System32' }
    else { 'Sysnative' }
    return Join-Path $env:SystemRoot "$folder\regsvr32.exe"
}

function Invoke-Regsvr32([string]$Path, [bool]$Is32Bit, [string[]]$Options) {
    $arguments = @('/s') + $Options + "`"$Path`""
    $process = Start-Process (Get-Regsvr32 $Is32Bit) -ArgumentList $arguments -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        throw "regsvr32 $($Options -join ' ') failed for $Path (exit code $($process.ExitCode))"
    }
}

# The parts are those that DllInstall in the library knows.
function Install-Library([string]$From, [string]$Name, [bool]$Is32Bit, [string[]]$Parts) {
    $to = Join-Path $folder $Name
    try {
        Copy-Item -LiteralPath $From -Destination $to -Force
    }
    catch [IO.IOException] {
        throw "cannot replace $to. $inUse ($($_.Exception.Message))"
    }
    foreach ($part in $Parts) { Invoke-Regsvr32 $to $Is32Bit '/n', "/i:$part" }
    Write-Host "Installed: $to ($($Parts -join ', '))"
}

if (-not [Environment]::Is64BitOperatingSystem) { throw 'AirSub Camera needs 64-bit Windows.' }
$isWindows11 = [Environment]::OSVersion.Version.Build -ge 22000
$inUse = 'Quit airsub, close every program that uses cameras and try again.'
if ($isWindows11) { $inUse += ' If that is not enough, restart Windows first: its camera service may still use the file.' }
$parts = @()
if ($isWindows11) { $parts += 'mf' }
if ($DirectShow -or -not $isWindows11) { $parts += 'directshow' }
$hasFilter = $parts -contains 'directshow'
if ($Dll32 -and -not $hasFilter) { throw '-Dll32 is a DirectShow filter: on Windows 11, add -DirectShow to install it.' }
if ($hasFilter -and -not $PSBoundParameters.ContainsKey('Dll32')) {
    $beside = Join-Path $PSScriptRoot 'airsub_camera32.dll'
    if (Test-Path -LiteralPath $beside) { $Dll32 = $beside }
}

# Everything is checked before anything is changed.
if (-not (Test-Path -LiteralPath $Dll -PathType Leaf)) { throw "not found: $Dll. Build it first, see docs/camera-windows.md." }
$Dll = (Resolve-Path -LiteralPath $Dll).ProviderPath
if ((Get-Machine $Dll) -ne 0x8664) { throw "not a library for 64-bit programs: $Dll" }
if ($Dll32) {
    if (-not (Test-Path -LiteralPath $Dll32 -PathType Leaf)) { throw "not found: $Dll32" }
    $Dll32 = (Resolve-Path -LiteralPath $Dll32).ProviderPath
    if ((Get-Machine $Dll32) -ne 0x14c) { throw "not a library for 32-bit programs: $Dll32" }
}

# Only administrators can write there, so nobody else can replace what other users' programs and Windows itself load.
$folder = Join-Path $env:ProgramW6432 'AirSub Camera'
New-Item -ItemType Directory -Force $folder | Out-Null
Install-Library $Dll 'airsub_camera.dll' $false $parts
if ($Dll32) { Install-Library $Dll32 'airsub_camera32.dll' $true @('directshow') }

# Without the filter, one from an earlier installation would be a second camera with the same name that stays dark.
if (-not $hasFilter) {
    Invoke-Regsvr32 (Join-Path $folder 'airsub_camera.dll') $false '/u', '/n', '/i:directshow'
    $old = Join-Path $folder 'airsub_camera32.dll'
    if (Test-Path -LiteralPath $old -PathType Leaf) {
        Invoke-Regsvr32 $old $true '/u'
        try { Remove-Item -LiteralPath $old -Force }
        catch { Write-Warning "unregistered, but cannot delete $old. $inUse" }
    }
}

if ($isWindows11) {
    Write-Host 'Start airsub with --output camera, then choose "AirSub Camera" in OBS, the browser or the meeting program.'
    Write-Host 'The camera is in their lists only while airsub runs.'
}
else {
    Write-Host 'Restart OBS, browsers and meeting programs, then choose "AirSub Camera" there.'
}
