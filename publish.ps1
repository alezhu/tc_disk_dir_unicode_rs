#Requires -Version 5.1
<#
.SYNOPSIS
    Creates installation zip archives for Total Commander plugin (static and dynamic CRT linking).

.DESCRIPTION
    Performs release build (build.ps1) for both CRT modes, renames libraries
    to .wcx / .wcx64, adds readme.txt and pluginst.inf and packages
    into two archives in dist\:
    - tc_diskdir_unicode_<version>_static.zip - static CRT linking (self-contained, no dependencies)
    - tc_diskdir_unicode_<version>_dynamic.zip - dynamic CRT linking (minimal size, requires VCRUNTIME)

    Files in archive are at root as required by Total Commander auto-install (pluginst.inf at root).

.PARAMETER OutDir
    Directory for output archives. Default is dist in project root.

.PARAMETER ExpectedVersion
    Version Cargo.toml must declare. Used to verify that a release tag matches the package version.

.PARAMETER StrictVersion
    Fail instead of warning when pluginst.inf declares a version different from Cargo.toml.

.PARAMETER StaticOnly
    Build only static CRT archive.

.PARAMETER DynamicOnly
    Build only dynamic CRT archive.

.EXAMPLE
    .\publish.ps1

.EXAMPLE
    .\publish.ps1 -StaticOnly

.EXAMPLE
    .\publish.ps1 -DynamicOnly

.EXAMPLE
    .\publish.ps1 -ExpectedVersion 1.2.3 -StrictVersion
#>
[CmdletBinding()]
param(
    [string]$OutDir = "dist",
    [string]$ExpectedVersion,
    [switch]$StrictVersion,
    [switch]$StaticOnly,
    [switch]$DynamicOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
$crateName = "tc_diskdir_unicode"

# Version from Cargo.toml
$cargoToml = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
if ($cargoToml -notmatch '(?m)^\s*version\s*=\s*"([^"]+)"') {
    throw "Cannot read version from Cargo.toml"
}
$version = $Matches[1]

# Release tag (or any caller-supplied version) must match Cargo.toml
if ($ExpectedVersion -and $ExpectedVersion -ne $version) {
    throw "Cargo.toml declares version $version, but $ExpectedVersion was expected"
}

# pluginst.inf is edited manually - warn if version is stale
$pluginst = Get-Content -LiteralPath (Join-Path $root "pluginst.inf") -Raw
if ($pluginst -match '(?m)^\s*version\s*=\s*(\S+)') {
    $pluginstVersion = $Matches[1]
    if ($pluginstVersion -ne $version) {
        $message = "pluginst.inf says version=$pluginstVersion, Cargo.toml says $version"
        if ($StrictVersion) {
            throw $message
        }
        Write-Warning $message
    }
}

# Target -> filename in archive
$targets = @(
    [pscustomobject]@{ Triple = "i686-pc-windows-msvc";   File = "$crateName.wcx";   Machine = 0x014C }
    [pscustomobject]@{ Triple = "x86_64-pc-windows-msvc"; File = "$crateName.wcx64"; Machine = 0x8664 }
)

# PE header: verify wcx is 32-bit, wcx64 is 64-bit
function Get-PeMachine([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $peOffset = [BitConverter]::ToInt32($bytes, 0x3C)
    return [BitConverter]::ToUInt16($bytes, $peOffset + 4)
}

function Build-Zip([string]$Mode) {
    $modeDir = "target\$Mode"
    $suffix = if ($Mode -eq "static") { "_static" } else { "_dynamic" }

    Push-Location $root
    try {
        Write-Host "=== Creating $($Mode) CRT zip ==="

        $outPath = if ([IO.Path]::IsPathRooted($OutDir)) {
            $OutDir
        } else {
            Join-Path $root $OutDir
        }
        New-Item -ItemType Directory -Force -Path $outPath | Out-Null

        # Staging directory next to final archive
        $stage = Join-Path $outPath ".stage_$Mode"
        if (Test-Path -LiteralPath $stage) {
            Remove-Item -LiteralPath $stage -Recurse -Force
        }
        New-Item -ItemType Directory -Force -Path $stage | Out-Null

        foreach ($name in @("readme.txt", "pluginst.inf")) {
            $source = Join-Path $root $name
            if (-not (Test-Path -LiteralPath $source)) {
                throw "Missing installer file: $source"
            }
            Copy-Item -LiteralPath $source -Destination (Join-Path $stage $name)
        }

        foreach ($target in $targets) {
            $source = Join-Path $root "$modeDir\$($target.Triple)\release\$crateName.dll"
            if (-not (Test-Path -LiteralPath $source)) {
                throw "Build artifact not found: $source"
            }

            $machine = Get-PeMachine $source
            if ($machine -ne $target.Machine) {
                throw ("Unexpected PE machine 0x{0:X4} in {1}, expected 0x{2:X4}" -f $machine, $source, $target.Machine)
            }

            Copy-Item -LiteralPath $source -Destination (Join-Path $stage $target.File)
        }

        $zipName = "${crateName}_${version}${suffix}.zip"
        $zipPath = Join-Path $outPath $zipName
        if (Test-Path -LiteralPath $zipPath) {
            Remove-Item -LiteralPath $zipPath -Force
        }

        Compress-Archive -Path (Join-Path $stage "*") -DestinationPath $zipPath -CompressionLevel Optimal
        Remove-Item -LiteralPath $stage -Recurse -Force

        Write-Host "Created: $zipPath"
        Get-ChildItem -LiteralPath $zipPath | Select-Object Name, Length | Format-Table -AutoSize
    }
    finally {
        Pop-Location
    }
}

Push-Location $root
try {
    # Build both modes (or selected one)
    $buildParams = @{}
    if ($StaticOnly) { $buildParams.StaticOnly = $true }
    elseif ($DynamicOnly) { $buildParams.DynamicOnly = $true }
    & (Join-Path $root "build.ps1") @buildParams
    if (-not $?) {
        throw "Release build failed."
    }

    if ($StaticOnly) {
        Build-Zip "static"
    }
    elseif ($DynamicOnly) {
        Build-Zip "dynamic"
    }
    else {
        Build-Zip "static"
        Build-Zip "dynamic"
    }
}
finally {
    Pop-Location
}