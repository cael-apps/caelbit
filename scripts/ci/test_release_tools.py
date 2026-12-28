"""Tests for the release scripts: check_imports.py and publish_release.py.

    python3 -I scripts/ci/test_release_tools.py

Publishing is tested against a stand-in for Forgejo that runs on this machine for the length of
the test, so nothing is published anywhere.
"""
import http.server, importlib.util, json, os, re, subprocess, sys, tempfile, threading, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))


def load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


check_imports = load("check_imports")
publish_release = load("publish_release")
VERSION = re.search(r'^version *= *"(.*?)"', open(os.path.join(ROOT, "Cargo.toml")).read(), re.M).group(1)
_CHANGELOG_TEXT = open(os.path.join(ROOT, "CHANGELOG.md"), encoding="utf-8").read()
_LATEST_SECTION = re.search(r"^## \[?(\d+\.\d+\.\d+)\]?(?:[ \t]+-[ \t]+.*)?[ \t]*$", _CHANGELOG_TEXT, re.M)
PUBLISHED_VERSION = VERSION if publish_release.notes_for(VERSION) else (_LATEST_SECTION.group(1) if _LATEST_SECTION else VERSION)
TOKEN = "stand-in-token-9f2c"


class Imports(unittest.TestCase):
    def test_reads_the_names_out_of_objdump(self):
        text = "\tDLL Name: KERNEL32.dll\n\tvma: ...\n\tDLL Name: ws2_32.dll\n\tDLL Name: KERNEL32.dll\n"
        self.assertEqual(check_imports.imports_of(text), ["kernel32.dll", "ws2_32.dll"])

    def test_windows_own_files_are_fine(self):
        self.assertEqual(check_imports.not_allowed("caelbit-claude.exe", ["KERNEL32.dll", "ws2_32.dll", "api-ms-win-core-synch-l1-2-0.dll"]), [])

    def test_a_compiler_runtime_file_is_refused(self):
        self.assertEqual(check_imports.not_allowed("caelbit.exe", ["kernel32.dll", "libgcc_s_seh-1.dll", "libwinpthread-1.dll"]),
                         ["libgcc_s_seh-1.dll", "libwinpthread-1.dll"])

    def test_the_webview_loader_is_fine_for_the_window_only(self):
        self.assertEqual(check_imports.not_allowed("some/folder/CaelBit.exe", ["WebView2Loader.dll"]), [])
        self.assertEqual(check_imports.not_allowed("caelbit-claude.exe", ["WebView2Loader.dll"]), ["webview2loader.dll"])


class Size(unittest.TestCase):
    def test_a_helper_that_carries_caelbits_own_code_is_refused(self):
        # 0.14.0's was 5.3 MB: the list of Claude's actions named the code behind each of them, and
        # with that came the whole script engine
        said = check_imports.too_large("some/folder/caelbit-claude.exe", 5_288_960)
        self.assertIn("5.3 MB", said)
        self.assertIn("at most 2.0 MB", said)

    def test_a_small_helper_is_fine(self):
        self.assertIsNone(check_imports.too_large("caelbit-claude.exe", 1_500_000))

    def test_caelbit_itself_may_be_as_large_as_it_is(self):
        self.assertIsNone(check_imports.too_large("caelbit.exe", 18_463_744))


