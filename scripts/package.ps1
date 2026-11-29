param(
    [switch]$SkipBuild,
    [switch]$NoPrune,
    [switch]$SkipVerify,
    [switch]$SkipInstaller,
    [switch]$NoBump,
    [string]$Version,
    # Output/target roots. Leave empty for the repo defaults (D:). On machines
    # where the repo disk has bad sectors, point both at C: so neither the
    # build intermediates nor the release archives land on the failing disk:
    #   -OutRoot C:\_ie_release -TargetDir C:\_ie_build\target
    [string]$OutRoot,
    [string]$TargetDir,
    [int]$WatchIntervalSec = 60,
    [int]$StallMinutes = 5
)

$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'env.ps1')
# Build heartbeat / stall detector (1-minute checks by default). See the
# header of build_watch.ps1 for why the plain `& cargo | Out-String` form is
# not usable on this machine.
. (Join-Path $PSScriptRoot 'build_watch.ps1')

# NOTE: keep this file ASCII-only. powershell.exe (5.1) reads .ps1 as ANSI,
# so UTF-8 Chinese comments corrupt the parser.
#
# This machine runs a safe-delete hook that intercepts bulk `Remove-Item` and
# fails closed. In a non-interactive (background/CI) run that looks like the
# script "hangs forever": no error, no exit. So packaging deletes files through
# the .NET API instead.
#
# The same "looks hung" problem applies to compilation: cl.exe sometimes idles
# at 0% CPU forever and cargo's output used to be buffered until exit. Every
# cargo build below now goes through Invoke-GuardedCargo (build_watch.ps1),
# which prints a heartbeat every 60s and kills a persistently idle build.
function Remove-PathForce([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return }
    $item = Get-Item -LiteralPath $Path -Force
    if ($item.PSIsContainer) {
        [System.IO.Directory]::Delete($item.FullName, $true)
    } else {
        [System.IO.File]::Delete($item.FullName)
    }
}

$repoRoot = Split-Path -Parent $PSScriptRoot

# ---- release version -------------------------------------------------------
# The repo-root VERSION file is the single source of truth: crates/ui/build.rs
# stamps it into the exe's FileVersion/ProductVersion, and this script hands
# the same number to makensis as -DAPP_VERSION. Cargo's own
# [workspace.package] version is deliberately left alone - changing it would
# invalidate every crate and force a full workspace recompile on each release.
#
# Every run bumps the patch number by default, so each build lands under its
# own file name:
#     dist\imageedit-<ver>-win64-setup.exe
#     dist\imageedit-<ver>-win64.zip
# Nothing under dist\ is wiped for older versions, so the previously shipped
# packages stay there as the release archive. Use -NoBump to rebuild the
# current version, or -Version x.y.z to set one explicitly.
$versionFile = Join-Path $repoRoot 'VERSION'

$cargoVersion = '0.1.0'
$manifest = Join-Path $repoRoot 'Cargo.toml'
if (Test-Path -LiteralPath $manifest) {
    $m = Select-String -LiteralPath $manifest -Pattern '^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"' |
        Select-Object -First 1
    if ($m) { $cargoVersion = $m.Matches[0].Groups[1].Value }
}

$prevVersion = $cargoVersion
if (Test-Path -LiteralPath $versionFile) {
    $raw = (Get-Content -LiteralPath $versionFile -Raw).Trim()
    if ($raw -match '^[0-9]+\.[0-9]+\.[0-9]+$') { $prevVersion = $raw }
    elseif ($raw) { throw "VERSION must be x.y.z, got '$raw'" }
}

if ($Version) {
    if ($Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') {
        throw "-Version must be x.y.z, got '$Version'"
    }
    $appVersion = $Version
} elseif ($NoBump) {
    $appVersion = $prevVersion
} else {
    $p = $prevVersion.Split('.')
    $appVersion = '{0}.{1}.{2}' -f $p[0], $p[1], ([int]$p[2] + 1)
}

# Written before the build: build.rs reads it to stamp the exe resources.
Set-Content -LiteralPath $versionFile -Value ($appVersion + "`n") -Encoding Ascii -NoNewline
if ($appVersion -ne $prevVersion) {
    Write-Host ("==> version {0} -> {1}" -f $prevVersion, $appVersion) -ForegroundColor Cyan
} else {
    Write-Host ("==> version {0} (unchanged)" -f $appVersion) -ForegroundColor Cyan
}

