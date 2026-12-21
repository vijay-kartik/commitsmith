# Install smith (Commitsmith) from GitHub Releases on Windows.
#
#   irm https://raw.githubusercontent.com/vijay-kartik/commitsmith/main/install/install.ps1 | iex
#
# Settings (environment variables):
#   SMITH_VERSION      version to install, for example 0.1.0 (default: the latest release)
#   SMITH_INSTALL_DIR  where to put smith.exe (default: %LOCALAPPDATA%\Programs\smith)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$Repo = 'vijay-kartik/commitsmith'
$BaseUrl = if ($env:SMITH_BASE_URL) { $env:SMITH_BASE_URL } else { "https://github.com/$Repo/releases" }
$InstallDir = if ($env:SMITH_INSTALL_DIR) { $env:SMITH_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\smith' }
$Target = 'x86_64-pc-windows-msvc'

if (-not [Environment]::Is64BitOperatingSystem) { throw 'smith needs 64-bit Windows' }

$Version = $env:SMITH_VERSION
if (-not $Version) {
    $latest = Invoke-WebRequest -Uri "$BaseUrl/latest" -UseBasicParsing -MaximumRedirection 5
    $Version = ($latest.BaseResponse.ResponseUri, $latest.BaseResponse.RequestMessage.RequestUri |
        Where-Object { $_ } | Select-Object -First 1).AbsolutePath.Split('/')[-1]
}
$Version = $Version.TrimStart('v')
if (-not $Version -or $Version -eq 'latest') { throw "could not find the latest release at $BaseUrl" }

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
