"""Disposable dogfood -> Dev exercise. Only the two locally built executables run."""
import base64
import contextlib
import hashlib
import json
from pathlib import Path
import re
import runpy
import shutil
import socket
import socketserver
import sqlite3
import subprocess as sp
import sys
import tempfile
import threading
import time
from unittest.mock import patch

BIN = Path(sys.argv[1]).resolve()
DB = "conversations.sqlite3"
FILE = "a" * 32
PAYLOAD = b"\x00private bytes\xff"
PRIVATE = "PRIVATE_SENTINEL"


class FakeWorker(socketserver.StreamRequestHandler):
    def handle(self):
        self.request.settimeout(3)
        self.wfile.write(b'{"type":"authenticated"}\n')
        request = json.loads(self.rfile.readline())
        self.server.calls.append(request.get("call", {}).get("op"))
        self.wfile.write(b'{"type":"workspace_slots_set"}\n')


@contextlib.contextmanager
def fake_worker(sandbox):
    endpoint = sandbox / "fake.sock"
    endpoint.unlink(missing_ok=True)
    with socketserver.UnixStreamServer(str(endpoint), FakeWorker) as worker:
        worker.calls = []
        thread = threading.Thread(target=worker.serve_forever)
        thread.start()
        try:
            yield
        finally:
            worker.shutdown()
            thread.join()
        # Startup synchronizes capacity even on an entirely idle server.
        assert worker.calls == ["set_workspace_slots"], worker.calls


@contextlib.contextmanager
def serve(home, sandbox):
    (home / "config.toml").write_text(f"""port=0
[models]
front="fixture"
[toryo]
host="developer"
project_model="fixture"
owner_key_file="fixture-key"
[toryo.connection]
kind="this_pc"
endpoint="{sandbox}/fake.sock"
""")
    (home / "fixture-key").write_text("fake")
    stop = sandbox / "idle"
    stop.unlink(missing_ok=True)
    log = sandbox / "log"
    with fake_worker(sandbox), log.open("w") as stream:
        server = sp.Popen([BIN / "fuzukue-server", "serve", "--home", home],
                          cwd=sandbox, env=dict(HOME=str(sandbox), PATH=str(sandbox),
                          XDG_STATE_HOME=str(sandbox), FUZUKUE_IDLE_SHUTDOWN_FILE=str(stop)),
                          stdout=stream, stderr=stream)
        try:
            for _ in range(200):
                assert server.poll() is None, log.read_text()
                match = re.search(r"listening on 127\.0\.0\.1:(\d+)", log.read_text())
                if match:
                    break
                time.sleep(.05)
            assert match, log.read_text()
            with socket.create_connection(("127.0.0.1", int(match[1])), timeout=5) as sock:
                with sock.makefile("rwb") as io:
                    def request(op, **args):
                        io.write(json.dumps(dict(op=op, **args)).encode() + b"\n")
                        io.flush()
                        return json.loads(io.readline())
                    yield request
            stop.touch()
            assert server.wait(6) == 0, log.read_text()
        finally:
            if server.poll() is None:
                server.kill()
                server.wait()
    assert not (sandbox / "called").exists()


