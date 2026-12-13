$ErrorActionPreference = "Stop"

$Repo = "jmclaughlin724/ast-codemap"
if ($env:CODEMAP_INSTALL_DIR) {
    $InstallDir = $env:CODEMAP_INSTALL_DIR
} elseif ($HOME) {
    $InstallDir = Join-Path $HOME ".local\bin"
} else {
    throw "codemap: neither CODEMAP_INSTALL_DIR nor HOME is set"
}

$Arch = ""
try {
    $Arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
} catch {
    $Arch = $env:PROCESSOR_ARCHITECTURE
}
switch ($Arch.ToUpperInvariant()) {
    "ARM64" { $Target = "aarch64-pc-windows-msvc" }
    "X64" { $Target = "x86_64-pc-windows-msvc" }
    "AMD64" { $Target = "x86_64-pc-windows-msvc" }
    default {
        throw "codemap: unsupported Windows architecture '$Arch'. Install via 'cargo install ast-codemap'."
    }
}

$Archive = "codemap-$Target.zip"
if ($env:CODEMAP_RELEASE_BASE_URL) {
    $BaseUrl = $env:CODEMAP_RELEASE_BASE_URL.TrimEnd("/")
} elseif ($env:CODEMAP_VERSION) {
    $Ver = $env:CODEMAP_VERSION.TrimStart("v")
    $BaseUrl = "https://github.com/$Repo/releases/download/v$Ver"
} else {
    $BaseUrl = "https://github.com/$Repo/releases/latest/download"
}

[Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

function Get-InstallFile {
    param([string]$Uri, [string]$OutFile)
    $params = @{
        Uri = $Uri
        OutFile = $OutFile
        TimeoutSec = 30
    }
    if ($PSVersionTable.PSVersion.Major -lt 6) {
        $params["UseBasicParsing"] = $true
    }
    Invoke-WebRequest @params | Out-Null
}

$TmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("codemap-install-" + [System.Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $TmpDir | Out-Null

try {
    $ArchivePath = Join-Path $TmpDir $Archive
    $SumsPath = Join-Path $TmpDir "SHA256SUMS"

    Write-Host "Downloading $Archive..."
    Get-InstallFile "$BaseUrl/$Archive" $ArchivePath
    Get-InstallFile "$BaseUrl/SHA256SUMS" $SumsPath

    $Expected = $null
    foreach ($Line in Get-Content -LiteralPath $SumsPath) {
        $Parts = $Line.Trim().Split(' ', 2, [StringSplitOptions]::RemoveEmptyEntries)
        if ($Parts.Length -eq 2 -and $Parts[0].Length -eq 64 -and $Parts[1].Trim().TrimStart('*') -eq $Archive) {
            $Expected = $Parts[0].ToLowerInvariant()
            break
        }
    }

    $Actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $ArchivePath).Hash.ToLowerInvariant()
    if (-not $Expected -or $Expected -ne $Actual) {
        throw "codemap: SHA-256 verification failed for $Archive (expected '$Expected', got '$Actual')"
    }
    Write-Host "Verified SHA-256 ($Actual)"

    Expand-Archive -LiteralPath $ArchivePath -DestinationPath $TmpDir -Force
    $Extracted = Join-Path $TmpDir "codemap-$Target\codemap.exe"
    if (-not (Test-Path -LiteralPath $Extracted -PathType Leaf)) {
        throw "codemap: archive did not contain expected binary codemap-$Target\codemap.exe"
    }

    New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
    $Dest = Join-Path $InstallDir "codemap.exe"
    $Staged = Join-Path $InstallDir (".codemap.tmp." + [System.Guid]::NewGuid().ToString("N") + ".exe")
    Copy-Item -LiteralPath $Extracted -Destination $Staged -Force
    try {
        Move-Item -Force -LiteralPath $Staged -Destination $Dest
    } catch {
        Remove-Item -Force -LiteralPath $Staged -ErrorAction SilentlyContinue
        throw
    }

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
