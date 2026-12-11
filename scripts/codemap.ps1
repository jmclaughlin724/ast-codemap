# Auto-bootstrapping Windows launcher for ast-codemap across Claude Code, Codex, Antigravity, and Hermes.
# It resolves the binary in the order `scripts/codemap` documents.
# All download/build output goes to stderr so MCP stdio and hook stdout stay pure JSON.
$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Root = Split-Path -Parent $ScriptDir

$BundledBin = Join-Path $ScriptDir "codemap-bin.exe"
if (Test-Path -LiteralPath $BundledBin -PathType Leaf) {
  & $BundledBin @args
  exit $LASTEXITCODE
}

function Test-FreshBinary {
  param([string]$BinPath)
  if (-not (Test-Path -LiteralPath $BinPath -PathType Leaf)) {
    return $false
  }
  $binTime = (Get-Item -LiteralPath $BinPath).LastWriteTimeUtc
  foreach ($rel in @("Cargo.toml", "Cargo.lock", "build.rs", "schemas\package.json")) {
    $p = Join-Path $Root $rel
    if ((Test-Path -LiteralPath $p -PathType Leaf) -and ((Get-Item -LiteralPath $p).LastWriteTimeUtc -gt $binTime)) {
      return $false
    }
  }
  # build.rs reads the top-level schemas/*.schema.json.
  $schemaDir = Join-Path $Root "schemas"
  if (Test-Path -LiteralPath $schemaDir -PathType Container) {
    $newer = Get-ChildItem -LiteralPath $schemaDir -File -Filter "*.schema.json" | Where-Object { $_.LastWriteTimeUtc -gt $binTime } | Select-Object -First 1
    if ($null -ne $newer) {
      return $false
    }
  }
  $srcDir = Join-Path $Root "src"
  if (Test-Path -LiteralPath $srcDir -PathType Container) {
    $newer = Get-ChildItem -LiteralPath $srcDir -Recurse -File | Where-Object { $_.LastWriteTimeUtc -gt $binTime } | Select-Object -First 1
    if ($null -ne $newer) {
      return $false
    }
  }
  return $true
}

$LocalBin = Join-Path $Root "target\release\codemap.exe"
if (Test-FreshBinary $LocalBin) {
  & $LocalBin @args
  exit $LASTEXITCODE
}

if ($env:PLUGIN_DATA) {
  $DataDir = $env:PLUGIN_DATA
} elseif ($env:CLAUDE_PLUGIN_DATA) {
  $DataDir = $env:CLAUDE_PLUGIN_DATA
} elseif ($env:LOCALAPPDATA) {
  $DataDir = Join-Path $env:LOCALAPPDATA "codemap"
} else {
  $DataDir = Join-Path $HOME ".cache\codemap"
}

$PkgVer = ""
$RepoUrl = ""
$CargoToml = Join-Path $Root "Cargo.toml"
# The Claude Code plugin folder keeps its manifest in .claude-plugin/; the other plugins and the
# source checkout keep it at the root.
$PluginJson = Join-Path $Root "plugin.json"
if (-not (Test-Path -LiteralPath $PluginJson -PathType Leaf)) {
  $PluginJson = Join-Path $Root ".claude-plugin/plugin.json"
}
$Manifest = $null
if (Test-Path -LiteralPath $PluginJson -PathType Leaf) {
  $Manifest = Get-Content -Raw -LiteralPath $PluginJson | ConvertFrom-Json
  $RepoUrl = $Manifest.repository
}
if (Test-Path -LiteralPath $CargoToml -PathType Leaf) {
  foreach ($line in (Get-Content -LiteralPath $CargoToml)) {
    $trimmed = $line.Trim()
    if ($trimmed.StartsWith('version = "') -and $trimmed.EndsWith('"')) {
      $PkgVer = $trimmed.Substring(11, $trimmed.Length - 12)
      break
    }
  }
} elseif ($null -ne $Manifest) {
  $PkgVer = $Manifest.version
}

function Get-WindowsTarget {
  $arch = ""
  try {
    $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
  } catch {
    $arch = $env:PROCESSOR_ARCHITECTURE
  }
  switch ($arch.ToUpperInvariant()) {
    "ARM64" { return "aarch64-pc-windows-msvc" }
    "X64" { return "x86_64-pc-windows-msvc" }
    "AMD64" { return "x86_64-pc-windows-msvc" }
    default { return $null }
  }
}

function Get-RemoteFile {
  param([string]$Url, [string]$Dest)
  $uri = [System.Uri]::new($Url)
  if ($uri.IsFile) {
    Copy-Item -LiteralPath $uri.LocalPath -Destination $Dest -Force
    return
  }
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  $headers = @{}
  $token = if ($env:CODEMAP_GITHUB_TOKEN) { $env:CODEMAP_GITHUB_TOKEN } elseif ($env:GITHUB_TOKEN) { $env:GITHUB_TOKEN } else { $env:GH_TOKEN }
  if ($token -and $Url.StartsWith("https://github.com/")) {
    $headers["Authorization"] = "Bearer $token"
  }
  $params = @{
    Uri = $Url
    OutFile = $Dest
    TimeoutSec = 30
    Headers = $headers
  }
  if ($PSVersionTable.PSVersion.Major -lt 6) {
    $params["UseBasicParsing"] = $true
  }
  Invoke-WebRequest @params | Out-Null
}

