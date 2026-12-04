#Requires -Version 5.1
<#
.SYNOPSIS
    Собирает 32- и 64-битную версии плагина Total Commander.

.DESCRIPTION
    Собирает cdylib для i686 (32 бита) и x86_64 (64 бита) в обычные каталоги
    cargo: target\<трипл>\release\tc_diskdir_unicode.dll.
    Готовый архив для установки собирает publish.ps1.

.PARAMETER DebugBuild
    Собрать debug-профиль вместо release.

.EXAMPLE
    .\build.ps1

.EXAMPLE
    .\build.ps1 -DebugBuild
#>
[CmdletBinding()]
param(
    [switch]$DebugBuild
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$root = $PSScriptRoot

$targets = @(
    "i686-pc-windows-msvc"
    "x86_64-pc-windows-msvc"
)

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

    foreach ($target in $targets) {
        Write-Host "Building $target [$profile]..."
        & cargo @cargoArgs --target $target
        if ($LASTEXITCODE -ne 0) {
            throw "Build failed for $target."
        }
    }
}
finally {
    Pop-Location
}
