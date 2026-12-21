#!/usr/bin/env python3
import base64
import json
import sys
from pathlib import Path

root = Path(__file__).parent
mode = (root / "mode").read_text()
if sys.argv[1:] == ["auth", "login", "--hostname", "github.com", "--web"]:
    import time

    assert mode == "signed-out"
    print("! First copy your one-time code: TEST-1234", file=sys.stderr, flush=True)
    time.sleep(2.5)
    (root / "mode").write_text("ok")
    sys.exit(0)
if mode == "signed-out":
    sys.exit(1)
assert sys.argv[1:5] == ["api", "--hostname", "github.com", "--method"]
method, route = sys.argv[5:7]
starters = root / "starters"
slug = "momota1029/fuzukue-apps" if starters.exists() else "owner/book"
if route in ("/repos/momota1029/fuzukue","/repos/momota1029/fuzukue/issues"):
    slug = "momota1029/fuzukue"
repo_name = slug.split("/")[1]
route = route.removeprefix("/repos/" + slug)
assert sys.argv[7:] == (
    ["--header", "Content-Type: application/json", "--input", "-"]
    if method == "POST"
    else []
)
payload = json.load(sys.stdin) if method == "POST" else None
with (root / "calls").open("a") as log:
    print(json.dumps([method, route, payload]), file=log)
if (route == "/pulls" and mode == "reject") or (
    route == "/repos/me/book" and mode == "provisioning"
):
    sys.exit(1)
upstream = {
    "full_name": slug,
    "default_branch": "release/v1",
    "id": 9 if mode == "replaced" else 1,
    "owner": {"id": 2},
    "private": False,
}
fork = {
    "full_name": "me/notes" if mode == "existing" else "me/" + repo_name,
    "id": 3,
    "owner": {"id": 4},
    "private": False,
    "fork": True,
    "parent": dict(upstream, id=9) if mode == "unrelated" else upstream,
}
for name in [repo_name, "notes"]:
    if route.startswith("/repos/me/" + name + "/git/"):
        route = route[len("/repos/me/" + name) :]
user = {
    "login": "renamed" if mode == "renamed" else "me",
    "id": 5 if mode == "other-user" else 4,
}
if mode == "owner":
    user = {"login": slug.split("/")[0], "id": 2}
responses = {
    "": upstream,
    "/user": user,
    "/forks?per_page=100&page=1": [fork] if mode in ["existing", "unrelated"] else [],
    "/forks": fork,
    "/repos/me/" + repo_name: fork,
    "/repos/me/notes": fork,
    "/branches/release%2Fv1": {
        "name": "release/v1",
        "commit": {
            "sha": ("c" if mode == "advanced" else "a") * 40,
            "commit": {"tree": {"sha": "b" * 40}},
        },
    },
    "/git/trees/" + "b" * 40 + "?recursive=1": {
        "truncated": False,
        "tree": [
            {
                "path": "lib/本.yu",
                "type": "blob",
                "mode": "100755",
                "sha": "c" * 40,
                "size": 4,
            },
            {
                "path": "lib/link.yu",
                "type": "blob",
                "mode": "120000",
                "sha": "c" * 40,
                "size": 4,
            },
            {
                "path": "../x.yu",
                "type": "blob",
                "mode": "100644",
                "sha": "c" * 40,
                "size": 4,
            },
        ],
    },
    "/git/blobs/" + "c" * 40: {"encoding": "base64", "content": "YmFz\nZQ==\n"},
    "/git/trees": {"sha": "d" * 40},
    "/git/commits": {"sha": "e" * 40},
    "/git/refs": {"ref": (payload or {}).get("ref"), "object": {"sha": "e" * 40}},
    "/pulls": {"number": 23},
    "/issues": {"number": 24},
}
if starters.exists():
    listing = responses["/git/trees/" + "b" * 40 + "?recursive=1"]["tree"]
    for i, (path, source) in enumerate(json.loads(starters.read_text())):
        if mode == "missing" and path == "reading.yu":
            continue
        if mode == "different" and path == "research.yu":
            source = "!" + source[1:]
        sha = f"{i+1:040x}"
        data = source.encode()
        listing.append(
            {
                "path": path,
                "type": "blob",
                "mode": "100644",
                "sha": sha,
                "size": len(data),
            }
        )
        responses["/git/blobs/" + sha] = {
            "encoding": "base64",
            "content": base64.b64encode(data).decode(),
        }
print(json.dumps(responses[route]))
