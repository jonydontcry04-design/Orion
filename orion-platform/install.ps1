# Installs the Orion platform for the current user by copying this folder.
# It changes no system setting, writes nothing to the registry and needs no
# administrator rights. To remove it, delete the destination folder.
#
#   .\install.ps1                       install to %LOCALAPPDATA%\Programs\OrionPlatform
#   .\install.ps1 -Destination D:\Orion install somewhere else
#   .\install.ps1 -Check                also run the end-to-end tests from the installed copy
param(
    [string]$Destination = (Join-Path $env:LOCALAPPDATA 'Programs\OrionPlatform'),
    [switch]$Check
)

$ErrorActionPreference = 'Stop'
$source = $PSScriptRoot
foreach ($needed in 'orion.exe', 'orion-lab.exe', 'guests\hello.dll', 'profiles\lab-baseline.json') {
    if (-not (Test-Path (Join-Path $source $needed))) {
        throw "$needed is missing beside this script. Run build.ps1 and install from target\dist\orion-platform."
    }
}

# An earlier copy is kept until the new one is in place, and put back if the
# copy fails: an interrupted update never leaves a half-installed program.
$previous = "$Destination.previous"
if (Test-Path $previous) { Remove-Item -Recurse -Force $previous }
if (Test-Path $Destination) {
    Move-Item $Destination $previous
}
try {
    New-Item -ItemType Directory -Force $Destination | Out-Null
    Copy-Item -Recurse -Force (Join-Path $source '*') $Destination
    # Caches and saved files of the earlier copy carry over.
    $kept = Join-Path $previous 'orion-data'
    if (Test-Path $kept) { Copy-Item -Recurse -Force $kept $Destination }
    & (Join-Path $Destination 'orion.exe') services | Out-Null
    if ($LASTEXITCODE -ne 0) { throw 'the installed runtime does not start' }
} catch {
    if (Test-Path $Destination) { Remove-Item -Recurse -Force $Destination }
    if (Test-Path $previous) { Move-Item $previous $Destination }
    throw
}
if (Test-Path $previous) { Remove-Item -Recurse -Force $previous }

if ($Check) {
    $out = Join-Path $Destination 'orion-data\install-check'
    & (Join-Path $Destination 'orion-lab.exe') run --repeat 1 --tests 'engine.boot,engine.services,engine.faults,engine.image' --out $out
    if ($LASTEXITCODE -ne 0) { throw 'the installed copy failed its end-to-end tests' }
}
Write-Host "Orion platform installed in $Destination"
Write-Host "Try:  `"$Destination\orion.exe`" run `"$Destination\guests\render.dll`""
