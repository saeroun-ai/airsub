#Requires -Version 5.1
<#
.SYNOPSIS
Builds the "AirSub Camera" library and puts it next to the install scripts in target\camera-windows\package.

.DESCRIPTION
Needs Rust and either the MSVC build tools or MinGW-w64. Installs and registers nothing.

.PARAMETER With32Bit
Also builds the DirectShow filter for 32-bit programs. Needs the Rust target i686-pc-windows-msvc.
#>
[CmdletBinding()]
param([switch]$With32Bit)

$ErrorActionPreference = 'Stop'

$root = Split-Path (Split-Path $PSScriptRoot)
$target = Join-Path $root 'target\camera-windows'
$package = Join-Path $target 'package'

function Build([string]$Triple, [string]$Name) {
    & cargo build --release --locked --target $Triple `
        --manifest-path (Join-Path $PSScriptRoot 'Cargo.toml') --target-dir $target
    if ($LASTEXITCODE -ne 0) { throw "cargo failed for $Triple" }
    Copy-Item (Join-Path $target "$Triple\release\airsub_camera.dll") (Join-Path $package $Name) -Force
}

$rustHost = (& rustc -vV | Select-String '^host: (.+)$').Matches[0].Groups[1].Value
if ($rustHost -notlike 'x86_64-pc-windows-*') { throw "unsupported Rust host: $rustHost" }

New-Item -ItemType Directory -Force $package | Out-Null
Build $rustHost 'airsub_camera.dll'
if ($With32Bit) { Build 'i686-pc-windows-msvc' 'airsub_camera32.dll' }
foreach ($script in 'install.ps1', 'uninstall.ps1') {
    Copy-Item (Join-Path $PSScriptRoot $script) $package -Force
}
Write-Host "Built: $package"
Write-Host 'To install it, run install.ps1 from there as an administrator.'
