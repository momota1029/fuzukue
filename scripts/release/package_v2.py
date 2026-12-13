#!/usr/bin/env python3
"""Offline release assembly and preflight. Takes only public keys and signed inputs."""
import argparse
import base64
import gzip
import io
import json
from pathlib import Path
import re
import shutil
import sys
import tarfile
import tempfile

import github_v2 as gh

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE / "windows"))
import bootstrap
import package


def canonical(data):
    return (json.dumps(data, sort_keys=True, separators=(",", ":")) + "\n").encode()


def pair(output, linux, windows, commit, sequence):
    """Create a detached signing request from the two native package jobs."""
    gh.require(re.fullmatch("[a-f0-9]{40}", commit) and 0 < sequence < 2**64, "Invalid release")
    gh.require(not output.exists(), "Use a fresh feed directory")
    packages = []
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        stage = Path(tmp) / "feed"
        release = stage / "releases" / commit
        for system, suffix, source in (("linux", "", linux), ("windows", ".exe", windows)):
            data = json.loads(bootstrap.metadata(source / "manifest.json"))
            gh.require(data["revision"] == commit and data["schema"] == 1
                       and all(a["platform"]["os"] == system for a in data["artifacts"]),
                       "Mixed native releases")
            packages.append(data)
            for role, names in bootstrap.FILES.items():
                items = [name + suffix for name in names]
                if role == "server" and system == "windows":
                    items.extend(bootstrap.SUPPORT)
                for name in items:
                    path = Path("artifacts") / role / (system + "-x64") / name
                    (release / path).parent.mkdir(parents=True, exist_ok=True)
                    gh.require(not (source / path).is_symlink(), "Unexpected source link")
                    shutil.copyfile(source / path, release / path)
        first, second = packages
        gh.require(first["protocol"] == second["protocol"], "Protocol mismatch")
        first.update(artifacts=first["artifacts"] + second["artifacts"],
                     windows_launcher=second["windows_launcher"], windows_enrollment=second["windows_enrollment"])
        manifest = release / "manifest.json"
        manifest.write_bytes(canonical(first))
        offer = dict(schema=1, name="dogfood", revision=commit, sequence=sequence,
                     manifest_sha256=gh.digest(manifest)["sha256"])
        for path, data in bootstrap.release_files(stage, offer):
            gh.check_component(path, data, commit)
        (stage / "channel.payload").write_bytes(canonical(offer))
        stage.rename(output)


def attach(feed, signature, key):
    from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey
    raw = bootstrap.metadata(feed / "channel.payload")
    public = bytes.fromhex(key)
    gh.require(len(public) == 32 and any(public), "Invalid feed key")
    Ed25519PublicKey.from_public_bytes(public).verify(signature, raw)
    offer = json.loads(raw)
    gh.require(offer["name"] == "dogfood" and offer["schema"] == 1
               and re.fullmatch("[0-9a-f]{40}", offer["revision"])
               and type(offer["sequence"]) is int and 0 < offer["sequence"] < 2**64, "Invalid channel")
    for path, data in bootstrap.release_files(feed, offer):
        gh.check_component(path, data, offer["revision"])
    head = feed / bootstrap.HEAD
    head.parent.mkdir(parents=True, exist_ok=True)
    with head.open("xb") as target:
        target.write(canonical(dict(payload=base64.b64encode(raw).decode(),
                                    signature=base64.b64encode(signature).decode())))


def archive(path, entries):
    with path.open("xb") as file, gzip.GzipFile(filename="", fileobj=file, mode="wb", compresslevel=6, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w|") as tar:
            for name, executable, data in entries:
                info = tarfile.TarInfo(str(name))
                info.mode = 0o755 if executable else 0o644
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))


def mac_bundle(app):
    for source in sorted(app.rglob("*")):
        gh.require(not source.is_symlink(), "Unexpected bundle link")
        if source.is_file():
            yield source.relative_to(app.parent), source.stat().st_mode & 0o111, source.read_bytes()


def installers(index, feed, tag):
    gh.keys(index, feed)
    gh.version(tag)
    script = (ROOT / "install.sh").read_text()
    marker = "v2_index='' v2_feed='' v2_tag=''"
    gh.require(script.count(marker) == script.count("# V2_CHECKER") == 1, "Installer template changed")
    script = script.replace(marker, f"v2_index='{index}' v2_feed='{feed}' v2_tag='{tag}'")
    yield "install.sh", script.replace("# V2_CHECKER", (HERE / "github_v2.py").read_text()).encode()
    yield "Install.ps1", package.render(bytes.fromhex(feed), index, tag)


