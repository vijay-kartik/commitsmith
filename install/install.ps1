# Install smith (Commitsmith) on Windows.
#
#   irm https://vijay-kartik.github.io/commitsmith/install.ps1 | iex
#
# Everything comes from the website, which carries a copy of each release's Windows build, so this
# also works on networks that block github.com.
#
# Settings (environment variables):
#   SMITH_VERSION      version to install, for example 0.1.0 (default: the latest release)
#   SMITH_INSTALL_DIR  where to put smith.exe (default: %LOCALAPPDATA%\Programs\smith)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$BaseUrl = if ($env:SMITH_BASE_URL) { $env:SMITH_BASE_URL } else { 'https://vijay-kartik.github.io/commitsmith' }
$InstallDir = if ($env:SMITH_INSTALL_DIR) { $env:SMITH_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\smith' }
$Target = 'x86_64-pc-windows-msvc'

if (-not [Environment]::Is64BitOperatingSystem) { throw 'smith needs 64-bit Windows' }

$Version = $env:SMITH_VERSION
if (-not $Version) {
    $Version = "$(Invoke-RestMethod -Uri "$BaseUrl/latest.txt" -UseBasicParsing)".Trim()
    if ($Version -notmatch '^\d+\.\d+\.\d+$') { throw "could not find the latest version at $BaseUrl" }
}
$Version = $Version.TrimStart('v')

$Name = "smith-$Version-$Target"
$Url = "$BaseUrl/download/v$Version/$Name.zip"
$Tmp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
New-Item -ItemType Directory -Path $Tmp | Out-Null
try {
    Write-Host "smith-install: downloading smith $Version for $Target"
    Invoke-WebRequest -Uri $Url -OutFile "$Tmp\$Name.zip" -UseBasicParsing
    Invoke-WebRequest -Uri "$Url.sha256" -OutFile "$Tmp\$Name.zip.sha256" -UseBasicParsing
    $expected = (Get-Content "$Tmp\$Name.zip.sha256" -Raw).Split(' ')[0].Trim().ToLower()
    $actual = (Get-FileHash "$Tmp\$Name.zip" -Algorithm SHA256).Hash.ToLower()
    if ($expected -ne $actual) { throw "checksum mismatch for $Name.zip" }

    Expand-Archive -Path "$Tmp\$Name.zip" -DestinationPath $Tmp -Force
    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    Copy-Item "$Tmp\$Name\smith.exe" (Join-Path $InstallDir 'smith.exe') -Force
    Write-Host "smith-install: installed $(Join-Path $InstallDir 'smith.exe')"

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (-not (($userPath -split ';') -contains $InstallDir)) {
        $newPath = if ($userPath) { "$userPath;$InstallDir" } else { $InstallDir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
        Write-Host "smith-install: added $InstallDir to your PATH; open a new terminal to use smith"
    }
    & (Join-Path $InstallDir 'smith.exe') --version
}
finally {
    Remove-Item -Recurse -Force $Tmp -ErrorAction SilentlyContinue
}
