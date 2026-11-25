# Registers (or unregisters) the Win11 new-context-menu sparse package for
# the batch-rename handler. Runs per-user, no admin rights needed.
#
# Install-time flow (NSIS calls this after copying files):
#   1. Trust the bundled dev certificate (public part only) in the CurrentUser
#      root store so Windows accepts the signed identity package.
#   2. Add-AppxPackage -Path <msix> -ExternalLocation <install dir>.
#      Same-version re-registration (0x80073CFB) is resolved by unregister +
#      retry, mirroring the official sparse-package installer guidance.
#
# Uninstall: -Unregister removes the package (and, when -RemoveCert is given,
# the trusted cert we added).

[CmdletBinding()]
param(
    [string]$MsixPath,
    [string]$ExternalLocation,
    [string]$CerPath,
    [string]$PackageName = 'ImageEdit.ImageEdit',
    [switch]$Unregister,
    [switch]$RemoveCert
)
$ErrorActionPreference = 'Stop'

function Get-ImageEditCertThumbprint {
    (Get-ChildItem Cert:\CurrentUser\Root -ErrorAction SilentlyContinue |
        Where-Object { $_.Subject -eq 'CN=ImageEdit' } | Select-Object -First 1).Thumbprint
}

try {
    if ($Unregister) {
        Get-AppxPackage -Name $PackageName | Remove-AppxPackage -ErrorAction SilentlyContinue
        if ($RemoveCert) {
            $t = Get-ImageEditCertThumbprint
            if ($t) { certutil -delstore -user Root $t | Out-Null }
        }
        exit 0
    }

    if (-not $MsixPath -or -not $ExternalLocation) { throw 'MsixPath and ExternalLocation are required.' }

    # 1. Trust the signing certificate (public key only).
    # Empirically the Add-AppxPackage trust chain only honors
    # LocalMachine\Root (CurrentUser Root/TrustedPeople still give
    # 0x800B0109), so one elevated certutil run is required the first time.
    if ($CerPath -and (Test-Path $CerPath)) {
        $want = (New-Object System.Security.Cryptography.X509Certificates.X509Certificate2 $CerPath).Thumbprint
        $lmHave = (Get-ChildItem Cert:\LocalMachine\Root -ErrorAction SilentlyContinue |
            Where-Object { $_.Subject -eq 'CN=ImageEdit' } | Select-Object -First 1).Thumbprint
        if ($lmHave -ne $want) {
            $isAdmin = (New-Object Security.Principal.WindowsPrincipal (
                [Security.Principal.WindowsIdentity]::GetCurrent())
            ).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
            if ($isAdmin) {
                certutil -addstore Root $CerPath | Out-Null
            } else {
                # One-time UAC prompt; declining is fatal for the new menu.
                $ps = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
                try {
                    Start-Process -FilePath $ps -Verb RunAs -Wait -ArgumentList @(
                        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command',
                        "certutil -addstore Root `"$CerPath`"")
                } catch {
                    Write-Error 'Certificate trust declined (UAC cancelled). Win11 new-style menu will not appear until the CN=ImageEdit cert is in LocalMachine\Root.'
                    exit 1
                }
            }
            $lmHave = (Get-ChildItem Cert:\LocalMachine\Root -ErrorAction SilentlyContinue |
                Where-Object { $_.Subject -eq 'CN=ImageEdit' } | Select-Object -First 1).Thumbprint
            if ($lmHave -ne $want) { throw 'certutil -addstore Root did not take effect.' }
        }
        # Per-user copies as well: harmless, and honored on some builds.
        $cuHave = Get-ImageEditCertThumbprint
        if ($cuHave -ne $want) {
            # certutil: no security UI prompt (Import-Certificate pops one
            # that fails in non-interactive/installer contexts).
            certutil -addstore -user Root $CerPath 2>&1 | Out-Null
            certutil -addstore -user TrustedPeople $CerPath 2>&1 | Out-Null
        }
    }

    # 2. Register the identity package against the install directory.
    try {
        Add-AppxPackage -Path $MsixPath -ExternalLocation $ExternalLocation -ErrorAction Stop
    } catch {
        # Same version already registered: replace it. Any other failure must
        # NOT unregister a working prior package, so re-throw.
        if ($_.Exception.HResult -ne [int]0x80073CFB) { throw }
        Get-AppxPackage -Name $PackageName | Remove-AppxPackage -ErrorAction SilentlyContinue
        Add-AppxPackage -Path $MsixPath -ExternalLocation $ExternalLocation -ErrorAction Stop
    }
    Write-Host "Sparse package registered for $PackageName."
} catch {
    Write-Error $_
    exit 1
}
