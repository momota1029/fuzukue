"""Exercise /literature on the selected project using synthetic local ledgers."""
import runpy
import shutil
import sys
import tempfile
from pathlib import Path

project = runpy.run_path(str(Path(__file__).with_name("test-v3-project.py")))
v3 = project["v3"]
sample = Path(__file__).resolve().parents[1] / "examples/lab/references"


def fixture(root):
    refs = shutil.copytree(sample, root / "references")
    ledger = refs / "ledger.toml"
    ledger.write_text(ledger.read_text().replace("CC0-1.0", "private terms"))
    return refs


def exercise(server):
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        docs = base / "documents"
        fake = project["fixture"](base, docs)
        root = docs / "study"
        refs = fixture(root)
        name = project["PROJECT"]
        thread = project["THREAD"]
        with (v3["server"](server, docs, base / "state", desktop={}, codex=fake) as addr,
              v3["client"](addr) as api):
            args = dict(file=thread, project=name)
            api("bind_project", "thread", previous="", **args)

            def ask(key, text="/literature"):
                api("ask", "accepted", id=key, message=text, **args)
                turn = v3["until_complete"](api, key, thread)["chat"][-1]
                assert turn["phase"] == "done" and not turn.get("suggestions"), turn
                reply = turn["reply"]
                for private in ("private terms", "example.org", "Fixture notes",
                                "sha256", str(base), "secret"):
                    assert private not in reply, reply
                return reply

            before = {p: p.read_bytes() for p in refs.rglob("*") if p.is_file()}
            pending = ask("changed")
            for text in ("1 件中 1 件", "利用条件", "lab / concentration-notes",
                         "papers/levy-families", "books/concentration-notes"):
                assert text in pending, pending
            assert all(p.read_bytes() == data for p, data in before.items())
            shutil.copyfile(sample / "ledger.toml", refs / "ledger.toml")
            assert "1 件中 0 件" in ask("current", f"/literature {name}")
            assert "登録先" in ask("invalid", "/literature ../elsewhere")
            assert "登録先" in ask("lines", "/literature\n/card")
            plan = refs / "selection.toml"
            original = plan.read_text()
            plan.write_text(original.replace("合成例", "新条件"))
            assert "選別条件" in ask("criteria")
            plan.write_text(original)
            notes = refs / "fixture-notes/notes.txt"
            notes.unlink()
            assert "資料を確認できない" in ask("missing")
            notes.symlink_to(sample / "fixture-notes/notes.txt")
            assert "読み取り権限" in ask("linked")
            plan.write_text('secret = "')
            assert "読み取り権限" in ask("malformed")
    print("v3 literature: current, changed, unavailable and refused selections passed")


if __name__ == "__main__":
    exercise(sys.argv[1])
