#requires -Version 7.2
# Disposable GitHub-hosted windows-2025 runners only. Never run setup on a workstation.
[CmdletBinding()]
param([switch]$RunInstaller)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

function Assert-InstallerRunner([System.Collections.IDictionary]$Context, [string]$Root) {
    if ($Context['GITHUB_ACTIONS'] -cne 'true' -or $Context['RUNNER_ENVIRONMENT'] -cne 'github-hosted' -or
        $Context['RUNNER_OS'] -cne 'Windows' -or $Context['RUNNER_ARCH'] -cne 'X64' -or
        $Context['GITHUB_EVENT_NAME'] -cnotin 'push','workflow_dispatch' -or $Context['GITHUB_JOB'] -cne 'packages' -or
        $Context['GITHUB_RUN_ID'] -cnotmatch '\A[1-9][0-9]*\z' -or !$Root -or $Context['GITHUB_WORKSPACE'] -ne $Root) {
        throw 'Requires the disposable GitHub-hosted Windows packages job.'
    }
}

function Assert-InstallerFile([string]$Path) {
    $item = Get-Item -LiteralPath $Path -Force
    if ($item -isnot [IO.FileInfo] -or !$item.Length -or $item.LinkType -or
        ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) { throw 'Expected a regular non-empty package file.' }
    for ($dir = $item.Directory; $null -ne $dir; $dir = $dir.Parent) {
        if ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected redirected package path.' }
    }
}

function Assert-StagedPackages([string]$Stage, [string]$Version) {
    if ($Version -cnotmatch '\A(0|[1-9][0-9]*)(\.(0|[1-9][0-9]*)){2}\z') { throw 'Invalid build version.' }
    $manifestPath = Join-Path $Stage 'windows-release.json'
    $sums = Join-Path $Stage 'SHA256SUMS.txt'
    Assert-InstallerFile $manifestPath
    Assert-InstallerFile $sums
    $manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
    if ($manifest.schemaVersion -ne 1 -or $manifest.version -cne $Version -or
        $manifest.signed -isnot [bool] -or $manifest.signed -or $manifest.target -cne 'x86_64-pc-windows-msvc') {
        throw 'Expected an unsigned Windows x64 manifest for this version.'
    }
    $expected = [ordered]@{
        installer = "Calltrix-$Version-x64-Setup.exe"
        portable = "Calltrix-$Version-x64-Portable.zip"
    }
    $lines = ''
    foreach ($kind in $expected.Keys) {
        $entry = $manifest.$kind
        $name = $expected[$kind]
        if ($entry.fileName -cne $name -or $entry.sha256 -cnotmatch '\A[0-9a-f]{64}\z') { throw 'Invalid manifest entry.' }
        $file = Join-Path $Stage $name
        Assert-InstallerFile $file
        if ((Get-Item -LiteralPath $file).Length -ne $entry.bytes -or
            (Get-FileHash -LiteralPath $file).Hash -ne $entry.sha256) { throw 'Staged package differs from its manifest.' }
        $lines += "$($entry.sha256)  $name" + [char]10
    }
    if ([IO.File]::ReadAllText($sums) -cne $lines) { throw 'Checksum file differs from the manifest.' }
}

if ($MyInvocation.InvocationName -eq '.') { return } # Load only pure guard checks for tests.
if (!$RunInstaller) { throw 'Explicit -RunInstaller opt-in is required.' }
$root = Split-Path -Parent $PSScriptRoot
Assert-InstallerRunner ([Environment]::GetEnvironmentVariables()) $root
if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::ProcessArchitecture -ne 'X64' -or
    $PWD.Path -ne $root -or (Get-CimInstance -ClassName Win32_OperatingSystem).Caption -notlike '*Windows Server 2025*') {
    throw 'Run only from a fresh checkout on a GitHub-hosted Windows Server 2025 x64 machine.'
}

function Assert-NoCalltrix {
    if ([Diagnostics.Process]::GetProcessesByName('calltrix').Length) { throw 'Calltrix must not be running.' }
}

function Invoke-InstallerStep([string]$File, [string[]]$Options) {
    Assert-InstallerFile $File
    Assert-NoCalltrix
    $process = Start-Process -FilePath $File -ArgumentList $Options -WindowStyle Hidden -Wait -PassThru
    if ($process.ExitCode -ne 0) { throw "NSIS failed with exit code $($process.ExitCode)." }
    Assert-NoCalltrix
}

$version = (Get-Content -LiteralPath 'package.json' -Raw | ConvertFrom-Json).version
$stage = Join-Path $root 'src-tauri/target/windows-packages'
Assert-StagedPackages $stage $version
$setup = Join-Path $stage "Calltrix-$version-x64-Setup.exe"
$original = Join-Path $root "src-tauri/target/release/bundle/nsis/Calltrix_$($version)_x64-setup.exe"
Assert-InstallerFile $original
$metadata = (Get-Item -LiteralPath $setup).VersionInfo
if ((Get-FileHash -LiteralPath $setup).Hash -ne (Get-FileHash -LiteralPath $original).Hash -or
    $metadata.ProductName -cne 'Calltrix' -or $metadata.ProductVersion -cne $version) {
    throw 'Staged installer does not match the freshly built Tauri setup.'
}
$config = Get-Content -LiteralPath 'src-tauri/tauri.conf.json' -Raw | ConvertFrom-Json
if ($config.identifier -cne 'com.calltrix.app' -or $config.productName -cne 'Calltrix' -or
    $config.bundle.windows.PSObject.Properties['nsis'] -or $config.bundle.windows.PSObject.Properties['webviewInstallMode']) {
    throw 'Recheck installer smoke assumptions after changing Tauri installer defaults.'
}

