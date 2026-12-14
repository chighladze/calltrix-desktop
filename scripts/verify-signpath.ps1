#Requires -Version 7.0
param(
    [Parameter(Mandatory)]
    [ValidateSet('Apps', 'Bundle', 'Packages')]
    [string]$Stage
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-CalltrixSignature($Signature, $Metadata, [string]$Version, [string]$Fingerprint) {
    if ($Signature.Status -ne 'Valid' -or $Signature.SignatureType -ne 'Authenticode' -or
        $null -eq $Signature.SignerCertificate -or $null -eq $Signature.TimeStamperCertificate) {
        throw 'Expected a valid, timestamped, embedded Authenticode signature.'
    }
    $leaf = $Signature.SignerCertificate.GetCertHashString([Security.Cryptography.HashAlgorithmName]::SHA256)
    if (-not [string]::Equals($leaf, $Fingerprint, [StringComparison]::OrdinalIgnoreCase)) {
        throw 'The signing certificate does not match the approved SHA-256 fingerprint.'
    }
    Assert-CalltrixProduct $Metadata $Version
}

function Assert-CalltrixProduct($Metadata, [string]$Version) {
    if (-not [string]::Equals($Metadata.ProductName, 'Calltrix', [StringComparison]::Ordinal) -or
        -not [string]::Equals($Metadata.ProductVersion, $Version, [StringComparison]::Ordinal)) {
        throw 'The product name or version does not match this build.'
    }
}

function Assert-CalltrixVariant([byte[]]$Contents, [bool]$IsPortable) {
    # Tauri replaces UNK with NSS during NSIS bundling. Both builds can contain NSS constants.
    $binary = [Text.Encoding]::ASCII.GetString($Contents)
    if ($binary.Contains('__TAURI_BUNDLE_TYPE_VAR_UNK') -ne $IsPortable -or
        (-not $IsPortable -and -not $binary.Contains('__TAURI_BUNDLE_TYPE_VAR_NSS'))) {
        throw 'Unexpected Tauri bundle marker for this application variant.'
    }
}

function Assert-CalltrixInstallerPayload([string]$Installer, [string]$Application) {
    # Hash the raw pipe. A PowerShell text pipeline would corrupt the PE bytes.
    $process = [Diagnostics.Process]::new()
    $process.StartInfo = [Diagnostics.ProcessStartInfo]::new('C:/Program Files/7-Zip/7z.exe')
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.CreateNoWindow = $true
    $process.StartInfo.RedirectStandardOutput = $true
    foreach ($argument in @('x', '-tNsis', '-so', '-ir!calltrix.exe', '--', $Installer)) {
        $process.StartInfo.ArgumentList.Add($argument)
    }
    try {
        if (-not $process.Start()) { throw 'Unable to start 7-Zip.' }
        $embedded = Get-FileHash -InputStream $process.StandardOutput.BaseStream -Algorithm SHA256
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw '7-Zip could not inspect the NSIS installer.' }
        $original = Get-FileHash -LiteralPath $Application -Algorithm SHA256
        if ($embedded.Hash -cne $original.Hash) {
            throw 'The NSIS payload differs from the signed application.'
        }
    } finally {
        $process.Dispose()
    }
}

$approved = $env:SIGNPATH_CERT_SHA256
if (-not $IsWindows) { throw 'SignPath verification requires Windows.' }
if ($approved -cnotmatch '\A[0-9a-fA-F]{64}\z') {
    throw 'Set SIGNPATH_CERT_SHA256 to the approved leaf certificate SHA-256 fingerprint.'
}
$version = (Get-Content -LiteralPath 'package.json' -Raw | ConvertFrom-Json).version
if ($version -isnot [string] -or $version -cnotmatch '\A(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}\z') {
    throw 'Expected a canonical X.Y.Z application version.'
}
$installed = 'src-tauri/target/release/calltrix.exe'
$portable = 'src-tauri/target/x86_64-pc-windows-msvc/release/calltrix.exe'
$installer = "src-tauri/target/release/bundle/nsis/Calltrix_${version}_x64-setup.exe"
$files = @($installed, $portable)
if ($Stage -ne 'Apps') { $files += $installer }

# Keep the verified inputs open for reading through the payload comparison.
$handles = @()
try {
    foreach ($relative in $files) {
        $file = Get-Item -LiteralPath $relative
        if ($file -isnot [IO.FileInfo] -or $file.Length -eq 0 -or
            ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Expected a regular, nonempty Windows executable.'
        }
        $handles += $file.OpenRead()
        if ($Stage -eq 'Bundle' -and $relative -eq $installer) {
            # The outer installer awaits signing. Still check its identity and payload.
            Assert-CalltrixProduct $file.VersionInfo $version
            continue
        }
        $signature = Microsoft.PowerShell.Security\Get-AuthenticodeSignature -LiteralPath $file.FullName
        Assert-CalltrixSignature $signature $file.VersionInfo $version $approved
        if ($relative -ne $installer) {
            Assert-CalltrixVariant ([IO.File]::ReadAllBytes($file.FullName)) ($relative -eq $portable)
        }
        Write-Output "Verified signature and product metadata for $relative"
    }
    if ($Stage -ne 'Apps') {
        Assert-CalltrixInstallerPayload (Get-Item -LiteralPath $installer).FullName (Get-Item -LiteralPath $installed).FullName
        Write-Output 'Verified the signed application inside the installer.'
    }
} finally {
    foreach ($handle in $handles) { $handle.Dispose() }
}
