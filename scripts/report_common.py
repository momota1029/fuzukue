"""Shared output rules for the two offline model reports."""
import argparse
import json
from math import ceil
from statistics import median
import sys


# Model settings can contain arbitrary provider or user supplied strings.
# Only these exact public labels may appear in a report.
MODELS = frozenset("""
    gpt-5 gpt-5-mini gpt-5-codex gpt-5.1 gpt-5.1-codex gpt-5.1-codex-mini
    gpt-5.1-codex-max gpt-5.2 gpt-5.2-codex gpt-5.3-codex gpt-5.3-codex-spark
    gpt-5.4 gpt-5.4-mini gpt-5.4-nano gpt-5.5
    gpt-6 gpt-6-luna gpt-6.1-terra gpt-6.2-astra gpt-6.2-sol
    haiku sonnet opus claude-sonnet-4-5 claude-opus-4-5 claude-haiku-4-5
    claude-sonnet-4-6 claude-opus-4-6 claude-opus-4-7
    claude-haiku-5-5 claude-sonnet-5-5 claude-opus-5-5
""".split())


class ReportParser(argparse.ArgumentParser):
    def error(self, message):
        # argparse errors can echo file names and even whole unknown arguments.
        self.exit(2, "Invalid arguments. See --help.\n")


def fail(message):
    print(message, file=sys.stderr)
    raise SystemExit(2)


def label(value, allowed):
    return value if isinstance(value, str) and value in allowed else "unknown"


def number(value):
    if type(value) is int and 0 <= value < 2**63:
        return value
    return None


def obj(value):
    return value if isinstance(value, dict) else {}


def record(raw):
    try:
        return obj(json.loads(raw))
    except (ValueError, TypeError, RecursionError):
        return {}


def summary(values):
    """Same median and nearest-rank p95 as latency-report.py."""
    if not values:
        return 0, "-", "-", "-"
    ordered = sorted(values)
    p95 = ordered[ceil(0.95 * len(ordered)) - 1]
    return len(ordered), f"{median(ordered):.3f}", f"{p95:.3f}", f"{ordered[-1]:.3f}"