function Try-DownloadRelease {
  if (-not $PkgVer) { return $false }
  $target = Get-WindowsTarget
  if (-not $target) {
    [Console]::Error.WriteLine("codemap: no release archive is built for this Windows architecture")
    return $false
  }
  if (-not $env:CODEMAP_RELEASE_BASE_URL -and -not $RepoUrl) {
    [Console]::Error.WriteLine("codemap: $PluginJson names no repository to download the release from")
    return $false
  }

  $archive = "codemap-$target.zip"
  $baseUrl = if ($env:CODEMAP_RELEASE_BASE_URL) {
    $env:CODEMAP_RELEASE_BASE_URL.TrimEnd("/")
  } else {
    "$RepoUrl/releases/download/v$PkgVer"
  }
  $releaseDir = Join-Path $DataDir "bin\v$PkgVer"
  $releaseBin = Join-Path $releaseDir "codemap.exe"
  $tmpDir = Join-Path $DataDir "tmp.$PID"

  New-Item -ItemType Directory -Path $tmpDir -Force | Out-Null
  New-Item -ItemType Directory -Path $releaseDir -Force | Out-Null

  try {
    $archivePath = Join-Path $tmpDir $archive
    $sumsPath = Join-Path $tmpDir "SHA256SUMS"
    Get-RemoteFile "$baseUrl/$archive" $archivePath
    Get-RemoteFile "$baseUrl/SHA256SUMS" $sumsPath

    $expected = $null
    foreach ($line in (Get-Content -LiteralPath $sumsPath)) {
      $parts = $line.Trim().Split(' ', 2, [StringSplitOptions]::RemoveEmptyEntries)
      if ($parts.Length -eq 2 -and $parts[0].Length -eq 64) {
        $entryFile = $parts[1].Trim().TrimStart('*')
        if ($entryFile -eq $archive) {
          $expected = $parts[0].ToLowerInvariant()
          break
        }
      }
    }
    $actual = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if (-not $expected -or $expected -ne $actual) {
      [Console]::Error.WriteLine("codemap: SHA-256 verification failed for $archive (expected $expected, got $actual)")
      if ($env:CODEMAP_RELEASE_BASE_URL) {
        exit 1
      }
      return $false
    }

    Expand-Archive -LiteralPath $archivePath -DestinationPath $tmpDir -Force
    $extracted = Join-Path $tmpDir "codemap-$target\codemap.exe"
    if (-not (Test-Path -LiteralPath $extracted -PathType Leaf)) {
      [Console]::Error.WriteLine("codemap: $archive holds no codemap-$target\codemap.exe")
      return $false
    }
    Move-Item -LiteralPath $extracted -Destination $releaseBin -Force
    return $true
  } catch {
    [Console]::Error.WriteLine("codemap: downloading the $PkgVer release from $baseUrl failed: $_")
    return $false
  } finally {
    if (Test-Path -LiteralPath $tmpDir) {
      Remove-Item -LiteralPath $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
  }
}

$CargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
# A source checkout with cargo builds from its source; everything else runs a released binary.
$SourceBuild = $false
if ($env:CODEMAP_BUILD_FROM_SOURCE) {
  $SourceBuild = $true
} elseif ((Test-Path -LiteralPath $CargoToml -PathType Leaf) -and ($null -ne $CargoCmd)) {
  $SourceBuild = $true
}

if (-not $SourceBuild) {
  $ReleaseBin = Join-Path $DataDir "bin\v$PkgVer\codemap.exe"
  if ($PkgVer -and (Test-Path -LiteralPath $ReleaseBin -PathType Leaf)) {
    & $ReleaseBin @args
    exit $LASTEXITCODE
  }

  $FoundCmd = Get-Command codemap.exe -ErrorAction SilentlyContinue
  if ($null -ne $FoundCmd -and $FoundCmd.Source -ne $BundledBin) {
    $verOut = (& $FoundCmd.Source --version 2>$null)
    if (-not $PkgVer -or ($verOut -eq "codemap $PkgVer")) {
      & $FoundCmd.Source @args
      exit $LASTEXITCODE
    }
  }

  if (-not $env:CODEMAP_NO_DOWNLOAD) {
    if (Try-DownloadRelease) {
      & $ReleaseBin @args
      exit $LASTEXITCODE
    }
  }
}

# A plugin folder holds no source (no Cargo.toml), so only a source checkout builds the binary.
if (-not (Test-Path -LiteralPath $CargoToml -PathType Leaf)) {
  [Console]::Error.WriteLine("codemap: no codemap $PkgVer binary for this plugin: none is cached in $DataDir\bin, no ``codemap`` on PATH reports ``codemap $PkgVer``, and the release download failed or CODEMAP_NO_DOWNLOAD is set (release: $RepoUrl/releases/tag/v$PkgVer)")
  exit 1
}

if ($null -eq $CargoCmd) {
  [Console]::Error.WriteLine("codemap: cargo is not on PATH, so this source checkout cannot build codemap; install Rust (https://rustup.rs)")
  exit 1
}

& cmd.exe /c "cargo build --release --quiet --manifest-path `"$CargoToml`" 1>&2"
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& $LocalBin @args
exit $LASTEXITCODE
