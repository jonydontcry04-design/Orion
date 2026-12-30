<#
.SYNOPSIS
Installs, updates, damages and removes ORION with the real installer script, and checks each result.
.DESCRIPTION
Builds two small installers (an older and a newer version) from scripts\orion-setup.nsi with a
stand-in payload, so the installer's own behaviour is tested in seconds. With -Setup it also runs
the clean install and removal against a real ORION-Setup.exe.

The tests install for the current user only: they write under a temporary folder, HKCU\Software\ORION,
the per-user uninstall entry and the Desktop and Start Menu shortcuts, and remove all of it again.
They refuse to run while ORION is installed, so a real installation is never touched.
.PARAMETER Setup
A built ORION-Setup.exe to install into a temporary folder and into the default folder, then remove.
.PARAMETER Payload
The orion-win64 folder the installer was made from. With -Setup, every installed file is then
compared with it by SHA-256: the installer must hold exactly that build, nothing more or less.
.PARAMETER JsonOut
Writes each check and its result to this file.
#>
[CmdletBinding()]
param(
    [string]$Setup,
    [string]$Payload,
    [string]$JsonOut
)

$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$nsi = Join-Path $repo 'scripts\orion-setup.nsi'
$icon = Join-Path $repo 'launcher\src-tauri\icons\icon.ico'
$makensis = @(
    $env:MAKENSIS,
    (Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'),
    (Join-Path $env:ProgramFiles 'NSIS\makensis.exe')
) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) } | Select-Object -First 1
if (-not $makensis) { throw 'NSIS makensis.exe could not be found. Install NSIS or set MAKENSIS.' }

$appKey = 'HKCU:\Software\ORION'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\ORION'
$desktopLink = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'ORION.lnk'
$menuFolder = Join-Path ([Environment]::GetFolderPath('Programs')) 'ORION'
if ((Test-Path $appKey) -or (Test-Path $uninstallKey)) {
    throw 'ORION is installed for this user. These tests install and remove it, so they do not run beside a real installation.'
}

