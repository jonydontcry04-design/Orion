# Builds the Orion platform from source: the runtime, the Auto-Lab and Orion's
# own guest programs, runs the tests, and gathers what an installation needs
# in target\dist\orion-platform.
#
#   .\build.ps1              build, test, package
#   .\build.ps1 -SkipTests   build and package only
param([switch]$SkipTests)

$ErrorActionPreference = 'Stop'
$root = $PSScriptRoot

function Invoke-Step([string]$What, [string]$In, [string[]]$Command) {
    Write-Host "== $What"
    Push-Location $In
    try {
        & $Command[0] $Command[1..($Command.Length - 1)]
        if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
}

Invoke-Step 'runtime and lab (release)' $root @('cargo', 'build', '--release', '--workspace')
Invoke-Step 'guest programs (release)' (Join-Path $root 'guests') @('cargo', 'build', '--release')
if (-not $SkipTests) {
    Invoke-Step 'unit and integration tests' $root @('cargo', 'test', '--workspace')
}

$dist = Join-Path $root 'target\dist\orion-platform'
if (Test-Path $dist) { Remove-Item -Recurse -Force $dist }
New-Item -ItemType Directory -Force (Join-Path $dist 'guests') | Out-Null
Copy-Item (Join-Path $root 'target\release\orion.exe'), (Join-Path $root 'target\release\orion-lab.exe'), (Join-Path $root 'target\release\orion-desktop.exe') $dist
Copy-Item (Join-Path $root 'guests\target\x86_64-pc-windows-msvc\release\*.dll') (Join-Path $dist 'guests')
Copy-Item -Recurse (Join-Path $root 'profiles') $dist
Copy-Item (Join-Path $root 'README.md'), (Join-Path $root 'LEEME.txt'), (Join-Path $root 'LICENSE-MIT'), (Join-Path $root 'LICENSE-APACHE'), (Join-Path $root 'THIRD-PARTY.md') $dist

# The Windows installer carries the packaged folder inside itself.
$payload = Join-Path $root 'target\dist\payload.bin'
Invoke-Step 'pack the release' $root @((Join-Path $root 'target\release\orion-pack.exe'), $dist, $payload)
$env:ORION_PAYLOAD = $payload
Invoke-Step 'installer' $root @('cargo', 'build', '--release', '-p', 'orion-setup', '--bin', 'OrionSetup')
Remove-Item Env:ORION_PAYLOAD
Copy-Item (Join-Path $root 'target\release\OrionSetup.exe') (Join-Path $root 'target\dist\OrionSetup.exe')

if (-not $SkipTests) {
    # The packaged copy must work on its own: the lab finds the runtime and
    # the guests beside itself.
    $check = Join-Path $root 'target\dist\package-check'
    Invoke-Step 'packaged copy: end-to-end tests' $dist @((Join-Path $dist 'orion-lab.exe'), 'run', '--repeat', '1', '--tests', 'engine.boot,engine.services,engine.faults,engine.image', '--out', $check)
}
Write-Host "Packaged in $dist"
