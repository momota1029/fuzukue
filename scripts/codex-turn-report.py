#!/usr/bin/env python3
"""Compare top-level Codex turns in a session directory by model and effort.

Each metric is median/sample-count for completed turns. Text and tool timings
use the first matching response_item timestamp relative to task_started, not
the time a UI painted a token. A day selects files by session start directory.
"""
import argparse
from collections import defaultdict
from datetime import date, datetime
import json
from pathlib import Path
import re
from statistics import median


ORIGINS = {"codex_vscode": "vscode", "fuzukue-server": "fuzukue-unknown", "toryo": "toryo"}
EFFORTS = ("none", "minimal", "low", "medium", "high", "xhigh", "max", "ultra", "persistent")
MODEL = re.compile(r"gpt-[0-9]{1,2}(?:\.[0-9]{1,2})?-(?:astra|sol|terra|luna|mini|codex)")
METRICS = ("ttft_ms", "text_ms", "tool_ms", "duration_ms", "first_uncached", "input", "cached", "output", "calls")


def object_json(raw):
    try:
        value = json.loads(raw)
        return value if isinstance(value, dict) else {}
    except (ValueError, TypeError, RecursionError):
        return {}


def timestamp_ms(value):
    if isinstance(value, str):
        try:
            return round(datetime.fromisoformat(value.replace("Z", "+00:00")).timestamp() * 1000)
        except (ValueError, OverflowError, OSError):
            pass
    return None


def number(value):
    return type(value) is int and 0 <= value < 2**63


def response(turn, payload, timestamp):
    kind = payload.get("type")
    content = payload.get("content")
    parts = [part for part in content if isinstance(part, dict)] if isinstance(content, list) else []
    if turn["source"] == "fuzukue-unknown" and kind == "message" and payload.get("role") == "user":
        for part in parts:
            source = object_json(part.get("text")).get("request_source")
            if isinstance(source, str) and source:
                turn["source"] = "fuzukue" if source == "user" else "excluded"
                break
    if kind in ("function_call", "custom_tool_call", "web_search_call", "local_shell_call"):
        field = "tool_ms"
    elif kind == "message" and payload.get("role") == "assistant" and any(
        isinstance(part.get("text"), str) and part["text"].strip() for part in parts
    ):
        field = "text_ms"
    else:
        return
    now = timestamp_ms(timestamp)
    if now is not None and turn["start"] is not None and now >= turn["start"]:
        turn.setdefault(field, now - turn["start"])


def turns(lines):
    """Stream one session. Never return a message, identifier or arbitrary label."""
    origin = turn = turn_id = None
    for line in lines:
        row = object_json(line)
        kind, payload = row.get("type"), row.get("payload")
        if not isinstance(payload, dict):
            continue  # A live log may end with a partial line.
        event = payload.get("type") if kind == "event_msg" else None
        if kind == "session_meta":
            name = payload.get("originator")
            if payload.get("source") != "vscode" or not isinstance(name, str) or name not in ORIGINS:
                return
            origin = ORIGINS[name]
        elif event == "task_started" and origin:
            if turn:
                yield turn
            turn_id = payload.get("turn_id")
            turn = dict(source=origin, model="unknown", effort="unknown", status="missing",
                        start=timestamp_ms(row.get("timestamp")))
        elif not turn or (turn_id and payload.get("turn_id", turn_id) != turn_id):
            continue
        elif kind == "turn_context":
            model, effort = payload.get("model"), payload.get("effort")
            turn["model"] = model if isinstance(model, str) and MODEL.fullmatch(model) else "unknown"
            turn["effort"] = effort if effort in EFFORTS else "unknown"
        elif kind == "response_item":
            response(turn, payload, row.get("timestamp"))
        elif kind == "token_usage_record":
            # Only per-call usage. turn_token_usage and thread_token_usage are cumulative.
            turn["calls"] = turn.get("calls", 0) + 1
            usage = payload.get("usage")
            if not isinstance(usage, dict) or turn.get("partial_usage"):
                turn["partial_usage"] = True
                continue
            values = [usage.get(key) for key in ("input_tokens", "cached_input_tokens", "output_tokens")]
            if all(map(number, values)) and values[0] >= values[1]:
                turn.setdefault("first_uncached", values[0] - values[1])
                for key, value in zip(("input", "cached", "output"), values):
                    turn[key] = turn.get(key, 0) + value
            else:
                turn["partial_usage"] = True
        elif event in ("task_complete", "turn_aborted"):
            turn["status"] = "complete" if event == "task_complete" else "aborted"
            for key, field in (("ttft_ms", "time_to_first_token_ms"), ("duration_ms", "duration_ms")):
                if number(payload.get(field)):
                    turn[key] = payload[field]
            if turn.get("partial_usage"):
                for key in ("input", "cached", "output"):
                    turn.pop(key, None)
            yield turn
            turn = None
    if turn:
        yield turn


def report(directory, model=None, effort=None, since=None, until=None):
    groups = defaultdict(list)
    excluded = unreadable = 0
    for path in directory.glob("*.jsonl"):
        try:
            with path.open("rb") as lines:
                for turn in turns(lines):
                    started = turn["start"]
                    if since is not None and (started is None or started < since):
                        continue
                    if until is not None and (started is None or started >= until):
                        continue
                    if (model and model != turn["model"]) or (effort and effort != turn["effort"]):
                        continue
                    if turn["source"] == "excluded":
                        excluded += 1
                    else:
                        groups[turn["model"], turn["effort"], turn["source"]].append(turn)
        except OSError:
            unreadable += 1
    print(f"# completed turn medians/counts, non-user excluded={excluded}, unreadable files={unreadable}")
    print("model effort source complete aborted missing", *METRICS)
    for labels, group in sorted(groups.items()):
        complete = [turn for turn in group if turn["status"] == "complete"]
        aborted = sum(turn["status"] == "aborted" for turn in group)
        metrics = []
        for key in METRICS:
            values = [turn[key] for turn in complete if number(turn.get(key))]
            metrics.append(f"{median(values)}/{len(values)}" if values else "-")
        print(*labels, len(complete), aborted, len(group) - len(complete) - aborted, *metrics)


class Parser(argparse.ArgumentParser):
    def error(self, message):
        self.exit(2, "Invalid arguments. See --help.\n")


if __name__ == "__main__":
    parser = Parser(description=__doc__)
    parser.add_argument("--date", type=date.fromisoformat, default=date.today(), metavar="YYYY-MM-DD")
    parser.add_argument("--sessions-root", type=Path, default=Path.home() / ".codex" / "sessions")
    parser.add_argument("--model", help="Filter by exact model, e.g. gpt-6.3-astra")
    parser.add_argument("--effort", choices=EFFORTS)
    parser.add_argument("--since", type=datetime.fromisoformat, help="Inclusive turn start time, ISO 8601")
    parser.add_argument("--until", type=datetime.fromisoformat, help="Exclusive turn start time, ISO 8601")
    args = parser.parse_args()
    since, until = (timestamp_ms(v.isoformat()) if v else None for v in (args.since, args.until))
    if since is not None and until is not None and until <= since:
        parser.error("empty turn window")
    report(args.sessions_root / args.date.strftime("%Y/%m/%d"), args.model, args.effort, since, until)
