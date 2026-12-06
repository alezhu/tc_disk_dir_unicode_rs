#Requires -Version 5.1
<#
.SYNOPSIS
    Builds 32-bit and 64-bit versions of the Total Commander plugin with dynamic and static CRT linking.

.DESCRIPTION
    Builds cdylib for i686 (32-bit) and x86_64 (64-bit) in two modes:
    - static: with CRT linked statically (+crt-static) — self-contained DLL, no VCRUNTIME dependencies
    - dynamic: with CRT linked dynamically (-crt-static) — minimal size, requires Visual C++ Redistributable
    Results are placed in target\<mode>\<triple>\release\tc_diskdir_unicode.dll.
    Ready-to-install archives are created by publish.ps1.

.PARAMETER DebugBuild
    Build debug profile instead of release.

.PARAMETER StaticOnly
    Build only the static CRT linked version.

.PARAMETER DynamicOnly
    Build only the dynamic CRT linked version.

.EXAMPLE
    .\build.ps1

.EXAMPLE
    .\build.ps1 -DebugBuild

.EXAMPLE
    .\build.ps1 -StaticOnly

.EXAMPLE
    .\build.ps1 -DynamicOnly
#>
[CmdletBinding(DefaultParameterSetName = "Both")]
param(
    [switch]$DebugBuild,
    [Parameter(ParameterSetName = "StaticOnly")][switch]$StaticOnly,
    [Parameter(ParameterSetName = "DynamicOnly")][switch]$DynamicOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$root = $PSScriptRoot

$targets = @(
    "i686-pc-windows-msvc"
    "x86_64-pc-windows-msvc"
)

$modes = @()
if ($StaticOnly) {
    $modes += @{ Name = "static";  Flag = "+crt-static" }
}
elseif ($DynamicOnly) {
    $modes += @{ Name = "dynamic"; Flag = "-crt-static" }
}
else {
    $modes += @{ Name = "static";  Flag = "+crt-static" }
    $modes += @{ Name = "dynamic"; Flag = "-crt-static" }
}

Push-Location $root
try {
    $profile = if ($DebugBuild) { "debug" } else { "release" }
    $cargoArgs = @("build")
    if (-not $DebugBuild) {
        $cargoArgs += "--release"
    }

    $installed = @(& rustup target list --installed)
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to get the list of installed rustup targets."
    }

    foreach ($target in $targets) {
        if ($installed -notcontains $target) {
            Write-Host "Installing Rust target $target..."
            & rustup target add $target
            if ($LASTEXITCODE -ne 0) {
                throw "Failed to install target $target."
            }
        }
    }

    foreach ($mode in $modes) {
        $env:RUSTFLAGS = "-C target-feature=$($mode.Flag)"
        Write-Host "=== Building with $($mode.Name) CRT ($($mode.Flag)) ==="
        foreach ($target in $targets) {
            Write-Host "Building $target [$profile] ($($mode.Name) CRT)..."
            & cargo @cargoArgs --target $target --target-dir "target\$($mode.Name)"
            if ($LASTEXITCODE -ne 0) {
                throw "Build failed for $target ($($mode.Name) CRT)."
            }
        }
        Remove-Item Env:RUSTFLAGS -ErrorAction SilentlyContinue
    }
}
finally {
    Pop-Location
}
