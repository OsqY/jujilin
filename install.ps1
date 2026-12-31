$ErrorActionPreference = "Stop"

$Repo = "OsqY/jujilin"
$InstallDir = Join-Path $env:LOCALAPPDATA "jujilin\bin"

Write-Host "Fetching latest jujilin Windows release from GitHub..."
$release = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "jujilin-installer" }
$asset = $release.assets | Where-Object { $_.name -like "*x86_64-pc-windows-msvc.zip" } | Select-Object -First 1

if (-not $asset) {
    throw "Could not find a Windows x86_64 release asset in $($release.tag_name)."
}

$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("jujilin-install-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

try {
    $zipPath = Join-Path $tmpDir $asset.name
    Write-Host "Downloading $($asset.name) ($($release.tag_name))..."
    Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $zipPath

    $extractDir = Join-Path $tmpDir "extracted"
    Expand-Archive -Path $zipPath -DestinationPath $extractDir -Force

    $exeSrc = Join-Path $extractDir "jujilin.exe"
    $exeDst = Join-Path $InstallDir "jujilin.exe"
    Copy-Item -Path $exeSrc -Destination $exeDst -Force

    $currentPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if ($null -eq $currentPath) { $currentPath = "" }
    $parts = $currentPath -split ";" | Where-Object { $_ -ne "" }
    $exists = $parts | Where-Object { $_.TrimEnd("\").ToLowerInvariant() -eq $InstallDir.TrimEnd("\").ToLowerInvariant() }
    if (-not $exists) {
        $newPath = if ($currentPath -eq "") { $InstallDir } else { ($parts + $InstallDir) -join ";" }
        [Environment]::SetEnvironmentVariable("Path", $newPath, "User")
        Write-Host "[OK] Added $InstallDir to your User PATH."
    } else {
        Write-Host "[OK] $InstallDir is already in your User PATH."
    }

    Write-Host "[OK] Installed jujilin ($($release.tag_name)) to $exeDst"
    Write-Host ""
    Write-Host "Open a NEW terminal window and run:"
    Write-Host "  jujilin --version"
    Write-Host "  jujilin setup --adapter all --local-only"
}
finally {
    if (Test-Path $tmpDir) {
        Remove-Item -Recurse -Force $tmpDir
    }
}
