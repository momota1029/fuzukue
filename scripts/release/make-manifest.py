#!/usr/bin/env python3
"""Assemble release metadata and checksums for the desktop assets."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import re
import subprocess
from pathlib import Path


def file_hash(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(block)
    return sha.hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("repository", help="GitHub OWNER/REPO")
    parser.add_argument("assets", type=Path)
    parser.add_argument("--include-intel", action="store_true", help="require macOS Intel packages as well")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", args.tag):
        parser.error("expected a v-prefixed SemVer tag")
    if not re.fullmatch(r"[A-Za-z0-9-]+/[A-Za-z0-9_.-]+", args.repository):
        parser.error("expected a GitHub OWNER/REPO")

    assets = args.assets.resolve()
    base = f"https://github.com/{args.repository}/releases/download/{args.tag}"
    spec = {
        "channel": "beta" if "-" in args.tag else "stable",
        "version": args.tag[1:],
        "artifacts": [],
    }
    platforms = ["macos-aarch64"]
    if args.include_intel:
        platforms.append("macos-x86_64")
    for platform in platforms:
        name = f"fuzukue-v2-{args.tag}-{platform}.tar.gz"
        spec["artifacts"].append({
            "kind": "macos-v2", "platform": platform, "path": name, "url": f"{base}/{name}",
        })
    commit, timestamp = subprocess.check_output(
        ["git", "-C", str(root), "show", "-s", "--format=%H%n%cI", "HEAD"],
        text=True,
    ).splitlines()
    spec.update(schema_version=1, commit=commit, commit_date=timestamp,
                created_at=datetime.now(timezone.utc).isoformat(), next_public_keys=[])
    for item in spec["artifacts"]:
        path = assets / item.pop("path")
        if not path.is_file() or path.stat().st_size == 0:
            parser.error(f"missing or empty package: {path}")
        item.update(name=path.name, size=path.stat().st_size, sha256=file_hash(path),
                    changed_since_previous=True)
    manifest = (json.dumps(spec, indent=2) + "\n").encode("utf-8")
    names = ("macos-release-manifest.json", "SHA256SUMS-macos")
    write_metadata(assets, manifest, *names)


def write_metadata(assets, manifest, manifest_name, sums_name):
    rows = [(item["sha256"], item["name"]) for item in json.loads(manifest)["artifacts"]]
    rows.append((hashlib.sha256(manifest).hexdigest(), manifest_name))
    (assets / manifest_name).write_bytes(manifest)
    (assets / sums_name).write_text(
        "".join(f"{sha}  {name}\n" for sha, name in sorted(rows, key=lambda row: row[1])),
        encoding="ascii",
    )


if __name__ == "__main__":
    main()