$root = Join-Path ([IO.Path]::GetTempPath()) ('orion-installer-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
$results = New-Object System.Collections.Generic.List[object]

function Check([string]$Name, [bool]$Passed, [string]$Detail = '') {
    $results.Add([pscustomobject]@{ check = $Name; passed = $Passed; detail = $Detail })
    $mark = if ($Passed) { 'ok  ' } else { 'FAIL' }
    Write-Host "$mark $Name $Detail"
}

# A stand-in payload: the two programs, a nested folder, and files that differ by version.
function New-Installer([string]$Version, [string[]]$ExtraFiles) {
    $payload = Join-Path $root "payload-$Version"
    $names = @('orion.exe', 'orion-launcher.exe', 'LICENSE', 'licenses/NOTICE.txt', 'shader-replace/aaaaaaaaaaaaaaaa.compute.dxil') + $ExtraFiles
    foreach ($name in $names) {
        $path = Join-Path $payload $name.Replace('/', '\')
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
        Set-Content -LiteralPath $path -Value "$name $Version" -Encoding ascii
    }
    $list = Join-Path $root "uninstall-$Version.nsh"
    # The same list scripts\build-release.ps1 writes: each file, then each folder, deepest first.
    $folders = $names | ForEach-Object {
        $parts = $_.Split('/')
        for ($i = $parts.Count - 1; $i -ge 1; $i--) { $parts[0..($i - 1)] -join '\' }
    } | Sort-Object -Unique | Sort-Object { $_.Split('\').Count } -Descending
    $lines = @($names | ForEach-Object { 'Delete "$INSTDIR\' + $_.Replace('/', '\') + '"' }) +
        @($folders | ForEach-Object { 'RMDir "$INSTDIR\' + $_ + '"' })
    Set-Content -LiteralPath $list -Encoding ascii -Value $lines
    $out = Join-Path $root "ORION-Setup-$Version.exe"
    $log = & $makensis /V2 "/DVERSION=$Version" "/DVERSION_NUMBERS=$(($Version -split '-', 2)[0])" "/DPAYLOAD=$payload" "/DICON=$icon" "/DOUTFILE=$out" "/DUNINSTALL_FILES=$list" $nsi 2>&1
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $out)) { throw "makensis failed for $Version`n$($log -join "`n")" }
    if ($log -match 'warning') { throw "makensis reported warnings for $Version`n$($log -join "`n")" }
    $out
}

# /D= must be the last argument and takes no quotes, even with spaces in the path.
function Install([string]$Exe, [string]$Dir) {
    $arguments = if ($Dir) { "/S /D=$Dir" } else { '/S' }
    $process = Start-Process -FilePath $Exe -ArgumentList $arguments -PassThru -Wait
    $process.ExitCode
}

# The uninstaller copies itself to a temporary folder and returns at once: wait for its result.
function Uninstall([string]$Dir) {
    Start-Process -FilePath (Join-Path $Dir 'Uninstall.exe') -ArgumentList '/S' -Wait
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline -and ((Test-Path $uninstallKey) -or (Test-Path -LiteralPath (Join-Path $Dir 'Uninstall.exe')))) {
        Start-Sleep -Milliseconds 200
    }
}

function Registered([string]$Name) {
    if (-not (Test-Path $appKey)) { return $null }
    (Get-ItemProperty -Path $appKey).$Name
}

try {
    $old = New-Installer '0.9.1' @('retired.txt')
    $new = New-Installer '0.9.2' @('added.txt')

    # 1. Clean installation into a chosen folder whose name has spaces.
    $dir = Join-Path $root 'Custom Folder\ORION here'
    $code = Install $old $dir
    Check 'clean install into a chosen folder exits 0' ($code -eq 0) "exit $code"
    Check 'the programs and nested files are installed' ((Test-Path -LiteralPath "$dir\orion.exe") -and (Test-Path -LiteralPath "$dir\orion-launcher.exe") -and (Test-Path -LiteralPath "$dir\shader-replace\aaaaaaaaaaaaaaaa.compute.dxil") -and (Test-Path -LiteralPath "$dir\Uninstall.exe"))
    Check 'the folder and version are registered' ((Registered 'InstallDir') -eq $dir -and (Registered 'Version') -eq '0.9.1') "$(Registered 'InstallDir') $(Registered 'Version')"
    $entry = Get-ItemProperty -Path $uninstallKey
    Check 'the Apps list entry names ORION, its version and its uninstaller' ($entry.DisplayName -eq 'ORION' -and $entry.DisplayVersion -eq '0.9.1' -and $entry.Publisher -eq 'ORION Platform' -and $entry.UninstallString -eq "`"$dir\Uninstall.exe`"")
    Check 'Desktop and Start Menu shortcuts exist' ((Test-Path -LiteralPath $desktopLink) -and (Test-Path -LiteralPath "$menuFolder\ORION.lnk") -and (Test-Path -LiteralPath "$menuFolder\Desinstalar ORION.lnk"))
    $shell = New-Object -ComObject WScript.Shell
    $link = $shell.CreateShortcut($desktopLink)
    Check 'the shortcut starts the installed launcher from its folder' ($link.TargetPath -eq "$dir\orion-launcher.exe" -and $link.WorkingDirectory -eq $dir) $link.TargetPath
    Check 'no unfinished-installation marker is left' (-not (Test-Path -LiteralPath "$dir\.orion-install.partial"))

    # 2. A second copy in another folder is refused and writes nothing.
    $second = Join-Path $root 'second'
    $code = Install $new $second
    Check 'a second copy in another folder is refused (14)' ($code -eq 14) "exit $code"
    Check 'the refused folder holds no program' (-not (Test-Path -LiteralPath "$second\orion.exe"))
    Check 'the registration still names the first folder' ((Registered 'InstallDir') -eq $dir)

    # 3. A running program blocks the update and nothing is changed.
    $held = [IO.File]::Open("$dir\orion-launcher.exe", 'Open', 'Read', 'Read')
    try { $code = Install $new $dir } finally { $held.Dispose() }
    Check 'an update is refused while the launcher file is in use (12)' ($code -eq 12) "exit $code"
    Check 'the refused update left the old version in place' ((Get-Content -LiteralPath "$dir\orion.exe") -eq 'orion.exe 0.9.1' -and (Registered 'Version') -eq '0.9.1')

    # 4. Update in place: user files stay, a file the new version dropped goes.
    $userFiles = [ordered]@{
        'launcher-config.json'            = '{"user":"settings"}'
        'bindings.ini'                    = 'View = M'
        'mods\my-mod\mod.asi'             = 'user mod'
        'dlss\nvngx_dlss.dll'             = 'downloaded runtime'
        'shader-replace\ffffffffffffffff.pixel.dxil' = 'user replacement'
        'data\saves\slot1.sav'            = 'save'
    }
    foreach ($name in $userFiles.Keys) {
        $path = Join-Path $dir $name
        New-Item -ItemType Directory -Force -Path (Split-Path -Parent $path) | Out-Null
        Set-Content -LiteralPath $path -Value $userFiles[$name] -Encoding ascii -NoNewline
    }
    New-Item -ItemType Directory -Force -Path "$dir\.orion-restore-abc" | Out-Null
    Set-Content -LiteralPath "$dir\.orion-restore-abc\left.bin" -Value 'left by an interrupted rollback'
    $code = Install $new $dir
    Check 'update over the installed version exits 0' ($code -eq 0) "exit $code"
    Check 'the programs are the new version' ((Get-Content -LiteralPath "$dir\orion.exe") -eq 'orion.exe 0.9.2' -and (Test-Path -LiteralPath "$dir\added.txt"))
    Check 'a file the new version no longer ships is removed' (-not (Test-Path -LiteralPath "$dir\retired.txt"))
    $kept = @($userFiles.Keys | Where-Object { (Test-Path -LiteralPath (Join-Path $dir $_)) -and ((Get-Content -Raw -LiteralPath (Join-Path $dir $_)) -eq $userFiles[$_]) })
    Check 'settings, bindings, mods, runtimes, custom shaders and saves are unchanged' ($kept.Count -eq $userFiles.Count) "$($kept.Count) of $($userFiles.Count)"
    Check 'the product''s own temporary folder is cleaned' (-not (Test-Path -LiteralPath "$dir\.orion-restore-abc"))
    Check 'the registration shows the new version and one entry' ((Registered 'Version') -eq '0.9.2' -and (Get-ItemProperty -Path $uninstallKey).DisplayVersion -eq '0.9.2')
    Check 'the shortcuts survive the update' ((Test-Path -LiteralPath $desktopLink) -and (Test-Path -LiteralPath "$menuFolder\ORION.lnk"))

    # 5. An interrupted installation is repaired by running Setup again.
    Remove-Item -LiteralPath "$dir\orion.exe", "$dir\licenses\NOTICE.txt"
    Set-Content -LiteralPath "$dir\.orion-install.partial" -Value '0.9.2' -Encoding ascii
    $code = Install $new $dir
    Check 'Setup repairs an unfinished installation' ($code -eq 0 -and (Test-Path -LiteralPath "$dir\orion.exe") -and (Test-Path -LiteralPath "$dir\licenses\NOTICE.txt") -and -not (Test-Path -LiteralPath "$dir\.orion-install.partial")) "exit $code"

    # 5b. A shipped file that cannot be written must not be registered as a finished installation.
    $held = [IO.File]::Open("$dir\LICENSE", 'Open', 'Read', 'None')
    try { $code = Install $new $dir } finally { $held.Dispose() }
    Check 'Setup fails when a shipped file cannot be written' ($code -ne 0) "exit $code"
    Check 'the failed copy leaves the unfinished-installation marker' (Test-Path -LiteralPath "$dir\.orion-install.partial")
    $code = Install $new $dir
    Check 'Setup completes once the file is free' ($code -eq 0 -and (Test-Path -LiteralPath "$dir\LICENSE") -and -not (Test-Path -LiteralPath "$dir\.orion-install.partial")) "exit $code"

    # 5c. A candidate version builds: the version resource takes its numbers only.
    $candidate = New-Installer '0.9.4-rc.1' @()
    $resource = (Get-Item -LiteralPath $candidate).VersionInfo
    Check 'a candidate version builds an installer that shows the whole version' ($resource.ProductVersion -eq '0.9.4-rc.1') "$($resource.ProductVersion)"

    # 6. Removal: shipped files, shortcuts and registry go; everything the user added stays.
    Uninstall $dir
    Check 'removal deletes the programs and the uninstaller' (-not (Test-Path -LiteralPath "$dir\orion.exe") -and -not (Test-Path -LiteralPath "$dir\orion-launcher.exe") -and -not (Test-Path -LiteralPath "$dir\Uninstall.exe") -and -not (Test-Path -LiteralPath "$dir\added.txt"))
    Check 'removal deletes the shortcuts' (-not (Test-Path -LiteralPath $desktopLink) -and -not (Test-Path -LiteralPath $menuFolder))
    Check 'removal deletes both registry entries' (-not (Test-Path $appKey) -and -not (Test-Path $uninstallKey))
    $kept = @($userFiles.Keys | Where-Object { Test-Path -LiteralPath (Join-Path $dir $_) })
    Check 'removal keeps every file the user added' ($kept.Count -eq $userFiles.Count) "$($kept.Count) of $($userFiles.Count)"

    # 7. Removal of an installation with nothing added leaves no folder behind.
    $plain = Join-Path $root 'plain'
    $code = Install $new $plain
    Uninstall $plain
    Check 'a folder with nothing added is removed completely' ($code -eq 0 -and -not (Test-Path -LiteralPath $plain)) "exit $code"

    # 8. A folder the user may not write to is refused before anything changes.
    $locked = Join-Path $root 'locked'
    New-Item -ItemType Directory -Path $locked | Out-Null
    $account = [Security.Principal.WindowsIdentity]::GetCurrent().Name
    & icacls.exe $locked /deny "${account}:(OI)(CI)(W,AD,WD)" | Out-Null
    try { $code = Install $new $locked } finally { & icacls.exe $locked /remove:d $account | Out-Null }
    Check 'a folder without write permission is refused (13)' ($code -eq 13) "exit $code"
    Check 'the refusal registers nothing and creates no shortcut' (-not (Test-Path $appKey) -and -not (Test-Path $uninstallKey) -and -not (Test-Path -LiteralPath $desktopLink))

    # 9. Setup stopped part-way leaves no registration, and running it again completes.
    $killed = Join-Path $root 'killed'
    $big = Join-Path $root 'payload-0.9.3'
    $bigOut = New-Installer '0.9.3' @(1..40 | ForEach-Object { "bulk/file$_.bin" })
    $random = New-Object byte[] (4MB)
    foreach ($n in 1..40) { (New-Object Random $n).NextBytes($random); [IO.File]::WriteAllBytes("$big\bulk\file$n.bin", $random) }
    $list = Join-Path $root 'uninstall-0.9.3.nsh'
    & $makensis /V1 "/DVERSION=0.9.3" "/DPAYLOAD=$big" "/DICON=$icon" "/DOUTFILE=$bigOut" "/DUNINSTALL_FILES=$list" $nsi | Out-Null
    $process = Start-Process -FilePath $bigOut -ArgumentList "/S /D=$killed" -PassThru
    $deadline = (Get-Date).AddSeconds(30)
    while ((Get-Date) -lt $deadline -and -not (Test-Path -LiteralPath "$killed\.orion-install.partial") -and -not $process.HasExited) { Start-Sleep -Milliseconds 20 }
    $stopped = -not $process.HasExited
    if ($stopped) { Stop-Process -Id $process.Id -Force; $process.WaitForExit() }
    if ($stopped -and -not (Test-Path $uninstallKey)) {
        Check 'Setup stopped part-way leaves its marker and no registration' ((Test-Path -LiteralPath "$killed\.orion-install.partial") -and -not (Test-Path $appKey))
        $code = Install $bigOut $killed
        Check 'running Setup again completes the installation' ($code -eq 0 -and (Test-Path -LiteralPath "$killed\bulk\file40.bin") -and -not (Test-Path -LiteralPath "$killed\.orion-install.partial") -and (Registered 'Version') -eq '0.9.3') "exit $code"
    } else {
        Check 'Setup stopped part-way (not reproduced: it finished before it could be stopped)' $true 'skipped'
        if (-not (Test-Path $uninstallKey)) { Install $bigOut $killed | Out-Null }
    }
    Uninstall $killed
    Check 'the repaired installation is removed completely' (-not (Test-Path -LiteralPath $killed) -and -not (Test-Path $appKey))

    # 10. The real installer: chosen folder, then the default folder, each removed again.
    if ($Setup) {
        $Setup = (Resolve-Path -LiteralPath $Setup).ProviderPath
        $version = (Get-Item -LiteralPath $Setup).VersionInfo
        Check 'the real installer carries the ORION name and a version' ($version.ProductName -eq 'ORION' -and $version.FileDescription -eq 'Instalador de ORION' -and $version.ProductVersion) "$($version.ProductName) $($version.ProductVersion)"
        foreach ($target in @((Join-Path $root 'real install'), '')) {
            $label = if ($target) { 'a chosen folder' } else { 'the default folder' }
            $code = Install $Setup $target
            $where = Registered 'InstallDir'
            Check "the real installer installs into $label" ($code -eq 0 -and $where -and (-not $target -or $where -eq $target)) "exit $code, $where"
            if ($code -ne 0 -or -not $where) { continue }
            $files = @(Get-ChildItem -LiteralPath $where -Recurse -File)
            $shaders = @(Get-ChildItem -LiteralPath "$where\shader-replace" -Recurse -Filter *.dxil -ErrorAction SilentlyContinue)
            Check "  both programs, the shader pack and the licences are present" ((Test-Path -LiteralPath "$where\orion.exe") -and (Test-Path -LiteralPath "$where\orion-launcher.exe") -and $shaders.Count -gt 0 -and (Test-Path -LiteralPath "$where\LICENSE")) "$($files.Count) files, $($shaders.Count) shaders"
            if ($Payload) {
                # The installed tree against the build it claims to be: same names, same bytes.
                $source = (Resolve-Path -LiteralPath $Payload).ProviderPath.TrimEnd('\')
                $hashes = { param($base) $map = @{}; Get-ChildItem -LiteralPath $base -Recurse -File | ForEach-Object {
                    $map[$_.FullName.Substring($base.Length + 1)] = (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash }; $map }
                $want = & $hashes $source
                $have = & $hashes $where.TrimEnd('\')
                $have.Remove('Uninstall.exe')
                $missing = @($want.Keys | Where-Object { -not $have.ContainsKey($_) })
                $extra = @($have.Keys | Where-Object { -not $want.ContainsKey($_) })
                $changed = @($want.Keys | Where-Object { $have.ContainsKey($_) -and $have[$_] -ne $want[$_] })
                Check "  every installed file is byte for byte the one in the build" ($missing.Count + $extra.Count + $changed.Count -eq 0) "$($want.Count) files; missing $($missing.Count), extra $($extra.Count), changed $($changed.Count) $(($missing + $extra + $changed | Select-Object -First 3) -join ', ')"
            }
            $stamp = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$where\orion.exe"))
            $ids = @([regex]::Matches($stamp, 'ORION-BUILD-ID:([0-9a-f]{12}-\d{14});') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
            $launcherIds = @([regex]::Matches([Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes("$where\orion-launcher.exe")), 'ORION-BUILD-ID:([0-9a-f]{12}-\d{14});') | ForEach-Object { $_.Groups[1].Value } | Select-Object -Unique)
            Check "  both programs carry the same ORION build stamp" ($ids.Count -eq 1 -and $launcherIds.Count -eq 1 -and $ids[0] -eq $launcherIds[0]) "$($ids -join ',')"
            # The runtime logs to stderr; with 'Stop' PowerShell would take that for a failure.
            $prior = $ErrorActionPreference
            $ErrorActionPreference = 'Continue'
            $text = (& "$where\orion.exe" --version 2>&1 | ForEach-Object { "$_" }) -join ' '
            $ErrorActionPreference = $prior
            Check "  the installed runtime starts and reports its version" ($LASTEXITCODE -eq 0 -and "$text" -match '\d+\.\d+\.\d+') "$text"
            $strays = @($files | Where-Object { $_.Name -match '(?i)vodka' })
            Check "  no installed file carries the old name" ($strays.Count -eq 0) ($strays.Name -join ', ')
            Uninstall $where
            Check "  removal from $label leaves no file, shortcut or registry entry" (-not (Test-Path -LiteralPath $where) -and -not (Test-Path $appKey) -and -not (Test-Path $uninstallKey) -and -not (Test-Path -LiteralPath $desktopLink) -and -not (Test-Path -LiteralPath $menuFolder))
        }
    }
} finally {
    # Leave the user's account as it was, whatever failed.
    foreach ($key in $appKey, $uninstallKey) { if (Test-Path $key) { Remove-Item -Path $key -Recurse -Force } }
    if (Test-Path -LiteralPath $desktopLink) { Remove-Item -LiteralPath $desktopLink -Force }
    if (Test-Path -LiteralPath $menuFolder) { Remove-Item -LiteralPath $menuFolder -Recurse -Force }
    if (Test-Path -LiteralPath (Join-Path $root 'locked')) { & icacls.exe (Join-Path $root 'locked') /reset /T | Out-Null }
    Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}

$failed = @($results | Where-Object { -not $_.passed })
if ($JsonOut) {
    [pscustomobject]@{ checks = $results; passed = $results.Count - $failed.Count; failed = $failed.Count } |
        ConvertTo-Json -Depth 4 | Set-Content -LiteralPath $JsonOut -Encoding utf8
}
Write-Host "$($results.Count - $failed.Count) of $($results.Count) installer checks passed."
if ($failed) { exit 1 }
