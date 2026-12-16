#!/usr/bin/env python3
"""Compare completed Codex rollout turns from task start, independent of UI timing."""
from collections import defaultdict
from contextlib import nullcontext
from dataclasses import dataclass
from datetime import datetime
from pathlib import Path
import sys
from typing import Optional

sys.path.insert(0, str(Path(__file__).resolve().parent))  # Also support python3 -I.
from report_common import MODELS, ReportParser, fail, label, number, obj, record, summary


EFFORTS = ("none", "minimal", "low", "medium", "high", "xhigh", "max")
METRICS = ("first_event_ms", "first_text_ms", "first_tool_ms", "duration_ms",
           "fresh_input_tokens", "cached_input_tokens", "output_tokens")


def timestamp(value):
    if isinstance(value, str):
        try:
            instant = datetime.fromisoformat(value.replace("Z", "+00:00"))
            if instant.tzinfo:
                return instant
        except ValueError:
            pass
    return None


def text(value):
    return isinstance(value, str) and bool(value.strip())


def activity(frame, payload):
    kind = payload.get("type")
    if frame == "event_msg":
        if kind == "agent_message" and text(payload.get("message")):
            return "text"
        if kind == "agent_message_delta" and text(payload.get("delta")):
            return "text"
        if kind in ("exec_command_begin", "mcp_tool_call_begin", "web_search_begin",
                    "patch_apply_begin", "custom_tool_call_begin", "image_generation_begin",
                    "view_image_tool_call", "dynamic_tool_call_request"):
            return "tool"
    elif frame == "response_item":
        if kind in ("function_call", "custom_tool_call", "web_search_call",
                    "local_shell_call", "image_generation_call", "tool_search_call"):
            return "tool"
        if kind == "message" and payload.get("role") == "assistant":
            parts = payload.get("content")
            if isinstance(parts, list) and any(
                obj(part).get("type") == "output_text" and text(part.get("text"))
                for part in parts
            ):
                return "text"
    return None


def usage(fields):
    fields = obj(fields)
    inputs = number(fields.get("input_tokens"))
    cached = number(fields.get("cached_input_tokens"))
    outputs = number(fields.get("output_tokens"))
    if None not in (inputs, cached, outputs) and cached <= inputs:
        return inputs - cached, cached, outputs
    return None


@dataclass
class Turn:
    turn_id: Optional[str]
    start: datetime
    model: str = "unknown"
    effort: str = "unknown"
    first_text: Optional[datetime] = None
    first_tool: Optional[datetime] = None
    tokens: Optional[tuple] = None

    def context(self, payload):
        self.turn_id = self.turn_id or payload.get("turn_id")
        self.model = label(payload.get("model"), MODELS)
        self.effort = label(payload.get("effort"), EFFORTS)

    def observe(self, kind, instant):
        if instant is None or instant < self.start:
            return
        if kind == "text" and (self.first_text is None or instant < self.first_text):
            self.first_text = instant
        if kind == "tool" and (self.first_tool is None or instant < self.first_tool):
            self.first_tool = instant

    def metrics(self, end, duration):
        def elapsed(instant):
            if instant is not None and instant <= end:
                return (instant - self.start).total_seconds() * 1000
            return None

        first_text = elapsed(self.first_text)
        first_tool = elapsed(self.first_tool)
        first = min((v for v in (first_text, first_tool) if v is not None), default=None)
        if duration is None:
            duration = elapsed(end)
        return (first, first_text, first_tool, duration, *(self.tokens or (None, None, None)))


def token_sample(payload, instant, seen):
    info = obj(payload.get("info"))
    last = usage(info.get("last_token_usage"))
    if last is None:
        return None
    # Rate-limit updates replay the preceding sample, even across turns.
    # The session total identifies a step. Never sum session totals.
    total = obj(info.get("total_token_usage"))
    marker = number(total.get("total_tokens"))
    if marker is None:
        marker = usage(total)
    key = marker if marker is not None else (instant, last)
    if key in seen:
        return None
    seen.add(key)
    return last


def turns(lines, completed):
    current = pending = None
    session = None
    seen_usage = set()
    for line in lines:
        row = record(line)
        frame = row.get("type")
        payload = obj(row.get("payload"))
        if frame == "session_meta":
            session = payload.get("id") if text(payload.get("id")) else None
            current = pending = None
            seen_usage.clear()
            continue
        turn_id = payload.get("turn_id")
        if turn_id is not None and not text(turn_id):
            continue
        kind = payload.get("type") if frame == "event_msg" else None
        instant = timestamp(row.get("timestamp"))
        if kind in ("task_started", "turn_started"):
            if current and (turn_id or instant) == (current.turn_id or current.start):
                continue
            current = Turn(turn_id, instant) if instant else None
            if current and pending and pending.get("turn_id") in (None, turn_id):
                current.context(pending)
            pending = None
            continue
        if frame == "turn_context" and current is None:
            pending = payload
            continue
        if current and turn_id and current.turn_id and turn_id != current.turn_id:
            continue
        if kind == "token_count":
            last = token_sample(payload, instant, seen_usage)
            if last and current and instant and instant >= current.start:
                current.tokens = tuple(a + b for a, b in zip(current.tokens or (0, 0, 0), last))
            continue
        if current is None:
            continue
        if frame == "turn_context":
            current.context(payload)
        elif kind in ("turn_aborted", "task_aborted"):
            current = None
        elif kind in ("task_complete", "turn_complete"):
            turn, current = current, None
            if payload.get("error") is not None or not instant or instant < turn.start:
                continue
            key = session, turn.turn_id or turn_id or turn.start
            if key in completed:
                continue
            completed.add(key)
            yield turn.model, turn.effort, turn.metrics(instant, number(payload.get("duration_ms")))
        else:
            current.observe(activity(frame, payload), instant)


def main():
    parser = ReportParser(prog="codex-turn-report.py", description=__doc__)
    parser.add_argument("logs", nargs="*", help="Rollout JSONL files (default stdin)")
    args = parser.parse_args()
    groups = defaultdict(lambda: defaultdict(list))
    completed = set()
    try:
        for path in args.logs or ["-"]:
            with nullcontext(sys.stdin.buffer) if path == "-" else open(path, "rb") as lines:
                for model, effort, metrics in turns(lines, completed):
                    for name, value in zip(METRICS, metrics):
                        if value is not None:
                            groups[model, effort][name].append(value)
    except (OSError, ValueError, OverflowError):
        fail("Cannot read rollout input.")
    if not groups:
        fail("No completed turns found.")
    print("model effort metric count median p95 max total")
    for (model, effort), metrics in sorted(groups.items()):
        for name in METRICS:
            values = metrics[name]
            total = sum(values) if values and name.endswith("_tokens") else "-"
            print(model, effort, name, *summary(values), total)


if __name__ == "__main__":
    main()