def seed(db, schema):
    db.executescript("""
        DROP TABLE chat_followups;
        PRAGMA user_version=24;
        PRAGMA foreign_keys=ON;
        PRAGMA journal_mode=WAL;
        PRAGMA wal_autocheckpoint=0;
        INSERT INTO threads(id,title) VALUES('z','PRIVATE_SENTINEL'),('a','second');
        INSERT INTO thread_archives VALUES('z');
        INSERT INTO memory_items(id,scope,title,body,worker_shared,parent_id,archived_at,replaced_by)
        VALUES(7,'global','G','private',0,NULL,NULL,NULL),
              (8,'workspace:project','root','note',1,NULL,NULL,NULL),
              (9,'workspace:project','child','archived',0,8,10,8),
              (10,'workspace:other','other','hidden',0,NULL,NULL,NULL);
        INSERT INTO thread_todos VALUES(41,'a','open','doing',NULL,'plan',1),
                                      (42,'z','closed','done','proof','',0);
        INSERT INTO desk_conversations(thread_id,conversation_id) VALUES('z','secret-session');
        INSERT INTO schedules VALUES('nightly','a',1);
        INSERT INTO github_issue_links(thread_id,repo,number) VALUES('z','PRIVATE_SENTINEL',1);
        INSERT INTO github_inbox VALUES('z','event','PRIVATE_SENTINEL');
        INSERT INTO github_posted_comments VALUES('PRIVATE_SENTINEL');
        INSERT INTO github_intake(thread_id,repo,account,repository) VALUES('z','secret','1','2');
        INSERT INTO external_events(thread_id,event_key,text) VALUES('z','trigger','pending');
        INSERT INTO attachments VALUES('unused','z','ignored','image/png',20,8,1,0);
    """)
    if schema == 23:
        # Undo the complete v24 migration in the disposable fixture only.
        db.executescript("""
            DROP TABLE github_intake;
            PRAGMA user_version=23;
        """)
    file = dict(id=FILE, thread_id="z", name="photo.txt", media_type="image/png",
                size=len(PAYLOAD), uploaded_at=8)
    db.execute("INSERT INTO attachments VALUES(?,?,?,?,?,?,1,1)", tuple(file.values()))
    for thread, events in [
        ("z", [dict(type="user_message", text="question", client_request_id="first", attachments=[file]),
               dict(type="job_linked", toryo_host="secret-host", job_id="job"),
               dict(type="question", text="which?", prompt_id="prompt"),
               dict(type="answered", text="one", prompt_id="prompt"),
               dict(type="reply_delta", text="reply"),
               dict(type="turn_finished", outcome="completed")]),
        ("a", [dict(type="user_message", text="interrupted", client_request_id="second"),
               dict(type="approval", text="secret-approval", prompt_id="p")])
    ]:
        for cursor, event in enumerate(events, 1):
            db.execute("INSERT INTO events VALUES(?,?,?)", (thread, cursor, json.dumps(event)))
    if schema == 23:
        db.execute("INSERT INTO events VALUES('a',3,?)",
                   (json.dumps(dict(type="progress", text=PRIVATE)),))
    db.executescript("""
        INSERT INTO turns(thread_id,cursor,request_id,text,pending,work,finished)
        VALUES('a',1,'second','interrupted','p','{"secret":1}',0),('z',1,'first','question',NULL,NULL,1);
        INSERT INTO worker_jobs(id,thread_id,origin,workspace,spec,outcome,remote)
        VALUES('job','a',1,'project','{}',NULL,NULL),
              ('running','a',1,'project','{"x":1}',NULL,'{"host":"secret"}'),
              ('draft','a',1,'project','{"refs":[41]}',NULL,NULL),
              ('retry','z',1,'project','{}','completed','{"integration_retry":true}');
        INSERT INTO worker_job_drafts VALUES('draft',NULL);
        INSERT INTO worker_messages(job_id,origin,text) VALUES('job',1,'secret-message');
        INSERT INTO worker_prompts(id,job_id,kind,text) VALUES('p','job','approval','secret');
        INSERT INTO todo_worker_jobs VALUES('job',41,1,1,'pending');
    """)


def hashes(root):
    return {p.relative_to(root): hashlib.sha256(p.read_bytes()).digest()
            for p in root.rglob("*") if p.is_file()}


