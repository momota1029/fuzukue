#!/usr/bin/env python3
"""Summarize opt-in timing records without copying arbitrary log messages."""
import argparse
from collections import Counter, defaultdict
import fileinput
from math import ceil, isfinite
import re
from statistics import median


def samples(lines):
    for line in lines:
        parts = line.split()
        if not parts:
            continue
        kind = parts[0]
        fields = dict(word.split("=", 1) for word in parts[1:] if "=" in word)
        if kind == "wire_request":
            name = fields.get("op", "")
        elif kind == "store_access":
            name = ".".join(fields.get(k, "") for k in ("mode", "source", "line"))
        elif kind == "toryo_call":
            name = fields.get("reply", "")
        elif kind == "history_profile":
            name = fields.get("mode", "")
        elif kind == "model_settings":
            name = fields.get("run", "")
        elif kind in ("wire_connect", "wire_frame", "tab_switch", "tab_draft",
                      "tab_reopen", "attachment_transfer", "memo_read", "memo_total",
                      "pdf_bridge", "result_link", "dispatch", "work_snapshot", "rate_cache"):
            name = ""
        else:
            continue
        if not re.fullmatch(r"[a-z0-9_.]*", name):
            continue
        for field, value in fields.items():
            if not re.fullmatch(r"[a-z_]+_(ms|us)", field):
                continue
            if not re.fullmatch(r"[0-9]+(?:[.][0-9]+)?", value):
                continue
            ms = float(value) / (1000 if field.endswith("_us") else 1)
            if isfinite(ms):
                yield ".".join(filter(None, (kind, name, field[:-3]))), ms


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("logs", nargs="*", help="Log paths (default stdin)")
    parser.add_argument("--buckets", action="store_true", help="Include counts by whole millisecond")
    args = parser.parse_args()
    groups = defaultdict(list)
    with fileinput.input(files=args.logs or ("-",), encoding="utf-8", errors="replace") as lines:
        for name, value in samples(lines):
            groups[name].append(value)
    if not groups:
        parser.error("No timing records found. Enable FUZUKUE_TRACE_MS=1.")
    print("operation count median_ms p95_ms max_ms over_1ms" + (" buckets_ms" if args.buckets else ""))
    for name, values in sorted(groups.items()):
        values.sort()
        p95 = values[ceil(0.95 * len(values)) - 1]
        row = [name, len(values), f"{median(values):.3f}", f"{p95:.3f}",
               f"{values[-1]:.3f}", sum(v > 1 for v in values)]
        if args.buckets:
            counts = Counter(int(v) for v in values)
            row.append(",".join(f"{ms}={n}" for ms, n in counts.items()))
        print(*row)


if __name__ == "__main__":
    main()
