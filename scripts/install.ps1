# Standalone SHA-256-verified installer for ast-codemap (`codemap` CLI) on Windows (x86_64 & arm64).
# Usage:
#   irm https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.ps1 | iex
# Optional environment variables:
#   CODEMAP_VERSION       Install a specific version (e.g. 0.3.0); defaults to latest release.
#   CODEMAP_INSTALL_DIR   Destination directory; defaults to $HOME\.local\bin.

$ErrorActionPreference = "Stop"

$Repo = "jmclaughlin724/ast-codemap"
$InstallDir = if ($env:CODEMAP_INSTALL_DIR) { $env:CODEMAP_INSTALL_DIR } else { Join-Path $HOME ".local\bin" }

$Arch = $env:PROCESSOR_ARCHITECTURE
if ($Arch -eq "ARM64") {
    $Target = "aarch64-pc-windows-msvc"
} elseif ($Arch -eq "AMD64" -or $Arch -eq "x86_64") {
    $Target = "x86_64-pc-windows-msvc"
} else {
    throw "codemap: unsupported Windows architecture '$Arch'. Install via 'cargo install ast-codemap'."
}

$Archive = "codemap-$Target.zip"
if ($env:CODEMAP_VERSION) {
    $Ver = $env:CODEMAP_VERSION.TrimStart("v")
    $BaseUrl = "https://github.com/$Repo/releases/download/v$Ver"
} else {
    $BaseUrl = "https://github.com/$Repo/releases/latest/download"
}

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("codemap-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TmpDir | Out-Null

try {
    $ArchivePath = Join-Path $TmpDir $Archive
    $SumsPath = Join-Path $TmpDir "SHA256SUMS"

    Write-Host "Downloading $Archive..."
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/$Archive" -OutFile $ArchivePath
    Invoke-WebRequest -UseBasicParsing -Uri "$BaseUrl/SHA256SUMS" -OutFile $SumsPath

    $Expected = $null
    foreach ($Line in Get-Content $SumsPath) {
        $Parts = $Line.Trim().Split([char[]]@(' ', "`t"), 2, [StringSplitOptions]::RemoveEmptyEntries)
        if ($Parts.Length -eq 2 -and $Parts[0].Length -eq 64 -and $Parts[1].Trim().TrimStart('*') -eq $Archive) {
            $Expected = $Parts[0].ToLowerInvariant()
            break
        }
    }

    $Actual = (Get-FileHash -Algorithm SHA256 -Path $ArchivePath).Hash.ToLowerInvariant()
    if (-not $Expected -or $Expected -ne $Actual) {
        throw "codemap: SHA-256 verification failed for $Archive (expected '$Expected', got '$Actual')"
    }
    Write-Host "Verified SHA-256 ($Actual)"

    Expand-Archive -Path $ArchivePath -DestinationPath $TmpDir -Force
    $Extracted = Join-Path $TmpDir "codemap-$Target\codemap.exe"
    if (-not (Test-Path $Extracted)) {
        throw "codemap: archive did not contain expected binary codemap-$Target\codemap.exe"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $Dest = Join-Path $InstallDir "codemap.exe"
    Move-Item -Force -Path $Extracted -Destination $Dest

    $VersionOut = & $Dest --version
    Write-Host "Installed $VersionOut -> $Dest"

    $UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
    if (-not $UserPath -or ($UserPath.Split(";") -notcontains $InstallDir)) {
        Write-Host ""
        Write-Host "Add $InstallDir to your PATH to run 'codemap' directly."
    }
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $TmpDir
}
