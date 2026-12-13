"""Shared by the two release installers and the installed startup checks."""
import fcntl
import hashlib
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import sys
import tarfile
import tempfile
import urllib.request

REPO = "momota1029/fuzukue"
INDEX = "v2-release.json"
SIG = INDEX + ".sig"
WIN = "windows-x64-wsl2"
MACS = ("macos-aarch64", "macos-x86_64")
BINARIES = ("fuzukue-client", "fuzukue-server", "toryo", "toryo-server", "fuzukue-git-watch")
LIMIT = 2**31


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def version(tag):
    require(re.fullmatch(r"v(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", tag), "Expected stable tag")
    return tuple(map(int, tag[1:].split(".")))


def keys(index, feed):
    require(index != feed and all(re.fullmatch("[0-9a-f]{64}", k) and int(k, 16)
                                 for k in (index, feed)), "Missing or invalid independent public keys")
    return bytes.fromhex(index), bytes.fromhex(feed)


def assets(tag):
    version(tag)
    return {p: f"fuzukue-v2-{tag}-{p}.tar.gz" for p in (*MACS, WIN)}


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return dict(size=path.stat().st_size, sha256=sha.hexdigest())


def verify_index(raw, signature, tag, index, feed):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    public, _ = keys(index, feed)
    Ed25519PublicKey.from_public_bytes(public).verify(signature, raw)
    data = json.loads(raw)
    require(data["schema"] == 1 and data["repository"] == REPO and data["tag"] == tag
            and re.fullmatch("[a-f0-9]{40}", data["commit"])
            and type(data["sequence"]) is int and 0 < data["sequence"] < 2**64
            and data["feed_key"] == feed, "Wrong release identity")
    files = data["files"]
    require(set(files) == {*assets(tag).values(), "Install.ps1", "install.sh"}, "Incomplete release")
    for entry in files.values():
        require(type(entry["size"]) is int and 0 < entry["size"] <= LIMIT
                and re.fullmatch("[0-9a-f]{64}", entry["sha256"]), "Invalid file metadata")
    return data


def binary(data, name, platform, commit):
    if platform in MACS:
        cpu = 0x100000C if platform == MACS[0] else 0x1000007
        ok = data[:8] == b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little")
    elif platform == "windows-x64":
        offset = int.from_bytes(data[60:64], "little")
        ok = data[:2] == b"MZ" and data[offset:offset+6] == b"PE\0\0\x64\x86"
    else:
        ok = platform == "linux-x64" and data[:6] == b"\x7fELF\x02\x01" and data[18:20] == b">\0"
    require(ok, "Wrong CPU or executable format: " + name)
    if name.removesuffix(".exe") in BINARIES[:-1]:
        require(commit.encode() in data, "Wrong build: " + name)


def check_component(path, data, commit):
    if path.name.removesuffix(".exe") in BINARIES or path.name.endswith(".exe"):
        binary(data, path.name, path.parent.name, commit)


def feed_files(feed, key, commit, sequence):
    import bootstrap
    _, head = bootstrap.channel(feed, key)
    require((head["revision"], head["sequence"]) == (commit, sequence), "Wrong feed revision/sequence")
    for path, data in bootstrap.verified_files(feed, key):
        check_component(path, data, commit)
        yield path, data


def inspect_archive(path, platform, release, work):
    """Never delegate extraction of names, links or modes to tar."""
    tag, commit = release["tag"], release["commit"]
    seen = set()
    regular = set()
    total = 0
    root = "fuzukue.app/Contents/"
    with tarfile.open(path, "r:gz") as archive:
        for member in archive:
            name = member.name
            require(re.fullmatch(r"[A-Za-z0-9_][A-Za-z0-9_.-]*(/[A-Za-z0-9_][A-Za-z0-9_.-]*)*", name)
                    and name.lower() not in seen and len(seen) < 512
                    and (member.isfile() or member.isdir()), "Unsafe archive member")
            seen.add(name.lower())
            total += member.size
            require(0 <= member.size <= LIMIT and total <= 4 * LIMIT, "Oversized archive")
            if platform == WIN:
                require(name.startswith(("channels/", "releases/")) and member.isfile(), "Bad feed path")
                target = work / "feed" / name
                target.parent.mkdir(parents=True, exist_ok=True)
                with target.open("xb") as dest:
                    shutil.copyfileobj(archive.extractfile(member), dest)
            else:
                require(platform in MACS and (name == "fuzukue.app" or name.startswith("fuzukue.app/")),
                        "Bad bundle path")
                if member.isdir():
                    continue
                regular.add(name)
                require(member.size > 0, "Empty bundle member")
                if name == root + "Resources/bin/git":
                    require(member.mode & 0o111, "Git helper is not executable")
                if name == root + "Info.plist":
                    info = plistlib.loads(archive.extractfile(member).read())
                    for field, expected in dict(CFBundleIdentifier="com.fuzukue.v2",
                            CFBundleExecutable="fuzukue-client", LSMinimumSystemVersion="15.0",
                            FuzukueReleaseTag=tag, FuzukueReleaseCommit=commit).items():
                        require(info[field] == expected, "Wrong bundle " + field)
                if name.startswith(root + "MacOS/"):
                    exe = name[len(root + "MacOS/"):]
                    require(exe in BINARIES and member.mode & 0o111, "Unexpected executable")
                    binary(archive.extractfile(member).read(), exe, platform, commit)
    if platform == WIN:
        expected = {str(p).lower() for p, _ in feed_files(work / "feed", bytes.fromhex(release["feed_key"]),
                                                         commit, release["sequence"])}
        require(seen == expected, "Unexpected feed files")
    else:
        required = ["Info.plist", "_CodeSignature/CodeResources",
                    *("MacOS/" + n for n in BINARIES),
                    *("Resources/" + n for n in ("bin/git", "install.sh", "start-v2.sh",
                                                  "github_v2.py", "activate_v2.py", "fuzukue.icns"))]
        for name in required:
            require(root + name in regular, "Missing " + name)


