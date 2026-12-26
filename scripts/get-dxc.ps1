<#
.SYNOPSIS
Fetches the DXC the published replacement shaders were compiled with.

.DESCRIPTION
The pinned shader pack (SHADER_PACK_SHA256) was compiled with DXC 1.8.2502.11. Another DXC
produces different bytes, so a build with it stops at the pack check. Microsoft ships that
compiler inside the Windows SDK servicing package "Microsoft.Windows.SDK.CPP" on nuget.org.

This script downloads that package, takes dxc.exe, dxcompiler.dll and dxil.dll out of it,
and keeps them only if all three match the SHA-256 recorded below and carry a valid
Microsoft signature. Nothing is installed system-wide and no SDK is replaced: the files go
to one folder, by default target\tools\dxc-1.8.2502.11 in this checkout, which
build-release.ps1 and check.ps1 pick up when DXC is not set.

.PARAMETER Dest
Folder for the three files.

.PARAMETER Package
A Microsoft.Windows.SDK.CPP .nupkg already on disk, instead of downloading it.

.EXAMPLE
.\scripts\get-dxc.ps1
#>
[CmdletBinding()]
param(
    [string]$Dest,
    [string]$Package
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$version = '1.8.2502.11'
$sdk = '10.0.26100.7705'
$url = "https://api.nuget.org/v3-flatcontainer/microsoft.windows.sdk.cpp/$sdk/microsoft.windows.sdk.cpp.$sdk.nupkg"
$files = [ordered]@{
    'dxc.exe'        = '7c6918a0e2d4e437629fa8549f5ce800970494780f363bbbe1e3d3034f435aee'
    'dxcompiler.dll' = '78b5e21a91707b4a567ef281a519c52a45b709561202f54c5ad79c5a315847ed'
    'dxil.dll'       = '77e039c905030a641e53658a008b74e90635a5ea9b6b79eabd0f2003bdfca59a'
}

$repo = Split-Path -Parent $PSScriptRoot
if (-not $Dest) { $Dest = Join-Path $repo "target\tools\dxc-$version" }

function Test-Compiler([string]$folder) {
    foreach ($name in $files.Keys) {
        $path = Join-Path $folder $name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return "missing $name" }
        if ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash -ne $files[$name]) { return "$name is not the recorded file" }
        $signature = Get-AuthenticodeSignature -LiteralPath $path
        if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(^|,\s*)O=Microsoft Corporation(,|$)') {
            return "$name has no valid Microsoft signature ($($signature.Status))"
        }
    }
    $null
}

if (-not (Test-Compiler $Dest)) {
    Write-Host "DXC $version is already in $Dest"
    Join-Path $Dest 'dxc.exe'
    return
}

$work = Join-Path ([IO.Path]::GetTempPath()) "orion-dxc-$PID"
New-Item -ItemType Directory -Force -Path $work | Out-Null
try {
    if ($Package) {
        $nupkg = (Resolve-Path -LiteralPath $Package).ProviderPath
    } else {
        $nupkg = Join-Path $work 'sdk.nupkg'
        Write-Host "Downloading Microsoft.Windows.SDK.CPP $sdk from nuget.org (about 160 MB)..."
        [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest -Uri $url -OutFile $nupkg -UseBasicParsing
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $staging = Join-Path $work 'out'
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    $zip = [IO.Compression.ZipFile]::OpenRead($nupkg)
    try {
        foreach ($name in $files.Keys) {
            $entry = $zip.Entries | Where-Object FullName -EQ "c/bin/10.0.26100.0/x64/$name"
            if (-not $entry) { throw "The package has no c/bin/10.0.26100.0/x64/$name." }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $staging $name), $true)
        }
    } finally { $zip.Dispose() }
    $problem = Test-Compiler $staging
    if ($problem) { throw "The downloaded compiler was refused: $problem. Nothing was kept." }
    New-Item -ItemType Directory -Force -Path $Dest | Out-Null
    foreach ($name in $files.Keys) { Copy-Item -LiteralPath (Join-Path $staging $name) -Destination (Join-Path $Dest $name) -Force }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
Write-Host "DXC $version verified (SHA-256 and Microsoft signature) in $Dest"
Join-Path $Dest 'dxc.exe'
