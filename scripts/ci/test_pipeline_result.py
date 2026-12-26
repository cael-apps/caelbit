"""Tests for pipeline_result.py, the script that reads a pipeline run's result from Forgejo.

    python3 -I scripts/ci/test_pipeline_result.py

It is tested against a stand-in for Forgejo that runs on this machine for the length of the test.
The stand-in answers in the shapes Forgejo 15's own API description gives. For a run's jobs, a job's
steps and a step's output, which Forgejo has had since 16, it answers the way Forgejo 17.0.2
did for the real runs 74 and 78.
"""
import http.server, importlib.util, json, os, re, subprocess, sys, tempfile, threading, unittest, urllib.parse
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))


def load(name):
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


pipeline_result = load("pipeline_result")
TOKEN = "stand-in-token-4b7e"
SHA = "2be6ace1ac17709ce3aaa91d81d24783622a632f"
OTHER = "e412192a956eb691e219347a6e2b43ea8ef3c320"
TESTS, WINDOW, BUILD = "Pipeline / Rust tests (push)", "Pipeline / The window (push)", "Pipeline / Windows build (push)"
BASE = "/api/v1/repos/someone/caelbit"


def a_run(number, status, ref="main", sha=SHA):
    return {"id": 400 + number, "index_in_repo": number, "status": status, "commit_sha": sha, "prettyref": ref,
            "html_url": f"http://forgejo.example/someone/caelbit/actions/runs/{number}"}


def job_rows(number, histories, first_id, sha=SHA):
    """A row for each state a job of run `number` went through, oldest first, the way Forgejo adds them.

    "skipped" here is a job that was left out because a job it waits for failed. Forgejo gives such a
    row the state `success`, and only its text says what happened (seen for real with runs 74 and 78).
    """
    said = {"pending": "Has started running", "success": "Successful in 2m31s", "failure": "Failing after 48s",
            "skipped": "Has been skipped"}
    rows = []
    for i, (context, states) in enumerate(histories.items()):
        for state in states:
            rows.append({"id": first_id + len(rows), "context": context, "status": "success" if state == "skipped" else state,
                         "description": said.get(state, ""),
                         "target_url": f"http://forgejo.example/someone/caelbit/actions/runs/{number}/jobs/{i}", "sha": sha})
    return rows


JOB = {TESTS: "Rust tests", WINDOW: "The window", BUILD: "Windows build"}     # a job's own name, without "Pipeline /"
UI_STEP = "The interface in a browser, against a fake back end"
WINDOW_STEPS = [("Set up job", "success"), ("Get the code", "success"), ("Has this very commit passed before?", "success"),
                ("Install build tools", "success"), (UI_STEP, "failure"), ("The real app against the stand-in game", "skipped"),
                ("Keep the screenshots when something fails", "success"), ("Complete job", "failure")]
# what the interface test printed in the real run 74, in outline: 50 steps, then why it stopped
UI_LOG = [f"[{i:02d}] step {i} of the interface test" for i in range(1, 51)] + [
    "Traceback (most recent call last):",
    '  File "/workspace/someone/caelbit/app/ui-test/run_ui_test.py", line 1118, in <module>',
    "    assert labels == ['Replace', 'with', 'Difficulty'], labels",
    "AssertionError: []"]


