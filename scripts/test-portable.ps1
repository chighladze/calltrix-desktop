#requires -Version 7.2
# No launch by default. Requires x64 Windows, local NTFS and Node.js 24+.
# Pass the expected SHA-256 from the reviewed build, never from an untrusted download.
[CmdletBinding()]
param(
    [switch]$RunPortable,
    [string]$PackagesPath = (Join-Path $PSScriptRoot '../src-tauri/target/windows-packages'),
    [Parameter(Mandatory)]
    [ValidatePattern('^[a-fA-F0-9]{64}$')]
    [string]$ExpectedSha256
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows -or ![Environment]::Is64BitProcess) { throw 'Requires x64 Windows PowerShell 7.' }
$node = (Get-Command node.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$token = [guid]::NewGuid().ToString('N')
$scratch = Join-Path $PSScriptRoot "smoke-$token"
$version = (Get-Content -LiteralPath (Join-Path $PSScriptRoot '../package.json') -Raw | ConvertFrom-Json).version
if ($version -notmatch '^\d+\.\d+\.\d+$') { throw 'Invalid version.' }
$leaf = "Calltrix-$version-x64-Portable.zip"
$downloads = (Resolve-Path -LiteralPath $PackagesPath).Path
$archive = Join-Path $downloads $leaf
$files = 'Calltrix.exe','LICENSE','README.txt','THIRD_PARTY_NOTICES.txt'

function Assert-LocalPath([string]$Path) {
    $full = [IO.Path]::GetFullPath($Path)
    if ($full -notmatch '^[a-zA-Z]:\\') { throw 'Expected a local drive.' }
    $drive = [IO.DriveInfo]::new([IO.Path]::GetPathRoot($full))
    if ($drive.DriveType -ne 'Fixed' -or $drive.DriveFormat -ne 'NTFS') { throw 'Expected local NTFS.' }
    for ($p = $full; $p; $p = [IO.Path]::GetDirectoryName($p)) {
        if ([IO.File]::GetAttributes($p) -band [IO.FileAttributes]::ReparsePoint) { throw 'Refusing a linked path.' }
    }
}
function Assert-Quiet {
    if ([Diagnostics.Process]::GetProcessesByName('Calltrix').Length) { throw 'An existing Calltrix process was detected. No action taken on it.' }
}
function Assert-Scratch {
    if ($scratch -cne (Join-Path $PSScriptRoot "smoke-$token") -or $token -cnotmatch '^[a-f0-9]{32}$') { throw 'Invalid temporary path.' }
    Assert-LocalPath $scratch
    if (Get-ChildItem -LiteralPath $scratch -Recurse -Force -Attributes ReparsePoint | Select-Object -First 1) {
        throw 'Unexpected link inside the test folder. Leaving it untouched.'
    }
}
function Invoke-Fixtures([string]$Action, [string]$Phase) {
    Assert-Scratch
    & $node --disable-warning=ExperimentalWarning (Join-Path $PSScriptRoot 'portable-fixtures.mjs') $Action $token $Phase
    if ($LASTEXITCODE -ne 0) { throw "Synthetic fixture check failed ($Action)." }
}
function Invoke-TestLaunch([string]$Folder, [string]$Digest) {
    Assert-Scratch
    Assert-Quiet
    $exe = Join-Path $Folder 'Calltrix.exe'
    $data = Join-Path $Folder 'data'
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $Digest) { throw 'Extracted executable changed.' }
    if (Test-Path -LiteralPath (Join-Path $data 'accounts.json')) {throw 'Unexpected accounts.'}
    $info = [Diagnostics.ProcessStartInfo]::new($exe)
    $info.WorkingDirectory = $scratch
    $info.UseShellExecute = $false
    $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Hidden
    foreach ($key in @($info.Environment.Keys)) {
        if ($key -match '^(CALLTRIX_|WEBVIEW2_|RUST_LOG$|RUST_BACKTRACE$)') { [void]$info.Environment.Remove($key) }
    }
    $info.Environment['CALLTRIX_LOG_TO_STDERR'] = 'false'
    $info.Environment['CALLTRIX_LOG_TO_FILE'] = 'false'
    $info.Environment['CALLTRIX_LOG_ERROR_FILE'] = 'false'
    $info.Environment['WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS'] = '--disable-background-networking --disable-sync --no-first-run'
    foreach ($key in 'APPDATA','LOCALAPPDATA','TEMP','TMP') {
        $info.Environment[$key] = [IO.Directory]::CreateDirectory((Join-Path $scratch "isolated-$key")).FullName
    }
    $app = [Diagnostics.Process]::Start($info)
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
            if ($app.HasExited) { throw "Unexpected early exit ($($app.ExitCode))." }
            $ready = $app.MainWindowHandle -ne 0 -and $app.MainWindowTitle -eq 'Calltrix' -and
                     (Test-Path -LiteralPath "$data\calltrix.db" -PathType Leaf) -and
                     (Test-Path -LiteralPath "$data\runtime-start.json" -PathType Leaf) -and
                     (Test-Path -LiteralPath "$data\webview" -PathType Container)
            if ($clock.Elapsed.TotalSeconds -gt 45) { throw 'Portable startup timed out.' }
        } until ($ready)
        Start-Sleep -Seconds 2
        if (!$app.CloseMainWindow() -or !$app.WaitForExit(20000)) { throw 'Graceful window close failed.' }
        if ($app.ExitCode -ne 0) { throw 'Portable did not exit cleanly.' }
    } finally {
        # Only the Process object returned by this launch may be closed.
        if (!$app.HasExited) {
            [void]$app.CloseMainWindow()
            if (!$app.WaitForExit(5000)) { $app.Kill(); [void]$app.WaitForExit(5000) }
        }
        $app.Dispose()
    }
    Assert-Quiet
    Assert-Scratch
    $id = [IO.File]::ReadAllText("$data\portable.id")
    $start = (Get-Content -Raw -LiteralPath "$data\runtime-start.json" | ConvertFrom-Json).launch
    $end = (Get-Content -Raw -LiteralPath "$data\runtime-complete.json" | ConvertFrom-Json).launch
    $v4 = '^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$'
    if ($id -cnotmatch $v4 -or $start -cnotmatch $v4 -or $start -cne $end) { throw 'Identity or completion marker mismatch.' }
    if (!(Get-ChildItem -LiteralPath "$data\webview" -Force | Select-Object -First 1)) { throw 'WebView profile is empty.' }
    $outside = Get-ChildItem -LiteralPath $scratch -File -Force -Recurse | Where-Object {
        $_.Name -in 'calltrix.db','settings.json','portable.id','runtime-start.json','accounts.json' -and $_.DirectoryName -ne $data
    }
    if ($outside) { throw 'Profile file found outside the expected data folder.' }
    return @{ id = $id; launch = $start }
}

