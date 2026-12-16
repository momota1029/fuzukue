"""Black-box tests using synthetic Codex rollout events only."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPT = Path(__file__).with_name("codex-turn-report.py")
PRIVATE = "synthetic-private-marker"


def frame(ms, frame_type, **payload):
    return json.dumps({
        "timestamp": f"2026-01-01T00:00:{ms // 1000:02d}.{ms % 1000:03d}Z",
        "type": frame_type, "payload": payload,
    }) + "\n"


def event(ms, kind, **payload):
    return frame(ms, "event_msg", type=kind, **payload)


def start(ms=0, turn=PRIVATE, model="gpt-6.2-sol", effort="high"):
    return (event(ms, "task_started", turn_id=turn)
            + frame(ms + 1, "turn_context", turn_id=turn, model=model, effort=effort, cwd=PRIVATE))


def tokens(ms, total, inputs=20, cached=7, outputs=4):
    info = {"last_token_usage": dict(input_tokens=inputs, cached_input_tokens=cached,
                                    output_tokens=outputs, reasoning_output_tokens=3)}
    if total is not None:
        info["total_token_usage"] = {"total_tokens": total}
    return event(ms, "token_count", info=info, rate_limits={"unrelated": PRIVATE})


def run(log, *args):
    return subprocess.run([sys.executable, "-IB", str(SCRIPT), *args],
                          input=log.encode(), capture_output=True)


class TurnReport(unittest.TestCase):
    def report(self, log, *args):
        result = run(log, *args)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stderr, b"")
        self.assertNotIn(PRIVATE.encode(), result.stdout)
        rows = result.stdout.decode("ascii").splitlines()
        self.assertEqual(rows[0], "model effort metric count median p95 max total")
        return rows[1:]

    def test_first_tool_and_text_from_start_with_step_usage_replays(self):
        log = (event(0, "user_message", message=PRIVATE)
               + start(100)
               + event(102, "agent_reasoning", text=PRIVATE)
               + frame(103, "response_item", type="message", role="user",
                       content=[dict(type="output_text", text=PRIVATE)])
               + event(105, "agent_message", message="  ")
               + frame(110, "response_item", type="function_call", arguments=PRIVATE)
               + event(111, "exec_command_begin", command=[PRIVATE])
               + tokens(115, 1024) + tokens(119, 1024)
               + event(120, "task_started", turn_id=PRIVATE)
               + frame(125, "response_item", type="message", role="assistant",
                       content=[dict(type="output_text", text=PRIVATE)])
               + event(130, "agent_message", message=PRIVATE)
               + tokens(150, 1048) + tokens(151, 1024)
               + event(200, "task_complete", turn_id=PRIVATE, duration_ms=94,
                       time_to_first_token_ms=2, last_agent_message=PRIVATE))
        self.assertEqual(self.report(log + log), [
            "gpt-6.2-sol high first_event_ms 1 10.000 10.000 10.000 -",
            "gpt-6.2-sol high first_text_ms 1 25.000 25.000 25.000 -",
            "gpt-6.2-sol high first_tool_ms 1 10.000 10.000 10.000 -",
            "gpt-6.2-sol high duration_ms 1 94.000 94.000 94.000 -",
            "gpt-6.2-sol high fresh_input_tokens 1 26.000 26.000 26.000 26",
            "gpt-6.2-sol high cached_input_tokens 1 14.000 14.000 14.000 14",
            "gpt-6.2-sol high output_tokens 1 8.000 8.000 8.000 8",
        ])

    def test_grouping_latency_coverage_and_cross_turn_replay(self):
        log = (start() + tokens(8, 24) + event(20, "agent_message", message=PRIVATE)
               + event(60, "task_complete")
               + start(100, "second", effort="low") + tokens(101, 24)
               + event(130, "mcp_tool_call_begin") + tokens(140, 40, 12, 0, 4)
               + event(150, "task_complete")
               + start(200, "third", model="gpt-6-luna", effort="low")
               + event(220, "task_complete", last_agent_message=PRIVATE))
        rows = self.report(log)
        self.assertEqual(len(rows), 21)
        self.assertIn("gpt-6-luna low first_event_ms 0 - - - -", rows)
        self.assertIn("gpt-6.2-sol high first_event_ms 1 20.000 20.000 20.000 -", rows)
        self.assertIn("gpt-6.2-sol low first_event_ms 1 30.000 30.000 30.000 -", rows)
        self.assertIn("gpt-6.2-sol low first_text_ms 0 - - - -", rows)
        self.assertIn("gpt-6.2-sol low fresh_input_tokens 1 12.000 12.000 12.000 12", rows)
        self.assertIn("gpt-6.2-sol low cached_input_tokens 1 0.000 0.000 0.000 0", rows)

    def test_median_and_nearest_rank_p95(self):
        log = "".join(start(i * 100, str(i)) + event(i * 100 + i, "task_complete")
                      for i in range(1, 21))
        self.assertIn("gpt-6.2-sol high duration_ms 20 10.500 19.000 20.000 -", self.report(log))

    def test_session_boundaries_and_context_before_start(self):
        def session(name):
            return (frame(0, "session_meta", id=name)
                    + frame(10, "turn_context", model="gpt-6.2-astra", effort="medium",
                            turn_id="local")
                    + event(30, "turn_started", turn_id="local")
                    + frame(30, "response_item", type="custom_tool_call", input=PRIVATE)
                    + tokens(80, 24)
                    + event(120, "turn_complete", turn_id="local"))

        rows = self.report(session("a") + session("a") + session("b"))
        self.assertIn("gpt-6.2-astra medium first_tool_ms 2 0.000 0.000 0.000 -", rows)
        self.assertIn("gpt-6.2-astra medium output_tokens 2 4.000 4.000 4.000 8", rows)

    def test_malformed_unknown_and_out_of_turn_values_do_not_escape(self):
        sample = tokens(160, None)
        rows = self.report(
            PRIVATE + "\n[]\n" + start() + event(1, "turn_aborted")
            + start(30, "failed") + event(40, "task_complete", error={"message": PRIVATE})
            + start(100, "next", "gpt-5-" + PRIVATE, PRIVATE)
            + event(99, "agent_message", message=PRIVATE)
            + event(900, "image_generation_begin")
            + event(105, "task_complete", turn_id="wrong")
            + frame(110, "response_item", type=["function_call"], content={})
            + tokens(120, 1, inputs=True) + tokens(130, 2, cached=21)
            + tokens(135, 3, outputs=-1) + tokens(136, 4, outputs=PRIVATE)
            + sample * 2 + event(180, "task_complete") + start(300, "unfinished"))
        self.assertEqual(len(rows), 7)
        self.assertIn("unknown unknown duration_ms 1 80.000 80.000 80.000 -", rows)
        self.assertIn("unknown unknown first_event_ms 0 - - - -", rows)
        self.assertIn("unknown unknown output_tokens 1 4.000 4.000 4.000 4", rows)

    def test_files_are_isolated_and_duplicate_files_do_not_add_turns(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / PRIVATE
            path.write_text(start() + event(40, "task_complete") + start(100, "unfinished"))
            rows = self.report(event(200, "task_complete"), path, path, "-")
            self.assertIn("gpt-6.2-sol high duration_ms 1 40.000 40.000 40.000 -", rows)

    def test_fixed_errors_without_paths_arguments_or_partial_output(self):
        with tempfile.TemporaryDirectory() as folder:
            for args, message in [
                ((), b"No completed turns found.\n"),
                (("--" + PRIVATE,), b"Invalid arguments. See --help.\n"),
                (("-", Path(folder) / PRIVATE), b"Cannot read rollout input.\n"),
            ]:
                log = start() + event(10, "task_complete") if args else PRIVATE
                result = run(log, *args)
                self.assertEqual((result.returncode, result.stdout, result.stderr), (2, b"", message))


if __name__ == "__main__":
    unittest.main()
