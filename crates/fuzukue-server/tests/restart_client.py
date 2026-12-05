"""Verify recurring-job replay with the shared protocol, using an isolated fuzukue-server home."""

import argparse
import json
from pathlib import Path
import socket
import subprocess
import time


def recv(reader):
    line = reader.readline()
    assert line, "server disconnected"
    return json.loads(line)


def send(sock, **request):
    sock.sendall((json.dumps(request) + "\n").encode())


def request(address, **body):
    with socket.create_connection(address, timeout=35) as conn, conn.makefile("rb") as reader:
        send(conn, **body)
        response = recv(reader)
        assert response["type"] != "error", response
        return response


def replay(address, thread_id, after, until, timeout=35):
    with socket.create_connection(address, timeout=timeout) as conn, conn.makefile("rb") as reader:
        send(conn, op="subscribe", thread_id=thread_id, after=after)
        while True:
            response = recv(reader)
            assert response["type"] == "event" and response["thread_id"] == thread_id, response
            event = response["event"]
            assert event["cursor"] == after + 1, event
            after = event["cursor"]
            yield event
            if until(event):
                return


def wait_for_thread(address, title):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        try:
            for thread in request(address, op="list_threads")["threads"]:
                if thread["title"] == title:
                    return thread["id"]
        except ConnectionError:
            pass
        time.sleep(0.1)
    raise AssertionError("recurring thread did not appear")


def terminal(event):
    return event["type"] == "turn_finished"


def check_result(events, text):
    assert events[-1]["outcome"] == "completed", events
    links = [e for e in events if e["type"] == "job_linked"]
    results = [e for e in events if e["type"] == "result_linked"]
    assert len(links) == len(results) == 1, events
    assert links[0]["job_id"] == results[0]["job_id"], events
    assert results[0]["result_id"], events
    reply = "".join(e["text"] for e in events if e["type"] == "reply_delta")
    assert "I’ll check.\n\n" + text == reply, events
    acknowledgment = next(e for e in events if e["type"] == "reply_delta")
    command = next(e for e in events if e.get("text") == "Project command preparing")
    assert acknowledgment["cursor"] < command["cursor"] < links[0]["cursor"], events
    return results[0]