def a_job(job_id, run, name, status, steps):
    """A job of `run` the way Forgejo gives one job: with its steps, each a (name, state) here."""
    return {"id": job_id, "run_id": run["id"], "attempt": 1, "handle": f"handle-{job_id}", "repo_id": 18, "owner_id": 1,
            "name": name, "needs": None, "runs_on": ["ubuntu-24.04"], "task_id": job_id - 100, "status": status,
            "html_url": f"http://forgejo.example/someone/caelbit/actions/runs/{run['index_in_repo']}/jobs/0/attempt/1",
            "steps": [{"number": i, "name": n, "status": state, "started": "2026-11-24T18:27:51-06:00",
                       "stopped": "2026-11-24T18:28:22-06:00"} for i, (n, state) in enumerate(steps)]}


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

    def answer_text(self, status, text, kind="text/plain; charset=utf-8"):
        data = text.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        """Nothing here may change anything: whatever tries is written down and turned away."""
        self.server.state.setdefault("writes", []).append((self.command, self.path))
        self.answer(405, {"message": "the stand-in only answers questions"})

    do_PUT = do_PATCH = do_DELETE = do_POST

    def newer(self, s, path, q):
        """The entries Forgejo has had since 16. True when one of them answered."""
        m = re.fullmatch(re.escape(BASE) + r"/actions/runs/(\d+)/jobs", path)
        if m:       # asked by the run's `id`, not by its number in the repository; the list has no steps
            if not any(r["id"] == int(m.group(1)) for r in s["runs"]):
                self.answer(404, {"message": "no such run"})
            else:
                self.answer(200, [{k: v for k, v in j.items() if k != "steps"}
                                  for j in s.get("jobs", []) if j["run_id"] == int(m.group(1))])
            return True
        m = re.fullmatch(re.escape(BASE) + r"/actions/jobs/(\d+)(/logs)?", path)
        if not m:
            return False
        job = next((j for j in s.get("jobs", []) if j["id"] == int(m.group(1))), None)
        if not job:
            self.answer(404, {"message": "no such job"})
        elif not m.group(2):
            if s.get("garbled"):
                self.answer_text(200, "<html>something in between answered</html>", "text/html")
            else:
                self.answer(200, job)
        else:       # a step's output, or the whole job's; every line starts with the moment it was printed
            numbers = [int(q["step"])] if "step" in q else [step["number"] for step in job["steps"]]
            lines = [line for n in numbers for line in s.get("logs", {}).get((job["id"], n), [])]
            self.answer_text(200, "".join(f"2026-11-25T00:28:{i % 60:02d}.{2351585 + i}Z {line}\n" for i, line in enumerate(lines)))
        return True

    def do_GET(self):
        s = self.server.state
        path, _, query = self.path.partition("?")
        q = {k: v[0] for k, v in urllib.parse.parse_qs(query).items()}
        s["calls"].append((path, self.headers.get("Authorization")))
        if self.headers.get("Authorization") != f"token {TOKEN}":
            return self.answer(401, {"message": "token is required"})
        if s.get("away", 0) > 0:
            s["away"] -= 1
            return self.answer(502, {"message": "bad gateway"})
        if s.get("refuse") and path.endswith(s["refuse"]):
            return self.answer(403, {"message": "not allowed here"})
        if s.get("gone") and path.endswith(s["gone"]):
            return self.answer(404, {"message": "not found"})
        if path == BASE + "/actions/runs":
            s["asked"] += 1
            if s.get("later") and s["asked"] >= s["later"][0]:
                s["runs"], s["rows"] = s["later"][1], s["later"][2]
            runs = [r for r in s["runs"] if r["commit_sha"] == q.get("head_sha")]
            return self.answer(200, {"workflow_runs": runs, "total_count": len(runs)})
        m = re.fullmatch(re.escape(BASE) + r"/commits/([0-9a-f]+)/statuses", path)
        if m:
            rows = sorted((r for r in s["rows"] if r["sha"] == m.group(1)), key=lambda r: -r["id"])
            page, limit = int(q.get("page", 1)), int(q.get("limit", 30))
            return self.answer(200, rows[(page - 1) * limit:page * limit])
        if not s.get("old") and self.newer(s, path, q):     # "old": a Forgejo from before 16
            return
        return self.answer(404, {"message": "no such page"})


