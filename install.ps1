$ErrorActionPreference = "Stop"

$Repo = if ($env:NULLCAST_REPO) { $env:NULLCAST_REPO } else { "Cherie05/nullcast" }
$Version = if ($env:NULLCAST_VERSION) { $env:NULLCAST_VERSION } else { "latest" }
$Target = "x86_64-pc-windows-msvc"
$InstallDir = if ($env:NULLCAST_INSTALL_DIR) { $env:NULLCAST_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "nullcast\bin" }

if ($Version -eq "latest") {
    $Rel = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/releases/latest" -Headers @{ "User-Agent" = "nullcast-installer" }
    $Tag = $Rel.tag_name
} else {
    $Tag = $Version
}

if (-not $Tag) {
    throw "Could not resolve release tag from $Repo"
}

$Archive = "nullcast-$Tag-$Target.zip"
$DownloadBase = "https://github.com/$Repo/releases/download/$Tag"
$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("nullcast-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $TmpDir | Out-Null

try {
    $ZipPath = Join-Path $TmpDir $Archive
    $SumsPath = Join-Path $TmpDir "SHA256SUMS"

    Write-Host "Downloading $Archive ($Tag)..."
    Invoke-WebRequest -Uri "$DownloadBase/$Archive" -OutFile $ZipPath
    Invoke-WebRequest -Uri "$DownloadBase/SHA256SUMS" -OutFile $SumsPath

    $SumLine = Get-Content $SumsPath | Where-Object { $_ -match ([regex]::Escape($Archive) + "$") } | Select-Object -First 1
    if (-not $SumLine) {
        throw "Checksum entry for $Archive not found in SHA256SUMS"
    }
    $Expected = ($SumLine -split "\s+")[0].ToLowerInvariant()
    $Actual = (Get-FileHash -Path $ZipPath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($Expected -ne $Actual) {
        throw "SHA-256 verification failed: expected $Expected, got $Actual"
    }

    Expand-Archive -Path $ZipPath -DestinationPath $TmpDir -Force
    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $ExeSrc = Join-Path $TmpDir "nullcast-$Tag-$Target\nullcast.exe"
    Copy-Item -Path $ExeSrc -Destination (Join-Path $InstallDir "nullcast.exe") -Force

    Write-Host "Installed nullcast ($Tag) to $InstallDir\nullcast.exe (SHA-256 verified)"
    if (-not (($env:PATH -split ";") -contains $InstallDir)) {
        Write-Host "Add '$InstallDir' to your PATH to invoke 'nullcast' directly."
    }
} finally {
    Remove-Item -Path $TmpDir -Recurse -Force -ErrorAction SilentlyContinue
}
