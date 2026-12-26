"""Reads a pipeline run's result from Forgejo, so nobody has to open the Actions page for it.

    python -I scripts/ci/pipeline_result.py [<commit, branch or tag>] [--wait] [--minutes N]

Without a name it looks at the commit that is checked out. It prints every run Forgejo started for
that commit (a push to a branch and a version tag on the same commit are two runs) and each job in
it. With --wait it keeps asking until those runs have finished, for at most --minutes (30).

For a job that failed it also says which step failed, and shows the end of what that step printed:
the last 30 lines, without the lines that only say "Compiling ..." or "Downloaded ...". That needs
Forgejo 16 or later. Whatever goes wrong there is said in a line: it never changes how the script
ends, and never takes away anything else it prints.

How it ends: 0 when every run finished green; 1 when a run finished and wasn't green; 3 when a run
hasn't finished, or there is no run yet; 2 when it couldn't ask (no token, or Forgejo can't be
reached or refuses).

This runs on a developer's PC, not in the pipeline. It needs an access token, made in Forgejo by
whoever runs it and saved in the environment variable CLAUDE_FORGEJO_TOKEN. On Windows the variable
is also read from where Windows keeps it, so a program that was started before it was saved still
finds it. The token is never printed. The server and the repository come from the address this
repository has saved for `origin` (`git config remote.origin.url`); a
test gives them instead in CAELBIT_FORGEJO_API (ending in /api/v1) and CAELBIT_FORGEJO_REPO
(owner/name), and then the token is taken from the environment only.
"""
import argparse, importlib.util, os, re, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
TOKEN_NAME = "CLAUDE_FORGEJO_TOKEN"
FINISHED = {"success", "failure", "cancelled", "skipped"}   # what Forgejo calls a run that is over
WORDS = {"success": "green", "failure": "red", "error": "red", "pending": "not finished"}
HASH = r"[0-9a-f]{40}(?:[0-9a-f]{24})?"
TAIL = 30       # how many of a failed step's last lines are shown
WIDE = 300      # a longer line is cut off here
STAMP = re.compile(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z ?")     # Forgejo puts the moment before every line of a log
PAINT = re.compile(r"\x1b\[[0-9;?]*[ -/]*[@-~]|[\x00-\x08\x0b-\x1f\x7f]")   # colours, and what else a console would act on
PROGRESS = re.compile(r"\s*(?:(?:Compiling|Downloaded) \S+ v\d\S*(?: \(.*\))?|Downloading crates \.\.\.)\s*")   # cargo, hundreds of times


def load(name):
    """Another script from this folder (with -I, Python doesn't look here for imports)."""
    spec = importlib.util.spec_from_file_location(name, os.path.join(HERE, name + ".py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def from_remote(url):
    """(API address, "owner/name") worked out from the repository's web address, or None."""
    m = re.fullmatch(r"(https?://)(?:[^/@]*@)?(.+)/([^/]+)/([^/]+?)(?:\.git)?/?", url.strip())
    return (f"{m.group(1)}{m.group(2)}/api/v1", f"{m.group(3)}/{m.group(4)}") if m else None


def git(*args):
    try:
        r = subprocess.run(["git", "-C", ROOT] + list(args), capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return None
    return r.stdout.strip() if r.returncode == 0 else None


def settings(env):
    """(API address, "owner/name", token, None), or (None, None, None, what's missing)."""
    api, repo, token = env.get("CAELBIT_FORGEJO_API"), env.get("CAELBIT_FORGEJO_REPO"), env.get(TOKEN_NAME)
    if not (api and repo):
        # the address as it is saved: `git remote get-url` gives what Git's insteadOf setting makes of it
        found = from_remote(git("config", "--get", "remote.origin.url") or "")
        if not found:
            return None, None, None, "Couldn't work out where Forgejo is: `git config remote.origin.url` isn't an http(s) address."
        api, repo = found
        if not token and sys.platform == "win32":
            try:
                import winreg
                with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
                    token = winreg.QueryValueEx(key, TOKEN_NAME)[0]
            except OSError:
                token = None
    token = (token or "").strip()
    if not token:
        return None, None, None, (f"There is no token: {TOKEN_NAME} isn't set on this PC. Make one in Forgejo "
                                  f"(Settings, Applications) and save it yourself: setx {TOKEN_NAME} \"<the token>\"")
    return api.rstrip("/"), repo, token, None


def commit_of(name):
    """(full hash, None), or (None, why not)."""
    if re.fullmatch(HASH, name):
        return name, None
    sha = git("rev-parse", "--verify", "--quiet", name + "^{commit}")
    if not sha or not re.fullmatch(HASH, sha):
        return None, f"Git here doesn't know a commit, branch or tag called {name!r}."
    return sha, None


def refusal(what, status, out):
    if status == 0:
        return f"Forgejo didn't answer ({out})."
    hint = ""
    if status in (401, 403):
        hint = f" The token in {TOKEN_NAME} wasn't accepted, or isn't allowed to read this."
    elif status == 404:
        hint = f" For a private repository that usually means the token in {TOKEN_NAME} wasn't accepted or can't see it."
    return f"Forgejo wouldn't {what} (HTTP {status}): {out}.{hint}"


def read(call, sha):
    """(runs, None, 0), each run with its jobs under "jobs"; or (None, what went wrong, the HTTP status)."""
    status, out = call("GET", f"/actions/runs?head_sha={sha}&limit=50")
    if status != 200:
        return None, refusal("list the pipeline runs", status, out), status
    runs = [r for r in (out or {}).get("workflow_runs") or [] if r.get("commit_sha", sha) == sha]
    runs.sort(key=lambda r: r.get("index_in_repo") or 0)

    # Forgejo keeps each job's state as a "commit status" row, and adds a row whenever it changes.
    rows, note = [], None
    for page in range(1, 11):
        status, out = call("GET", f"/commits/{sha}/statuses?limit=50&page={page}")
        if status != 200:
            note = refusal("list the jobs", status, out)
            break
        rows += out or []
        if len(out or []) < 50:
            break
    rows.sort(key=lambda r: r.get("id") or 0)
    for run in runs:
        latest = {}
        for row in rows:
            m = re.search(r"/actions/runs/(\d+)", row.get("target_url") or "")
            if m and int(m.group(1)) == run.get("index_in_repo"):
                latest[row.get("context") or "?"] = row
        run["jobs"], run["note"] = list(latest.values()), note
    return runs, None, 0


def last_lines(text, most=TAIL):
    """(the last `most` lines of a log that are worth reading, how many such lines it had, how many were left out).

    Left out: the lines with which cargo says what it is compiling or has downloaded. Empty lines
    don't count either way. Each line loses the moment Forgejo put before it and its colours.
    """
    kept, left_out = [], 0
    for line in text.splitlines():
        line = PAINT.sub("", STAMP.sub("", line, count=1) if STAMP.match(line) else line).rstrip()
        if not line.strip():
            continue
        if PROGRESS.fullmatch(line):
            left_out += 1
            continue
        kept.append(line if len(line) <= WIDE else line[:WIDE] + " ...")
    return kept[-most:], len(kept), left_out


def asked(call, path, raw=False):
    """`call`, for a question whose answer must not be able to stop this script."""
    try:
        return call("GET", path, raw=True) if raw else call("GET", path)
    except Exception as e:      # an answer that isn't what it should be, say a page from something in between
        return 0, f"the answer made no sense ({type(e).__name__})"


def wants_why(run):
    """Has a job of this run failed? Then its steps are worth asking for, also while the run is still going."""
    return run.get("status") == "failure" or any(job.get("status") in ("failure", "error") for job in run.get("jobs") or [])


def why(call, run):
    """The lines to print about each job of this run that failed: which step, and the end of its output.

    Forgejo has the three entries this asks since 16.0: a run's jobs (by the run's `id`, which is not
    its number in the repository), one job with its steps, and a job's log, whole or one step's.
    """
    def cannot(what, status, out):
        # by now the token has been accepted, so here a 404 means that Forgejo has nothing to give
        return f"Forgejo can't {what} (HTTP 404)." if status == 404 else refusal(what, status, out)

    status, jobs = asked(call, f"/actions/runs/{run.get('id')}/jobs")
    if status != 200 or not isinstance(jobs, list):
        older = " A Forgejo older than 16 has no entry for that." if status == 404 else ""
        return [f"Which step failed isn't known. {cannot('list the jobs of this run', status, jobs)}{older}"]
    out = []
    for job in jobs:
        if not isinstance(job, dict) or job.get("status") != "failure":
            continue
        head = f'Failed: "{job.get("name") or "?"}"'
        status, one = asked(call, f"/actions/jobs/{job.get('id')}")
        if status == 200 and isinstance(one, dict):
            # "Complete job", the last entry, is red as well when a step before it was: the first red one is the cause
            step = next((s for s in one.get("steps") or [] if s.get("status") == "failure"), None)
            head += f', in the step "{step.get("name") or "?"}".' if step else ". Forgejo names no step that failed in it."
        else:
            step = None
            head += f". Which step isn't known. {cannot('say what steps it had', status, one)}"
        what = "that step" if step else "the job"
        status, text = asked(call, f"/actions/jobs/{job.get('id')}/logs" + (f"?step={step.get('number')}" if step else ""), raw=True)
        if status != 200:
            gone = " It may not keep it any more." if status == 404 else ""
            out.append(f"{head} {cannot(f'give the output of {what}', status, text)}{gone}")
            continue
        lines, kept, left_out = last_lines(text)
        if not lines:
            out.append(f"{head} There is no output of {what} to show.")
            continue
        out.append(f"{head} The end of what {what} printed:")
        out += [f"  | {line}" for line in lines]
        count = f"the last {len(lines)} of {kept} lines" if kept > len(lines) else "the only line" if kept == 1 else f"all {kept} lines"
        more = f'; {left_out} more that only say "Compiling" or "Downloaded" are left out' if left_out else ""
        out.append(f"  ({count}{more})")
    return out


def verdict(runs):
    if not runs or any(r.get("status") not in FINISHED for r in runs):
        return 3
    return 0 if all(r.get("status") == "success" for r in runs) else 1


def show(sha, runs):
    for run in runs:
        state = run.get("status") or "unknown"
        print(f"Run {run.get('index_in_repo')} for {run.get('prettyref') or '?'} ({sha[:7]}): {WORDS.get(state, state)}")
        for job in run["jobs"]:
            state, text = job.get("status") or "unknown", job.get("description") or ""
            # a job that was left out because one it waits for failed: Forgejo's row says `success`, only its text says skipped
            if state == "success" and text.strip().lower().startswith("has been skipped"):
                state, text = "skipped", ""
            said = f"  ({text})" if text else ""
            print(f"  {WORDS.get(state, state):<14}{job.get('context') or '?'}{said}")
        if run.get("note"):
            print(f"  {run['note']}")
        if run.get("html_url"):
            print(f"  {run['html_url']}")
        for line in run.get("why") or []:
            print(f"  {line}")


def main(argv):
    for stream in (sys.stdout, sys.stderr):     # a log may hold what this console can't show: print "?" there, don't stop
        try:
            stream.reconfigure(errors="replace")
        except (AttributeError, ValueError):
            pass
    p = argparse.ArgumentParser(prog="pipeline_result.py", description="Reads a pipeline run's result from Forgejo.")
    p.add_argument("name", nargs="?", default="HEAD", help="a commit, branch or tag (default: what is checked out)")
    p.add_argument("--wait", action="store_true", help="keep asking until the runs have finished")
    p.add_argument("--minutes", type=float, default=30, help="how long --wait keeps asking (default 30)")
    p.add_argument("--every", type=float, default=20, help="seconds between two questions (default 20)")
    args = p.parse_args(argv)

    sha, problem = commit_of(args.name)
    if problem:
        print(problem, file=sys.stderr)
        return 2
    api, repo, token, problem = settings(os.environ)
    if problem:
        print(problem, file=sys.stderr)
        return 2
    call, problem = load("publish_release").connect({"GITHUB_API_URL": api, "GITHUB_REPOSITORY": repo, "FORGEJO_TOKEN": token})
    if problem:
        print(problem, file=sys.stderr)
        return 2

    deadline = time.monotonic() + args.minutes * 60
    while True:
        runs, problem, status = read(call, sha)
        waiting = args.wait and time.monotonic() < deadline
        if problem:
            # while waiting, a server that is restarting or a dropped connection is worth another try
            if waiting and (status == 0 or status >= 500):
                time.sleep(args.every)
                continue
            print(problem, file=sys.stderr)
            return 2
        result = verdict(runs)
        if result != 3 or not waiting:
            break
        time.sleep(args.every)

    # Why a job failed. Asked once, at the end, and nothing here may change the result or stop the report.
    for run in runs:
        if wants_why(run):
            try:
                run["why"] = [line.replace(token, "***") for line in why(call, run)]
            except Exception as e:
                run["why"] = [f"Which step failed isn't known: asking for it went wrong ({type(e).__name__})."]

    show(sha, runs)
    if not runs:
        print(f"Forgejo has no pipeline run for {sha[:7]}. Has that commit been pushed?")
    elif result == 3 and args.wait:
        print(f"Not finished after {args.minutes:g} minutes.")
    return result


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
