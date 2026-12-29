#Requires -Version 5.1
#Requires -RunAsAdministrator
<#
.SYNOPSIS
Removes what install.ps1 installed: the registration of "AirSub Camera" and its files in "Program Files\AirSub Camera".
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

$folder = Join-Path $env:ProgramW6432 'AirSub Camera'
$system = if ([Environment]::Is64BitProcess) { 'System32' } else { 'Sysnative' }
$filters = @(
    @{ Name = 'airsub_camera.dll'; Regsvr32 = "$env:SystemRoot\$system\regsvr32.exe" },
    @{ Name = 'airsub_camera32.dll'; Regsvr32 = "$env:SystemRoot\SysWOW64\regsvr32.exe" }
)

$found = $false
foreach ($filter in $filters) {
    $path = Join-Path $folder $filter.Name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { continue }
    $found = $true
    $process = Start-Process $filter.Regsvr32 -ArgumentList '/u', '/s', "`"$path`"" -Wait -PassThru
    if ($process.ExitCode -ne 0) {
        throw "regsvr32 could not unregister $path (exit code $($process.ExitCode)); the file is still there"
    }
    try {
        Remove-Item -LiteralPath $path -Force
    }
    catch {
        throw "unregistered, but cannot delete $path. Quit airsub, close every program that uses cameras and delete it by hand; on Windows 11, a restart may be needed first. ($($_.Exception.Message))"
    }
    Write-Host "Removed: $path"
}
if (-not $found) { Write-Host "Nothing to remove in $folder" }

# Files that are not from install.ps1 stay.
if ((Test-Path -LiteralPath $folder) -and -not (Get-ChildItem -LiteralPath $folder -Force)) {
    Remove-Item -LiteralPath $folder
}
