"""Builds the two release zips: the Windows build and the source.

Build first (see README, "Building from source"):
    cargo build -p caelbit --release --target x86_64-pc-windows-gnu
    cargo build -p caelbit-mcp --bin caelbit-claude --release --target x86_64-pc-windows-gnu
    cargo build -p caelbit-mcp --bin caelbit-claude          # this computer's build: asked for the tool list
Run:
    python3 -I scripts/package.py 0.5.1 [output folder]

scripts/ci/release.sh build does all of this in one go; the pipeline uses it.

The Claude extension (CaelBit-for-Claude.mcpb) is packed with Anthropic's `mcpb` tool, which also
checks it. Point MCPB at the tool if it isn't on the PATH:  MCPB=/path/to/node_modules/.bin/mcpb
"""
import json, os, shutil, subprocess, sys, zipfile

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
VER = sys.argv[1]
DIST = os.path.abspath(sys.argv[2]) if len(sys.argv) > 2 else os.path.join(os.path.dirname(ROOT), "dist")
MCPB = os.environ.get("MCPB") or shutil.which("mcpb")
# where cargo puts what it builds (CARGO_TARGET_DIR moves it)
TARGET_DIR = os.environ.get("CARGO_TARGET_DIR") or os.path.join(ROOT, "target")
REL = os.path.join(TARGET_DIR, "x86_64-pc-windows-gnu", "release")
HELPER_HERE = os.path.join(TARGET_DIR, "debug", "caelbit-claude")

declared = [l.split('"')[1] for l in open(os.path.join(ROOT, "Cargo.toml")) if l.startswith("version")][0]
if declared != VER:
    sys.exit(f"Cargo.toml says version {declared}, not {VER}: bump the version first (Cargo.toml, app/tauri.conf.json, app/ui/index.html, README.md)")
if not MCPB:
    sys.exit("the mcpb tool wasn't found: npm install @anthropic-ai/mcpb, then set MCPB to node_modules/.bin/mcpb")

stage = os.path.join(DIST, "CaelBit")
shutil.rmtree(stage, ignore_errors=True)
os.makedirs(os.path.join(stage, "examples"))
shutil.copy2(os.path.join(REL, "caelbit.exe"), os.path.join(stage, "CaelBit.exe"))
shutil.copy2(os.path.join(REL, "WebView2Loader.dll"), stage)
shutil.copy2(os.path.join(REL, "caelbit-claude.exe"), stage)
shutil.copy2(os.path.join(ROOT, "README.md"), stage)
shutil.copy2(os.path.join(ROOT, "README.md"), os.path.join(stage, "README.txt"))
shutil.copy2(os.path.join(ROOT, "LICENSE"), os.path.join(stage, "LICENSE.txt"))
shutil.copy2(os.path.join(ROOT, "THIRD_PARTY_LICENSES.md"), stage)
for f in os.listdir(os.path.join(ROOT, "examples")):
    shutil.copy2(os.path.join(ROOT, "examples", f), os.path.join(stage, "examples"))

# ---- the extension for the Claude desktop app: the helper program plus a description of it
def helper_tools():
    """The tool names and descriptions, asked from the helper itself so they can't drift."""
    ask = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}}) + "\n"
    out = subprocess.run([HELPER_HERE, "--settings", os.path.join(DIST, "no-such-settings.json")], input=ask, capture_output=True, text=True, timeout=30).stdout
    return [{"name": t["name"], "description": t["description"]} for t in json.loads(out)["result"]["tools"]]

bundle = os.path.join(DIST, "bundle")
shutil.rmtree(bundle, ignore_errors=True)
os.makedirs(os.path.join(bundle, "server"))
manifest = json.load(open(os.path.join(ROOT, "crates", "caelbit-mcp", "bundle", "manifest.json"), encoding="utf-8"))
manifest["version"] = VER
manifest["tools"] = helper_tools()
assert len(manifest["tools"]) >= 20, manifest["tools"]
json.dump(manifest, open(os.path.join(bundle, "manifest.json"), "w", encoding="utf-8"), indent=2, ensure_ascii=False)
shutil.copy2(os.path.join(ROOT, "app", "icons", "icon.png"), os.path.join(bundle, "icon.png"))
shutil.copy2(os.path.join(REL, "caelbit-claude.exe"), os.path.join(bundle, "server", "caelbit-claude.exe"))
mcpb_file = os.path.join(stage, "CaelBit-for-Claude.mcpb")
subprocess.run([MCPB, "validate", os.path.join(bundle, "manifest.json")], check=True)
subprocess.run([MCPB, "pack", bundle, mcpb_file], check=True, stdout=subprocess.DEVNULL)
shutil.rmtree(bundle)

win = os.path.join(DIST, f"CaelBit-{VER}-windows-x64.zip")
with zipfile.ZipFile(win, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for dp, dn, fn in os.walk(stage):
        dn.sort()
        for f in sorted(fn):
            full = os.path.join(dp, f)
            z.write(full, os.path.relpath(full, DIST))

# ---- the source zip: exactly the files Git tracks at this commit, so it matches the version's tag
src = os.path.join(DIST, f"CaelBit-{VER}-source.zip")
if os.path.exists(src):
    os.remove(src)
if os.path.isdir(os.path.join(ROOT, ".git")):
    dirty = subprocess.run(["git", "-C", ROOT, "status", "--porcelain"], capture_output=True, text=True, check=True).stdout.strip()
    if dirty:
        print("note: there are changes that aren't committed; the source zip holds the last commit, without them")
    subprocess.run(["git", "-C", ROOT, "archive", "--format=zip", "-9", f"--prefix=caelbit-{VER}/", "-o", src, "HEAD"], check=True)
else:
    # not a Git checkout (an unpacked source zip): take the files that are there
    SKIP_DIRS = {"target", "__pycache__", ".git", ".forgejo", "node_modules"}
    with zipfile.ZipFile(src, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for dp, dn, fn in os.walk(ROOT):
            relp = os.path.relpath(dp, ROOT)
            dn[:] = sorted(d for d in dn if d not in SKIP_DIRS and os.path.join(relp, d).replace("\\", "/") not in ("app/gen", "./app/gen")
                           and os.path.abspath(os.path.join(dp, d)) != DIST)
            for f in sorted(fn):
                if f.endswith((".pyc", ".tmp")):
                    continue
                full = os.path.join(dp, f)
                z.write(full, os.path.join(f"caelbit-{VER}", os.path.relpath(full, ROOT)))
for p in (win, src):
    print(p, os.path.getsize(p))
