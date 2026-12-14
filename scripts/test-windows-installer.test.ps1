#requires -Version 7.2
# Pure checks. Never opt into a real installation, even in CI.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$harness = Join-Path $PSScriptRoot 'test-windows-installer.ps1'
. $harness

function Assert-GuardFailure([scriptblock]$Action, [string]$Expected) {
    try { & $Action } catch {
        if ($_.Exception.Message -notlike $Expected) { throw }
        return
    }
    throw 'Unsafe input passed installer guard.'
}

Assert-GuardFailure { & $harness } 'Explicit -RunInstaller*'
$workspace = 'C:\ci\project'
$runner = @{
    GITHUB_ACTIONS = 'true'; RUNNER_ENVIRONMENT = 'github-hosted'; RUNNER_OS = 'Windows'
    RUNNER_ARCH = 'X64'; GITHUB_JOB = 'packages'; GITHUB_RUN_ID = '1'
    GITHUB_EVENT_NAME = 'push'; GITHUB_WORKSPACE = $workspace
}
Assert-InstallerRunner $runner $workspace
foreach ($field in $runner.Keys) {
    $missing = $runner.Clone()
    $missing.Remove($field)
    Assert-GuardFailure { Assert-InstallerRunner $missing $workspace } 'Requires the disposable*'
}
foreach ($bad in @(@{ RUNNER_ENVIRONMENT = 'self-hosted' }, @{ GITHUB_EVENT_NAME = 'pull_request' }, @{ RUNNER_ARCH = 'ARM64' })) {
    $changed = $runner.Clone()
    foreach ($key in $bad.Keys) { $changed[$key] = $bad[$key] }
    Assert-GuardFailure { Assert-InstallerRunner $changed $workspace } 'Requires the disposable*'
}
Assert-GuardFailure { Assert-InstallerRunner $runner 'C:\different' } 'Requires the disposable*'

$temp = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('calltrix-package-test-' + [guid]::NewGuid().ToString('N')))
try {
    $stage = $temp.FullName
    $version = '0.1.0'
    $manifest = @{ schemaVersion = 1; version = $version; signed = $false; target = 'x86_64-pc-windows-msvc' }
    $sums = ''
    foreach ($kind in 'installer','portable') {
        $suffix = if ($kind -eq 'installer') { 'Setup.exe' } else { 'Portable.zip' }
        $name = "Calltrix-$version-x64-$suffix"
        $fixture = Join-Path $stage $name
        [IO.File]::WriteAllText($fixture, "synthetic $kind")
        $hash = (Get-FileHash -LiteralPath $fixture).Hash.ToLowerInvariant()
        $manifest[$kind] = @{ fileName = $name; bytes = (Get-Item -LiteralPath $fixture).Length; sha256 = $hash }
        $sums += "$hash  $name" + [char]10
    }
    $metadata = Join-Path $stage 'windows-release.json'
    $checksum = Join-Path $stage 'SHA256SUMS.txt'
    [IO.File]::WriteAllText($metadata, ($manifest | ConvertTo-Json))
    [IO.File]::WriteAllText($checksum, $sums)
    Assert-StagedPackages $stage $version
    Assert-GuardFailure { Assert-StagedPackages $stage '../bad' } 'Invalid build version*'
    Assert-GuardFailure { Assert-StagedPackages $stage '0.1.1' } 'Expected an unsigned*'
    [IO.File]::WriteAllText($checksum, 'stale')
    Assert-GuardFailure { Assert-StagedPackages $stage $version } 'Checksum file differs*'
    [IO.File]::WriteAllText($checksum, $sums)
    $manifest.signed = $true
    [IO.File]::WriteAllText($metadata, ($manifest | ConvertTo-Json))
    Assert-GuardFailure { Assert-StagedPackages $stage $version } 'Expected an unsigned*'
    $manifest.signed = $false
    $name = $manifest.installer.fileName
    $manifest.installer.fileName = '../unexpected.exe'
    [IO.File]::WriteAllText($metadata, ($manifest | ConvertTo-Json))
    Assert-GuardFailure { Assert-StagedPackages $stage $version } 'Invalid manifest entry*'
    $manifest.installer.fileName = $name
    [IO.File]::WriteAllText($metadata, ($manifest | ConvertTo-Json))
    [IO.File]::WriteAllText((Join-Path $stage $name), 'synthetic installex')
    Assert-GuardFailure { Assert-StagedPackages $stage $version } 'Staged package differs*'
} finally {
    # Only remove the four fixed synthetic files. Never follow child directories.
    foreach ($name in 'windows-release.json','SHA256SUMS.txt','Calltrix-0.1.0-x64-Setup.exe','Calltrix-0.1.0-x64-Portable.zip') {
        [IO.File]::Delete((Join-Path $temp.FullName $name))
    }
    $temp.Delete($false)
}
Write-Output 'Installer opt-in, runner guards, version, manifest and hash checks passed. No installer executed.'
