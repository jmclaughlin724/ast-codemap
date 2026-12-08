#!/bin/sh
set -eu

# Standalone SHA-256-verified installer for ast-codemap (`codemap` CLI) (macOS & Linux, x86_64 & arm64).
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/jmclaughlin724/ast-codemap/master/scripts/install.sh | sh
# Options (via environment variables):
#   CODEMAP_VERSION       Install a specific version (e.g. 0.3.0); defaults to latest release.
#   CODEMAP_INSTALL_DIR   Destination directory; defaults to $HOME/.local/bin.

REPO="jmclaughlin724/ast-codemap"
INSTALL_DIR="${CODEMAP_INSTALL_DIR:-${HOME:-/tmp}/.local/bin}"

detect_target() {
  os=$(uname -s 2>/dev/null || true)
  arch=$(uname -m 2>/dev/null || true)
  case "$os:$arch" in
    Darwin:arm64|Darwin:aarch64) echo "aarch64-apple-darwin" ;;
    Darwin:x86_64) echo "x86_64-apple-darwin" ;;
    Linux:x86_64|Linux:amd64) echo "x86_64-unknown-linux-gnu" ;;
    Linux:aarch64|Linux:arm64) echo "aarch64-unknown-linux-gnu" ;;
    *)
      echo "codemap: unsupported platform ${os}:${arch}. Install via 'cargo install ast-codemap' or grab a release from https://github.com/${REPO}/releases" >&2
      exit 1
      ;;
  esac
}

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

TARGET=$(detect_target)
ARCHIVE="codemap-${TARGET}.tar.gz"

if [ -n "${CODEMAP_VERSION:-}" ]; then
  VER="${CODEMAP_VERSION#v}"
  BASE_URL="https://github.com/${REPO}/releases/download/v${VER}"
else
  BASE_URL="https://github.com/${REPO}/releases/latest/download"
fi

TMP_DIR=$(mktemp -d 2>/dev/null || mktemp -d -t codemap-install)
trap 'rm -rf "$TMP_DIR"' EXIT INT TERM

echo "Downloading ${ARCHIVE}..."
download "${BASE_URL}/${ARCHIVE}" "${TMP_DIR}/${ARCHIVE}"
download "${BASE_URL}/SHA256SUMS" "${TMP_DIR}/SHA256SUMS"

EXPECTED=$(awk -v f="$ARCHIVE" '$2 == f || $2 == ("*" f) { print tolower($1); exit }' "${TMP_DIR}/SHA256SUMS")
ACTUAL=$(sha256_file "${TMP_DIR}/${ARCHIVE}")

if [ -z "$EXPECTED" ] || [ "$EXPECTED" != "$ACTUAL" ]; then
  echo "codemap: SHA-256 verification failed for ${ARCHIVE} (expected ${EXPECTED:-missing}, got ${ACTUAL:-missing})" >&2
  exit 1
fi
echo "Verified SHA-256 (${ACTUAL})"

tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "${TMP_DIR}"
EXTRACTED="${TMP_DIR}/codemap-${TARGET}/codemap"
if [ ! -f "$EXTRACTED" ]; then
  echo "codemap: archive did not contain expected binary codemap-${TARGET}/codemap" >&2
  exit 1
fi

mkdir -p "$INSTALL_DIR"
chmod +x "$EXTRACTED"
mv -f "$EXTRACTED" "${INSTALL_DIR}/codemap"

echo "Installed $("${INSTALL_DIR}/codemap" --version) -> ${INSTALL_DIR}/codemap"
case ":${PATH:-}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo ""
    echo "Add ${INSTALL_DIR} to your PATH to run 'codemap' directly:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