class Notes(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.path = os.path.join(self.dir.name, "CHANGELOG.md")
        with open(self.path, "w") as f:
            f.write("# What changed\n\nIntro.\n\n## 1.2.10\n\n- ten\n\n## 1.2.1\n\n- one\n- more\n\n## 1.2.0\n\n- zero\n")

    def tearDown(self):
        self.dir.cleanup()

    def test_takes_only_that_versions_section(self):
        self.assertEqual(publish_release.notes_for("1.2.1", self.path), "- one\n- more")

    def test_a_longer_version_number_is_a_different_section(self):
        self.assertEqual(publish_release.notes_for("1.2.10", self.path), "- ten")

    def test_the_last_section_runs_to_the_end(self):
        self.assertEqual(publish_release.notes_for("1.2.0", self.path), "- zero")

    def test_no_section_gives_nothing(self):
        self.assertEqual(publish_release.notes_for("9.9.9", self.path), "")

    def test_supports_bracketed_keep_a_changelog_heading(self):
        with open(self.path, "w") as f:
            f.write("# What changed\n\n## [1.2.3] - 2026-12-27\n\n- bracketed\n\n## 1.2.2\n\n- plain\n")
        self.assertEqual(publish_release.notes_for("1.2.3", self.path), "- bracketed")

    def test_every_version_being_built_has_notes(self):
        self.assertTrue(
            publish_release.notes_for(VERSION) or publish_release.notes_for("Unreleased"),
            f"CHANGELOG.md has neither a section for {VERSION} nor [Unreleased]",
        )


class FakeForgejo(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def answer(self, status, obj=None):
        data = json.dumps(obj).encode() if obj is not None else b""
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def handle_one(self, method):
        s = self.server.state
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0))
        s["calls"].append((method, self.path, self.headers.get("Authorization"), body))
        if s.get("hang_up"):
            self.close_connection = True
            return
        if self.headers.get("Authorization") != f"token {TOKEN}":
            return self.answer(401, {"message": "token is required"})
        if s.get("refuse") == (method, self.path.split("?")[0]):
            return self.answer(403, {"message": "not allowed here"})
        base = "/api/v1/repos/someone/caelbit"
        if method == "GET" and self.path == base + "/releases?limit=50":
            return self.answer(200, list(s["releases"].values()))
        m = re.fullmatch(re.escape(base) + r"/releases/tags/(.+)", self.path)
        if method == "GET" and m:
            rel = s["releases"].get(m.group(1))
            return self.answer(200, rel) if rel else self.answer(404, {"message": "not found"})
        if method == "POST" and self.path == base + "/releases":
            want = json.loads(body)
            rel = {"id": 7, "tag_name": want["tag_name"], "name": want["name"], "body": want["body"], "assets": [],
                   "html_url": f"http://forgejo.example/someone/caelbit/releases/tag/{want['tag_name']}"}
            s["releases"][want["tag_name"]] = rel
            return self.answer(201, rel)
        m = re.fullmatch(re.escape(base) + r"/releases/(\d+)/assets\?name=(.+)", self.path)
        if method == "POST" and m:
            rel = next(r for r in s["releases"].values() if r["id"] == int(m.group(1)))
            s["next"] += 1
            rel["assets"].append({"id": s["next"], "name": m.group(2)})
            s["bodies"][s["next"]] = body
            return self.answer(201, {"id": s["next"], "name": m.group(2)})
        m = re.fullmatch(re.escape(base) + r"/releases/(\d+)/assets/(\d+)", self.path)
        if method == "DELETE" and m:
            rel = next(r for r in s["releases"].values() if r["id"] == int(m.group(1)))
            rel["assets"] = [a for a in rel["assets"] if a["id"] != int(m.group(2))]
            return self.answer(204)
        return self.answer(404, {"message": "no such page"})

    def do_GET(self):
        self.handle_one("GET")

    def do_POST(self):
        self.handle_one("POST")

    def do_DELETE(self):
        self.handle_one("DELETE")


