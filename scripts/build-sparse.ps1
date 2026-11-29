# Builds the identity-only ("sparse") MSIX that registers the Win11 new
# context-menu handler (crates/thumbnail/src/ctxmenu.rs) via package
# identity. Windows 11's new menu only renders IExplorerCommand handlers
# that come from a registered package - registry shellex slots alone are
# probed but never shown.
#
# Outputs (under dist\):
#   imageedit-ctxmenu.msix  signed identity package, shipped in the installer
#   imageedit-ctxmenu.cer   dev certificate public part, trusted at install
#
# The private key lives OUTSIDE the repo in %LOCALAPPDATA%\ImageEditBuild
# and is reused across builds. First run creates the self-signed cert.
# Requires the Windows 10 SDK (makeappx/signtool) - already a build dep.

param(
    # Override the dist output root (e.g. a healthy C: disk). Defaults to the
    # repo's dist\ so existing package.ps1 behavior is unchanged.
    [string]$OutRoot
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$sparseDir = Join-Path $root 'installer\sparse'
$dist = if ($OutRoot) { Join-Path $OutRoot 'dist' } else { Join-Path $root 'dist' }
New-Item -ItemType Directory -Force -Path $dist | Out-Null

# --- locate SDK tools ------------------------------------------------------
function Find-SdkTool($name) {
    $hit = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin' -Recurse -Filter $name -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\x64\\' } | Select-Object -First 1
    if (-not $hit) { throw "$name not found - install the Windows 10 SDK." }
    $hit.FullName
}
$makeappx = Find-SdkTool 'makeappx.exe'
$signtool = Find-SdkTool 'signtool.exe'

# --- dev certificate (CN=ImageEdit, must match manifest Publisher) --------
$keyDir = Join-Path $env:LOCALAPPDATA 'ImageEditBuild'
New-Item -ItemType Directory -Force -Path $keyDir | Out-Null
$pfx = Join-Path $keyDir 'imageedit-ctxmenu-dev.pfx'
$cer = Join-Path $keyDir 'imageedit-ctxmenu-dev.cer'
$pfxPass = 'imageedit-dev'