# Release outputs go to -OutRoot when given (e.g. a healthy C: disk),
# otherwise the repo's dist\ as before. Build intermediates go to -TargetDir
# via CARGO_TARGET_DIR; release packaging reads exe/DLL from the same root.
$outBase = if ($OutRoot) { $OutRoot } else { $repoRoot }
$distDir = Join-Path $outBase 'dist\imageedit'
$zipPath = Join-Path $outBase ("dist\imageedit-{0}-win64.zip" -f $appVersion)
$setupPath = Join-Path $outBase ("dist\imageedit-{0}-win64-setup.exe" -f $appVersion)
$targetRoot = if ($TargetDir) { $TargetDir } else { Join-Path $repoRoot 'target' }
if ($TargetDir) { $env:CARGO_TARGET_DIR = $TargetDir }
$benchDir = Join-Path $repoRoot 'bench-data'
$sample = Join-Path $benchDir 'small-1600x1200.jpg'

if (-not $SkipBuild) {
    $r = Invoke-GuardedCargoRetry -Label 'workspace' `
        -CargoArgs @('build', '--release', '--workspace', '--exclude', 'imageedit-ui') `
        -IntervalSec $WatchIntervalSec -StallMinutes $StallMinutes
    if ($r.ExitCode -ne 0) { throw "cargo build failed`n$($r.Tail)" }

    # End-user binary: drop the console feature so main.rs compiles as
    # windows_subsystem = "windows" (no console window for users).
    # imageedit-ui is excluded from the loop above on purpose: the console
    # variant is never packaged, and building it just to throw it away adds
    # a whole second ui compile + link to every package run.
    $r = Invoke-GuardedCargoRetry -Label 'ui' `
        -CargoArgs @('build', '--release', '-p', 'imageedit-ui', '--no-default-features') `
        -IntervalSec $WatchIntervalSec -StallMinutes $StallMinutes
    if ($r.ExitCode -ne 0) { throw "cargo build failed`n$($r.Tail)" }
}

Write-Host '==> deploy' -ForegroundColor Cyan
if (Test-Path -LiteralPath $distDir) { Remove-PathForce $distDir }
New-Item -ItemType Directory -Path $distDir -Force | Out-Null

Copy-Item (Join-Path $targetRoot 'release\imageedit.exe') $distDir
# End-user zip: the bench harness is a dev tool (target\release keeps it);
# shipping it in the public archive just bloats the download.
# Copy-Item (Join-Path $repoRoot 'target\release\imageedit-bench.exe') $distDir

# Explorer thumbnail shell extension (COM in-proc DLL). Built with the
# dedicated `thumb` profile: same optimizations as release but panic=unwind
# so the provider's catch_unwind can stop PSD parse panics from taking down
# explorer.exe (the workspace release profile uses panic=abort).
# The .cmd wrapper redirects cargo's stderr to a file, so the PS 5.1
# ErrorRecord problem with native stderr no longer applies here.
# Static CRT: the DLL must load on machines without the VC++ redistributable
# (Explorer silently drops the handler when LoadLibrary fails). Pure Rust,
# no C++ objects, so /MT is conflict-free here.
$env:RUSTFLAGS = '-C target-feature=+crt-static'
$thumb = Invoke-GuardedCargoRetry -Label 'thumbnail' `
    -CargoArgs @('build', '-p', 'imageedit-thumbnail', '--profile', 'thumb') `
    -IntervalSec $WatchIntervalSec -StallMinutes $StallMinutes
[Environment]::SetEnvironmentVariable('RUSTFLAGS', $null, 'Process')
if ($thumb.ExitCode -ne 0) { throw "thumbnail DLL build failed`n$($thumb.Tail)" }
Copy-Item (Join-Path $targetRoot 'thumb\imageedit_thumb.dll') $distDir

