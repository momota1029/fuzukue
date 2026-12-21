"""Fetch pinned CTAN examples and measure TeX to Yumark conversions without running TeX."""
import argparse
import csv
import hashlib
import json
import subprocess
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path


CATALOG = Path(__file__).with_name("tex-samples.sha256")
MIRRORS = ["https://mirrors.ibiblio.org/CTAN/", "https://ftp.fau.de/ctan/"]


def fetch(cache, line):
    digest, path = line.split()
    target = cache / Path(path).name
    if target.exists():
        if not target.is_symlink() and hashlib.sha256(target.read_bytes()).hexdigest() == digest:
            return target
        raise ValueError(f"Cached file differs from catalogue: {target}")
    for mirror in MIRRORS:
        try:
            with urllib.request.urlopen(mirror + path, timeout=25) as response:
                data = response.read(2 * 1024 * 1024)
            if hashlib.sha256(data).hexdigest() != digest:
                raise ValueError(f"CTAN file changed: {path}")
            with target.open("xb") as stream:
                stream.write(data)
            return target
        except (OSError, ValueError) as exc:
            error = exc
    raise error


def measure(converter, output, path):
    dest = output / path.stem
    try:
        args = [converter, path, "--out", dest]
        pdf = subprocess.run([*args, "--pdf"], capture_output=True, timeout=120)
        status, detail = "pdf", pdf.stderr.decode(errors="replace").strip()[:250]
        if pdf.returncode:
            status = "draft"
            detail = pdf.stderr.decode(errors="replace").splitlines()[0:1]
            detail = "".join(detail)[:250]
            if dest.exists() or subprocess.run(args, capture_output=True, timeout=120).returncode:
                return [path.name, "error", "", "", "", "", detail]
        m = json.loads((dest / "main.yu.map.json").read_bytes())
        formulas = m.get("math", {}).get("formulas", [])
        return [path.name, status, len(formulas), sum(bool(f.get("reason")) for f in formulas),
                m["draft"]["source"].count("\\tex_literal("),
                len(m.get("project", {}).get("pending", [])), detail]
    except (OSError, subprocess.TimeoutExpired, ValueError) as exc:
        return [path.name, "error", "", "", "", "", str(exc)[:250]]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("converter", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--cache", type=Path, required=True)
    args = parser.parse_args()
    args.cache.mkdir(parents=True, exist_ok=True)
    lines = CATALOG.read_text(encoding="utf-8").splitlines()
    with ThreadPoolExecutor(4) as pool:
        inputs = list(pool.map(lambda line: fetch(args.cache, line), lines))
        args.output.mkdir(parents=True, exist_ok=False)
        files = [p for p in inputs if p.suffix == ".tex"]
        with (args.output / "report.csv").open("x", encoding="utf-8", newline="") as stream:
            writer = csv.writer(stream)
            writer.writerow(["file", "stage", "formulas", "literal_math", "literal_calls",
                             "pending", "diagnostic"])
            rows = list(pool.map(lambda p: measure(args.converter, args.output, p), files))
            writer.writerows(rows)
    print({stage: sum(r[1] == stage for r in rows) for stage in ("pdf", "draft", "error")})


if __name__ == "__main__":
    main()
