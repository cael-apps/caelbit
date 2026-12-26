"""Checks CaelBit's Claude connection with the official MCP client libraries (Node.js).

Each run is a whole session: list the tools, attach to the stand-in game, find its gold, change
it, freeze it. It is done seven ways:
  * straight to CaelBit's local address (HTTP), with the current client library in its three
    modes (2026-07-28 only / probe first / handshake) and with the earlier client library;
  * through the caelbit-claude helper program (the way the Claude desktop app connects), with the
    current library (2026-07-28 only, and handshake) and the earlier library.

Build first:
    cargo build -p caelbit-core --bin testtarget
    cargo build -p caelbit-mcp --example serve --bin caelbit-claude
    (cd crates/caelbit-mcp/interop && npm install)
Run:
    python3 -I crates/caelbit-mcp/interop/run_interop.py
"""
import json, os, socket, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
# where cargo puts what it builds (CARGO_TARGET_DIR moves it)
DEBUG = os.path.join(os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target"), "debug")
SERVE = os.path.join(DEBUG, "examples", "serve")
HELPER = os.path.join(DEBUG, "caelbit-claude")
TARGET = os.path.join(DEBUG, "testtarget")
KEY = "interop-key-0123456789abcdef"

for path in (SERVE, HELPER, TARGET, os.path.join(HERE, "node_modules")):
    if not os.path.exists(path):
        sys.exit(f"missing {path}: see the build steps at the top of this file")

with socket.socket() as s:
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]

server = subprocess.Popen([SERVE, str(port), KEY], stdout=subprocess.PIPE, text=True)
try:
    url = server.stdout.readline().split()[0]
    with tempfile.TemporaryDirectory() as tmp:
        # what CaelBit's own settings file holds once the connection is switched on
        settings = os.path.join(tmp, "settings.json")
        with open(settings, "w") as f:
            json.dump({"claude": {"enabled": True, "port": port, "token": KEY}}, f)
        runs = [
            ["v2.mjs", "pin", "http", url, KEY],
            ["v2.mjs", "auto", "http", url, KEY],
            ["v2.mjs", "legacy", "http", url, KEY],
            ["v1.mjs", "http", url, KEY],
            ["v2.mjs", "pin", "stdio", HELPER, settings],
            ["v2.mjs", "legacy", "stdio", HELPER, settings],
            ["v1.mjs", "stdio", HELPER, settings],
        ]
        failed = 0
        for script, *args in runs:
            r = subprocess.run(["node", os.path.join(HERE, script), *args, TARGET], cwd=HERE, timeout=120)
            if r.returncode != 0:
                failed += 1
                print(f"FAILED: {script} {' '.join(args[:2])}")
    print(f"INTEROP FAILED ({failed} of {len(runs)})" if failed else f"INTEROP PASSED ({len(runs)} runs)")
    sys.exit(1 if failed else 0)
finally:
    server.kill()
