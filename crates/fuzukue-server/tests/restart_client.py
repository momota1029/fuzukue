"""Client helpers for the isolated fuzukue-server integration exercises."""

import json
import socket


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


def terminal(event):
    return event["type"] == "turn_finished"
