#!/usr/bin/env python3
"""Replay an independent editable-math inventory against the Linux editor."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile

PROJECT = Path(__file__).resolve().parents[1]


def require(condition, description):
    if not condition:
        raise ValueError(description)


def table(path):
    with path.open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream, delimiter="\t"))


def inputs(papers, baseline):
    result = {}
    for line in (baseline / "inputs.sha256").read_text().splitlines():
        digest, name = line.split(maxsplit=1)
        path = Path(name)
        require(not path.is_absolute() and ".." not in path.parts, "Unsafe input name")
        source = (papers / path).resolve(strict=True)
        require(source.is_relative_to(papers), "Input outside paper folder")
        data = source.read_bytes()
        require(hashlib.sha256(data).hexdigest() == digest, "Input checksum mismatch")
        result[path] = data
    return result


def stage(folder, files, root, split):
    # Each run has a fresh server workspace, even for identically named roots.
    for path, data in files.items():
        if path == root:
            continue
        relative = path.relative_to(root.parent)
        require(relative.parts[0] not in {
            "audit.tex", "audit-split.tex", "audit-tail.tex", "introduction.md", "targets.json"
        }, "Reserved fixture filename")
        dest = folder / relative
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(data)
    original = files[root]
    (folder / "audit.tex").write_bytes(original)
    if split is not None:
        require(0 < split < len(original) and original[split - 1] == 10
                and original.endswith(b"\n"), "Split at a line boundary in a newline-terminated file")
        tail = folder / "audit-tail.tex"
        tail.write_bytes(original[split:])
        head = folder / "audit-split.tex"
        command = rb"\input{audit-tail.tex}"
        head.write_bytes(original[:split] + command)
        require(head.read_bytes().removesuffix(command) + tail.read_bytes() == original,
                "Split changed original bytes")


def measure(record, files, root, split, units):
    """Match the scan, including units hidden inside larger source spans."""
    require(record["split"] == (split is not None), "Unexpected loading route")
    source = record["source"].encode()
    segments = []
    for start, end, offset, child in record["segments"]:
        path = root if child is None else root.parent / child
        if child == "audit-tail.tex" and split is not None:
            path, offset = root, offset + split
        require(0 <= start < end <= len(source) and
                source[start:end] == files[path][offset:offset + end - start],
                "Source map bytes differ")
        segments.append((path, offset, offset + end - start, start))
    require({s[0] for s in segments} == files.keys(), "Incomplete include coverage")
    candidates = [tuple(p[:2]) for p in record["parts"] if p[2] in ("math", "failed")]
    seen = set()
    results = []
    for unit in units:
        path = Path(unit["location"].rsplit(":", 2)[0])
        a, b = int(unit["source_byte_start"]), int(unit["source_byte_end"])
        starts = [base + a - off for file, off, end, base in segments
                  if file == path and off <= a < b <= end]
        require(len(starts) == 1, "Missing or ambiguous source segment")
        lo, hi = starts[0], starts[0] + b - a
        if "source" in unit:
            literal = source[lo:hi].decode().replace("\r", "").replace("\n", "⏎").replace("\t", "⇥")
            require(literal == unit["source"], "Stale inventory")
        require(record["caret"] < lo or record["caret"] > hi, "Caret touches math")
        require((lo, hi) not in seen, "Repeated unit")
        seen.add((lo, hi))
        hits = [p for p in record["parts"] if lo < p[1] and p[0] < hi]
        require(len(hits) == 1, "Missing or overlapping projection")
        start, end, kind, body = hits[0]
        require(start <= lo and hi <= end, "Partial projection")
        exact = (lo, hi) == (start, end)
        if kind in ("math", "failed"):
            require(exact, "Formula span mismatch")
            stage = "painted" if kind == "math" else "renderer"
            if kind == "math" and unit.get("first_blocker"):
                require(unit["first_blocker"] not in re.findall(r"\\[a-zA-Z]+", body),
                        "Original blocking command still in renderer input")
        else:
            require(kind == "text" or (kind == "generated" and source[lo:hi].decode() in body),
                    "Formula disappeared from view")
            stage = "projection" if exact else "enclosing text"
        before = unit["status"]
        require(before in ("typeset", "raw"), "Unknown baseline status")
        after = "typeset" if stage == "painted" else "raw"
        results.append((unit["paper"], unit["measured_route"], lo, hi, unit["kind"],
                        before, after, unit["cause"], stage, "split copy" if split is not None else "direct"))
    require(len(candidates) == len(set(candidates)) and set(candidates) <= seen,
            "Unmatched or duplicate formula candidate")
    return results


def run_case(out, files, root, split, targets, units, round_trip):
    with tempfile.TemporaryDirectory(dir=out) as tmp:
        folder = Path(tmp) / "fixture"
        folder.mkdir()
        stage(folder, files, root, split)
        (folder / "targets.json").write_text(json.dumps(targets))
        shots = Path(tmp) / "shots"
        env = {k: v for k, v in os.environ.items() if not k.startswith("FUZUKUE_SHOT_")}
        env["FUZUKUE_SHOT_MATH_AUDIT"] = str(folder)
        if round_trip:
            env["FUZUKUE_SHOT_MATH_ROUND_TRIP"] = "1"
        subprocess.run(["bash", "scripts/shot.sh", "--fuzukue-client-editor", shots],
                       cwd=PROJECT, env=env, check=True)
        if round_trip:
            require((shots / "reopened.png").is_file(), "Missing save and reopen verification")
        record = json.loads((shots / "math.json").read_bytes())
        results = measure(record, files, root, split, units)
        for image in shots.glob("*.png"):
            shutil.move(image, out / image.name)
        return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--papers", type=Path, required=True)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--paper", action="append", help="only this ID (repeatable)")
    parser.add_argument("--split", action="append", default=[], metavar="ID=BYTE")
    parser.add_argument("--round-trip", action="append", default=[], metavar="ID",
                        help="after measuring, edit, undo, redo, save and reopen this unsplit fixture")
    parser.add_argument("--targets", type=Path, help="optional lines of ID, projected byte, [label]")
    args = parser.parse_args()
    papers, out = args.papers.resolve(), args.out.resolve()
    require(not any(out.is_relative_to(p) for p in (PROJECT, papers, args.baseline.resolve())),
            "Choose a fresh private output directory outside project, papers and baseline")
    cases = {r["paper"]: r for r in table(args.baseline / "loading.tsv")}
    inventory = table(args.baseline / "inventory.tsv")
    splits = {key: int(value) for key, value in (s.split("=") for s in args.split)}
    selected = args.paper or list(cases)
    require(selected and (set(selected) | set(splits)) <= cases.keys(), "Unknown or empty case list")
    require(set(args.round_trip) <= set(selected) - splits.keys(), "Round trips require unsplit cases")
    targets = {}
    if args.targets:
        for line in args.targets.read_text().splitlines():
            key, offset, *_ = line.split()
            targets.setdefault(key, []).append(int(offset))
    originals = inputs(papers, args.baseline)
    out.mkdir(mode=0o700, parents=True)
    try:
        totals = {}
        with (out / "comparison.tsv").open("w", newline="", encoding="utf-8") as stream:
            writer = csv.writer(stream, delimiter="\t", lineterminator="\n")
            writer.writerow("paper baseline_route start end kind before after baseline_cause stage current_route".split())
            for key in selected:
                require(re.fullmatch(r"[a-zA-Z0-9_-]+", key), "Invalid case ID")
                root = Path(cases[key]["root"])
                files = {f: data for f, data in originals.items() if f.is_relative_to(root.parent)}
                units = [u for u in inventory if u["paper"] == key]
                split = splits.get(key)
                route = "direct" if split is None else "split copy"
                previous = {u["measured_route"] for u in units}
                require(len(units) == int(cases[key]["independent_units"]) and
                        previous in ({"direct"}, {"split copy"}), "Check baseline inventory and route")
                comparison = f"{previous.pop()} -> {route}"
                (out / key).mkdir()
                rows = run_case(out / key, files, root, split, targets.get(key, []), units, key in args.round_trip)
                writer.writerows(rows)
                stream.flush()
                before = sum(r[5] == "raw" for r in rows)
                after = sum(r[6] == "raw" for r in rows)
                lost = sum(r[5:7] == ("typeset", "raw") for r in rows)
                print(f"{key} ({comparison}) raw {before} -> {after} / {len(rows)}, regressions {lost}",
                      flush=True)
                totals.setdefault(comparison, []).extend(rows)
        for route, rows in totals.items():
            before = sum(r[5] == "raw" for r in rows)
            after = sum(r[6] == "raw" for r in rows)
            print(f"{route} total raw {before} -> {after} / {len(rows)}")
    finally:
        require(inputs(papers, args.baseline) == originals, "Originals changed")
        print(f"Verified {len(originals)} original SHA-256 checksums")


if __name__ == "__main__":
    main()