def fetch(url, dest, limit):
    with urllib.request.urlopen(url, timeout=30) as response, dest.open("xb") as out:
        require(response.url.startswith("https://"), "Insecure download")
        while True:
            chunk = response.read(1024 * 1024)
            if not chunk:
                break
            limit -= len(chunk)
            require(limit >= 0, "Download too large")
            out.write(chunk)


def resolve_tag(api, tag, work):
    path = work / "ref"
    fetch(api + "git/ref/tags/" + tag, path, 65536)
    ref = json.loads(path.read_bytes())
    require(ref["ref"] == "refs/tags/" + tag, "Wrong tag ref")
    obj = ref["object"]
    for depth in range(10):
        sha = obj["sha"]
        require(re.fullmatch("[a-f0-9]{40}", sha), "Invalid git object")
        if obj["type"] == "commit":
            return sha
        require(obj["type"] == "tag", "Tag does not identify a commit")
        path = work / ("tag-" + str(depth))
        fetch(api + "git/tags/" + sha, path, 2**20)
        annotation = json.loads(path.read_bytes())
        require(annotation["sha"] == sha, "Wrong annotated tag")
        obj = annotation["object"]
    raise ValueError("Excessive tag nesting")


def discover(work, platform, index, feed, current=None, requested=None):
    require(platform in (*MACS, WIN), "Unsupported platform")
    keys(index, feed)
    api = f"https://api.github.com/repos/{REPO}/"
    endpoint = "latest"
    if requested:
        version(requested)
        endpoint = "tags/" + requested
    fetch(api + "releases/" + endpoint, work / "response", 2**20)
    response = json.loads((work / "response").read_bytes())
    tag = response["tag_name"]
    require(response["draft"] is False and response["prerelease"] is False
            and (not requested or tag == requested), "Not the requested stable release")
    version(tag)
    if current and version(tag) <= version(current["tag"]):
        require(version(tag) == version(current["tag"]), "Older tag")
        return None
    advertised = {}
    for name in [INDEX, SIG, "install.sh", "Install.ps1", *assets(tag).values()]:
        matches = [a for a in response["assets"] if a["name"] == name]
        require(len(matches) == 1 and matches[0]["state"] == "uploaded",
                "Missing or duplicate asset: " + name)
        advertised[name] = matches[0]["size"]
    url = f"https://github.com/{REPO}/releases/download/{tag}/"
    fetch(url + INDEX, work / INDEX, 65536)
    fetch(url + SIG, work / SIG, 64)
    raw = (work / INDEX).read_bytes()
    release = verify_index(raw, (work / SIG).read_bytes(), tag, index, feed)
    require(advertised[INDEX] == len(raw) and advertised[SIG] == 64
            and all(advertised[n] == entry["size"] for n, entry in release["files"].items()),
            "Incomplete or inconsistent GitHub assets")
    if current:
        require(release["sequence"] > current["sequence"] and release["commit"] != current["commit"],
                "Replayed build or sequence")
    require(resolve_tag(api, tag, work) == release["commit"], "Tag moved")
    name = assets(tag)[platform]
    expected = release["files"][name]
    fetch(url + name, work / name, expected["size"])
    require(digest(work / name) == expected, "Archive digest mismatch")
    inspect_archive(work / name, platform, release, work)
    return dict(tag=tag, commit=release["commit"], sequence=release["sequence"], platform=platform,
                index=index, feed=feed, manifest=hashlib.sha256(raw).hexdigest())