def validate(directory, tag, commit, index, feed, sequence):
    gh.keys(index, feed)
    gh.require(re.fullmatch("[0-9a-f]{40}", commit), "Expected full commit")
    spec = dict(schema=1, repository=gh.REPO, tag=tag, commit=commit, sequence=sequence, feed_key=feed)
    files = {}
    for name, expected in installers(index, feed, tag):
        path = directory / name
        gh.require(path.read_bytes() == expected, "Installer differs from source or pins")
        files[name] = gh.digest(path)
    for platform, name in gh.assets(tag).items():
        path = directory / name
        with tempfile.TemporaryDirectory() as tmp:
            gh.inspect_archive(path, platform, spec, Path(tmp))
            if platform == gh.WIN:
                supervisor = (Path(tmp) / "feed/releases" / commit
                              / "artifacts/server/windows-x64/dogfood-windows.ps1")
                gh.require(supervisor.read_text() == (ROOT / "scripts/dogfood-windows.ps1").read_text(),
                           "Windows supervisor differs from tagged source")
        if platform in gh.MACS:
            with tarfile.open(path) as tar:
                for source in (HERE / "activate_v2.py", HERE / "github_v2.py", HERE / "macos/start-v2.sh", ROOT / "install.sh"):
                    entry = "fuzukue.app/Contents/Resources/" + source.name
                    gh.require(tar.extractfile(entry).read() == source.read_bytes(), "Bundle helper mismatch")
        files[name] = gh.digest(path)
        gh.require(0 < files[name]["size"] <= gh.LIMIT, "Invalid archive size")
    return canonical(dict(spec, files=files))


def prepare(output, mac, signed_feed, tag, commit, index, feed):
    gh.version(tag)
    _, key = gh.keys(index, feed)
    _, head = bootstrap.channel(signed_feed, key)
    sequence = head["sequence"]
    gh.require(not output.exists(), "Use a fresh output directory")
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        stage = Path(tmp) / "release"
        stage.mkdir()
        for name, data in installers(index, feed, tag):
            (stage / name).write_bytes(data)
        for platform, name in gh.assets(tag).items():
            if platform == gh.WIN:
                entries = gh.feed_files(signed_feed, key, commit, sequence)
                archive(stage / name, ((p, False, data) for p, data in entries))
            else:
                shutil.copyfile(mac / name, stage / name)
        (stage / gh.INDEX).write_bytes(validate(stage, tag, commit, index, feed, sequence))
        stage.rename(output)


def preflight(directory, tag, commit, index, feed):
    raw = (directory / gh.INDEX).read_bytes()
    spec = gh.verify_index(raw, (directory / gh.SIG).read_bytes(), tag, index, feed)
    gh.require({p.name for p in directory.iterdir() if p.is_file() and not p.is_symlink()}
               == {gh.INDEX, gh.SIG, *spec["files"]} and len(list(directory.iterdir())) == 7,
               "Unexpected release contents")
    gh.require(raw == validate(directory, tag, commit, index, feed, spec["sequence"]),
               "Signed inventory differs from inputs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    native = commands.add_parser("pair")
    native.add_argument("directory", type=Path)
    native.add_argument("--linux", required=True, type=Path)
    native.add_argument("--windows", required=True, type=Path)
    native.add_argument("--commit", required=True)
    native.add_argument("--sequence", required=True, type=int)
    signed = commands.add_parser("attach")
    signed.add_argument("directory", type=Path)
    signed.add_argument("--signature", required=True, type=Path)
    signed.add_argument("--feed-key", required=True)
    bundle = commands.add_parser("bundle")
    bundle.add_argument("app", type=Path)
    bundle.add_argument("archive", type=Path)
    for mode in ("prepare", "preflight"):
        sub = commands.add_parser(mode)
        sub.add_argument("directory", type=Path)
        for option in ("tag", "commit", "index-key", "feed-key"):
            sub.add_argument("--" + option, required=True)
        if mode == "prepare":
            sub.add_argument("--mac", required=True, type=Path)
            sub.add_argument("--signed-feed", required=True, type=Path)
    args = parser.parse_args()
    if args.command == "pair":
        pair(args.directory, args.linux, args.windows, args.commit, args.sequence)
    elif args.command == "attach":
        attach(args.directory, args.signature.read_bytes(), args.feed_key)
    elif args.command == "bundle":
        archive(args.archive, mac_bundle(args.app))
    else:
        identity = (args.tag, args.commit, args.index_key, args.feed_key)
        if args.command == "prepare":
            prepare(args.directory, args.mac, args.signed_feed, *identity)
            print("Unsigned inventory. External signature and preflight required.")
        else:
            preflight(args.directory, *identity)
            print("Verified", args.tag, args.commit)
