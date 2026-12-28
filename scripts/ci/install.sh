#!/usr/bin/env bash
# Installs what a fresh Ubuntu 24.04 machine needs to build and test CaelBit: the pipeline's
# job container, or a new Claude workspace.
#
#   scripts/ci/install.sh base      Rust and the C build tools (needed by everything)
#   scripts/ci/install.sh cross     the Windows cross-compiler (building the Windows programs)
#   scripts/ci/install.sh wine      the cross-compiler and Wine (running tests as Windows programs)
#   scripts/ci/install.sh node      Node.js (the check with the official MCP client libraries)
#   scripts/ci/install.sh window    what the two window tests need (interface and end-to-end)
#
# Several can be given at once. It installs system packages, so it refuses to run outside a
# container unless CAELBIT_INSTALL_ON_HOST=1 is set.
set -euo pipefail
cd "$(dirname "$0")/../.."

if [ ! -f /.dockerenv ] && [ ! -f /run/.containerenv ] && [ "${CAELBIT_INSTALL_ON_HOST:-}" != "1" ]; then
  echo "This doesn't look like a container. To install system packages on this machine anyway, set CAELBIT_INSTALL_ON_HOST=1." >&2
  exit 1
fi

as_root() { if [ "$(id -u)" -eq 0 ]; then "$@"; else sudo "$@"; fi; }
# Only fetches something when a package is missing: the pipeline's image has them all.
apt_install() {
  dpkg -s "$@" >/dev/null 2>&1 && return 0
  [ -n "${apt_updated:-}" ] || { as_root apt-get update -q; apt_updated=1; }
  as_root env DEBIAN_FRONTEND=noninteractive apt-get install -y -q --no-install-recommends "$@"
}

for what in "$@"; do
  echo "::group::Installing: $what"
  case "$what" in
    base)
      apt_install build-essential pkg-config curl ca-certificates file git python3
      if ! command -v rustup >/dev/null 2>&1 && [ ! -x "$HOME/.cargo/bin/rustup" ]; then
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
      fi
      [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
      rustup toolchain install stable --profile minimal --component rustfmt --component clippy --target x86_64-pc-windows-gnu
      rustup default stable
      rustc --version
      ;;
    cross)
      apt_install mingw-w64
      ;;
    wine)
      apt_install mingw-w64 wine64
      ;;
    node)
      if ! command -v node >/dev/null 2>&1; then apt_install nodejs npm; fi
      node --version
      ;;
    window)
      apt_install libwebkit2gtk-4.1-dev libgtk-3-dev librsvg2-dev libayatana-appindicator3-dev \
        libssl-dev webkit2gtk-driver xvfb python3-pip
      if ! python3 -c 'import os, selenium; from playwright.sync_api import sync_playwright; p = sync_playwright().start(); ok = os.path.isfile(p.chromium.executable_path); p.stop(); raise SystemExit(0 if ok else 1)' 2>/dev/null; then
        python3 -m pip install --break-system-packages --quiet playwright selenium
        python3 -m playwright install --with-deps chromium
      fi
      [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
      command -v tauri-driver >/dev/null 2>&1 || cargo install tauri-driver --locked
      ;;
    *)
      echo "unknown: $what (base, cross, wine, node or window)" >&2
      exit 2
      ;;
  esac
  echo "::endgroup::"
done