class Publish(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeForgejo)
        self.state = self.server.state = {"releases": {}, "calls": [], "next": 100, "bodies": {}}
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.dir = tempfile.TemporaryDirectory()
        self.files = []
        for name, content in (("CaelBit-windows.zip", b"PK-windows\x00\x01\r\n--bytes"), ("CaelBit-source.zip", b"PK-source")):
            p = os.path.join(self.dir.name, name)
            with open(p, "wb") as f:
                f.write(content)
            self.files.append(p)

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()
        self.dir.cleanup()

    def run_it(self, version=PUBLISHED_VERSION, ref=None, files=None, command="publish", **more):
        # only what the job would set: nothing leaks in from the machine running the test
        env = {"PATH": os.environ.get("PATH", ""), "GITHUB_REPOSITORY": "someone/caelbit",
               "GITHUB_API_URL": f"http://127.0.0.1:{self.server.server_address[1]}/api/v1",
               "GITHUB_REF": ref if ref is not None else f"refs/tags/v{version}", "FORGEJO_TOKEN": TOKEN}
        env.update(more)
        env = {k: v for k, v in env.items() if v is not None}
        args = [version] + (files or self.files) if command == "publish" else []
        return subprocess.run([sys.executable, "-I", os.path.join(HERE, "publish_release.py"), command] + args,
                              env=env, capture_output=True, text=True, timeout=60)

    def changes(self):
        return [(m, p) for m, p, _, _ in self.state["calls"] if m != "GET"]

    def test_makes_the_release_and_attaches_both_files(self):
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        rel = self.state["releases"][f"v{PUBLISHED_VERSION}"]
        self.assertEqual(rel["name"], f"CaelBit {PUBLISHED_VERSION}")
        self.assertEqual(rel["body"], publish_release.notes_for(PUBLISHED_VERSION))
        self.assertEqual([a["name"] for a in rel["assets"]], ["CaelBit-windows.zip", "CaelBit-source.zip"])
        # the file arrives whole, in the form field Forgejo reads
        sent = self.state["bodies"][rel["assets"][0]["id"]]
        self.assertIn(b'name="attachment"; filename="CaelBit-windows.zip"', sent)
        self.assertIn(b"\r\n\r\nPK-windows\x00\x01\r\n--bytes\r\n--", sent)

    def test_a_second_run_replaces_the_files_instead_of_doubling_them(self):
        self.assertEqual(self.run_it().returncode, 0)
        with open(self.files[0], "wb") as f:
            f.write(b"PK-windows-rebuilt")
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        assets = self.state["releases"][f"v{PUBLISHED_VERSION}"]["assets"]
        self.assertEqual(sorted(a["name"] for a in assets), ["CaelBit-source.zip", "CaelBit-windows.zip"])
        self.assertIn(b"PK-windows-rebuilt", self.state["bodies"][next(a["id"] for a in assets if a["name"] == "CaelBit-windows.zip")])

    def test_a_tag_that_does_not_match_the_version_publishes_nothing(self):
        r = self.run_it(ref="refs/tags/v0.0.1")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("v0.0.1", r.stderr)
        self.assertEqual(self.state["calls"], [])

    def test_a_branch_push_publishes_nothing(self):
        r = self.run_it(ref="refs/heads/main")
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.state["calls"], [])

    def test_a_missing_file_publishes_nothing(self):
        r = self.run_it(files=[self.files[0], os.path.join(self.dir.name, "not-there.zip")])
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("not-there.zip", r.stderr)
        self.assertEqual(self.state["calls"], [])

    def test_says_what_forgejo_answered_when_it_refuses(self):
        self.state["refuse"] = ("POST", "/api/v1/repos/someone/caelbit/releases")
        r = self.run_it()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("403", r.stderr)
        self.assertIn("not allowed here", r.stderr)

    def test_stops_when_a_file_is_refused(self):
        self.state["refuse"] = ("POST", "/api/v1/repos/someone/caelbit/releases/7/assets")
        r = self.run_it()
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("CaelBit-windows.zip", r.stderr)

    def test_the_token_is_sent_but_never_printed(self):
        r = self.run_it()
        self.assertTrue(all(auth == f"token {TOKEN}" for _, _, auth, _ in self.state["calls"]))
        self.assertNotIn(TOKEN, r.stdout + r.stderr)

    def test_the_older_token_name_works_too(self):
        r = self.run_it(FORGEJO_TOKEN=None, GITHUB_TOKEN=TOKEN)
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_says_so_plainly_when_forgejo_cannot_be_reached(self):
        self.server.shutdown()
        self.server.server_close()
        r = self.run_it()
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("Traceback", r.stderr)
        self.assertIn("Forgejo", r.stderr)

    def test_says_so_plainly_when_the_connection_drops(self):
        self.state["hang_up"] = True
        r = self.run_it()
        self.assertNotEqual(r.returncode, 0)
        self.assertNotIn("Traceback", r.stderr)
        self.assertIn("Forgejo", r.stderr)

    def test_the_check_reads_the_releases_and_changes_nothing(self):
        self.assertEqual(self.run_it().returncode, 0)
        before = len(self.changes())
        r = self.run_it(command="check", ref="refs/heads/main")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn(f"v{PUBLISHED_VERSION}", r.stdout)
        self.assertEqual(len(self.changes()), before)
        self.assertNotIn(TOKEN, r.stdout + r.stderr)

    def test_the_check_fails_when_the_token_is_not_accepted(self):
        r = self.run_it(command="check", ref="refs/heads/main", FORGEJO_TOKEN="some-other-token")
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("401", r.stderr)

    def test_without_a_token_nothing_is_tried(self):
        r = self.run_it(FORGEJO_TOKEN=None)
        self.assertNotEqual(r.returncode, 0)
        self.assertEqual(self.state["calls"], [])


if __name__ == "__main__":
    unittest.main(verbosity=1)
