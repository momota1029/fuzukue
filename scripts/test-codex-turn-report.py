"""Synthetic session logs only. No access to the user's Codex history."""
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("codex-turn-report.py")
turns = runpy.run_path(str(SCRIPT))["turns"]


def row(kind, second=0, **payload):
    return json.dumps(dict(type=kind, timestamp=f"2026-12-15T01:00:{second:02d}.000Z", payload=payload))


def meta(originator="fuzukue-server", source="vscode"):
    return row("session_meta", originator=originator, source=source, cwd="/secret-working-dir")


def message(role, text, second=0):
    return row("response_item", second, type="message", role=role, content=[dict(text=text)])


START = row("event_msg", type="task_started", turn_id="secret-id")
CONTEXT = row("turn_context", model="gpt-6.3-astra", effort="ultra")
USER = message("user", json.dumps(dict(request_source="user", original_request="secret-text")))
END = row("event_msg", 9, type="task_complete", duration_ms=9040, time_to_first_token_ms=250)


class Report(unittest.TestCase):
    def test_turn_filter_uses_the_start_time_across_timezones(self):
        with tempfile.TemporaryDirectory() as root:
            day = Path(root) / "2026/12/15"
            day.mkdir(parents=True)
            (day / "trial.jsonl").write_text("\n".join([
                meta(), START, CONTEXT, USER, END,
                row("event_msg", 10, type="task_started"), CONTEXT, USER, END,
            ]), encoding="utf-8")
            cmd = [sys.executable, str(SCRIPT), "--sessions-root", root, "--date", "2026-12-15",
                   "--since", "2026-12-15T10:00:00+09:00", "--until", "2026-12-15T01:00:10Z"]
            text = subprocess.check_output(cmd, text=True)
            self.assertIn("ultra fuzukue 1 0 0", text)
            self.assertNotIn("secret", text)

    def test_per_call_usage_and_first_response_items(self):
        lines = [
            meta(), START, CONTEXT, message("user", "secret-instructions"), USER,
            message("assistant", " ", 1), row("response_item", 2, type="function_call_output"),
            row("response_item", 3, type="custom_tool_call"), row("response_item", 4, type="function_call"),
            message("assistant", "secret-response", 5), message("assistant", "later", 7),
            row("token_usage_record", usage=dict(input_tokens=120, cached_input_tokens=80, output_tokens=10)),
            row("event_msg", type="token_count", info=dict(total_tokens=900)),
            row("token_usage_record", usage=dict(input_tokens=180, cached_input_tokens=160, output_tokens=20),
                turn_token_usage=dict(input_tokens=300)),
            row("event_msg", type="turn_aborted", turn_id="other"), END,
        ]
        [turn] = turns(lines)
        self.assertEqual(turn["source"], "fuzukue")
        self.assertEqual(turn["status"], "complete")
        for key, value in dict(ttft_ms=250, duration_ms=9040, text_ms=5000, tool_ms=3000,
                               first_uncached=40, input=300, cached=240, output=30, calls=2).items():
            self.assertEqual(turn[key], value)

    def test_incomplete_aborted_and_unknown_turns_stay_separate(self):
        lines = [
            meta(), START, USER, CONTEXT, START, row("event_msg", type="turn_aborted"),
            START, message("user", "secret-text"), END, START, '{"unfinished":',
        ]
        result = list(turns(lines))
        self.assertEqual([turn["status"] for turn in result], ["missing", "aborted", "complete", "missing"])
        for turn in result[1:]:
            self.assertEqual(turn["source"], "fuzukue-unknown")
            self.assertEqual(turn["model"], "unknown")
            self.assertEqual(turn["effort"], "unknown")

    def test_partial_usage_does_not_undercount_tokens(self):
        usage = row("token_usage_record", usage=dict(input_tokens=100, cached_input_tokens=90, output_tokens=5))
        [turn] = turns([meta(), START, USER, usage, row("token_usage_record", usage={}), END])
        self.assertEqual(turn["calls"], 2)
        self.assertEqual(turn["first_uncached"], 10)
        for key in ("input", "cached", "output"):
            self.assertNotIn(key, turn)

    def test_cli_groups_by_effort_excludes_notifications_and_subagents_and_redacts(self):
        notification = message("user", json.dumps(dict(request_source="worker_event")))
        logs = [
            [meta(), START, CONTEXT, USER, END,
             START, CONTEXT, USER, row("event_msg", type="task_complete", duration_ms=9060),
             START, CONTEXT, notification, USER, END,
             START, row("turn_context", model="secret-model", effort="secret-level"), END],
            [meta("codex_vscode"), START, CONTEXT, END],
            [meta("toryo"), START, row("turn_context", model="gpt-6.3-astra", effort="high"), END],
            [meta("toryo", dict(subagent="secret-id")), START, CONTEXT, END],
            [meta("codex_vscode", "cli"), START, CONTEXT, END],
            [meta("secret-app"), START, CONTEXT, END],
        ]
        with tempfile.TemporaryDirectory() as root:
            day = Path(root) / "2026/12/15"
            day.mkdir(parents=True)
            for i, log in enumerate(logs):
                (day / f"secret-{i}.jsonl").write_text("\n".join(log), encoding="utf-8")
            cmd = [sys.executable, str(SCRIPT), "--sessions-root", root, "--date", "2026-12-15"]
            result = subprocess.run(cmd, check=True, capture_output=True, text=True)
            filtered = subprocess.run(cmd + ["--model", "gpt-6.3-astra", "--effort", "ultra"],
                                      check=True, capture_output=True, text=True)
        self.assertNotIn("secret", result.stdout + result.stderr)
        self.assertNotIn(root, result.stdout + result.stderr)
        self.assertIn("excluded=1", result.stdout)
        self.assertIn("ultra fuzukue 2 0 0 250/1 - - 9050.0/2", result.stdout)
        self.assertIn("unknown unknown fuzukue-unknown 1 0 0", result.stdout)
        self.assertIn("ultra vscode 1 0 0", result.stdout)
        self.assertIn("high toryo 1 0 0", result.stdout)
        self.assertEqual(len(result.stdout.splitlines()), 6)
        self.assertEqual(len(filtered.stdout.splitlines()), 4)
        self.assertNotIn("toryo", filtered.stdout)
        self.assertNotIn("unknown", filtered.stdout)


if __name__ == "__main__":
    unittest.main()