def exercise(args, log):
    address = ("127.0.0.1", args.port)
    server = None

    def start():
        return subprocess.Popen([args.server, "serve", "--home", str(args.home)], stderr=log)

    def stop():
        assert server.poll() is None, "fuzukue-server quit unexpectedly"
        server.kill()
        server.wait(timeout=10)

    try:
        server = start()
        recurring = wait_for_thread(address, args.title)
        first = list(replay(
            address, recurring, 0,
            lambda event: terminal(event) or (
                event["type"] == "progress" and args.progress in event["text"]
            ),
        ))
        assert any(e["type"] == "job_linked" for e in first), first
        assert not terminal(first[-1]), first
        print(f"Observed project progress at cursor {first[-1]['cursor']}", flush=True)

        stop()
        server = start()
        assert recurring == wait_for_thread(address, args.title)
        remainder = list(replay(address, recurring, first[-1]["cursor"], terminal))
        result = check_result(first + remainder, args.expected)
        print(f"Resumed active job {result['job_id']} through cursor {remainder[-1]['cursor']}", flush=True)
        saved_result = request(address, op="get_result", thread_id=recurring, result_id=result["result_id"])["result"]
        assert saved_result["job"]["job"] == result["job_id"]
        assert saved_result["job"]["end"] == {"Exit": 0}

        stop()
        server = start()
        assert recurring == wait_for_thread(address, args.title)
        thread = request(address, op="get_thread", thread_id=recurring)["thread"]
        assert thread["id"] == recurring, thread
        assert thread["events"][:len(first + remainder)] == first + remainder, thread
        assert check_result(thread["events"][:len(first + remainder)], args.expected) == result
        recovered = request(address, op="get_result", thread_id=recurring, result_id=result["result_id"])["result"]
        assert recovered == saved_result
        with socket.create_connection(address, timeout=35) as conn, conn.makefile("rb") as reader:
            send(conn, op="get_result", thread_id=recurring, result_id="unknown")
            assert recv(reader)["code"] == "not_found"
        print("Retrieved the same native result through fuzukue-server after restart", flush=True)
        second = list(replay(address, recurring, remainder[-1]["cursor"], terminal))
        result2 = check_result(second, args.expected)
        assert result2["job_id"] != result["job_id"], second

        chat = request(address, op="create_thread", title="Interactive check")["thread"]["id"]
        request(address, op="post_message", thread_id=chat, client_request_id="hello-1", text="hello")
        plain = list(replay(address, chat, 0, terminal))
        assert plain[-1]["outcome"] == "completed", plain
        assert [e["text"] for e in plain if e["type"] == "reply_delta"] == ["Hello"], plain
        assert all(
            e["type"] in {"user_message", "reply_delta", "turn_finished"}
            or (e["type"] == "progress" and e["text"].startswith("Front desk"))
            for e in plain
        ), plain
        with socket.create_connection(address, timeout=35) as conn, conn.makefile("rb") as reader:
            send(conn, op="get_result", thread_id=chat, result_id=result["result_id"])
            assert recv(reader)["code"] == "not_found"
        post = dict(op="post_message", thread_id=chat, client_request_id="ask-1", text="ask")
        accepted = request(address, **post)
        prompt = list(replay(address, chat, plain[-1]["cursor"],
                             lambda e: e["type"] == "question" or terminal(e)))[-1]
        assert prompt["type"] == "question", prompt

        stop()
        server = start()
        assert recurring == wait_for_thread(address, args.title)
        assert accepted == request(address, **post)
        pending = request(address, op="get_thread", thread_id=chat)["thread"]["pending"]
        assert pending == {"id": prompt["prompt_id"], "kind": "question"}, pending
        request(address, op="answer", thread_id=chat, prompt_id=pending["id"], text="yes")
        answered = list(replay(address, chat, prompt["cursor"], terminal))
        assert answered[0]["type"] == "answered", answered
        assert answered[-1]["outcome"] == "completed", answered
        assert any(e.get("text") == "Front desk: Answer recorded" for e in answered), answered
        cancelled_thread = request(address, op="create_thread", title="Cancellation check")["thread"]["id"]
        request(address, op="post_message", thread_id=cancelled_thread, client_request_id="cancel-1", text="cancel")
        in_flight = list(replay(
            address, cancelled_thread, 0,
            lambda e: terminal(e) or (e["type"] == "progress" and args.progress in e["text"]),
        ))
        assert not terminal(in_flight[-1]), in_flight
        request(address, op="cancel", thread_id=cancelled_thread)
        cancelled = list(replay(address, cancelled_thread, in_flight[-1]["cursor"], terminal))
        assert cancelled[-1]["outcome"] == "cancelled", cancelled
        assert any(e["type"] == "result_linked" for e in cancelled), cancelled
        print(json.dumps({
            "thread_id": recurring, "first_result": result, "second_result": result2,
            "first_history_cursors": len(first + remainder), "prompt_recovered": True,
            "cancellation_confirmed": True,
        }))
    finally:
        if server is not None and server.poll() is None:
            server.kill()
            server.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server")
    parser.add_argument("home", type=Path)
    parser.add_argument("port", type=int)
    parser.add_argument("--title", default="Recurring check")
    parser.add_argument("--expected", default="Front desk: Fixture result from WSL")
    parser.add_argument("--progress", default="Project worker running a command")
    args = parser.parse_args()
    if (args.home / "conversations.sqlite3").exists():
        parser.error("the exercise needs a fresh isolated home")
    with (args.home / "restart-client.log").open("wb") as log:
        exercise(args, log)


if __name__ == "__main__":
    main()
