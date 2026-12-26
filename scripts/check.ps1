#requires -Version 5.1

<#
.SYNOPSIS
Runs the local runtime and launcher checks without packaging or launching the game.
.DESCRIPTION
Runtime and Full check v0.7.2 cache compatibility after the CLI build. Source
checks always run. Use the release DXC for the 182-file shader comparison.
ORION_SHADER_REPLACE_DIR selects a staged package instead of the default paths.
.PARAMETER Scope
Runtime runs the core library and CLI tests. Launcher builds the UI and tests
the Tauri workspace. Full (the default) runs both.
.EXAMPLE
.\scripts\check.ps1 -Scope Runtime
.EXAMPLE
.\scripts\check.ps1 -Scope Launcher
#>
[CmdletBinding()]
param(
    [ValidateSet('Runtime', 'Launcher', 'Full')]
    [string]$Scope = 'Full'
)

$ErrorActionPreference = 'Stop'

function Invoke-Check([string]$Program, [string[]]$Arguments) {
    Write-Host "[$PWD] $Program $($Arguments -join ' ')"
    # Windows PowerShell treats redirected native progress on stderr as errors.
    # Clear the previous status so a process that fails to start cannot pass.
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = $null
    & $Program @Arguments
    if ($null -eq $global:LASTEXITCODE) { throw "Could not run $Program." }
    if ($global:LASTEXITCODE -ne 0) {
        throw "$Program $($Arguments -join ' ') failed with exit code $global:LASTEXITCODE."
    }
}

$repo = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$cargo = (Get-Command cargo -CommandType Application | Select-Object -First 1).Source
Push-Location -LiteralPath $repo
# The tests check the program's defaults. Runtime switches left in this
# account's environment (LARP_*) would change what they exercise, so they are
# set aside for the run, named here, and put back afterwards.
$ambient = @(Get-ChildItem Env: | Where-Object { $_.Name -like 'LARP_*' })
if ($ambient) { Write-Host "Set aside for this run: $(($ambient | ForEach-Object { "$($_.Name)=$($_.Value)" }) -join ', ')" }
# The release compiler, when scripts\get-dxc.ps1 has fetched it: the build tree then
# holds the published shaders byte for byte and the comparison below is meaningful.
$hadDxc = $env:DXC
$fetchedDxc = Join-Path $repo 'target\tools\dxc-1.8.2502.11\dxc.exe'
if (-not $env:DXC -and (Test-Path -LiteralPath $fetchedDxc -PathType Leaf)) {
    $env:DXC = $fetchedDxc
    Write-Host "Shader compiler for this run: $fetchedDxc"
}
try {
    foreach ($entry in $ambient) { Remove-Item -LiteralPath "Env:$($entry.Name)" }
    if ($Scope -ne 'Launcher') {
        Invoke-Check $cargo @(
            'test', '--locked', '--lib',
            '-p', 'larp-core', '-p', 'larp-loader', '-p', 'larp-pipeline', '-p', 'larp-formats',
            '-p', 'larp-deflate', '-p', 'larp-opus',
            '-p', 'larp-gpu', '-p', 'larp-shader', '-p', 'larp-hle', '-p', 'larp-game', '-p', 'larp-ultrawide'
        )
        Invoke-Check $cargo @('test', '--locked', '-p', 'larp')

        # The CLI build normally populates target/shader-replace. Skip only
        # absent outputs, never a partial tree or an explicit package path.
        $compat = @('test', '--locked', '-p', 'larp-gpu', '--test', 'v072_cache_compat')
        if ($env:ORION_SHADER_REPLACE_DIR -or (Test-Path -LiteralPath 'target\shader-replace')) {
            Invoke-Check $cargo $compat
        } else {
            Write-Host 'No target/shader-replace directory. Skipping build tree hashes.'
            Invoke-Check $cargo ($compat + @('--', '--skip', 'shipped_replacements'))
        }

        # Packages exclude retired shaders, so check the staged tree strictly.
        $staged = Join-Path $repo 'dist\orion-win64\shader-replace'
        if (-not $env:ORION_SHADER_REPLACE_DIR -and (Test-Path -LiteralPath $staged)) {
            try {
                $env:ORION_SHADER_REPLACE_DIR = $staged
                Invoke-Check $cargo ($compat + @('--', '--exact', 'shipped_replacements'))
            } finally {
                $env:ORION_SHADER_REPLACE_DIR = $null
            }
        }
    }

    if ($Scope -ne 'Runtime') {
        Set-Location -LiteralPath (Join-Path $repo 'launcher')
        $pnpm = Get-Command pnpm -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        $prefix = @()
        if (-not $pnpm) {
            $pnpm = Get-Command corepack -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
            if (-not $pnpm) { throw 'Launcher checks require pnpm or Corepack on PATH.' }
            $prefix = @('pnpm')
        }

        # Corepack shims can otherwise add packageManager to package.json.
        $autoPin = $env:COREPACK_ENABLE_AUTO_PIN
        try {
            $env:COREPACK_ENABLE_AUTO_PIN = '0'
            Invoke-Check $pnpm.Source ($prefix + @('install', '--frozen-lockfile'))
            Invoke-Check $pnpm.Source ($prefix + @('run', 'test'))
            # Tauri embeds this output. Reject a skipped build even on a warm checkout.
            $index = Join-Path $PWD 'dist\index.html'
            $previous = [IO.File]::GetLastWriteTimeUtc($index)
            Invoke-Check $pnpm.Source ($prefix + @('run', 'build'))
            $built = Get-Item -LiteralPath $index
            if ($built.PSIsContainer -or $built.Length -eq 0 -or $built.LastWriteTimeUtc -eq $previous) {
                throw "The frontend build did not regenerate $index."
            }
        } finally {
            $env:COREPACK_ENABLE_AUTO_PIN = $autoPin
        }

        Set-Location -LiteralPath (Join-Path $repo 'launcher\src-tauri')
        Invoke-Check $cargo @('test', '--locked')
    }
} finally {
    foreach ($entry in $ambient) { Set-Item -LiteralPath "Env:$($entry.Name)" -Value $entry.Value }
    $env:DXC = $hadDxc
    Pop-Location
}
Write-Host "$Scope checks passed."