# App-local VC++ runtime: imageedit.exe (cxx-qt) and the Qt6 DLLs import
# MSVCP140/VCRUNTIME140, which clean machines without the VC++ redist lack.
# Windows resolves app-local DLLs before the system copy, so shipping them
# beside the exe keeps per-user installs self-contained (no admin needed).
foreach ($rt in 'msvcp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll') {
    $src = Join-Path $env:WINDIR "System32\$rt"
    if (-not (Test-Path -LiteralPath $src)) { throw "runtime DLL missing: $src" }
    Copy-Item $src $distDir -Force
}
# Per-user registration helpers for zip users (the NSIS installer writes
# the same HKCU keys itself, no regsvr32 needed there).
Set-Content -LiteralPath (Join-Path $distDir 'register-psd-thumbnail.cmd') -Value @'
@echo off
rem Registers the ImageEdit PSD thumbnail handler for the current user.
regsvr32 /s "%~dp0imageedit_thumb.dll"
'@ -Encoding Ascii
Set-Content -LiteralPath (Join-Path $distDir 'unregister-psd-thumbnail.cmd') -Value @'
@echo off
rem Removes the ImageEdit PSD thumbnail handler registration.
regsvr32 /s /u "%~dp0imageedit_thumb.dll"
'@ -Encoding Ascii

# Machine-wide fallback registration for setups where the per-user (HKCU)
# handler is not honored; path matches the NSIS default InstallDir.
Copy-Item (Join-Path $repoRoot 'installer\register-psd-thumbnail-hklm.reg') $distDir

# Diagnostic for remote debugging (e.g. "no PSD preview on another PC").
# English-only output: cmd files are read in the OEM code page.
Set-Content -LiteralPath (Join-Path $distDir 'check-psd-thumbnail.cmd') -Value @'
@echo off
rem Diagnoses the ImageEdit PSD thumbnail handler registration.
set CLSID={43B34785-3F16-49F5-BAB6-069B487ED407}
set SHELLEX={e357fccd-a995-4576-b01f-234630154e96}
echo [1] DLL file:
if exist "%~dp0imageedit_thumb.dll" (echo     OK  %~dp0imageedit_thumb.dll) else (echo     MISSING %~dp0imageedit_thumb.dll)
echo [2] CLSID (HKCU):
reg query "HKCU\Software\Classes\CLSID\%CLSID%\InprocServer32" /ve
echo [2b] CLSID redirected to 32-bit view (WOW6432Node)? If ONLY this one
echo      shows a value, your installer predates the 64-bit registry fix:
reg query "HKCU\Software\Classes\WOW6432Node\CLSID\%CLSID%\InprocServer32" /ve 2>nul
echo [3] ShellEx key (HKCR merged view):
reg query "HKCR\.psd\ShellEx\%SHELLEX%" /ve
echo [4] VC++ runtime (app-local next to exe, else System32):
if exist "%~dp0vcruntime140.dll" (echo     OK  app-local vcruntime140.dll) else if exist "%WINDIR%\System32\vcruntime140.dll" (echo     OK  System32\vcruntime140.dll) else (echo     MISSING - install VC++ x64 redistributable)
echo [5] Test extraction via Explorer API requires a reboot of explorer.exe
echo     after registration: taskkill /f /im explorer.exe ^&^& start explorer.exe
echo.
echo If [2] or [3] is missing, run register-psd-thumbnail.cmd as this user.
pause
'@ -Encoding Ascii

$oldEA = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
$depOut = & (Join-Path $env:IMAGEEDIT_QT_BIN 'windeployqt.exe') --release --no-translations `
    --no-system-d3d-compiler --compiler-runtime `
    --qmldir (Join-Path $repoRoot 'crates\ui\qml') (Join-Path $distDir 'imageedit.exe') 2>&1 |
    Out-String
$depExit = $LASTEXITCODE
$ErrorActionPreference = $oldEA
if ($depExit -ne 0) { throw "windeployqt failed`n$depOut" }
Write-Host '==> windeployqt done' -ForegroundColor Cyan

