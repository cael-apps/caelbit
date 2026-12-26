"""Tests for already_passed.py and the Forgejo workflow contract in .forgejo/workflows/ci.yml.

    python3 -I scripts/ci/test_already_passed.py
"""
import http.server, importlib.util, os, re, subprocess, sys, threading, unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))


def load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


forgejo = load("test_pipeline_result")
TOKEN, SHA = forgejo.TOKEN, forgejo.SHA
TESTS, WINDOW, BUILD = forgejo.TESTS, forgejo.WINDOW, forgejo.BUILD
a_run, job_rows = forgejo.a_run, forgejo.job_rows


class Asking(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), forgejo.FakeForgejo)
        self.state = self.server.state = {"runs": [], "rows": [], "calls": [], "asked": 0}
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def ask(self, job="linux", ref="refs/heads/main", **more):
        mine = ("GITHUB_", "FORGEJO_", "CAELBIT_FORGEJO", "CLAUDE_FORGEJO")
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith(mine)}
        env.update({"GITHUB_API_URL": f"http://127.0.0.1:{self.server.server_address[1]}/api/v1",
                    "GITHUB_REPOSITORY": "someone/caelbit", "GITHUB_SHA": SHA, "GITHUB_REF": ref,
                    "GITHUB_EVENT_NAME": "push", "FORGEJO_TOKEN": TOKEN})
        env.update(more)
        env = {k: v for k, v in env.items() if v is not None}
        return subprocess.run([sys.executable, "-I", os.path.join(HERE, "already_passed.py"), job],
                              env=env, capture_output=True, text=True, timeout=60)

    def says(self, r, answer):
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertEqual(r.stdout, f"ALREADY_PASSED={answer}\n", r.stderr)

    def green(self, number=7, ref="feature", first_id=1):
        self.state["runs"].append(a_run(number, "success", ref))
        self.state["rows"] += job_rows(number, {TESTS: ["pending", "success"], WINDOW: ["pending", "success"],
                                                BUILD: ["pending", "pending", "success"]}, first_id)

    def this_run(self, number=9, first_id=100):
        self.state["runs"].append(a_run(number, "running"))
        self.state["rows"] += job_rows(number, {TESTS: ["pending"], WINDOW: ["pending"], BUILD: ["pending"]}, first_id)

    def test_a_commit_with_a_green_run_has_passed(self):
        self.green()
        self.this_run()
        r = self.ask()
        self.says(r, 1)
        self.assertIn("Run 7", r.stderr)
        self.assertIn("2be6ace", r.stderr)

    def test_a_commit_that_only_this_run_knows_has_not(self):
        self.this_run()
        r = self.ask()
        self.says(r, 0)
        self.assertIn("2be6ace", r.stderr)

    def test_a_red_or_a_cancelled_run_does_not_count(self):
        self.state["runs"] += [a_run(7, "failure"), a_run(8, "cancelled")]
        self.this_run()
        self.says(self.ask(), 0)

    def test_one_green_run_among_others_is_enough(self):
        self.state["runs"].append(a_run(7, "failure"))
        self.green(8, first_id=20)
        self.this_run()
        r = self.ask()
        self.says(r, 1)
        self.assertIn("Run 8", r.stderr)

    def test_workflow_dispatch_always_runs(self):
        self.green()
        r = self.ask("linux", GITHUB_EVENT_NAME="workflow_dispatch")
        self.says(r, 0)
        self.assertIn("workflow_dispatch", r.stderr)
        self.assertEqual(self.state["calls"], [])

    def test_when_the_runs_cannot_be_listed_the_jobs_rows_decide(self):
        self.state["refuse"] = "/actions/runs"
        self.green()
        self.this_run()
        r = self.ask()
        self.says(r, 1)
        self.assertIn("Run 7", r.stderr)

    def test_rows_of_a_run_with_a_job_that_is_not_green_do_not_count(self):
        self.state["refuse"] = "/actions/runs"
        self.state["rows"] += job_rows(7, {TESTS: ["pending", "success"], WINDOW: ["pending", "failure"], BUILD: ["skipped"]}, 1)
        self.state["rows"] += job_rows(8, {TESTS: ["pending", "success"], WINDOW: ["pending", "success"], BUILD: ["pending"]}, 20)
        self.this_run()
        self.says(self.ask(), 0)

    def test_the_jobs_rows_are_read_past_their_first_page(self):
        self.state["refuse"] = "/actions/runs"
        self.green(7, first_id=1)
        for i in range(30):
            self.state["rows"] += job_rows(20 + i, {TESTS: ["pending", "failure"], WINDOW: ["pending"]}, 100 + 10 * i)
        self.says(self.ask(), 1)

    def test_a_token_forgejo_does_not_accept_means_do_the_work(self):
        self.green()
        r = self.ask(FORGEJO_TOKEN="not-the-token")
        self.says(r, 0)
        self.assertIn("401", r.stderr)

    def test_a_forgejo_that_cannot_be_reached_means_do_the_work(self):
        self.green()
        port = self.server.server_address[1]
        self.server.shutdown()
        self.server.server_close()
        r = self.ask(GITHUB_API_URL=f"http://127.0.0.1:{port}/api/v1")
        self.says(r, 0)
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), forgejo.FakeForgejo)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def test_outside_a_job_it_says_do_the_work_and_asks_nothing(self):
        self.green()
        self.says(self.ask(GITHUB_REPOSITORY=None), 0)
        self.says(self.ask(GITHUB_SHA=None), 0)
        self.says(self.ask(FORGEJO_TOKEN=None), 0)
        self.assertEqual(self.state["calls"], [])

    def test_the_token_is_sent_but_never_printed(self):
        self.green()
        r = self.ask()
        self.assertTrue(self.state["calls"])
        self.assertTrue(all(auth == f"token {TOKEN}" for _, auth in self.state["calls"]))
        self.assertNotIn(TOKEN, r.stdout + r.stderr)


class Workflow(unittest.TestCase):
    def jobs(self):
        with open(os.path.join(ROOT, ".forgejo", "workflows", "ci.yml"), encoding="utf-8") as f:
            body = f.read().split("\njobs:\n", 1)[1]
        return {m.group(1): re.split(r"^      - ", m.group(2), flags=re.M)[1:]
                for m in re.finditer(r"^  ([\w-]+):\n(.*?)(?=^  [\w-]+:\n|\Z)", body, re.M | re.S)}

    def test_heavy_jobs_dedup_and_audit_always_runs(self):
        jobs = self.jobs()
        self.assertEqual(sorted(jobs), ["audit", "linux", "privacy", "window", "windows-wine"])
        for job in ("linux", "window", "windows-wine"):
            steps = jobs[job]
            self.assertIn("actions/checkout", steps[0], job)
            self.assertIn(f"already_passed.py {job} ", steps[1], job)
            self.assertIn("FORGEJO_TOKEN: ${{ github.token }}", steps[1], job)
            self.assertNotRegex(steps[1], r"(?m)^        if:", job)
            for step in steps[2:]:
                name = step.splitlines()[0]
                found = re.search(r"(?m)^        if: (.*)$", step)
                self.assertTrue(found, f"{job}: the step {name!r} doesn't wait for the answer")
                self.assertIn("env.ALREADY_PASSED != '1'", found.group(1), f"{job}: {name}")
        for always_run in ("audit", "privacy"):
            body = "\n".join(jobs[always_run])
            self.assertNotIn("ALREADY_PASSED", body, always_run)
            self.assertNotRegex(body, r"already_passed\.py(?!\s+--self-test)", always_run)


if __name__ == "__main__":
    unittest.main()
