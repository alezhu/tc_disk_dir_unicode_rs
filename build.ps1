#Requires -Version 5.1
<#
.SYNOPSIS
    Собирает 32- и 64-битную версии плагина Total Commander с динамической и статической линковкой CRT.

.DESCRIPTION
    Собирает cdylib для i686 (32 бита) и x86_64 (64 бита) в два режима:
    - static: с линковкой CRT статически (+crt-static) — самодостаточная DLL, без зависимостей от VCRUNTIME
    - dynamic: с линковкой CRT динамически (-crt-static) — минимальный размер, требует установленного Visual C++ Redistributable
    Результаты кладутся в target\<mode>\<трипл>\release\tc_diskdir_unicode.dll.
    Готовые архивы для установки собирает publish.ps1.

.PARAMETER DebugBuild
    Собрать debug-профиль вместо release.

.PARAMETER StaticOnly
    Собрать только версию со статической линковкой CRT.

.PARAMETER DynamicOnly
    Собрать только версию с динамической линковкой CRT.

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