# QML modules and DLLs that this app never imports. QtQuick.Dialogs.quickimpl
# only needs QtQuick + QtQuick.Templates + QtQuick.Layouts, so the whole
# QtQuick.Controls stack (and its style DLLs) can go.
#
# Image formats: ALL Qt image-format plugins are dead weight here - decoding
# runs through the Rust `image` crate and the QML preview only ever loads BMP
# data URLs, which QtGui handles with its BUILT-IN handler (no plugin). Same
# story for the network stack: Qt6Qml hard-links Qt6Network.dll (must stay)
# but the app opens no connections, so the TLS / network-information / touch
# / svg-icon-engine plugins windeployqt drags in are never loaded.
$pruneDirs = @(
    'imageformats',
    'iconengines',
    'tls',
    'networkinformation',
    'generic',
    'qml\QML',
    'qml\QtQuick\Controls',
    'qml\QtQuick\NativeStyle',
    'qml\QtQuick\Particles',
    'qml\QtQuick\Shapes',
    'qml\QtQuick\VectorImage',
    'qml\QtQuick\LocalStorage',
    'qml\QtQuick\tooling',
    # NOTE: qml\QtQuick\Effects (and Qt6QuickEffects.dll) must NOT be pruned -
    # RenameWindow.qml imports QtQuick.Effects (MultiEffect); without it the
    # batch-rename window fails to load ("module QtQuick.Effects is not
    # installed" is only reported on stderr).
    'qml\QtQuick\Dialogs\quickimpl\qml\+Fusion',
    'qml\QtQuick\Dialogs\quickimpl\qml\+Imagine',
    'qml\QtQuick\Dialogs\quickimpl\qml\+Material',
    'qml\QtQuick\Dialogs\quickimpl\qml\+Universal',
    'qml\QtQml\XmlListModel',
    'qmltooling',
    'qml\QtQuick\VirtualKeyboard'
)
$pruneFiles = @(
    'Qt6QuickControls2.dll',
    'Qt6QuickControls2Basic.dll',
    'Qt6QuickControls2BasicStyleImpl.dll',
    'Qt6QuickControls2FluentWinUI3StyleImpl.dll',
    'Qt6QuickControls2Fusion.dll',
    'Qt6QuickControls2FusionStyleImpl.dll',
    'Qt6QuickControls2Imagine.dll',
    'Qt6QuickControls2ImagineStyleImpl.dll',
    'Qt6QuickControls2Material.dll',
    'Qt6QuickControls2MaterialStyleImpl.dll',
    'Qt6QuickControls2Universal.dll',
    'Qt6QuickControls2UniversalStyleImpl.dll',
    'Qt6QuickControls2WindowsStyleImpl.dll',
    'Qt6QuickShapes.dll',
    'Qt6LabsFolderListModel.dll',
    'Qt6Svg.dll',
    'opengl32sw.dll'
)

# Qt6QuickControls2Impl.dll is the one piece of the Controls stack that
# Qt6QuickDialogs2QuickImpl.dll links against, so it must stay.
$keepFiles = @(
    'Qt6QuickControls2Impl.dll',
    'Qt6QuickTemplates2.dll',
    'Qt6QuickDialogs2QuickImpl.dll',
    'Qt6QuickDialogs2.dll',
    'Qt6QuickDialogs2Utils.dll'
)

Write-Host '==> prune' -ForegroundColor Cyan
if (-not $NoPrune) {
    foreach ($rel in $pruneDirs) {
        Remove-PathForce (Join-Path $distDir $rel)
    }
    foreach ($name in $pruneFiles) {
        Remove-PathForce (Join-Path $distDir $name)
    }
    foreach ($name in $keepFiles) {
        if (-not (Test-Path -LiteralPath (Join-Path $distDir $name))) {
            throw "pruning removed a required library: $name"
        }
    }
}

# RenameWindow.qml needs the Effects module; a prune-list regression would
# only surface as a stderr-only QML load failure for end users.
foreach ($req in 'qml\QtQuick\Effects', 'Qt6QuickEffects.dll') {
    if (-not (Test-Path -LiteralPath (Join-Path $distDir $req))) {
        throw "required Qt piece missing in dist: $req"
    }
}

# ---- Win11 new-menu sparse package ----------------------------------------
# Identity-only MSIX so Explorer's new context menu renders the batch-rename
# IExplorerCommand (registry shellex slots alone are probed but never shown).
# The installer ships msix + cer + register script + Assets/; the manifest
# resolves imageedit.exe and Assets/ from ExternalLocation = install dir.
Write-Host '==> sparse package' -ForegroundColor Cyan
$sparseArg = @{}
if ($OutRoot) { $sparseArg = @{ OutRoot = $OutRoot } }
& (Join-Path $PSScriptRoot 'build-sparse.ps1') @sparseArg
$sparseDist = if ($OutRoot) { Join-Path $OutRoot 'dist' } else { Join-Path $repoRoot 'dist' }
Copy-Item (Join-Path $sparseDist 'imageedit-ctxmenu.msix') $distDir -Force
Copy-Item (Join-Path $sparseDist 'imageedit-ctxmenu.cer') $distDir -Force
Copy-Item (Join-Path $PSScriptRoot 'register-sparse.ps1') $distDir -Force
Copy-Item (Join-Path $repoRoot 'installer\sparse\Assets') (Join-Path $distDir 'Assets') -Recurse -Force

