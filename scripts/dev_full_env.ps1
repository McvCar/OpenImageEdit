# Load the full MSVC developer environment (INCLUDE/LIB/PATH) plus the
# project's Qt settings. Needed after `cargo clean` on this machine: the
# normal env.ps1 only sets Qt paths, so cc-rs cannot find system headers
# when lcms2-sys has to rebuild its C sources from scratch.
# CI does NOT need this script: msvc-dev-cmd already provides the same vars.
# ASCII-only on purpose (Windows PowerShell 5.1 reads .ps1 as GBK).
$vc = 'C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat'
if (-not (Test-Path $vc)) { throw "vcvars64.bat not found: $vc" }
$envText = cmd.exe /c "`"$vc`" && set" 2>$null
foreach ($line in $envText) {
    if ($line -match '^([^=]+)=(.*)$') {
        [Environment]::SetEnvironmentVariable($matches[1], $matches[2], 'Process')
    }
}
# reg.exe is blocked here, so vcvars cannot query the Windows SDK location.
# Discover the newest installed SDK from the filesystem instead.
$sdkRoot = 'C:\Program Files (x86)\Windows Kits\10'
$sdkLib = Get-ChildItem -LiteralPath (Join-Path $sdkRoot 'Lib') -Directory -ErrorAction SilentlyContinue |
    Sort-Object Name -Descending | Select-Object -First 1
if ($sdkLib) {
    $v = $sdkLib.Name
    $env:LIB = "$sdkRoot\Lib\$v\ucrt\x64;$sdkRoot\Lib\$v\um\x64;$env:LIB"
    $env:INCLUDE = "$sdkRoot\Include\$v\um;$sdkRoot\Include\$v\shared;$sdkRoot\Include\$v\ucrt;$env:INCLUDE"
    # cc-rs reads these when constructing INCLUDE for cl.exe. vcvars leaves
    # them empty because reg.exe is blocked in this sandbox.
    $env:WindowsSdkDir = "$sdkRoot\"
    $env:WindowsSDKVersion = "$v\"
    $env:UCRTVERSION = $v
}
. (Join-Path $PSScriptRoot 'env.ps1')