def exercise_handoff(base, root, schema):
    """Reuse the frozen fixture with the real importer and no Windows interop."""
    handoff = runpy.run_path(str(Path(__file__).with_name("dev-history-handoff.py")))
    home, local = base / "home", base / "local"
    dev = home / ".fuzukue-dev"
    dev.mkdir(parents=True)
    (local / "fuzukue-dev").mkdir(parents=True)
    original = local / "fuzukue"
    shutil.copytree(root, original)
    if schema == 23:
        # Match the two-file client-state profile, including f32 JSON output.
        (original / "update-install").mkdir()
        (original / "update-install/state.json").write_text(json.dumps({
            "current": {"server": {"revision": handoff["DOGFOOD_V23"]}},
        }))
        (original / "client-state/fonts.json").unlink()
        (original / "client-state/right-pane-width.json").write_text("340.0")
    server = original / "server"
    (server / "config.toml").write_text('''[[toryo]]
name="wsl"
project_workspace="fixture"
[[toryo]]
name="windows"
''')
    # Freeze a distinct pair with the new scopes committed only in the WAL.
    fixture = base / DB
    shutil.copyfile(server / DB, fixture)
    with contextlib.closing(sqlite3.connect(fixture)) as db:
        db.execute("PRAGMA journal_mode=WAL")
        db.execute("PRAGMA wal_autocheckpoint=0")
        if schema == 23:
            db.execute("PRAGMA user_version=14")
        db.execute("UPDATE memory_items SET scope='workspace:wsl' WHERE scope='workspace:project'")
        db.execute("UPDATE memory_items SET scope='workspace:windows' WHERE scope='workspace:other'")
        db.commit()
        for name in (DB, DB + "-wal"):
            shutil.copyfile(base / name, server / name)
    assert (server / (DB + "-wal")).stat().st_size > 32
    before = hashes(original)
    with patch("builtins.input", side_effect=["client-state", "wsl=developer,windows=windows", "PLACE"]):
        handoff["handoff"](BIN / "dev-history-import", home, local, "self-update", "fixture", lambda: None)
    assert before == hashes(original)
    run, = home.glob("history-141-*")
    receipt = json.loads((run / "verified.json").read_text())
    assert receipt["inventory"]["wal"] and receipt["inventory"]["schema"] == schema
    assert receipt["inventory"]["marker"] == 14
    assert not (run / "backup/update-install").exists()
    assert receipt["inventory"]["source_subscriptions"] == int(schema == 24)
    assert receipt["backup"] == handoff["manifest"](run / "backup")
    assert hashes(run / "backup/server")[Path(DB + "-wal")] == before[Path("server", DB + "-wal")]
    assert hashes(dev / "server/attachments") == hashes(server / "attachments")
    assert handoff["scopes"](dev / "server") == {
        7: "global", 8: "workspace:developer", 9: "workspace:developer", 10: "workspace:windows"}

    profile = local / "fuzukue-dev/profile"
    if schema == 23:
        assert not receipt["inventory"]["fonts.json"]
        assert {p.name for p in profile.iterdir()} == {"appearance.json", "right-pane-width.json"}
        assert json.loads((profile / "right-pane-width.json").read_text()) == 340.0
    assert handoff["manifest"](profile) == receipt["data"]["profile"]
    assert handoff["manifest"](dev / "server") == receipt["data"]["server"]
    with contextlib.closing(sqlite3.connect(dev / "server" / DB)) as db:
        assert db.execute("PRAGMA user_version").fetchone() == (25,)
        assert not db.execute("SELECT * FROM github_intake").fetchall()
    # Retire only the two verified placements, leaving both originals untouched.
    profile.rename(profile.with_name("retired-profile"))
    (dev / "server").rename(dev / "retired-server")
    assert not profile.exists() and not (dev / "server").exists()
    assert hashes(original) == before and handoff["manifest"](run / "backup") == receipt["backup"]


