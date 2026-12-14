#Requires -Version 7.0
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$verify = Join-Path $PSScriptRoot 'verify-signpath.ps1'

# The Actions upload root is a ZIP in both requests. Reject config drift
# that broadens the file list or drops a required product restriction.
$configs = @{
    'calltrix-windows-apps' = @('release/calltrix.exe', 'x86_64-pc-windows-msvc/release/calltrix.exe')
    'calltrix-windows-nsis' = @('Calltrix_${version}_x64-setup.exe')
}
foreach ($slug in $configs.Keys) {
    $path = Join-Path $PSScriptRoot "../.github/signpath/$slug.xml"
    [xml]$config = Get-Content -LiteralPath $path -Raw
    $root = $config.DocumentElement
    $files = $root.'zip-file'.ChildNodes
    if ($root.NamespaceURI -cne 'http://signpath.io/artifact-configuration/v1' -or
        $root.parameters.parameter.name -cne 'version' -or $root.parameters.parameter.required -cne 'true' -or
        $files.Count -ne $configs[$slug].Count -or
        (Compare-Object $configs[$slug] @($files | ForEach-Object { $_.path }) -CaseSensitive)) {
        throw "Unexpected inputs in $slug."
    }
    foreach ($file in $files) {
        if ($file.LocalName -cne 'pe-file' -or $file.'product-name' -cne 'Calltrix' -or
            $file.'product-version' -cne '${version}' -or $file.ChildNodes.Count -ne 1 -or
            $file.FirstChild.LocalName -cne 'authenticode-sign') {
            throw "Unexpected signing rule in $slug."
        }
    }
}

function Assert-CalltrixRejection([scriptblock]$Action, [string]$Expected) {
    try {
        & $Action
    } catch {
        if ($_.Exception.Message.Contains($Expected)) { return }
        throw
    }
    throw "Expected rejection containing '$Expected'."
}

# Load the same checks as CI, stopping at the missing fingerprint before any build input is read.
$env:SIGNPATH_CERT_SHA256 = $null
try {
    . $verify -Stage Apps
    throw 'Accepted a missing fingerprint.'
} catch {
    if (-not $_.Exception.Message.StartsWith('Set SIGNPATH_CERT_SHA256')) { throw }
}
foreach ($invalid in @(('a' * 63), ('x' * 64), ('0' * 64 + "`n"))) {
    $env:SIGNPATH_CERT_SHA256 = $invalid
    Assert-CalltrixRejection { & $verify -Stage Packages } 'Set SIGNPATH_CERT_SHA256'
}

# These are policy fixtures, never certificates from a store or generated signing keys.
$certificate = [pscustomobject]@{}
$certificate | Add-Member -MemberType ScriptMethod -Name GetCertHashString -Value {
    param($Algorithm)
    if ($Algorithm.Name -cne 'SHA256') { throw 'Unexpected fingerprint algorithm.' }
    return 'AB' * 32
}
$pin = 'ab' * 32
$signature = [pscustomobject]@{
    Status = [System.Management.Automation.SignatureStatus]::Valid
    SignatureType = [System.Management.Automation.SignatureType]::Authenticode
    SignerCertificate = $certificate
    TimeStamperCertificate = [object]::new()
}
$metadata = [pscustomobject]@{ ProductName = 'Calltrix'; ProductVersion = '1.2.3' }
Assert-CalltrixSignature $signature $metadata '1.2.3' $pin
Assert-CalltrixRejection { Assert-CalltrixSignature $signature $metadata '1.2.3' ('0' * 64) } 'fingerprint'
Assert-CalltrixRejection { Assert-CalltrixSignature $signature $metadata '1.2.4' $pin } 'product name'
$wrongProduct = [pscustomobject]@{ ProductName = 'calltrix'; ProductVersion = '1.2.3' }
Assert-CalltrixRejection { Assert-CalltrixSignature $signature $wrongProduct '1.2.3' $pin } 'product name'
foreach ($change in @(
    @{ Status = 'NotSigned' },
    @{ Status = 'HashMismatch' },
    @{ Status = 'NotTrusted' },
    @{ SignatureType = 'Catalog' },
    @{ SignerCertificate = $null },
    @{ TimeStamperCertificate = $null }
)) {
    $bad = $signature.PSObject.Copy()
    foreach ($field in $change.Keys) { $bad.$field = $change[$field] }
    Assert-CalltrixRejection { Assert-CalltrixSignature $bad $metadata '1.2.3' $pin } 'embedded Authenticode'
}

# A swapped pair or two copies of the same variant must fail at least one role.
$nsis = [Text.Encoding]::ASCII.GetBytes("MZ`0__TAURI_BUNDLE_TYPE_VAR_NSS")
$portable = [Text.Encoding]::ASCII.GetBytes("MZ`0__TAURI_BUNDLE_TYPE_VAR_NSS`0__TAURI_BUNDLE_TYPE_VAR_UNK")
Assert-CalltrixVariant $nsis $false
Assert-CalltrixVariant $portable $true
Assert-CalltrixVariant ([Text.Encoding]::ASCII.GetBytes('__TAURI_BUNDLE_TYPE_VAR_UNK')) $true
Assert-CalltrixRejection { Assert-CalltrixVariant $nsis $true } 'bundle marker'
Assert-CalltrixRejection { Assert-CalltrixVariant $portable $false } 'bundle marker'
foreach ($role in $false, $true) {
    Assert-CalltrixRejection { Assert-CalltrixVariant ([byte[]](0, 1, 2)) $role } 'bundle marker'
}

$fixture = Join-Path ([IO.Path]::GetTempPath()) "calltrix-signature-$([guid]::NewGuid())"
$null = New-Item -ItemType Directory -Path $fixture
Push-Location -LiteralPath $fixture
try {
    $env:SIGNPATH_CERT_SHA256 = $pin
    Set-Content -LiteralPath 'package.json' -Value '{"version":"01.2.3"}'
    Assert-CalltrixRejection { & $verify -Stage Apps } 'canonical X.Y.Z'
    Set-Content -LiteralPath 'package.json' -Value '{"version":"1.2.3"}'
    $null = New-Item -ItemType Directory -Path 'src-tauri/target/release' -Force
    Set-Content -LiteralPath 'src-tauri/target/release/calltrix.exe' -Value 'unsigned fixture'
    foreach ($phase in 'Apps', 'Bundle', 'Packages') {
        Assert-CalltrixRejection { & $verify -Stage $phase } 'embedded Authenticode'
    }
} finally {
    Pop-Location
    if ((Resolve-Path -LiteralPath $fixture).ProviderPath -eq [IO.Path]::GetFullPath($fixture)) {
        Remove-Item -LiteralPath $fixture -Recurse -Force
    }
}
Write-Output 'SignPath policy and unsigned-file rejection checks passed.'