def installed_windows(base, live, config):
    import bootstrap
    key = bytes.fromhex(config["feed"])
    _, head = bootstrap.channel(live, key)
    require(head["revision"] == config["commit"] and head["sequence"] == config["sequence"],
            "Installed feed changed")
    for root in (base, live.parent):
        install = root / "update-install"
        state = json.loads(bootstrap.metadata(install / "state.json"))
        require((install / "trusted-public-key").read_bytes() == key and state["channel"] == "dogfood"
                and state["transaction"] is None and set(state["current"]) == set(bootstrap.FILES)
                and all(v["revision"] == head["revision"] and v["digest"] == head["manifest_sha256"]
                        for v in state["current"].values()), "Inconsistent installed cohort")
        if state.get("held") != state["channel_revision"]:
            bootstrap.check_state(root, key, head, True)


def installed_mac(base, config):
    contents = Path.home() / "Applications/fuzukue-v2.app/Contents"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    require(config["platform"] in MACS, "Wrong installation platform")
    with (contents / "MacOS/fuzukue-client").open("rb") as client:
        binary(client.read(8), "header", config["platform"], config["commit"])
    require(info["FuzukueReleaseTag"] == config["tag"] == (base / "release").read_text().strip()
            and info["FuzukueReleaseCommit"] == config["commit"], "Installed app changed")


def stage(base):
    """Publish a hint only. No restart requests or feed changes from a download."""
    config = json.loads((base / "github-v2.json").read_bytes())
    platform, index, feed = config["platform"], config["index"], config["feed"]
    profile = base
    if (base / "github-trial.json").exists():
        return
    if platform == WIN:
        live = Path((base / "update-install/update-feed-source").read_text())
        require(live.is_absolute() and live.name == "update-feed", "Invalid installed feed")
        installed_windows(base, live, config)
        profile = live.parent
    else:
        installed_mac(base, config)
    cache = base / "github-staging"
    cache.mkdir(mode=0o700, exist_ok=True)
    with (cache / "lock").open("a") as lock, tempfile.TemporaryDirectory(dir=cache) as tmp:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        pending = cache / "pending.json"
        current = config
        if pending.exists():
            prior = json.loads(pending.read_bytes())
            require(all(prior[k] == config[k] for k in ("index", "feed", "platform")), "Trust changed")
            if version(prior["tag"]) > version(config["tag"]):
                require(prior["sequence"] > config["sequence"], "Invalid pending state")
                current = prior
        work = Path(tmp)
        candidate = discover(work, platform, index, feed, current)
        if not candidate:
            return
        require(candidate["commit"] != config["commit"], "Already installed build")
        candidate["directory"] = Path(tempfile.mkdtemp(dir=cache, prefix="verified-")).name
        destination = cache / candidate["directory"]
        try:
            for name in (INDEX, SIG, assets(candidate["tag"])[platform]):
                (work / name).rename(destination / name)
            (work / "pointer").write_text(json.dumps(candidate))
            with (base / "github-activation.lock").open("a") as activation:
                fcntl.flock(activation, fcntl.LOCK_EX | fcntl.LOCK_NB)
                require(not (base / "github-trial.json").exists()
                        and json.loads((base / "github-v2.json").read_bytes()) == config, "Installation changed")
                (work / "pointer").replace(pending)
        except Exception:
            shutil.rmtree(destination)
            raise
        hint = dict(candidate, installed=config["commit"])
        del hint["directory"]
        with tempfile.NamedTemporaryFile(dir=profile, delete=False) as tmp:
            tmp.write(json.dumps(hint).encode())
        Path(tmp.name).replace(profile / "github-ready.json")


if __name__ == "__main__":
    os.umask(0o077)
    if sys.argv[1] == "mac-install":
        work, base = map(Path, sys.argv[2:4])
        platform, index, feed, tag = sys.argv[4:]
        require(platform in MACS, "Wrong platform")
        old = base / "github-v2.json"
        if old.exists():
            previous = json.loads(old.read_bytes())
            require(previous["index"] == index and previous["feed"] == feed
                    and previous["platform"] == platform, "Trust or platform changed")
            require(version(tag) >= version(previous["tag"]), "Older installer")
        if (base / "release").exists():
            require(version(tag) >= version((base / "release").read_text().strip()), "Older installer")
        candidate = discover(work, platform, index, feed, requested=tag)
        if old.exists():
            require(candidate == previous or candidate["sequence"] > previous["sequence"]
                    and version(tag) > version(previous["tag"]), "Conflicting release")
        (work / "github-v2.json").write_text(json.dumps(candidate))
        print(tag, candidate["commit"])
    else:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        stage(Path(sys.argv[1]))