def exercise(base, schema):
    root = base / "windows"
    home = root / "server"
    home.mkdir(parents=True)
    client = root / "client-state"
    client.mkdir()
    (client / "appearance.json").write_text('"dark"')
    (client / "right-pane-width.json").write_text('300')
    (client / "connections.json").write_text(PRIVATE)
    fonts = client / "fonts.json"
    other_profile = root / "client"
    other_profile.mkdir()
    (other_profile / fonts.name).write_text(json.dumps({"ui": {"family": PRIVATE}}))
    for name in ("codex", "claude", "gh", "toryo", "toryo-server"):
        fake = base / name
        fake.write_text('#!/bin/sh\necho invoked >> "$HOME/called"\nexit 1\n')
        fake.chmod(0o700)
    with serve(home, base) as request:
        assert request("list_threads")["threads"] == []
    source = sqlite3.connect(home / DB)
    seed(source, schema)
    assert (home / (DB + "-wal")).stat().st_size > 32
    stage = base / "stage"
    data = stage / "data"
    dest = data / "server"

    def run(mode="--import", ok=True, target=stage, mapping="project", phase=None, source_v23=False):
        options = ["--source-v23"] if source_v23 else []
        args = [BIN / "dev-history-import", mode, *options, root, target]
        if mapping:
            args.append(mapping)
        result = sp.run(args,
                        env=dict(PATH=str(base), HOME=str(base)), cwd=base,
                        text=True, capture_output=True, timeout=15)
        assert PRIVATE not in result.stdout + result.stderr
        assert result.returncode == (0 if ok else 1), (result.stdout, result.stderr)
        if phase:
            assert result.stderr == f"Import stopped ({phase})\n"
        assert not list(base.glob(".history-*"))
        return result.stdout

    files = home / "attachments"
    files.mkdir()
    path = files / (FILE + ".png")
    run(ok=False, phase="events or referenced attachment")
    outside = base / "outside"
    outside.write_bytes(PAYLOAD)
    path.symlink_to(outside)
    run(ok=False)
    path.unlink()
    path.write_bytes(b"x")
    run(ok=False)
    path.write_bytes(PAYLOAD)
    with source:
        source.execute("UPDATE attachments SET name='../private.png' WHERE id=?", (FILE,))
        source.execute("""UPDATE events SET body=json_set(body,'$.attachments[0].name','../private.png')
                        WHERE thread_id='z' AND cursor=1""")
    run(ok=False)
    with source:
        source.execute("UPDATE attachments SET name='photo.txt' WHERE id=?", (FILE,))
        source.execute("""UPDATE events SET body=json_set(body,'$.attachments[0].name','photo.txt')
                        WHERE thread_id='z' AND cursor=1""")
    assert f"schema={schema} marker={schema}" in run("--dry-run")
    if schema == 24:
        run("--dry-run", source_v23=True, ok=False, phase="source schema")
        source.execute("PRAGMA user_version=14")
        run("--dry-run", source_v23=True, ok=False, phase="source tables")
    else:
        assert "schema=23 marker=23" in run("--dry-run", source_v23=True)
        source.execute("PRAGMA user_version=14")
        run("--dry-run", ok=False, phase="source tables")
        assert "schema=23 marker=14" in run("--dry-run", source_v23=True)
        source.execute("PRAGMA user_version=23")
    (client / "appearance.json").write_text(json.dumps({"endpoint": PRIVATE}))
    run(ok=False, phase="display preferences")
    (client / "appearance.json").write_text('"dark"')
    run(ok=False, mapping="missing")
    run(ok=False, target=root / "inside")

    no_fonts = base / "no-fonts"
    assert "fonts.json=false" in run("--dry-run", target=no_fonts)
    assert not no_fonts.exists()
    assert "fonts.json=false" in run(target=no_fonts)
    assert not (no_fonts / "data/profile/fonts.json").exists()
    for invalid in ('{"ui":', '[]', '{"ui":[]}', '{"editing":{"size":"18"}}',
                    '{"ui":{"family":{}}}', '{"ui":{"size":256}}', " " * 4097):
        fonts.write_text(invalid)
        before = hashes(root)
        run("--dry-run", ok=False)
        run(ok=False)
        assert not stage.exists() and hashes(root) == before
    fonts.unlink()
    external_fonts = base / "external-fonts.json"
    fonts.symlink_to(external_fonts)
    run(ok=False)
    external_fonts.write_text('{"ui":{"family":"Outside"}}')
    run(ok=False)
    fonts.unlink()
    fonts.hardlink_to(external_fonts)
    run(ok=False)
    fonts.unlink()
    assert not stage.exists()

    fonts.write_text(json.dumps({
        "ui": {"family": f"C:\\{PRIVATE}\\font.ttf", "size": 18},
        "editing": {"family": f"../{PRIVATE}.ttf", "size": 17},
    }))
    filtered = base / "filtered-fonts"
    run(target=filtered)
    assert json.loads((filtered / "data/profile/fonts.json").read_text()) == {"ui": {"size": 18}}

    expected_fonts = {"ui": {"family": "テスト UI", "size": 16},
                      "editing": {"family": None, "size": 22}}
    fonts.write_text(json.dumps({
        "ui": dict(expected_fonts["ui"], file=f"/{PRIVATE}/font.ttf"),
        "editing": expected_fonts["editing"],
        "files": {"family": PRIVATE, "size": 24},
        "endpoint": PRIVATE,
    }))
    before = hashes(root)
    assert "selected_unmapped=3" in run("--dry-run", mapping=None)
    dry = run("--dry-run")
    marker = 14 if schema == 24 else 23
    assert not stage.exists() and f"schema={schema} marker={marker} wal=true" in dry
    assert f"source_subscriptions={int(schema == 24)}" in dry and "source_retries=1" in dry
    assert "source_drafts=1" in dry
    assert "selected_unmapped=1" in dry and "selected_open=1" in dry and "fonts.json=true" in dry
    assert run() == dry.replace("staged=false", "staged=true")
    assert hashes(root) == before
    saved = hashes(stage)
    run(ok=False)
    assert saved == hashes(stage)
    source.close()
    assert not (home / (DB + "-wal")).exists()
    frozen = hashes(root)
    exercise_handoff(base / "handoff", root, schema)
    assert not (dest / "fixture-key").exists()

    def verify_profile(profile):
        assert {p.name for p in profile.iterdir()} == {"appearance.json", "right-pane-width.json", "fonts.json"}
        assert json.loads((profile / "appearance.json").read_text()) == "dark"
        assert json.loads((profile / "right-pane-width.json").read_text()) == 300
        assert json.loads((profile / "fonts.json").read_text()) == expected_fonts

    verify_profile(data / "profile")
    assert hashes(dest / "attachments") == hashes(files)
    assert {p.name for p in dest.iterdir()} == {DB, "attachments"}
    assert (dest / DB).stat().st_ino != (home / DB).stat().st_ino

    def verify():
        with contextlib.closing(sqlite3.connect(dest / DB)) as db:
            def rows(sql):
                return db.execute(sql).fetchall()
            assert rows("PRAGMA integrity_check") == [("ok",)] and not rows("PRAGMA foreign_key_check")
            assert rows("SELECT * FROM thread_archives") == [("z",)]
            assert rows("SELECT id,thread_id,state,waiting,spec,evidence FROM thread_todos ORDER BY id") == [
                (41, "a", "todo", 0, "plan", None), (42, "z", "done", 0, "", "proof")]
            assert rows("SELECT id,scope,parent_id,worker_shared,archived_at,replaced_by FROM memory_items ORDER BY id") == [
                (7, "global", None, 0, None, None), (8, "workspace:developer", None, 1, None, None),
                (9, "workspace:developer", 8, 0, 10, 8), (10, "workspace:other", None, 0, None, None)]
            assert rows("SELECT id,sent,in_inbox FROM attachments") == [(FILE, 1, 0)]
            for table in ("turns worker_jobs worker_prompts worker_messages worker_job_drafts todo_worker_jobs "
                          "schedules github_intake github_inbox github_issue_links github_posted_comments external_events chat_followups desk_conversations unopened_chat_documents").split():
                assert not rows("SELECT * FROM " + table)
            assert b"secret" not in (dest / DB).read_bytes()
    verify()
    with serve(dest, base) as request:
        time.sleep(.8)
        assert [t["id"] for t in request("list_threads")["threads"]] == ["a", "z"]
        old = request("get_thread", thread_id="z")["thread"]
        assert [e["cursor"] for e in old["events"]] == [1, 2, 3, 4, 5, 6]
        assert old["events"][1] == dict(cursor=2, type="progress", text="")
        assert old["events"][0]["client_request_id"] == "first"
        assert old["events"][4]["text"] == "reply" and old["events"][0]["attachments"][0]["id"] == FILE
        partial = request("get_thread", thread_id="a")["thread"]
        assert not partial["active"] and not partial.get("pending")
        assert partial["events"][-1]["outcome"] == "cancelled"
        if schema == 23:
            assert partial["events"][2] == dict(cursor=3, type="progress", text="")
        chunk = request("read_attachment", thread_id="z", attachment_id=FILE, offset=0)
        assert base64.b64decode(chunk["data"]) == PAYLOAD
    verify()
    # Roll back by retiring the entire independent stage, then rebuild without a WAL.
    retired = stage.rename(base / "retired")
    assert not stage.exists()
    verify_profile(retired / "data/profile")
    assert hashes(root) == frozen
    run()
    verify()
    verify_profile(data / "profile")
    assert hashes(dest / "attachments") == hashes(files)
    stage.rename(base / "independent")
    assert hashes(root) == frozen
    # Corrupt independent checkpointed fixtures, restoring the synthetic DB each time.
    mutations = ["PRAGMA application_id=0", "PRAGMA user_version=22", "PRAGMA user_version=26",
                 "ALTER TABLE threads DROP COLUMN title_attempted",
                 "ALTER TABLE worker_prompts DROP COLUMN opened_at_ms",
                 "DROP TABLE worker_job_drafts",
                 "DROP TABLE github_issue_links", "DROP TABLE github_inbox",
                 "DROP TABLE github_posted_comments",
                 "ALTER TABLE github_inbox RENAME COLUMN item TO PRIVATE_SENTINEL",
                 """UPDATE events SET body='{"type":"user_message","text":"PRIVATE_SENTINEL"}'
                    WHERE thread_id='z' AND cursor=1"""]
    if schema == 23:
        mutations += ["PRAGMA user_version=24", "PRAGMA user_version=14",
                      "CREATE TABLE github_intake(id)"]
    else:
        mutations += ["PRAGMA user_version=23", "DROP TABLE github_intake",
                      "ALTER TABLE github_intake DROP COLUMN watermark"]
    for mutation in mutations:
        shutil.copyfile(home / DB, base / "clean")
        with contextlib.closing(sqlite3.connect(home / DB)) as broken:
            broken.executescript(mutation)
        damaged = hashes(root)
        phase = "source tables"
        if mutation.startswith("PRAGMA application_id"):
            phase = "source identity or integrity"
        elif mutation in ("PRAGMA user_version=22", "PRAGMA user_version=26"):
            phase = "source schema"
        elif mutation.startswith("ALTER TABLE"):
            phase = "source columns"
        elif mutation.startswith("UPDATE events"):
            phase = "events or referenced attachment"
        run("--dry-run", ok=False, phase=phase)
        run(ok=False, phase=phase)
        assert hashes(root) == damaged and not stage.exists()
        if schema == 23 and mutation.startswith(("DROP TABLE", "ALTER TABLE", "CREATE TABLE")):
            with contextlib.closing(sqlite3.connect(home / DB)) as reopened:
                reopened.execute("PRAGMA user_version=14")
            run("--dry-run", source_v23=True, ok=False, phase=phase)
        shutil.copyfile(base / "clean", home / DB)
    wal = home / (DB + "-wal")
    wal.write_bytes(b"truncated")
    run(ok=False, phase="offline snapshot")
    wal.unlink()
    with contextlib.closing(sqlite3.connect(home / DB)) as broken:
        broken.execute("UPDATE thread_todos SET thread_id='missing'")
        broken.commit()
    run(ok=False)
    assert not stage.exists()
    print(f"PASS v{schema} offline snapshot, selective import, font projection, idle server readback, cleanup and rollback")


for version in (24, 23):
    with tempfile.TemporaryDirectory() as tmp:
        exercise(Path(tmp).resolve(), version)
