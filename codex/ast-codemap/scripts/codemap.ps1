$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Root = Split-Path -Parent $ScriptDir

if ($env:CODEMAP_BIN -and $env:CODEMAP_BIN -ne $MyInvocation.MyCommand.Path) {
  if (-not (Test-Path -LiteralPath $env:CODEMAP_BIN -PathType Leaf)) {
    [Console]::Error.WriteLine("codemap: CODEMAP_BIN does not exist: $($env:CODEMAP_BIN)")
    exit 1
  }
  & $env:CODEMAP_BIN @args
  exit $LASTEXITCODE
}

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
  foreach ($schemaSub in @("schemas", "schemas\manifests")) {
    $schemaDir = Join-Path $Root $schemaSub
    if (Test-Path -LiteralPath $schemaDir -PathType Container) {
      $newer = Get-ChildItem -LiteralPath $schemaDir -File -Filter "*.schema.json" | Where-Object { $_.LastWriteTimeUtc -gt $binTime } | Select-Object -First 1
      if ($null -ne $newer) {
        return $false
      }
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
} elseif ($HOME) {
  $DataDir = Join-Path $HOME ".cache\codemap"
} else {
  $DataDir = ""
}

$PkgVer = ""
$RepoUrl = ""
$CargoToml = Join-Path $Root "Cargo.toml"
$PluginJson = Join-Path $Root "plugin.json"
if (-not (Test-Path -LiteralPath $PluginJson -PathType Leaf)) {
  $PluginJson = Join-Path $Root ".claude-plugin/plugin.json"
}
$PluginYaml = Join-Path $Root "plugin.yaml"
$Manifest = $null
$YamlVer = ""
if (Test-Path -LiteralPath $PluginJson -PathType Leaf) {
  $Manifest = Get-Content -Raw -LiteralPath $PluginJson | ConvertFrom-Json
  if ($Manifest.repository -is [string]) {
    $RepoUrl = $Manifest.repository
  } elseif ($null -ne $Manifest.repository -and $null -ne $Manifest.repository.url) {
    $RepoUrl = [string]$Manifest.repository.url
  }
} elseif (Test-Path -LiteralPath $PluginYaml -PathType Leaf) {
  foreach ($line in (Get-Content -LiteralPath $PluginYaml)) {
    if ($line.StartsWith("version:")) {
      $YamlVer = $line.Substring(8).Trim().Trim('"').Trim("'")
    } elseif ($line.StartsWith("homepage:")) {
      $RepoUrl = $line.Substring(9).Trim().Trim('"').Trim("'")
    }
  }
}
if ($RepoUrl) {
  $RepoUrl = $RepoUrl.TrimEnd("/")
  if ($RepoUrl.EndsWith(".git")) {
    $RepoUrl = $RepoUrl.Substring(0, $RepoUrl.Length - 4)
  }
}
if (Test-Path -LiteralPath $CargoToml -PathType Leaf) {
  $inPackage = $false
  foreach ($line in (Get-Content -LiteralPath $CargoToml)) {
    $trimmed = $line.Trim()
    if (-not $trimmed -or $trimmed.StartsWith("#")) {
      continue
    }
    if ($trimmed.StartsWith("[")) {
      $hashIdx = $trimmed.IndexOf("#")
      $header = if ($hashIdx -ge 0) { $trimmed.Substring(0, $hashIdx).Trim() } else { $trimmed }
      $inPackage = ($header -eq "[package]")
      continue
    }
    if ($inPackage -and $trimmed.StartsWith("version")) {
      $rest = $trimmed.Substring(7)
      if ($rest.Length -gt 0 -and ($rest[0] -eq '=' -or [char]::IsWhiteSpace($rest[0]))) {
        $rest = $rest.TrimStart()
        if ($rest.StartsWith("=")) {
          $rest = $rest.Substring(1).TrimStart()
          if ($rest.StartsWith('"')) {
            $endQuote = $rest.IndexOf('"', 1)
            if ($endQuote -gt 1) {
              $PkgVer = $rest.Substring(1, $endQuote - 1)
              break
            }
          }
        }
      }
    }
  }
} elseif ($null -ne $Manifest) {
  $PkgVer = $Manifest.version
} elseif ($YamlVer) {
  $PkgVer = $YamlVer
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
  [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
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
  if (-not $DataDir) {
    [Console]::Error.WriteLine("codemap: neither PLUGIN_DATA, CLAUDE_PLUGIN_DATA, LOCALAPPDATA, nor HOME is set")
    return $false
  }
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
  $tmpDir = Join-Path $DataDir ("tmp." + [System.Guid]::NewGuid().ToString("N"))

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
    $mutex = [System.Threading.Mutex]::new($false, "Local\codemap-install-$PkgVer")
    $locked = $false
    try {
      try {
        $locked = $mutex.WaitOne(30000)
      } catch [System.Threading.AbandonedMutexException] {
        $locked = $true
      }
      if (-not (Test-Path -LiteralPath $releaseBin -PathType Leaf)) {
        Move-Item -LiteralPath $extracted -Destination $releaseBin -Force
      }
    } finally {
      if ($locked) {
        $mutex.ReleaseMutex()
      }
      $mutex.Dispose()
    }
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
$SourceBuild = $false
if ($env:CODEMAP_BUILD_FROM_SOURCE) {
  $SourceBuild = $true
} elseif ((Test-Path -LiteralPath $CargoToml -PathType Leaf) -and ($null -ne $CargoCmd)) {
  $SourceBuild = $true
}

if (-not $SourceBuild) {
  $FoundCmd = Get-Command codemap.exe -ErrorAction SilentlyContinue
  if ($null -ne $FoundCmd -and $FoundCmd.Source -ne $BundledBin -and $FoundCmd.Source -ne $MyInvocation.MyCommand.Path) {
    $verOut = (& $FoundCmd.Source --version 2>$null)
    if (-not $PkgVer -or ($verOut -eq "codemap $PkgVer")) {
      & $FoundCmd.Source @args
      exit $LASTEXITCODE
    }
  }

  if ($DataDir -and $PkgVer) {
    $ReleaseBin = Join-Path $DataDir "bin\v$PkgVer\codemap.exe"
    if (Test-Path -LiteralPath $ReleaseBin -PathType Leaf) {
      & $ReleaseBin @args
      exit $LASTEXITCODE
    }
  }

  if (-not $env:CODEMAP_NO_DOWNLOAD) {
    if (Try-DownloadRelease) {
      $ReleaseBin = Join-Path $DataDir "bin\v$PkgVer\codemap.exe"
      & $ReleaseBin @args
      exit $LASTEXITCODE
    }
  }
}

if (-not (Test-Path -LiteralPath $CargoToml -PathType Leaf)) {
  [Console]::Error.WriteLine("codemap: no codemap $PkgVer binary for this plugin: no ``codemap`` on PATH reports ``codemap $PkgVer``, none is cached in $DataDir\bin, and the release download failed or CODEMAP_NO_DOWNLOAD is set (release: $RepoUrl/releases/tag/v$PkgVer)")
  exit 1
}

if ($null -eq $CargoCmd) {
  [Console]::Error.WriteLine("codemap: cargo is not on PATH, so this source checkout cannot build codemap; install Rust (https://rustup.rs)")
  exit 1
}

& cargo build --release --locked --quiet --manifest-path $CargoToml 2>&1 | ForEach-Object { [Console]::Error.WriteLine($_) }
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& $LocalBin @args
exit $LASTEXITCODE