# Match the currentUser Tauri NSIS template. The silent uninstaller retains
# the install location preference unless the user chooses app-data deletion.
$local = [Environment]::GetFolderPath('LocalApplicationData')
$installDir = Join-Path $local 'Calltrix'
$uninstall = Join-Path $installDir 'uninstall.exe'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\Calltrix'
$preference = 'HKCU:\Software\calltrix\Calltrix'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$protected = @(
    $installDir, $uninstallKey, $preference, 'HKLM:\Software\calltrix\Calltrix',
    (Join-Path $local 'com.calltrix.app'),
    (Join-Path ([Environment]::GetFolderPath('ApplicationData')) 'com.calltrix.app'),
    (Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'Calltrix.lnk'),
    (Join-Path ([Environment]::GetFolderPath('Programs')) 'Calltrix.lnk')
)
foreach ($path in $protected) {
    if (Test-Path -LiteralPath $path) { throw 'Existing Calltrix install, software key, shortcut or profile. Refusing setup.' }
}
if ((Test-Path -LiteralPath $runKey) -and 'Calltrix' -in (Get-Item -LiteralPath $runKey).GetValueNames()) {
    throw 'Unexpected autostart entry.'
}
# The installer can also detect WiX packages under a GUID key.
foreach ($hive in 'HKLM:\SOFTWARE', 'HKLM:\SOFTWARE\WOW6432Node', 'HKCU:\Software') {
    $base = "$hive\Microsoft\Windows\CurrentVersion\Uninstall"
    if (Test-Path -LiteralPath $base) {
        foreach ($key in Get-ChildItem -LiteralPath $base) {
            if ($key.PSChildName -eq 'Calltrix' -or $key.GetValue('DisplayName') -eq 'Calltrix') {
                throw 'Existing uninstall registration. Refusing setup.'
            }
        }
    }
}
# Avoid triggering Tauri's downloadBootstrapper path. Check exactly the
# machine and user registry views that its x64 template reads.
$client = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$hasRuntime = $false
foreach ($key in "HKLM:\SOFTWARE\WOW6432Node\$client", "HKCU:\Software\$client") {
    if ((Test-Path -LiteralPath $key) -and (Get-Item -LiteralPath $key).GetValue('pv') -match '^[1-9]\d*\.') {
        $hasRuntime = $true
    }
}
if (!$hasRuntime) { throw 'WebView2 is not preinstalled. Refusing to start a download.' }

# Tauri patches UNK to NSS in the NSIS payload and restores the native
# build afterwards. Hash the embedded program instead of the restored file.
$extract = [Diagnostics.Process]::new()
try {
    $extract.StartInfo = [Diagnostics.ProcessStartInfo]::new('C:\Program Files\7-Zip\7z.exe')
    $extract.StartInfo.UseShellExecute = $false
    $extract.StartInfo.RedirectStandardOutput = $true
    $extract.StartInfo.CreateNoWindow = $true
    foreach ($arg in 'x','-tNsis','-so','-ir!calltrix.exe','--',$setup) { $extract.StartInfo.ArgumentList.Add($arg) }
    if (!$extract.Start()) { throw 'Unable to inspect NSIS.' }
    $embedded = (Get-FileHash -InputStream $extract.StandardOutput.BaseStream).Hash
    $extract.WaitForExit()
    if ($extract.ExitCode) { throw '7-Zip could not inspect NSIS.' }
} finally { $extract.Dispose() }

# No /R (launch), /UPDATE (upgrade), custom directory or delete-data flag.
# Bound the entire step with a workflow timeout. On failure the hosted
# runner is discarded, never attempt arbitrary cleanup or registry commands.
Invoke-InstallerStep $setup @('/S','/NS')
$record = Get-Item -LiteralPath $uninstallKey
if ($record.GetValue('DisplayName') -cne 'Calltrix' -or $record.GetValue('DisplayVersion') -cne $version -or
    $record.GetValue('MainBinaryName') -ne 'calltrix.exe' -or $record.GetValue('InstallLocation') -ne ('"' + $installDir + '"') -or
    $record.GetValue('UninstallString') -ne ('"' + $uninstall + '"') -or
    (Get-Item -LiteralPath $preference).GetValue('') -ne $installDir) { throw 'Unexpected per-user installation record.' }
$app = Join-Path $installDir 'calltrix.exe'
Assert-InstallerFile $app
if ((Get-FileHash -LiteralPath $app).Hash -ne $embedded) { throw 'Installed application differs from the NSIS payload.' }
foreach ($name in 'LICENSE','THIRD_PARTY_NOTICES.txt') {
    $installed = Join-Path $installDir $name
    Assert-InstallerFile $installed
    if ((Get-FileHash -LiteralPath $installed).Hash -ne (Get-FileHash -LiteralPath (Join-Path $root $name)).Hash) {
        throw 'Installed license differs from the reviewed source.'
    }
}
# Use the fixed location only, never execute a command read from the registry.
Invoke-InstallerStep $uninstall @('/S')
foreach ($path in $protected) {
    if ($path -ne $preference -and (Test-Path -LiteralPath $path)) { throw 'Unexpected files or registration after uninstall.' }
}
Write-Output 'Verified per-user NSIS install, payload, license files, registration and silent uninstall.'