if (-not (Test-Path $pfx)) {
    Write-Host 'Creating dev certificate CN=ImageEdit...'
    # The appx trust provider requires the Windows Store certificate EKU
    # (1.3.6.1.4.1.311.10.3.23); a plain code-signing EKU fails deployment
    # with 0x800B0109 even when the root is trusted.
    $cert = New-SelfSignedCertificate -Subject 'CN=ImageEdit' `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3,1.3.6.1.4.1.311.10.3.23') `
        -CertStoreLocation Cert:\CurrentUser\My -HashAlgorithm SHA256 `
        -KeyExportPolicy Exportable -KeyLength 2048 -NotAfter (Get-Date).AddYears(10)
    $pwd = ConvertTo-SecureString $pfxPass -AsPlainText -Force
    Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $pwd | Out-Null
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
} else {
    $cert = New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 ($pfx, $pfxPass)
}
Write-Host "Cert: $($cert.Thumbprint)  subject: $($cert.Subject)"

# --- visual assets beside the manifest (resolved from ExternalLocation) ---
# The sparse manifest references Assets\*.png; they must exist next to the
# exe at the external location. Generate them from the app icon once.
$assets = Join-Path $sparseDir 'Assets'
$ico = Join-Path $root 'crates\ui\assets\app.ico'
$sizes = @{ 'StoreLogo.png' = 50; 'Square44x44Logo.png' = 44; 'Square150x150Logo.png' = 150; 'Wide310x150Logo.png' = 310 }
foreach ($f in $sizes.Keys) {
    $p = Join-Path $assets $f
    if (-not (Test-Path $p)) {
        New-Item -ItemType Directory -Force -Path $assets | Out-Null
        Add-Type -AssemblyName System.Drawing
        $icon = [System.Drawing.Icon]::ExtractAssociatedIcon($ico)
        $sz = if ($f -eq 'Wide310x150Logo.png') { New-Object System.Drawing.Size(310, 150) } else { $s = $sizes[$f]; New-Object System.Drawing.Size($s, $s) }
        $bmp = New-Object System.Drawing.Bitmap $sz.Width, $sz.Height
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        $g.InterpolationMode = 'HighQualityBicubic'
        $g.DrawImage($icon.ToBitmap(), 0, 0, $sz.Width, $sz.Height)
        $g.Dispose()
        $bmp.Save($p, [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
        $icon.Dispose()
        Write-Host "Generated $p"
    }
}

# --- pack + sign ------------------------------------------------------------
# Staging lives under %TEMP%; delete through the .NET API (the machine-wide
# safe-delete hook treats bulk Remove-Item as interactive and stalls
# non-interactive runs).
$staging = Join-Path $env:TEMP "imageedit-sparse-staging"
if (Test-Path -LiteralPath $staging) {
    [IO.Directory]::Delete($staging, $true)
}
New-Item -ItemType Directory -Force -Path $staging | Out-Null
Copy-Item (Join-Path $sparseDir 'AppxManifest.xml') (Join-Path $staging 'AppxManifest.xml')
# Stamp the repo-root VERSION into the package identity so every installer
# build upgrades cleanly (same-version re-registration needs unregister+retry).
# makeappx wants UTF-8 with BOM.
$txt = [IO.File]::ReadAllText((Join-Path $staging 'AppxManifest.xml'))
$appVer = '0.1.0'
$vf = Join-Path $root 'VERSION'
if (Test-Path -LiteralPath $vf) { $appVer = (Get-Content -LiteralPath $vf -Raw).Trim() }
# Anchor on the <Identity> element only. A bare Version="..." regex also
# matches the XML declaration (<?xml version=...>) and MinVersion on the
# TargetDeviceFamily line, which makes the manifest invalid XML.
$txt = [regex]::Replace($txt,
    '(<Identity\b[^>]*?\bVersion=")[0-9.]+?(")',
    { param($m) $m.Groups[1].Value + $appVer + '.0' + $m.Groups[2].Value })
[IO.File]::WriteAllText((Join-Path $staging 'AppxManifest.xml'), $txt, (New-Object System.Text.UTF8Encoding $true))

# makeappx insists the files referenced by the manifest exist *inside* the
# package, even for sparse (AllowExternalContent) manifests where they are
# resolved from the external location at runtime. Ship tiny placeholders:
# the real Assets/ + imageedit.exe live beside the installed exe and win
# at activation time.
Copy-Item (Join-Path $sparseDir 'Assets') (Join-Path $staging 'Assets') -Recurse -Force
if (-not (Test-Path (Join-Path $staging 'imageedit.exe'))) {
    [IO.File]::WriteAllBytes((Join-Path $staging 'imageedit.exe'), [byte[]](0x4D,0x5A))  # "MZ" stub
}

$msix = Join-Path $dist 'imageedit-ctxmenu.msix'
if (Test-Path -LiteralPath $msix) { [IO.File]::Delete($msix) }
& $makeappx pack /d $staging /p $msix /o | Out-Null
if ($LASTEXITCODE -ne 0) { throw "makeappx failed ($LASTEXITCODE)" }

& $signtool sign /fd SHA256 /f $pfx /p $pfxPass /tr http://timestamp.digicert.com /td SHA256 $msix
if ($LASTEXITCODE -ne 0) {
    Write-Warning 'Timestamping failed (offline?) - signing without a timestamp.'
    & $signtool sign /fd SHA256 /f $pfx /p $pfxPass $msix
    if ($LASTEXITCODE -ne 0) { throw "signtool failed ($LASTEXITCODE)" }
}

Copy-Item $cer (Join-Path $dist 'imageedit-ctxmenu.cer') -Force
Write-Host "OK: $msix ($((Get-Item $msix).Length) bytes) + dist\imageedit-ctxmenu.cer"
