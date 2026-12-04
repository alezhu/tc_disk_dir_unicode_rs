#Requires -Version 5.1
<#
.SYNOPSIS
    Собирает установочный zip-архив плагина Total Commander.

.DESCRIPTION
    Выполняет релизную сборку (build.ps1), переименовывает библиотеки
    в .wcx / .wcx64, добавляет readme.txt и pluginst.inf и упаковывает
    всё в dist\<crate>_<version>.zip. Файлы в архиве лежат в корне, как
    требует автоустановка Total Commander (pluginst.inf в корне архива).

.PARAMETER OutDir
    Каталог для готового архива. По умолчанию dist в корне проекта.

.EXAMPLE
    .\publish.ps1
#>
[CmdletBinding()]
param(
    [string]$OutDir = "dist"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$root = $PSScriptRoot
$crateName = "tc_diskdir_unicode"

# Версия берётся из Cargo.toml, чтобы не расходиться с пакетом.
$cargoToml = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
if ($cargoToml -notmatch '(?m)^\s*version\s*=\s*"([^"]+)"') {
    throw "Cannot read version from Cargo.toml"
}
$version = $Matches[1]

# pluginst.inf правится руками — предупреждаем, если версия в нём отстала.
$pluginst = Get-Content -LiteralPath (Join-Path $root "pluginst.inf") -Raw
if ($pluginst -match '(?m)^\s*version\s*=\s*(\S+)') {
    $pluginstVersion = $Matches[1]
    if ($pluginstVersion -ne $version) {
        Write-Warning "pluginst.inf says version=$pluginstVersion, Cargo.toml says $version"
    }
}

# Цель -> имя файла внутри архива.
$targets = @(
    [pscustomobject]@{ Triple = "i686-pc-windows-msvc";   File = "$crateName.wcx";   Machine = 0x014C }
    [pscustomobject]@{ Triple = "x86_64-pc-windows-msvc"; File = "$crateName.wcx64"; Machine = 0x8664 }
)

# PE-заголовок: проверяем, что в wcx действительно 32 бита, а в wcx64 — 64.
function Get-PeMachine([string]$Path) {
    $bytes = [IO.File]::ReadAllBytes($Path)
    $peOffset = [BitConverter]::ToInt32($bytes, 0x3C)
    return [BitConverter]::ToUInt16($bytes, $peOffset + 4)
}

Push-Location $root
try {
    & (Join-Path $root "build.ps1")
    if (-not $?) {
        throw "Release build failed."
    }

    $outPath = if ([IO.Path]::IsPathRooted($OutDir)) {
        $OutDir
    } else {
        Join-Path $root $OutDir
    }
    New-Item -ItemType Directory -Force -Path $outPath | Out-Null

    # Промежуточный каталог рядом с готовым архивом, чтобы Compress-Archive
    # не тянул лишние пути.
    $stage = Join-Path $outPath ".stage"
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
        $source = Join-Path $root "target\$($target.Triple)\release\$crateName.dll"
        if (-not (Test-Path -LiteralPath $source)) {
            throw "Build artifact not found: $source"
        }

        $machine = Get-PeMachine $source
        if ($machine -ne $target.Machine) {
            throw ("Unexpected PE machine 0x{0:X4} in {1}, expected 0x{2:X4}" -f $machine, $source, $target.Machine)
        }

        Copy-Item -LiteralPath $source -Destination (Join-Path $stage $target.File)
    }

    $zipName = "${crateName}_$version.zip"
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