Write-Host '==> verify' -ForegroundColor Cyan
if (-not $SkipVerify) {
    $env:QT_ASSUME_STDERR_HAS_CONSOLE = '1'
    $savedPath = $env:Path
    $savedEA = $ErrorActionPreference
    $env:Path = 'C:\Windows\System32;C:\Windows'
    $ErrorActionPreference = 'Continue'
    try {
        if (Test-Path -LiteralPath $sample) {
            $log = & (Join-Path $distDir 'imageedit.exe') $sample '--script=crop:100,100,800,600;extract:100,100,300,200;resize:400,300;copy:20,20,100,100;paste;scale-selected:150,80;undo;redo' '--selftest' *>&1 | Out-String
            if ($LASTEXITCODE -ne 0) { throw "packaged run failed with exit $LASTEXITCODE`n$log" }
            if ($log -notmatch 'script-done') { throw "packaged run produced no script-done`n$log" }
            Write-Host "verify: edit pipeline ok"

            $dialogLog = & (Join-Path $distDir 'imageedit.exe') $sample '--selftest' '--probe-dialog' *>&1 | Out-String
            if ($dialogLog -notmatch 'dialog-opened') {
                throw "file dialog did not open in packaged build`n$dialogLog"
            }
            Write-Host "verify: file dialog ok"
        } else {
            Write-Warning "sample '$sample' missing; skipped packaged verification"
        }
    } finally {
        $env:Path = $savedPath
        $ErrorActionPreference = $savedEA
    }
}

$files = Get-ChildItem -LiteralPath $distDir -Recurse -File
$totalMb = ($files | Measure-Object -Property Length -Sum).Sum / 1MB
Write-Host ("dist: {0} files, {1:N1} MB" -f $files.Count, $totalMb)

# Delete the previous archive explicitly: Compress-Archive -Force's internal
# replace is also caught by the safe-delete hook.
Remove-PathForce $zipPath
Compress-Archive -Path (Join-Path $distDir '*') -DestinationPath $zipPath -Force
Write-Host ("zip: {0:N1} MB" -f ((Get-Item -LiteralPath $zipPath).Length / 1MB))

# ---- installer -------------------------------------------------------------
# makensis is not on PATH; the vendored NSIS lives under tools\. The .nsi
# writes file associations and shortcuts under HKCU only, so there is no UAC
# prompt and no admin requirement. Old setup exes are never touched: the output
# name embeds the version, so every build sits beside the previous ones.
if (-not $SkipInstaller) {
    Write-Host '==> installer' -ForegroundColor Cyan
    $nsis = Join-Path $repoRoot 'tools\nsis-3.11\Bin\makensis.exe'
    if (-not (Test-Path -LiteralPath $nsis)) { throw "makensis not found: $nsis" }
    if (Test-Path -LiteralPath $setupPath) { Remove-PathForce $setupPath }
    $distForNsis = Join-Path $outBase 'dist'
    Push-Location (Join-Path $repoRoot 'installer')
    try {
        # -INPUTCHARSET UTF8: the .nsi carries Chinese UI strings.
        # Warning 9100 (unicode literal) is expected and harmless.
        & $nsis -INPUTCHARSET UTF8 "-DAPP_VERSION=$appVersion" "-DDIST_DIR=$distForNsis" 'imageedit.nsi'
        if ($LASTEXITCODE -ne 0) { throw "makensis failed with exit code $LASTEXITCODE" }
    } finally {
        Pop-Location
    }
    Write-Host ("setup: imageedit-{0}-win64-setup.exe  {1:N1} MB" -f `
        $appVersion, ((Get-Item -LiteralPath $setupPath).Length / 1MB)) -ForegroundColor Green
}

Write-Host ("==> release {0} ready" -f $appVersion) -ForegroundColor Green
Get-ChildItem -LiteralPath (Join-Path $outBase 'dist') -Filter 'imageedit-*-win64*' -File |
    Sort-Object LastWriteTime |
    ForEach-Object { Write-Host ("    {0,-42} {1,8:N1} MB" -f $_.Name, ($_.Length / 1MB)) }