class Reading(unittest.TestCase):
    def setUp(self):
        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), FakeForgejo)
        self.state = self.server.state = {"runs": [], "rows": [], "calls": [], "asked": 0, "jobs": [], "logs": {}, "writes": []}
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def tearDown(self):
        self.server.shutdown()
        self.server.server_close()

    def run_it(self, *args, name=SHA, **more):
        # The script's own settings come only from here, never from the machine running the test. The
        # rest of the environment is passed on: a Windows program started with next to none of it
        # leaves a folder called %SystemDrive% behind.
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith(("CAELBIT_FORGEJO", "CLAUDE_FORGEJO"))}
        env.update({"CAELBIT_FORGEJO_API": f"http://127.0.0.1:{self.server.server_address[1]}/api/v1",
                    "CAELBIT_FORGEJO_REPO": "someone/caelbit", "CLAUDE_FORGEJO_TOKEN": TOKEN})
        env.update(more)
        env = {k: v for k, v in env.items() if v is not None}
        return subprocess.run([sys.executable, "-I", os.path.join(HERE, "pipeline_result.py"), name] + list(args),
                              env=env, capture_output=True, text=True, timeout=60)

    def green(self, number=7, ref="main", first_id=1):
        self.state["runs"].append(a_run(number, "success", ref))
        self.state["rows"] += job_rows(number, {TESTS: ["pending", "success"], WINDOW: ["pending", "success"],
                                                BUILD: ["pending", "pending", "success"]}, first_id)

    def red(self, number=8, ref="main", first_id=1, log=None):
        """A run like the real run 74: the window job failed in its interface step. Returns that job."""
        run = a_run(number, "failure", ref)
        self.state["runs"].append(run)
        self.state["rows"] += job_rows(number, {TESTS: ["pending", "success"], WINDOW: ["pending", "failure"], BUILD: ["skipped"]}, first_id)
        ok = a_job(500 + 10 * number, run, JOB[TESTS], "success",
                   [("Set up job", "success"), ("Rust tests on Linux", "success"), ("Complete job", "success")])
        bad = a_job(501 + 10 * number, run, JOB[WINDOW], "failure", WINDOW_STEPS)
        left_out = a_job(502 + 10 * number, run, JOB[BUILD], "skipped", [])
        self.state["jobs"] += [ok, bad, left_out]
        self.state["logs"][(ok["id"], 1)] = ["test result: ok. 166 passed"]
        self.state["logs"][(bad["id"], 4)] = UI_LOG if log is None else log
        self.state["logs"][(bad["id"], 7)] = ["Job failed"]
        return bad

    def shown(self, r):
        """The lines of a step's output that the script printed, without the bar in front of each."""
        return [line.strip()[2:] for line in r.stdout.splitlines() if line.strip().startswith("| ")]

    def as_before(self, r):
        """What the script said about run 8 before it knew about steps is all still there."""
        self.assertIn("Run 8 for main (2be6ace): red", r.stdout)
        self.assertRegex(r.stdout, rf"red +{re.escape(WINDOW)}  \(Failing after 48s\)")
        self.assertRegex(r.stdout, rf"green +{re.escape(TESTS)}")
        self.assertIn("http://forgejo.example/someone/caelbit/actions/runs/8", r.stdout)
        self.assertNotIn("Traceback", r.stderr)     # the script itself didn't stop; a step's own traceback is on the other channel

    def test_a_green_run_ends_with_0_and_names_every_job(self):
        self.green()
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("Run 7 for main (2be6ace): green", r.stdout)
        for job in (TESTS, WINDOW, BUILD):
            self.assertRegex(r.stdout, rf"green +{re.escape(job)}  \(Successful in 2m31s\)")
        self.assertIn("http://forgejo.example/someone/caelbit/actions/runs/7", r.stdout)

    def test_only_the_latest_state_of_a_job_counts(self):
        self.green()
        r = self.run_it()
        self.assertNotIn("not finished", r.stdout)
        self.assertEqual(r.stdout.count(TESTS), 1)

    def test_a_red_job_ends_with_1_and_is_named(self):
        self.state["runs"].append(a_run(8, "failure"))
        self.state["rows"] += job_rows(8, {TESTS: ["pending", "success"], WINDOW: ["pending", "failure"], BUILD: ["skipped"]}, 1)
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("Run 8 for main (2be6ace): red", r.stdout)
        self.assertRegex(r.stdout, rf"red +{re.escape(WINDOW)}  \(Failing after 48s\)")
        self.assertRegex(r.stdout, rf"green +{re.escape(TESTS)}")
        self.assertRegex(r.stdout, rf"skipped +{re.escape(BUILD)}")

    def test_a_job_that_was_left_out_is_not_called_green(self):
        # Forgejo's row for it says `success`; the script goes by the row's text
        self.state["runs"].append(a_run(8, "failure"))
        self.state["rows"] += job_rows(8, {TESTS: ["pending", "success"], WINDOW: ["pending", "failure"], BUILD: ["skipped"]}, 1)
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertRegex(r.stdout, rf"(?m)^  skipped +{re.escape(BUILD)}$")
        self.assertNotRegex(r.stdout, rf"green +{re.escape(BUILD)}")
        self.assertRegex(r.stdout, rf"green +{re.escape(TESTS)}  \(Successful in 2m31s\)")    # a job that ran and passed stays green

    def test_a_cancelled_run_is_not_green(self):
        self.state["runs"].append(a_run(8, "cancelled"))
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn("cancelled", r.stdout)

    def test_a_run_that_is_still_going_ends_with_3(self):
        self.state["runs"].append(a_run(9, "running"))
        self.state["rows"] += job_rows(9, {TESTS: ["pending", "success"], WINDOW: ["pending"], BUILD: ["pending"]}, 1)
        r = self.run_it()
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertIn("Run 9 for main (2be6ace): running", r.stdout)
        self.assertRegex(r.stdout, rf"not finished +{re.escape(WINDOW)}")

    def test_a_commit_without_a_run_ends_with_3_and_says_so(self):
        self.state["runs"].append(a_run(4, "success", sha=OTHER))
        r = self.run_it()
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertIn("no pipeline run for 2be6ace", r.stdout)
        self.assertNotIn("Run 4", r.stdout)

    def test_wait_keeps_asking_until_the_run_has_finished(self):
        self.state["runs"].append(a_run(7, "running"))
        self.state["rows"] += job_rows(7, {TESTS: ["pending"]}, 1)
        done = job_rows(7, {TESTS: ["pending", "success"], WINDOW: ["pending", "success"], BUILD: ["pending", "success"]}, 1)
        self.state["later"] = (3, [a_run(7, "success")], done)
        r = self.run_it("--wait", "--every", "0.05")
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertGreaterEqual(self.state["asked"], 3)
        self.assertIn("Run 7 for main (2be6ace): green", r.stdout)
        self.assertEqual(r.stdout.count("Run 7"), 1)      # it reports once, at the end

    def test_wait_also_waits_for_a_run_that_has_not_appeared_yet(self):
        self.state["later"] = (2, [a_run(7, "success")], [])
        r = self.run_it("--wait", "--every", "0.05")
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_wait_gives_up_after_its_minutes(self):
        self.state["runs"].append(a_run(7, "waiting"))
        r = self.run_it("--wait", "--every", "0.05", "--minutes", "0.005")
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertIn("Not finished after", r.stdout)

    def test_wait_tries_again_when_forgejo_is_away_for_a_moment(self):
        self.green()
        self.state["away"] = 2
        r = self.run_it("--wait", "--every", "0.05")
        self.assertEqual(r.returncode, 0, r.stderr)

    def test_without_wait_a_forgejo_that_is_away_is_reported(self):
        self.green()
        self.state["away"] = 2
        r = self.run_it()
        self.assertEqual(r.returncode, 2)
        self.assertIn("502", r.stderr)

    def test_two_runs_on_one_commit_keep_their_own_jobs(self):
        self.green(5, "main", first_id=1)
        self.state["runs"].append(a_run(6, "failure", "v0.5.1"))
        self.state["rows"] += job_rows(6, {TESTS: ["pending", "success"], WINDOW: ["pending", "success"], BUILD: ["pending", "failure"]}, 50)
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        first, second = r.stdout.split("Run 6 for v0.5.1")
        self.assertIn("Run 5 for main (2be6ace): green", first)
        self.assertNotIn("red", first)
        self.assertRegex(second, rf"red +{re.escape(BUILD)}")

    def test_jobs_are_found_past_the_first_page_of_rows(self):
        self.green(7, first_id=1)
        # a later run on the same commit that Forgejo no longer lists: its rows are newer, so they come first
        self.state["rows"] += job_rows(9, {f"Pipeline / filler {i} (push)": ["pending", "failure"] for i in range(60)}, 1000)
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertRegex(r.stdout, rf"green +{re.escape(BUILD)}")
        self.assertNotIn("filler", r.stdout)

    def test_jobs_that_cannot_be_listed_do_not_hide_the_run(self):
        self.green()
        self.state["refuse"] = "/statuses"
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertIn("Run 7 for main (2be6ace): green", r.stdout)
        self.assertIn("HTTP 403", r.stdout)

    def test_without_a_token_nothing_is_asked(self):
        r = self.run_it(CLAUDE_FORGEJO_TOKEN=None)
        self.assertEqual(r.returncode, 2)
        self.assertIn("CLAUDE_FORGEJO_TOKEN", r.stderr)
        self.assertEqual(self.state["calls"], [])

    def test_a_token_forgejo_does_not_accept_is_said_plainly(self):
        self.green()
        r = self.run_it(CLAUDE_FORGEJO_TOKEN="some-other-token")
        self.assertEqual(r.returncode, 2)
        self.assertIn("401", r.stderr)
        self.assertIn("wasn't accepted", r.stderr)
        self.assertNotIn("some-other-token", r.stdout + r.stderr)

    def test_the_token_is_sent_but_never_printed(self):
        self.green()
        r = self.run_it()
        self.assertTrue(self.state["calls"])
        self.assertTrue(all(auth == f"token {TOKEN}" for _, auth in self.state["calls"]))
        self.assertNotIn(TOKEN, r.stdout + r.stderr)

    def test_it_only_reads(self):
        self.green()
        self.run_it()
        self.assertEqual({path for path, _ in self.state["calls"]}, {BASE + "/actions/runs", BASE + f"/commits/{SHA}/statuses"})

    # Why a job failed: which step, and the end of what that step printed (Forgejo 16 and later).

    def test_a_red_job_says_which_step_failed_and_shows_its_last_lines(self):
        self.red()
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn(f'Failed: "{JOB[WINDOW]}", in the step "{UI_STEP}".', r.stdout)
        self.assertEqual(self.shown(r), UI_LOG[-30:])     # the last 30, without the moment each was printed
        self.assertIn("(the last 30 of 54 lines)", r.stdout)
        self.assertNotRegex(r.stdout, r"\d\d:\d\d:\d\d\.\d+Z")
        self.as_before(r)

    def test_only_the_job_that_failed_is_asked_about(self):
        bad = self.red()
        self.run_it()
        self.assertEqual([path for path, _ in self.state["calls"] if "/actions/jobs/" in path],
                         [BASE + f"/actions/jobs/{bad['id']}", BASE + f"/actions/jobs/{bad['id']}/logs"])

    def test_a_green_run_says_nothing_about_steps(self):
        self.green()
        r = self.run_it()
        self.assertEqual(r.returncode, 0, r.stderr)
        self.assertNotIn("Failed:", r.stdout)
        self.assertEqual(self.shown(r), [])

    def test_lines_that_only_say_compiling_or_downloaded_are_left_out(self):
        log = (["    Updating crates.io index", " Downloading crates ..."] + [f"  Downloaded crate-{i} v1.0.{i}" for i in range(40)]
               + ["error[E0308]: mismatched types"] + [f"   Compiling crate-{i} v1.0.{i}" for i in range(40)]
               + ["   Compiling caelbit-core v0.10.1 (/workspace/someone/caelbit/crates/caelbit-core)", "error: could not compile `caelbit-core`"])
        self.red(log=log)
        r = self.run_it()
        self.assertEqual(self.shown(r), ["    Updating crates.io index", "error[E0308]: mismatched types", "error: could not compile `caelbit-core`"])
        self.assertIn('(all 3 lines; 82 more that only say "Compiling" or "Downloaded" are left out)', r.stdout)

    def test_a_forgejo_from_before_16_changes_nothing_else(self):
        self.red()
        self.state["old"] = True
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.as_before(r)
        self.assertIn("Which step failed isn't known. Forgejo can't list the jobs of this run (HTTP 404). "
                      "A Forgejo older than 16 has no entry for that.", r.stdout)
        self.assertNotIn("CLAUDE_FORGEJO_TOKEN", r.stdout)      # the token was accepted: this is not about it
        self.assertEqual(self.shown(r), [])

    def test_output_that_forgejo_no_longer_has_is_said_plainly(self):
        bad = self.red()
        self.state["gone"] = f"/actions/jobs/{bad['id']}/logs"
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.as_before(r)
        self.assertIn(f'Failed: "{JOB[WINDOW]}", in the step "{UI_STEP}". Forgejo can\'t give the output of that step (HTTP 404). '
                      "It may not keep it any more.", r.stdout)
        self.assertEqual(self.shown(r), [])

    def test_a_forgejo_that_will_not_give_the_output_still_names_the_step(self):
        self.red()
        self.state["refuse"] = "/logs"
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.as_before(r)
        self.assertIn(f'Failed: "{JOB[WINDOW]}", in the step "{UI_STEP}".', r.stdout)
        self.assertIn("HTTP 403", r.stdout)
        self.assertEqual(self.shown(r), [])

    def test_a_forgejo_that_will_not_list_the_jobs_is_said_in_a_line(self):
        self.red()
        self.state["refuse"] = "/jobs"
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.as_before(r)
        self.assertIn("Which step failed isn't known", r.stdout)
        self.assertIn("HTTP 403", r.stdout)

    def test_an_answer_that_makes_no_sense_does_not_stop_it(self):
        self.red()
        self.state["garbled"] = True        # the job's steps can't be read, so the end of its whole output is shown
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.as_before(r)
        self.assertIn(f'Failed: "{JOB[WINDOW]}".', r.stdout)
        self.assertIn("Which step isn't known", r.stdout)
        self.assertEqual(self.shown(r)[-2:], ["AssertionError: []", "Job failed"])

    def test_a_failed_job_with_no_failed_step_shows_the_end_of_its_whole_output(self):
        run = a_run(8, "failure")       # like a runner that dies: the job is red, and no step says why
        self.state["runs"].append(run)
        self.state["rows"] += job_rows(8, {TESTS: ["pending", "failure"]}, 1)
        self.state["jobs"].append(a_job(581, run, JOB[TESTS], "failure", [("Set up job", "success"), ("Get the code", "success")]))
        self.state["logs"][(581, 0)] = ["pulling the image"]
        self.state["logs"][(581, 1)] = ["Cannot connect to the Docker daemon at tcp://dind:2375."]
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertIn(f'Failed: "{JOB[TESTS]}". Forgejo names no step that failed in it.', r.stdout)
        self.assertEqual(self.shown(r), ["pulling the image", "Cannot connect to the Docker daemon at tcp://dind:2375."])

    def test_two_failed_jobs_each_get_their_lines(self):
        self.red()
        first = self.state["jobs"][0]
        first["status"] = "failure"
        first["steps"][1]["status"] = first["steps"][2]["status"] = "failure"
        self.state["logs"][(first["id"], 1)] = ["test freeze_speed ... FAILED"]
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        one, two = r.stdout.split(f'Failed: "{JOB[WINDOW]}"')
        self.assertIn(f'Failed: "{JOB[TESTS]}", in the step "Rust tests on Linux".', one)
        self.assertIn("| test freeze_speed ... FAILED", one)
        self.assertIn("| AssertionError: []", two)

    def test_a_run_that_is_still_going_already_shows_a_job_that_failed(self):
        run = a_run(9, "running")
        self.state["runs"].append(run)
        self.state["rows"] += job_rows(9, {TESTS: ["pending", "failure"], WINDOW: ["pending"], BUILD: ["pending"]}, 1)
        self.state["jobs"].append(a_job(591, run, JOB[TESTS], "failure",
                                        [("Set up job", "success"), ("Rust tests on Linux", "failure"), ("Complete job", "failure")]))
        self.state["logs"][(591, 1)] = ["test freeze_speed ... FAILED"]
        r = self.run_it()
        self.assertEqual(r.returncode, 3, r.stderr)
        self.assertIn(f'Failed: "{JOB[TESTS]}", in the step "Rust tests on Linux".', r.stdout)
        self.assertEqual(self.shown(r), ["test freeze_speed ... FAILED"])

    def test_wait_shows_a_red_runs_lines_once_at_the_end(self):
        self.red()
        finished = (self.state["runs"], self.state["rows"])
        self.state["runs"], self.state["rows"] = [a_run(8, "running")], job_rows(8, {TESTS: ["pending"]}, 1)
        self.state["later"] = (3,) + finished
        r = self.run_it("--wait", "--every", "0.05")
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertEqual(r.stdout.count("Failed:"), 1)
        self.assertIn("| AssertionError: []", r.stdout)
        self.assertEqual(len([path for path, _ in self.state["calls"] if path.endswith("/jobs")]), 1)   # none while waiting

    def test_what_the_console_cannot_show_does_not_stop_it(self):
        self.red(log=UI_LOG + ["\u274c [runner]: exitcode '1': failure", "caf\u00e9 \u2192 \u65e5\u672c\u8a9e"])
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertNotIn("Traceback", r.stderr)
        self.assertIn("[runner]: exitcode '1': failure", r.stdout)
        self.assertIn("| AssertionError: []", r.stdout)

    def test_colours_and_very_long_lines_are_tamed(self):
        self.red(log=["\x1b[31mFAILED\x1b[0m tests/big.rs\r", "x" * 5000, "the end"])
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertNotIn("\x1b", r.stdout)
        self.assertEqual(self.shown(r)[0], "FAILED tests/big.rs")
        self.assertEqual(self.shown(r)[2], "the end")
        self.assertTrue(all(len(line) < 400 for line in r.stdout.splitlines()), max(map(len, r.stdout.splitlines())))

    def test_a_red_run_is_only_read_too(self):
        self.red()
        self.run_it()
        self.assertEqual(self.state["writes"], [])
        self.assertTrue(all(auth == f"token {TOKEN}" for _, auth in self.state["calls"]))

    def test_the_token_is_not_printed_even_when_a_step_printed_it(self):
        self.red(log=UI_LOG + [f"Authorization: token {TOKEN}"])
        r = self.run_it()
        self.assertEqual(r.returncode, 1, r.stderr)
        self.assertNotIn(TOKEN, r.stdout + r.stderr)
        self.assertIn("| Authorization: token ***", r.stdout)

    def test_says_so_plainly_when_forgejo_cannot_be_reached(self):
        self.server.shutdown()
        self.server.server_close()
        r = self.run_it()
        self.assertEqual(r.returncode, 2)
        self.assertNotIn("Traceback", r.stderr)
        self.assertIn("Forgejo didn't answer", r.stderr)


