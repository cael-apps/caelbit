#!/usr/bin/env bash
# Runs one layer of CaelBit's tests, the same way in the pipeline and in a workspace.
#
#   scripts/ci/run.sh fmt          the layout of the Rust code (rustfmt): looks, changes nothing
#   scripts/ci/run.sh clippy       likely mistakes in the Rust code (clippy): looks, changes nothing
#   scripts/ci/run.sh rust-linux   the Rust tests, natively on Linux
#   scripts/ci/run.sh rust-wine    the same tests built as Windows programs, run under Wine
#   scripts/ci/run.sh interop      whole sessions with the official MCP client libraries
#   scripts/ci/run.sh ui           the interface in a browser against a fake back end
#   scripts/ci/run.sh e2e          the real app (Linux build) against the stand-in game
#   scripts/ci/run.sh tools        the pipeline scripts' own tests (needs only Python)
#
# What each layer needs is installed by scripts/ci/install.sh.
set -euo pipefail
cd "$(dirname "$0")/../.."
[ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
export CARGO_TERM_COLOR="${CARGO_TERM_COLOR:-never}"
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="${CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER:-x86_64-w64-mingw32-gcc}"
export AR_x86_64_pc_windows_gnu="${AR_x86_64_pc_windows_gnu:-x86_64-w64-mingw32-ar}"

# The library crates. (The window itself, crate "caelbit", has no Rust tests of its own and needs
# the graphical libraries to build; the e2e layer builds and drives it.)
crates="-p caelbit-core -p caelbit-app -p caelbit-mcp"

case "${1:-}" in
  fmt)
    # Only looks. `cargo fmt --all` is what lays the files out; run it before every commit.
    if ! cargo fmt --all --check; then
      echo
      echo "The Rust code isn't laid out the way rustfmt lays it out. The differences are above. The files:"
      cargo fmt --all --check -- --files-with-diff 2>&1 | sed 's/^/  /' || true
      echo "Run \`cargo fmt --all\` and commit what it changes."
      exit 1
    fi
    echo "The Rust code is laid out the way rustfmt lays it out."
    ;;

  clippy-linux)
    cargo clippy $crates --all-targets -- -D warnings
    ;;

  clippy-windows)
    cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
    ;;

  clippy)
    # Only looks. Twice, because each system has code of its own, which is only looked at when
    # building for that system: the libraries for Linux, then everything, the window too, for
    # Windows. Both always run, so one run shows all there is to put right.
    linux="$crates --all-targets"
    windows="--workspace --all-targets --target x86_64-pc-windows-gnu"
    clean=yes
    for what in "$linux" "$windows"; do
      echo "== cargo clippy $what"
      cargo clippy $what -- -D warnings || clean=no
    done
    if [ "$clean" = no ]; then
      echo
      echo "Clippy has something to say about the Rust code, or couldn't look at it. The details are above. The places:"
      for what in "$linux" "$windows"; do
        cargo clippy $what --message-format short -- -D warnings 2>&1 | grep -E '^(crates|app)/' || true
      done | sort -u | sed 's/^/  /'
      echo "On a Windows PC, \`cargo clippy --workspace --all-targets\` shows all of them but those in code that is only for Linux."
      exit 1
    fi
    echo "Clippy has nothing to say about the Rust code."
    ;;

  rust-linux)
    cargo build -p caelbit-core --bin testtarget
    cargo test $crates
    ;;

  rust-wine)
    export WINEDEBUG=-all WINEPREFIX="${WINEPREFIX:-/tmp/wineprefix}" PATH="/usr/lib/wine:$PATH"
    target=x86_64-pc-windows-gnu
    cargo build -p caelbit-core --bin testtarget --target "$target"
    # build every test as a Windows program, and collect their paths
    tests=$(cargo test $crates --target "$target" --no-run --message-format=json-render-diagnostics | python3 -c '
import json, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-artifact" and m.get("profile", {}).get("test") and m.get("executable"):
        print(m["executable"])')
    [ -n "$tests" ] || { echo "no test programs were built" >&2; exit 1; }
    for t in $tests; do
      echo "== $(basename "$t")"
      # Skip Wine-only symlink test: Wine does not surface Linux-backed symlinks as Win32
      # reparse points; this test runs natively in rust-linux and on real Windows.
      wine64 "$t" --test-threads=1 --skip util::tests::validate_read_and_write_reject_dirs_empty_nul_and_symlinks
    done
    ;;

  interop)
    (cd crates/caelbit-mcp/interop && npm ci --no-audit --no-fund)
    cargo build -p caelbit-core --bin testtarget
    cargo build -p caelbit-mcp --example serve --bin caelbit-claude
    python3 -I crates/caelbit-mcp/interop/run_interop.py
    ;;

  ui)
    (cd app/ui-test && python3 -I run_ui_test.py)
    ;;

  e2e)
    cargo build -p caelbit
    cargo build -p caelbit-core --bin testtarget
    cargo build -p caelbit-mcp --bin caelbit-claude
    pkill -f Xvfb || true
    python3 -I app/e2e/run_e2e.py
    ;;

  tools)
    python3 -I scripts/ci/test_release_tools.py
    python3 -I scripts/ci/test_pipeline_result.py
    python3 -I scripts/ci/test_already_passed.py
    python3 -I scripts/ci/already_passed.py --self-test
    python3 -I scripts/ci/check_locales.py --self-test
    python3 -I scripts/ci/cael_ui_conformance.py --self-test
    python3 -I scripts/ci/privacy_check.py --self-test
    ;;

  *)
    echo "usage: scripts/ci/run.sh fmt | clippy | rust-linux | rust-wine | interop | ui | e2e | tools" >&2
    exit 2
    ;;
esac
