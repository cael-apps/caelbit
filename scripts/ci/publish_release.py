"""Publishes a release on the repository's Releases page in Forgejo, from inside the pipeline.

    python3 -I scripts/ci/publish_release.py notes <version>
        prints that version's section of CHANGELOG.md; fails if there isn't one

    python3 -I scripts/ci/publish_release.py check
        reads the list of releases and changes nothing: shows, on every build, that the job can
        reach Forgejo and that its token is accepted

    python3 -I scripts/ci/publish_release.py publish <version> <file> [<file> ...]
        makes (or reuses) the release for the tag being built, with the changelog section as its
        text, and attaches the files

Publishing uses the token Forgejo gives every pipeline job, which only works on this repository
and stops working when the job ends. Everything comes from the job's environment: GITHUB_REF (the
tag), GITHUB_REPOSITORY, GITHUB_API_URL or GITHUB_SERVER_URL, and the token in FORGEJO_TOKEN or
GITHUB_TOKEN. The token is never printed.
"""
import http.client, json, os, re, sys, urllib.error, urllib.parse, urllib.request, uuid

ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", ".."))
CHANGELOG = os.path.join(ROOT, "CHANGELOG.md")


def notes_for(version, changelog=CHANGELOG):
    """The text under "## <version>" (or Keep a Changelog "## [<version>] - date") in the changelog, or "" if absent."""
    with open(changelog, encoding="utf-8") as f:
        text = f.read()
    escaped = re.escape(version)
    m = re.search(rf"^## (?:\[{escaped}\]|{escaped})(?:[ \t]+-[ \t]+[^\r\n]*)?[ \t]*\r?\n(.*?)(?=^## |\Z)", text, re.M | re.S)
    return m.group(1).strip() if m else ""


def connect(env):
    """Returns (call, None), or (None, what's missing). `call` talks to this repository's API."""
    repo = env.get("GITHUB_REPOSITORY")
    api = env.get("GITHUB_API_URL") or (env.get("GITHUB_SERVER_URL", "").rstrip("/") + "/api/v1")
    token = env.get("FORGEJO_TOKEN") or env.get("GITHUB_TOKEN")
    if not repo or not api.startswith("http"):
        return None, "GITHUB_REPOSITORY and GITHUB_API_URL (or GITHUB_SERVER_URL) aren't set: this runs inside the pipeline"
    if not token:
        return None, "the pipeline's token isn't in FORGEJO_TOKEN or GITHUB_TOKEN"
    api = api.rstrip("/")

    def call(method, path, body=None, headers=None, raw=False):
        """(HTTP status, the answer read as JSON), or with `raw` the answer as the text it is (a job's log)."""
        req = urllib.request.Request(f"{api}/repos/{repo}{path}", data=body, method=method)
        req.add_header("Authorization", f"token {token}")
        req.add_header("Accept", "*/*" if raw else "application/json")
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req, timeout=300) as r:
                data = r.read()
                if raw:
                    return r.status, data.decode("utf-8", "replace")
                return r.status, (json.loads(data) if data else None)
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode("utf-8", "replace")[:500]
        except urllib.error.URLError as e:
            return 0, f"couldn't reach it: {e.reason}"
        except (OSError, http.client.HTTPException) as e:
            return 0, f"the connection broke: {e}"

    return call, None


def check(env):
    """Reads the list of releases: shows that the job can reach Forgejo and its token is accepted."""
    call, problem = connect(env)
    if problem:
        return problem
    status, releases = call("GET", "/releases?limit=50")
    if status != 200:
        return f"Forgejo wouldn't list the releases (HTTP {status}): {releases}"
    names = ", ".join(r.get("tag_name", "?") for r in releases) or "none yet"
    print(f"Forgejo's API answers and accepts the job's token. Releases so far: {names}")
    return None


def publish(version, files, env):
    ref = env.get("GITHUB_REF", "")
    if not ref.startswith("refs/tags/"):
        return f"not a tag build (GITHUB_REF is {ref!r}): nothing to publish"
    tag = ref[len("refs/tags/"):]
    if tag != f"v{version}":
        return f"the tag is {tag} but the version being built is {version}"
    notes = notes_for(version)
    if not notes:
        return f"CHANGELOG.md has no section for {version}"
    for f in files:
        if not os.path.isfile(f):
            return f"missing {f}"
    call, problem = connect(env)
    if problem:
        return problem

    status, release = call("GET", f"/releases/tags/{urllib.parse.quote(tag)}")
    if status == 404:
        body = json.dumps({"tag_name": tag, "name": f"CaelBit {version}", "body": notes, "draft": False, "prerelease": False}).encode()
        status, release = call("POST", "/releases", body, {"Content-Type": "application/json"})
        if status not in (200, 201):
            return f"Forgejo wouldn't create the release (HTTP {status}): {release}"
        print(f"created the release for {tag}")
    elif status == 200:
        print(f"the release for {tag} exists already; replacing its files")
    else:
        return f"Forgejo wouldn't say whether the release exists (HTTP {status}): {release}"

    for f in files:
        name = os.path.basename(f)
        for old in release.get("assets") or []:
            if old.get("name") == name:
                status, out = call("DELETE", f"/releases/{release['id']}/assets/{old['id']}")
                if status not in (200, 204):
                    return f"Forgejo wouldn't remove the old {name} (HTTP {status}): {out}"
        boundary = uuid.uuid4().hex
        payload = (f'--{boundary}\r\nContent-Disposition: form-data; name="attachment"; filename="{name}"\r\n'
                   f"Content-Type: application/zip\r\n\r\n").encode() + open(f, "rb").read() + f"\r\n--{boundary}--\r\n".encode()
        status, out = call("POST", f"/releases/{release['id']}/assets?name={urllib.parse.quote(name)}", payload,
                           {"Content-Type": f"multipart/form-data; boundary={boundary}"})
        if status not in (200, 201):
            return f"Forgejo wouldn't take {name} (HTTP {status}): {out}"
        print(f"attached {name} ({os.path.getsize(f)} bytes)")
    print(f"published: {release.get('html_url') or tag}")
    return None


def main(argv):
    if len(argv) == 2 and argv[0] == "notes":
        notes = notes_for(argv[1])
        if not notes:
            print(f"CHANGELOG.md has no section for {argv[1]}. Add \"## {argv[1]}\" with what changed.", file=sys.stderr)
            return 1
        print(notes)
        return 0
    if argv == ["check"]:
        problem = check(os.environ)
        if problem:
            print(problem, file=sys.stderr)
            return 1
        return 0
    if len(argv) >= 3 and argv[0] == "publish":
        problem = publish(argv[1], argv[2:], os.environ)
        if problem:
            print(problem, file=sys.stderr)
            return 1
        return 0
    print("usage: publish_release.py notes <version> | check | publish <version> <file> [<file> ...]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