Assert-LocalPath $PSScriptRoot
Assert-LocalPath $archive
if ($RunPortable) { Assert-Quiet }
$manifest = Get-Content -LiteralPath "$downloads\windows-release.json" -Raw | ConvertFrom-Json
if ($manifest.target -ne 'x86_64-pc-windows-msvc' -or $manifest.version -ne $version -or
    $manifest.portable.fileName -cne $leaf -or $manifest.portable.sha256 -ne $ExpectedSha256 -or
    (Get-Item -LiteralPath $archive).Length -ne $manifest.portable.bytes -or
    (Get-FileHash -LiteralPath $archive).Hash -ne $ExpectedSha256) { throw 'Archive integrity check failed.' }
$null = New-Item -ItemType Directory -Path $scratch
try {
    $first = Join-Path $scratch 'first'
    $folder = Join-Path $first 'Calltrix-Portable'
    $null = [IO.Directory]::CreateDirectory($folder)
    $stream = [IO.File]::OpenRead($archive)
    try {
        if ((Get-FileHash -InputStream $stream).Hash -ne $ExpectedSha256) { throw 'Archive changed.' }
        $stream.Position = 0
        $zip = [IO.Compression.ZipArchive]::new($stream, [IO.Compression.ZipArchiveMode]::Read)
        try {
            if ($zip.Entries.Count -ne $files.Length) { throw 'Unexpected ZIP entry count.' }
            foreach ($file in $files) {
                $entry = $zip.GetEntry("Calltrix-Portable/$file")
                if (!$entry -or $entry.Length -gt 64MB -or $entry.Length -le 0) { throw 'Invalid package contents.' }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,(Join-Path $folder $file),$false)
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
    $exe = Join-Path $folder 'Calltrix.exe'
    $bytes = [IO.File]::ReadAllBytes($exe)
    $pe = [BitConverter]::ToInt32($bytes,60)
    $ascii = [Text.Encoding]::ASCII.GetString($bytes)
    if ([BitConverter]::ToUInt16($bytes,0) -ne 0x5a4d -or $pe -lt 64 -or
        [BitConverter]::ToUInt32($bytes,$pe) -ne 0x4550 -or [BitConverter]::ToUInt16($bytes,$pe+4) -ne 0x8664 -or
        !$ascii.Contains('com.calltrix.app.portable') -or !$ascii.Contains('__TAURI_BUNDLE_TYPE_VAR_UNK')) {
        throw 'Unexpected application format.'
    }
    $digest = (Get-FileHash -LiteralPath $exe).Hash
    Write-Output 'PASS: reviewed ZIP, exact four files and Windows x64 executable.'
    if (!$RunPortable) {
        $null = [IO.Directory]::CreateDirectory((Join-Path $folder 'data'))
        Invoke-Fixtures 'selftest' 'first'
        Write-Output 'PASS: synthetic SQLite and settings fixture self-test. Application NOT launched.'
        return
    }
    $before = Invoke-TestLaunch $folder $digest
    Write-Output 'PASS: first startup, local data and WebView, graceful shutdown.'
    Invoke-Fixtures 'seed' 'first'
    $moved = Join-Path $scratch 'relocated'
    Assert-Scratch
    if ((Resolve-Path -LiteralPath $first).Path -cne "$scratch\first" -or $moved -cne "$scratch\relocated") { throw 'Invalid relocation.' }
    for ($i=0; ; $i++) {
        try { Move-Item -LiteralPath $first -Destination $moved -ErrorAction Stop; break }
        catch { if ($i -ge 20 -or (Test-Path -LiteralPath $moved)) { throw }; Start-Sleep -Milliseconds 500 }
    }
    $after = Invoke-TestLaunch (Join-Path $moved 'Calltrix-Portable') $digest
    if ($before.id -ne $after.id -or $before.launch -eq $after.launch) { throw 'Relocation or restart mismatch.' }
    Invoke-Fixtures 'verify' 'relocated'
    Write-Output 'PASS: same profile after move, new completed launch, normalized settings, contact and history rows, database integrity.'
} finally {
    Assert-Scratch
    for ($i=0; ; $i++) {
        try { Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction Stop; break }
        catch {
            if (!(Test-Path -LiteralPath $scratch)) { break }
            if ($i -ge 12) { throw }
            Start-Sleep -Milliseconds 500
            Assert-Scratch
        }
    }
}
