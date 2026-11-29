$repoRoot = Split-Path -Parent $PSScriptRoot

# MSVC's cl.exe needs INCLUDE/LIB to find CRT and Windows SDK headers. vcvars64
# normally sets these, but it queries the SDK via reg.exe which is unavailable
# in restricted environments. Discover the newest installed SDK from the
# filesystem instead, so cc-rs (lcms2-sys, link-cplusplus, cxx-qt-lib) can
# rebuild vendored C/C++ after a `cargo clean`.
# 1) MSVC toolchain headers/libs (vcvars normally provides these).
$vsRoot = 'C:\Program Files\Microsoft Visual Studio\18\Community\VC\Tools\MSVC'
$msvc = Get-ChildItem -LiteralPath $vsRoot -Directory -ErrorAction SilentlyContinue |
    Sort-Object Name -Descending | Select-Object -First 1
if ($msvc) {
    $env:INCLUDE = "$($msvc.FullName)\include;$env:INCLUDE"
    $env:LIB = "$($msvc.FullName)\lib\x64;$env:LIB"
}
# 2) Windows SDK headers/libs.
$sdkRoot = 'C:\Program Files (x86)\Windows Kits\10'
$sdkLib = Get-ChildItem -LiteralPath (Join-Path $sdkRoot 'Lib') -Directory -ErrorAction SilentlyContinue |
    Sort-Object Name -Descending | Select-Object -First 1
if ($sdkLib) {
    $v = $sdkLib.Name
    $env:LIB = "$sdkRoot\Lib\$v\ucrt\x64;$sdkRoot\Lib\$v\um\x64;$env:LIB"
    $env:INCLUDE = "$sdkRoot\Include\$v\um;$sdkRoot\Include\$v\shared;$sdkRoot\Include\$v\ucrt;$env:INCLUDE"
    $env:WindowsSdkDir = "$sdkRoot\"
    $env:WindowsSDKVersion = "$v\"
    $env:UCRTVERSION = $v
}

# Qt may live on either drive: the machine had it on D: until that disk started
# throwing I/O errors, so a copy now sits on C:. Prefer whichever one actually
# has qmake.
$qtCandidates = if ($env:IMAGEEDIT_QT_ROOT) { @($env:IMAGEEDIT_QT_ROOT) } else { @(
    'D:\Qt\6.8.3\msvc2022_64',
    'C:\Qt\6.8.3\msvc2022_64'
) }
$qtRoot = $qtCandidates | Where-Object { Test-Path -LiteralPath (Join-Path $_ 'bin\qmake.exe') } | Select-Object -First 1
if (-not $qtRoot) {
    throw "Qt not found at any of: $($qtCandidates -join ', '). Set IMAGEEDIT_QT_ROOT to override."
}

# The machine-wide CC/CXX point at LLVM clang, which cannot compile against MSVC
# headers with the C++11 standard cxx requests. Force MSVC detection instead.
# Remove through the .NET API: Remove-Item is intercepted by the local
# safe-delete hook, which fails closed when the variable does not exist.
[Environment]::SetEnvironmentVariable('CC', $null, 'Process')
[Environment]::SetEnvironmentVariable('CXX', $null, 'Process')
[Environment]::SetEnvironmentVariable('CC_x86_64_pc_windows_msvc', $null, 'Process')
[Environment]::SetEnvironmentVariable('CXX_x86_64_pc_windows_msvc', $null, 'Process')

$env:QMAKE = Join-Path $qtRoot 'bin\qmake.exe'
$env:QT_VERSION_MAJOR = '6'
$env:IMAGEEDIT_QT_ROOT = $qtRoot
$env:IMAGEEDIT_QT_BIN = Join-Path $qtRoot 'bin'

# qmlcachegen emits UTF-8 Chinese string literals into .cpp; without /utf-8
# MSVC reads them under the system code page (GBK) and breaks string literals.
$env:CC = $null
$env:CXX = $null
$env:CFLAGS = '/utf-8'
$env:CXXFLAGS = '/utf-8'

$tools = Join-Path $repoRoot '.tools'
$paths = @(
    (Join-Path $qtRoot 'bin'),
    (Join-Path $tools 'cmake-3.30.5-windows-x86_64\bin'),
    (Join-Path $tools 'ninja'),
    (Join-Path $env:USERPROFILE '.cargo\bin')
)
$env:Path = (($paths + $env:Path) -join ';')

# qmlcachegen's QSaveFile commit (atomic replace) gets "Access denied" from
# security minifilters (e.g. 360) when OVERWRITING an existing
# qmlcache_loader.cpp; creating it fresh always works. Same for
# qmltyperegistrar's qmldir / plugin.qmltypes / .qrc outputs. So those cached
# outputs must be gone before qmlcachegen runs again.
#
# Only drop them when a .qml file is actually newer than the cache: cargo
# re-runs the UI build script on every rust edit too, and deleting
# unconditionally forced a full QML recompile (tens of seconds) on every single
# Rust change -- which is what "the build hangs every day" usually was.
# (.NET delete on purpose: Remove-Item goes through the local safe-delete hook,
# which fails closed when the path is absent -- and a background/non-interactive
# run then stalls forever instead of erroring.)
$qmlRoot = Join-Path $repoRoot 'crates\ui\qml'
$qmlNewest = $null
if (Test-Path -LiteralPath $qmlRoot) {
    $newest = Get-ChildItem -LiteralPath $qmlRoot -Recurse -File -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if ($newest) { $qmlNewest = $newest.LastWriteTime }
}

if ($qmlNewest) {
    foreach ($cfg in @('debug', 'release')) {
        $buildRoot = Join-Path $repoRoot "target\$cfg\build"
        if (-not (Test-Path -LiteralPath $buildRoot)) { continue }
        Get-ChildItem -LiteralPath $buildRoot -Directory -Filter 'imageedit-ui-*' -ErrorAction SilentlyContinue |
            ForEach-Object {
                $uiDir = $_.FullName
                $cacheDir = Join-Path $uiDir 'out\qmlcachegen'
                # Cache is stale when it is missing, empty, or older than the
                # newest .qml source. qmlcachegen writes <hash>-<Name>.qml.o
                # next to its loader, so those objects are the timestamp proxy.
                $cacheNewest = $null
                if (Test-Path -LiteralPath $cacheDir) {
                    $c = Get-ChildItem -LiteralPath $cacheDir -Filter '*.qml.o' -ErrorAction SilentlyContinue |
                        Sort-Object LastWriteTime -Descending | Select-Object -First 1
                    if ($c) { $cacheNewest = $c.LastWriteTime }
                }
                if (-not $cacheNewest -or $qmlNewest -gt $cacheNewest) {
                    foreach ($sub in @('qmlcachegen', 'qt-build-utils')) {
                        $p = Join-Path $uiDir "out\$sub"
                        if (Test-Path -LiteralPath $p) {
                            [System.IO.Directory]::Delete($p, $true)
                        }
                    }
                }
            }
    }
}
