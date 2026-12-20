#!/bin/sh
set -eu

os=$(uname -s)
arch=$(uname -m)
case "$os:$arch" in
  Darwin:arm64|Darwin:aarch64) TARGET=aarch64-apple-darwin ;;
  Darwin:x86_64) TARGET=x86_64-apple-darwin ;;
  *) echo "codemap: unsupported platform $os:$arch. Requires macOS on Apple Silicon or Intel." >&2; exit 1 ;;
esac

REPO="jmclaughlin724/ast-codemap"
if [ -n "${CODEMAP_INSTALL_DIR:-}" ]; then
  INSTALL_DIR="$CODEMAP_INSTALL_DIR"
elif [ -n "${HOME:-}" ]; then
  INSTALL_DIR="${HOME}/.local/bin"
else
  echo "codemap: neither CODEMAP_INSTALL_DIR nor HOME is set; refusing to install into /tmp" >&2
  exit 1
fi

if [ "${1:-}" = "--activate" ]; then
  [ "$#" = 2 ] || { echo "usage: scripts/install.sh --activate SHA256" >&2; exit 1; }
  root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
  dest=${CODEMAP_INSTALL_DIR:?Set CODEMAP_INSTALL_DIR to a private installation directory outside Cargo outputs}
  source_bin="${CARGO_TARGET_DIR:-$root/target}/release/codemap"
  name=codemap
  expected=$2
  version="codemap $(jq -er '.version' "$root/plugin.json")"
  umask 077
  case "$dest/" in
    */target/*|*/../*|*/./*|*//*) echo "Unsafe installation path: $dest" >&2; exit 1 ;;
    /*) ;;
    *) echo "An absolute installation path is required" >&2; exit 1 ;;
  esac
  if [ ! -f "$source_bin" ] || [ -L "$source_bin" ]; then
    echo "A regular build artifact is required" >&2
    exit 1
  fi
  cargo_output=$(CDPATH='' cd -P -- "$(dirname -- "$source_bin")/.." && pwd -P)
  case "$dest/" in
    "$cargo_output/"*) echo "Refusing to activate inside Cargo outputs" >&2; exit 1 ;;
  esac
  checked_parent=$(CDPATH='' cd -P -- "$(dirname -- "$dest")" && pwd -P)
  if [ "$checked_parent" != "$(dirname -- "$dest")" ]; then
    echo "Refusing a redirected installation parent" >&2
    exit 1
  fi
  for directory in "$dest" "$dest/verified-tools" "$dest/verified-tools/dispatch"; do
    if [ -L "$directory" ]; then
      echo "Refusing a redirected installation directory: $directory" >&2
      exit 1
    fi
    if [ ! -d "$directory" ]; then mkdir "$directory"; fi
  done
  if [ -L "$dest/$name.sha256" ]; then
    echo "Refusing a redirected checksum file" >&2
    exit 1
  fi
  lock="$dest/.$name.installing"
  if ! mkdir "$lock"; then
    echo "Installation already in progress or interrupted: $lock" >&2
    exit 1
  fi
  trap 'rm -f "$lock/candidate" "$lock/next" "$lock/approved"; rmdir "$lock"' EXIT
  trap 'exit 1' HUP INT TERM
  previous=missing
  if [ -e "$dest/$name" ] || [ -L "$dest/$name" ]; then
    previous=$(readlink "$dest/$name") || { echo "Refusing to replace an unmanaged executable" >&2; exit 1; }
    old=$(shasum -a 256 "$dest/$name")
    [ "$(cat "$dest/$name.sha256")" = "${old%% *}  $name" ] || { echo "Invalid installed checksum" >&2; exit 1; }
    [ "$previous" = "verified-tools/${old%% *}/$name" ] || { echo "Installed digest changed" >&2; exit 1; }
  fi
  actual=$(shasum -a 256 "$source_bin")
  hash=${actual%% *}
  [ "$hash" = "$expected" ] || { echo "$name source SHA-256 mismatch" >&2; exit 1; }
  cp "$source_bin" "$lock/candidate"
  chmod 500 "$lock/candidate"
  staged=$(shasum -a 256 "$lock/candidate")
  [ "${staged%% *}" = "$hash" ] || { echo "Staged digest changed" >&2; exit 1; }
  reported=$("$lock/candidate" --version </dev/null)
  [ "$reported" = "$version" ] || { echo "$name version mismatch: $reported" >&2; exit 1; }
  folder="$dest/verified-tools/$hash"
  if [ ! -d "$folder" ]; then mkdir "$folder"; fi
  [ ! -L "$folder" ] || exit 1
  if [ -L "$folder/$name" ]; then echo "Refusing a linked release file" >&2; exit 1; fi
  if [ ! -e "$folder/$name" ]; then ln "$lock/candidate" "$folder/$name"; fi
  [ ! -L "$folder/$name" ] && [ -x "$folder/$name" ] || exit 1
  cmp "$lock/candidate" "$folder/$name"
  ln -s "verified-tools/$hash/$name" "$lock/next"
  after=$(shasum -a 256 "$source_bin")
  [ "$actual" = "$after" ] || { echo "Build changed during activation" >&2; exit 1; }
  printf '%s  %s\n' "$hash" "$name" > "$lock/approved"
  if [ "$previous" = missing ]; then
    ln -s "verified-tools/$hash/$name" "$dest/$name"
  else
    now=$(readlink "$dest/$name")
    checked=$(shasum -a 256 "$dest/$name")
    [ "$now" = "$previous" ] && [ "$checked" = "$old" ] || { echo "Destination changed during activation" >&2; exit 1; }
    mv -f "$lock/next" "$dest/$name"
  fi
  mv -f "$lock/approved" "$dest/$name.sha256"
  echo "$hash  $dest/$name"
  exit 0
fi

download() {
  url="$1"
  dest="$2"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --retry 3 --connect-timeout 10 "$url" -o "$dest"
  elif command -v wget >/dev/null 2>&1; then
    wget -q --tries=3 --timeout=30 -O "$dest" "$url"
  else
    echo "codemap: neither curl nor wget is installed" >&2
    exit 1
  fi
}

sha256_file() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{print tolower($1)}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{print tolower($1)}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$1" | awk '{print tolower($NF)}'
  else
    echo "codemap: no sha256 tool found (sha256sum, shasum, or openssl required)" >&2
    exit 1
  fi
}

ARCHIVE="codemap-${TARGET}.tar.gz"

if [ -n "${CODEMAP_RELEASE_BASE_URL:-}" ]; then
  BASE_URL="${CODEMAP_RELEASE_BASE_URL%/}"
elif [ -n "${CODEMAP_VERSION:-}" ]; then
  VER="${CODEMAP_VERSION#v}"
  BASE_URL="https://github.com/${REPO}/releases/download/v${VER}"
else
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
fi

STAGED=""
TMP_DIR=$(mktemp -d 2>/dev/null || mktemp -d -t codemap-install)
trap 'rm -rf "$TMP_DIR"; [ -n "$STAGED" ] && rm -f "$STAGED"' EXIT INT TERM

echo "Downloading ${ARCHIVE}..."
download "${BASE_URL}/${ARCHIVE}" "${TMP_DIR}/${ARCHIVE}"
download "${BASE_URL}/SHA256SUMS" "${TMP_DIR}/SHA256SUMS"

EXPECTED=$(awk -v f="$ARCHIVE" '$2 == f || $2 == ("*" f) { print tolower($1) }' "${TMP_DIR}/SHA256SUMS")
ACTUAL=$(sha256_file "${TMP_DIR}/${ARCHIVE}")

if [ -z "$EXPECTED" ] || [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "codemap: SHA-256 verification failed for ${ARCHIVE} (expected ${EXPECTED:-missing}, got ${ACTUAL:-missing})" >&2
  exit 1
fi
echo "Verified SHA-256 (${ACTUAL})"

tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${TMP_DIR}"
EXTRACTED="${TMP_DIR}/codemap-${TARGET}/codemap"
if [ ! -f "$EXTRACTED" ] || [ -L "$EXTRACTED" ]; then
  echo "codemap: archive did not contain expected binary codemap-${TARGET}/codemap" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
STAGED=$(mktemp "${INSTALL_DIR}/.codemap.tmp.XXXXXX")
cp "$EXTRACTED" "$STAGED"
chmod +x "$STAGED"
reported=$("$STAGED" --version </dev/null)
case "$reported" in
  "codemap "?*) ;;
  *) echo "codemap: invalid version response: $reported" >&2; exit 1 ;;
esac
if [ -n "${CODEMAP_VERSION:-}" ] && [ "$reported" != "codemap ${CODEMAP_VERSION#v}" ]; then
  echo "codemap: downloaded binary reports '$reported', expected codemap ${CODEMAP_VERSION#v}" >&2
  exit 1
fi
cmp "$EXTRACTED" "$STAGED"
if [ -d "${INSTALL_DIR}/codemap" ] || [ -L "${INSTALL_DIR}/codemap" ] || [ -e "${INSTALL_DIR}/codemap.sha256" ]; then
  echo "codemap: refusing to overwrite a directory or a managed installation" >&2
  exit 1
fi
mv -f "$STAGED" "${INSTALL_DIR}/codemap"
STAGED=""

echo "Installed $reported -> ${INSTALL_DIR}/codemap"
case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo ""
    echo "Add ${INSTALL_DIR} to your PATH to run 'codemap' directly:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