def git_head():
    try:
        r = subprocess.run(["git", "-C", ROOT, "rev-parse", "HEAD"], capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return None
    return r.stdout.strip() if r.returncode == 0 else None


class Names(unittest.TestCase):
    def test_the_api_address_and_repository_come_from_the_web_address(self):
        want = ("https://git.example.net/api/v1", "someone/caelbit")
        for url in ("https://git.example.net/someone/caelbit.git", "https://git.example.net/someone/caelbit",
                    "https://git.example.net/someone/caelbit/", "https://someone@git.example.net/someone/caelbit.git"):
            self.assertEqual(pipeline_result.from_remote(url), want, url)

    def test_a_forgejo_inside_a_folder_of_its_site_works_too(self):
        self.assertEqual(pipeline_result.from_remote("http://nas.example:3000/git/someone/caelbit.git"),
                         ("http://nas.example:3000/git/api/v1", "someone/caelbit"))

    def test_an_address_that_is_not_a_web_address_gives_nothing(self):
        self.assertIsNone(pipeline_result.from_remote("git@git.example.net:someone/caelbit.git"))
        self.assertIsNone(pipeline_result.from_remote(""))

    @unittest.skipUnless(git_head(), "not inside a Git checkout")
    def test_the_saved_address_counts_not_the_one_git_swaps_it_for(self):
        # Git's `insteadOf` setting can send the traffic somewhere else (SSH, under a name only this
        # PC knows). The repository still has its web address, and that is the one the API is at.
        with tempfile.TemporaryDirectory() as repo:
            for args in (["init", "--quiet"],
                         ["config", "remote.origin.url", "https://git.example.net/someone/caelbit.git"],
                         ["config", "url.ssh://some-name/.insteadOf", "https://git.example.net/"]):
                subprocess.run(["git", "-C", repo] + args, check=True, capture_output=True, timeout=30)
            with mock.patch.object(pipeline_result, "ROOT", repo):
                found = pipeline_result.settings({pipeline_result.TOKEN_NAME: TOKEN})
        self.assertEqual(found, ("https://git.example.net/api/v1", "someone/caelbit", TOKEN, None))

    def test_a_full_hash_needs_no_git(self):
        self.assertEqual(pipeline_result.commit_of(SHA), (SHA, None))

    @unittest.skipUnless(git_head(), "not inside a Git checkout")
    def test_a_branch_or_tag_name_is_looked_up_with_git(self):
        self.assertEqual(pipeline_result.commit_of("HEAD"), (git_head(), None))

    @unittest.skipUnless(git_head(), "not inside a Git checkout")
    def test_a_name_git_does_not_know_is_said_plainly(self):
        sha, problem = pipeline_result.commit_of("no-such-branch-anywhere")
        self.assertIsNone(sha)
        self.assertIn("no-such-branch-anywhere", problem)

    def test_what_counts_as_finished_and_green(self):
        v = pipeline_result.verdict
        self.assertEqual(v([]), 3)
        self.assertEqual(v([{"status": "success"}]), 0)
        self.assertEqual(v([{"status": "success"}, {"status": "running"}]), 3)
        self.assertEqual(v([{"status": "success"}, {"status": "failure"}]), 1)
        self.assertEqual(v([{"status": "blocked"}]), 3)
        self.assertEqual(v([{"status": "skipped"}]), 1)


class Lines(unittest.TestCase):
    """last_lines: (the lines to show, how many lines were worth reading, how many were left out)."""

    def test_the_moment_a_line_was_printed_is_taken_off_and_its_indent_kept(self):
        text = "2026-11-25T00:28:22.2351585Z AssertionError: []\n2026-11-25T00:28:22.29Z   indented\n"
        self.assertEqual(pipeline_result.last_lines(text), (["AssertionError: []", "  indented"], 2, 0))

    def test_only_the_last_ones_are_shown_and_all_are_counted(self):
        lines, kept, left_out = pipeline_result.last_lines("\n".join(f"line {i}" for i in range(100)), most=30)
        self.assertEqual((lines[0], lines[-1], len(lines), kept, left_out), ("line 70", "line 99", 30, 100, 0))

    def test_compiling_inside_a_sentence_stays(self):
        text = ("   Compiling rhai v1.27.0\nerror: Compiling caelbit failed\n  Downloaded anyhow v1.0.104\n Downloading crates ...\n"
                "   Compiling caelbit-core v0.10.1 (/workspace/someone/caelbit/crates/caelbit-core)\n")
        self.assertEqual(pipeline_result.last_lines(text), (["error: Compiling caelbit failed"], 1, 4))

    def test_empty_lines_do_not_count(self):
        self.assertEqual(pipeline_result.last_lines("one\n\n2026-11-25T00:28:22.2351585Z \n   \ntwo\n"), (["one", "two"], 2, 0))
        self.assertEqual(pipeline_result.last_lines(""), ([], 0, 0))


if __name__ == "__main__":
    unittest.main(verbosity=1)
