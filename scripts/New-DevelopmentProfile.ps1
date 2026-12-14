param([Parameter(Mandatory = $true)][string]$ProfilePath)
$ErrorActionPreference = 'Stop'
$destination = [System.IO.Path]::GetFullPath($ProfilePath)
if (Test-Path -LiteralPath $destination) { throw 'Choose a new, empty development profile path.' }
[System.IO.Directory]::CreateDirectory($destination) | Out-Null
[System.IO.Directory]::CreateDirectory([System.IO.Path]::Combine($destination, 'data')) | Out-Null
[System.IO.Directory]::CreateDirectory([System.IO.Path]::Combine($destination, 'webview')) | Out-Null
$marker = @{ kind = 'calltrix-development-v1'; id = [guid]::NewGuid().ToString() } | ConvertTo-Json
[System.IO.File]::WriteAllText([System.IO.Path]::Combine($destination, 'profile.json'), $marker, [System.Text.UTF8Encoding]::new($false))
Write-Output "Development profile created: $destination"
Write-Output 'Set CALLTRIX_DEVELOPMENT_PROFILE to this path before running npm run tauri dev.'
Write-Output 'Credentials and application data are not copied from an existing profile.'
