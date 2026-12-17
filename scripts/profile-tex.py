#!/usr/bin/env python3
"""Measure the Linux editable manuscript on disposable copies of audit.tex fixtures."""
import argparse
from collections import defaultdict
import csv
import hashlib
from math import ceil
import os
from pathlib import Path
from statistics import median
import subprocess

PROJECT = Path(__file__).resolve().parents[1]
ACTIONS = ("cold", "warm", "scroll", "caret", "typing", "unchanged")


def read_tsv(path):
    with path.open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream, delimiter="\t"))


def fingerprint(folder):
    result = {}
    for entry in folder.rglob("*"):
        if entry.is_symlink():
            raise ValueError("Use ordinary fixture files without symlinks")
        if entry.is_file():
            result[entry.relative_to(folder)] = hashlib.sha256(entry.read_bytes()).digest()
    if Path("audit.tex") not in result:
        raise ValueError("Missing fixture root audit.tex")
    return result


def summarize(samples, out):
    with (out / "summary.tsv").open("w", newline="", encoding="utf-8") as stream:
        writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
        fields = ("builds", "preview_builds", "layout_hits", "formula_hits", "formula_misses",
                  "glyph_hits", "glyph_misses", "rows", "width", "cache_bytes", "rss_kib",
                  "incremental", "rebuilt", "retained_prefix", "retained_suffix")
        writer.writerow(("case", "action", "n", "median_ms", "p95_ms",
                         "total_builds", "max_builds", *fields))
        for (case, action), rows in samples.items():
            ms = sorted(float(r["ms"]) for r in rows)
            builds = [int(r["builds"]) for r in rows]
            writer.writerow((case, action, len(ms), round(median(ms), 4), ms[ceil(.95 * len(ms)) - 1],
                             sum(builds), max(builds),
                             *(median(float(r[k]) for r in rows) for k in fields)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cases", type=Path, required=True, help="parent of small, large, split")
    parser.add_argument("--out", type=Path, required=True, help="fresh private output directory")
    parser.add_argument("--launches", type=int, default=20)
    parser.add_argument("--interactive", type=int, default=5, help="launches with warm inputs")
    parser.add_argument("--rounds", type=int, default=5, help="events per interactive action")
    parser.add_argument("--captures", action="store_true", help="also save private pilot PNGs")
    args = parser.parse_args()
    cases, out = args.cases.resolve(), args.out.resolve()
    names = ["small", "large", "split"]
    if not 0 < args.interactive <= args.launches or args.rounds < 1:
        parser.error("Expected positive counts and interactive <= launches")
    if out.is_relative_to(PROJECT) or out.is_relative_to(cases):
        parser.error("Keep results outside the project and fixtures")
    before = {name: fingerprint(cases / name) for name in names}
    out.mkdir(parents=True, mode=0o700)
    samples = defaultdict(list)
    identities = {}
    env = {k: v for k, v in os.environ.items() if not k.startswith("FUZUKUE_SHOT_")}
    env.update(FUZUKUE_HARNESS_LANG="ja", FUZUKUE_SHOT_EDITOR_RELEASE="1")
    if args.captures:
        env["FUZUKUE_SHOT_TEX_CAPTURES"] = "1"
    try:
        for i in range(args.launches):
            rounds = args.rounds if i < args.interactive else 0
            for name in names:
                dest = out / f"run{i + 1}" / name
                print(f"Run {i + 1}/{args.launches} {name}", flush=True)
                env.update(FUZUKUE_SHOT_MATH_AUDIT=str(cases / name),
                           FUZUKUE_SHOT_TEX_PROFILE=str(rounds))
                subprocess.run(["bash", "scripts/shot.sh", "--fuzukue-client-editor", dest],
                               env=env, cwd=PROJECT, check=True)
                meta, = read_tsv(dest / "memory.tsv")
                identity = tuple(meta[k] for k in ("root", "projected", "includes"))
                if identities.setdefault(name, identity) != identity:
                    raise ValueError("Source or include count changed between launches")
                rows = read_tsv(dest / "profile.tsv")
                for action in ACTIONS:
                    group = [r for r in rows if r["action"] == action]
                    if len(group) != (1 if action == "cold" else rounds):
                        raise ValueError(f"Incomplete sample for {action}")
                    if group:
                        samples[name, action].extend(group)
            names = names[1:] + names[:1]
            summarize(samples, out)
    finally:
        if before != {name: fingerprint(cases / name) for name in names}:
            raise ValueError("Fixture files changed")


if __name__ == "__main__":
    main()
