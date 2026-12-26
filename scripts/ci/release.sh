#!/usr/bin/env bash
# Builds the Windows release, and publishes it when the pipeline is building a version tag.
#
#   scripts/ci/release.sh build     build both Windows programs, check them, pack the zips into dist/
#   scripts/ci/release.sh check     see that the job can reach Forgejo's Releases (changes nothing)
#   scripts/ci/release.sh publish   attach dist/*.zip to a release for the tag (pipeline only)
#
# The version is the one in Cargo.toml. A tag vX.Y.Z has to match it.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-never}"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:-x86_64-w64-mingw32-gcc}"
export AR_x86_64_pc_windows_gnu="${AR_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-ar}"

version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
target=x86_64-pc-windows-gnu
out="${CARGO_TARGET_DIR:-target}/$target/release"

case "${1:-}" in
  build)
    ref="${GITHUB_REF:-}"
    if [[ "$ref" == refs/tags/v* && "${ref#refs/tags/v}" != "$version" ]]; then
      echo "The tag is ${ref#refs/tags/} but Cargo.toml says $version. Bump the version, or fix the tag." >&2
      exit 1
    fi
    # the release's text comes from CHANGELOG.md: no section for this version, no build
    python3 -I scripts/ci/publish_release.py notes "$version" > /dev/null
    echo "Building CaelBit $version for Windows"
    cargo build -p caelbit --release --target "$target"
    cargo build -p caelbit-mcp --bin caelbit-claude --release --target "$target"
    cargo build -p caelbit-mcp --bin caelbit-claude   # this machine's own build: package.py asks it for the tool list
    python3 -I scripts/ci/check_imports.py "$out/caelbit.exe" "$out/caelbit-claude.exe"
    (cd scripts/ci/tools && npm ci --no-audit --no-fund)
    MCPB="$PWD/scripts/ci/tools/node_modules/.bin/mcpb" python3 -I scripts/package.py "$version" dist
    ;;

  check)
    python3 -I scripts/ci/publish_release.py check
    ;;

  publish)
    python3 -I scripts/ci/publish_release.py publish "$version" "dist/CaelBit-$version-windows-x64.zip" "dist/CaelBit-$version-source.zip"
    ;;

  *)
    echo "usage: scripts/ci/release.sh build | check | publish" >&2
    exit 2
    ;;
esac
