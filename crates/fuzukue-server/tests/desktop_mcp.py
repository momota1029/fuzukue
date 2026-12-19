"""Positive desk calls for the private Linux shot. Only synthetic data lives here."""

import hashlib
import json
import os
from pathlib import Path
import sqlite3
import time


def prepare(root, fixtures):
    # Keep any subprocess lookup of gh offline, including during server startup.
    bin_dir = root.parent / "bin"
    gh = bin_dir / "gh"
    gh.write_text("#!/bin/sh\nexit 1\n")
    gh.chmod(0o700)
    # Only the build probe runs here. The proxy answers navigation requests.
    synctex = bin_dir / "synctex"
    synctex.write_text('#!/bin/sh\n[ "$1" = help ]\n')
    synctex.chmod(0o700)
    os.environ["PATH"] = f"{bin_dir}:{os.environ['PATH']}"
    (root / "glasswing.pdf").write_bytes((fixtures / "paper/glasswing.pdf").read_bytes())
    (root / "atlas.pdf").write_bytes((root / "observations.pdf").read_bytes())
    if book := os.environ.get("FUZUKUE_SHOT_YUMARK_APP"):
        (root / "book.yu").write_bytes(Path(book).read_bytes())
    (root / "changes.rs").write_text("fn original() {}\n")
    (root / "reading.md").write_bytes((fixtures.parent / "shots/fixtures/rich-document-reader.md").read_bytes())
    (root / "structure.md").write_text("sections:\n  - key: light\n    title: Starlight\n    cards: [sun]\n")
    (root / "cites.tex").write_text(r"""\documentclass{article}
\begin{document}
See \cite{star} for the measured luminosity.
\bibliography{stars}
\end{document}
""")
    (root / "stars.bib").write_text(
        "@article{moon, title={Light of the Moon}, author={A. Nova}, year={2020}}\n"
        "@article{star, title={Light of a star}, author={B. Nova}, year={2021}}\n")
    (root / "cites.pdf").write_bytes((root / "observations.pdf").read_bytes())
    (root / "cites.synctex").write_text(
        "SyncTeX Version:1\nInput:1:cites.tex\nContent:\n{1\n}1\n{2\n}2\nPostamble:\nPost scriptum:\n")
    for folder in ("pool/records", "pool/claims", "src"):
        (root / folder).mkdir(parents=True, exist_ok=True)
    (root / "src/light.md").write_text("---\nid: light\nkind: source\nbibkey: star\n---\nSource\n")
    (root / "pool/records/light.yaml").write_text("- {id: luminosity, src: light, loc: Table 1}\n")
    (root / "pool/claims/star.md").write_text(
        "---\nid: star\nkind: claim\nsupports: [luminosity]\n---\n## 文\nMeasured luminosity.\n")
    # Two pages, one bookmark pointing to the second page.
    objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 5 0 R >>",
        "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 600 800] >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> >>",
        "<< /Type /Page /Parent 2 0 R /Resources << >> >>",
        "<< /Type /Outlines /First 6 0 R /Last 6 0 R /Count 1 >>",
        "<< /Title (Findings) /Parent 5 0 R /Dest [4 0 R /Fit] >>",
    ]
    pdf = "%PDF-1.4\n"
    offsets = []
    for i, obj in enumerate(objects, 1):
        offsets.append(len(pdf))
        pdf += f"{i} 0 obj\n{obj}\nendobj\n"
    start = len(pdf)
    pdf += "xref\n0 7\n0000000000 65535 f \n"
    pdf += "".join(f"{n:010d} 00000 n \n" for n in offsets)
    pdf += f"trailer\n<< /Size 7 /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n"
    (root / "outline.pdf").write_bytes(pdf.encode())


def response(request):
    """Replace only external reads and deterministic history in the shot proxy."""
    op = request.get("op", "")
    if op == "watch_open_work":
        return dict(type="open_work", thread_id=request["thread_id"],
                    work={"todos": [dict(id=7, text="Check luminosity", state="todo")]})
    if op == "read_pdf_batch":
        # 32 batches of 16, including one lookahead each, then five more pages.
        first = request["first"]
        pages = [f"Star magnitude on page {i}" for i in range(first, min(486, request["last"] + 1))]
        return dict(type="pdf_batch", first=first, pages=pages, document_id=request["document_id"],
                    revision=request["revision"])
    if op == "locate_source_in_pdf":
        # Opening the output follows the initial caret automatically. Give
        # the subsequent explicit lookup a different, visible destination.
        if request["line"] == 2:
            return dict(type="source_pdf_location", page=1, x=.25, y=.4, stale=False)
        return dict(type="source_pdf_location", page=0, x=.25, y=.1, stale=False)
    if op == "locate_pdf":
        return dict(type="pdf_source_location", file="cites.tex", line=4, column=1, stale=False)
    if op == "git_hub_status":
        return dict(type="git_hub_status", account=None, report_repo="fixture/stars")
    if op == "list_git_hub_issues":
        return dict(type="git_hub_issues", links=[dict(repo="fixture/stars", number=42)],
                    repositories=[], enabled=[])
    if "git_hub" in op:
        return dict(type="error", code="offline", message="Offline fixture")
    if op == "list_git_history":
        skip = request.get("skip", 0)
        rows = [dict(hash=f"{i:040x}", timestamp=1700000000-i, subject=f"Observation {i}")
                for i in range(skip, min(skip + 128, 131))]
        return dict(type="git_history", commits=rows)
    if op == "get_result" and request["result_id"] == "fixture-result":
        return dict(type="result", result={"summary": "Measured luminosity"})
    if op == "get_document_edit_proposal" and request["client_request_id"] == "fixture-edit":
        text = "fn original() {}\n"
        revision = hashlib.sha256(text.encode()).hexdigest()
        return dict(type="document_edit_proposal", document_id=request["document_id"],
                    edit=dict(base=dict(text=text, revision=revision)),
                    proposal=dict(text="fn revised() {}\n", base_revision=revision))


def active(state, kind):
    return next(t["tab"] for t in state["tabs"] if t["active"] and t["kind"] == kind)


def workspace_app(tab, call, check, *, bundled=False):
    """Use one active post, one document handle and the user's live app."""
    def walk(nodes):
        for node in nodes:
            yield node
            yield from walk(node.get("children", []))

    def view(outline, status):
        receipt = call("yumark_app_view", tab=tab)
        assert receipt["status"] == "applied"
        app = receipt["app"]
        assert isinstance(app["session"], str) and app["session"]
        assert type(app["revision"]) is int
        controls = {n["id"]: n for n in walk(app["screen"]) if "id" in n}
        assert "chapters-list" not in controls
        assert controls["outline"]["value"] == outline
        assert controls["status"]["value"] == status
        assert controls["add"]["title"] == "章を追加"
        assert "args" not in controls["add"] and "action" not in controls["status"]
        assert controls["outline"]["action"] == "edit_outline"
        return app

    def invoke(app, key, name, **arguments):
        return dict(tab=tab, session=app["session"], revision=app["revision"],
                    name=name, arguments=arguments, request_id=key)

    def apply(app, request):
        receipt = call("yumark_app_call", **request)
        assert receipt["status"] == "applied"
        updated = receipt["app"]
        assert set(updated) == {"session", "revision"}
        assert updated["session"] == app["session"] and updated["revision"] > app["revision"]
        return receipt

    if bundled:
        current = view("", "待機")
        body = "ある朝、机の上に一冊の本があった。"
        apply(current, invoke(current, "body", "edit_manuscript", text=body))
        written = view("", "原稿を編集")
        assert next(n for n in walk(written["screen"]) if n.get("id") == "manuscript")["value"] == body
        updated = apply(written, invoke(written, "appendix", "add_chapter", title="付録"))
        assert view("付録", "追加　付録")["revision"] == updated["app"]["revision"]
        check("yumark-app-posted")
        check("yumark-app-other")
        call("yumark_app_view", tab=tab, expect_error=True)
        call("yumark_app_call", **invoke(updated["app"], "wrong-book", "add_chapter", title="他"), expect_error=True)
        assert all(t["kind"] != "app" for t in call("ui_state")["tabs"])
        check("yumark-app-back")
        old = tab
        tab = active(call("ui_state"), "app")
        assert old != tab
        assert view("付録", "追加　付録")["session"] == current["session"]
        return

    first = view("", "待機")
    tools = {tool["name"]: tool["inputSchema"] for tool in first["tools"]}
    assert set(tools) == {"add_chapter", "undo_chapter", "edit_outline", "edit_manuscript"}
    assert tools["edit_outline"]["properties"]["text"]["type"] == "string"
    assert tools["add_chapter"]["properties"]["title"]["type"] == "string"
    assert tools["undo_chapter"]["properties"]["count"]["type"] == "integer"
    assert "app" not in call("ui_state")

    request = invoke(first, "chapter-one", "add_chapter", title="第1章")
    added = apply(first, request)
    # An identical replay must not execute again. Neither a conflicting reuse
    # of the id nor a fresh request for the stale revision may add a chapter.
    assert call("yumark_app_call", **request) == added
    conflict = invoke(added["app"], "chapter-one", "add_chapter", title="Conflict")
    call("yumark_app_call", **conflict, expect_error=True)
    call("yumark_app_call", **dict(request, request_id="stale"), expect_error=True)
    after = view("第1章", "追加　第1章")
    assert after["session"] == first["session"]
    assert after["revision"] == added["app"]["revision"]

    check("yumark-app-click")
    both = view("第1章\n第2章", "追加　第2章")
    assert both["session"] == first["session"] and both["revision"] > after["revision"]
    # Undo is published by the app but has no button in the book example.
    undo = invoke(both, "undo-two", "undo_chapter", count=2, confirm=True)
    undone = apply(both, undo)
    last = view("第1章", "取り消し　第2章")
    assert last["revision"] == undone["app"]["revision"]
    check("yumark-app-undo")
    fresh = view("第1章", "取り消し　第2章")
    blocked = invoke(fresh, "wrong-session", "add_chapter", title="Rejected")
    call("yumark_app_call", **dict(blocked, session="0"*32), expect_error=True)
    edited = apply(fresh, invoke(fresh, "edit", "edit_outline", text="序論\n結論"))
    current = view("序論\n結論", "目次を編集")
    assert current["revision"] == edited["app"]["revision"]
    check("yumark-app-ime")
    call("yumark_app_view", tab=tab, expect_error=True)
    call("yumark_app_call", **invoke(current, "pending", "add_chapter", title="Busy"), expect_error=True)
    check("yumark-app-commit")
    assert view("序論\n本文", "目次を編集")["revision"] == current["revision"] + 1


def run(scene, root, call):
    control = root.parent
    serial = 0

    def check(name):
        # The runner checks the rendered control or the client state before we
        # leave a page. This channel carries no MCP arguments or credentials.
        signal = control / "inspect"
        temp = control / "inspect.tmp"
        temp.write_text(name)
        temp.rename(signal)
        deadline = time.monotonic() + 25
        while signal.exists():
            assert time.monotonic() < deadline, name
            time.sleep(.025)

    def settled(predicate):
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            value = call("ui_state")
            if not value["blocked"] and predicate(value):
                return value
            time.sleep(.05)
        raise AssertionError(value)

    def act(name, status=None, **args):
        nonlocal serial
        serial += 1
        value = call("ui_action", action=name, request_id=f"positive-{serial}", **args)
        assert value["status"] in (status or ("applied", "queued", "confirmation")), (name, value)
        return value

    def document(path, **args):
        nonlocal serial
        serial += 1
        state = call("open_file", path=path, request_id=f"open-{serial}", **args)
        assert state["status"] == "applied"
        return active(state, "document")

    def dialog(name, **args):
        result = act(name, ("confirmation",), **args)
        assert result["blocked"], name
        check(name)
        settled(lambda _: True)

    if scene.startswith("app_"):
        kind = "document" if scene == "app_file" else "app"
        state = settled(lambda v: any(t["active"] and t["kind"] == kind for t in v["tabs"]))
        assert not any(t["source"] and t["active"] for t in state["tabs"])
    else:
        state = settled(lambda v: any(t["source"] and t["active"] for t in v["tabs"]))
    source = next(t["tab"] for t in state["tabs"] if t["source"])

    def focus(tab):
        act("tab_focus", tab=tab)
        settled(lambda s: any(t["tab"] == tab and t["active"] for t in s["tabs"]))

    if scene.startswith("editor_"):
        # The runner observes the pending prompt and ends this disposable profile.
        # Never issue a decision or report a positive mutation receipt.
        args = {}
        if scene == "editor_save_environment":
            args = dict(workspace="fixture-environment", working_directory=str(root))
        path = "paper.tex" if scene == "editor_save_all" else "model.rs"
        doc = document(path, line=1, **args)
        options = {"editor_replace": dict(text="Fixture"),
                   "editor_replace_all": dict(query="main", text="fixture")}
        act(scene, tab=doc, **options.get(scene, {}))
        raise AssertionError("An approval-gated command completed")
    elif scene in ("app_second", "app_return"):
        app = call("yumark_app_view", tab=active(state, "app"))["app"]
        expected = "" if scene == "app_second" else "ある朝、机の上に一冊の本があった。"
        assert next(n["value"] for n in app["screen"][0]["children"] if n.get("id") == "manuscript") == expected
    elif scene == "app_post":
        workspace_app(active(state, "app"), call, check, bundled=True)
    elif scene in ("yumark_app", "app_file"):
        book = root / "book.yu"
        original = book.read_bytes()
        tab = document("book.yu")
        if scene == "yumark_app":
            check("yumark-app-open")
            call("yumark_app_view", tab=tab, expect_error=True)
            call("yumark_app_call", tab=tab, session="0"*32, revision=1, name="add_chapter",
                 arguments={"title":"Rejected"}, request_id="unrelated", expect_error=True)
        else:
            assert tab == active(state, "document")
            workspace_app(tab, call, check)
        assert book.read_bytes() == original
    elif scene == "window":
        for name in ["github_issues", "github_report_dialog", "switch_work", "connection_dialog",
                     "file_picker", "folder_picker", "file_create_dialog", "path_picker", "folder_add_dialog"]:
            dialog(name)
        dialog("tab_rename", tab=source)
        pinned = next(t["tab"] for t in state["tabs"] if t["pinned"])
        act("tab_unpin", tab=pinned)
        settled(lambda s: any(t["tab"] == pinned and not t["pinned"] for t in s["tabs"]))
        check("window-fixtures")
        assert act("menu_developer")["window"]["menu"]
        act("menu_close")
        assert not act("update_dismiss")["window"]["update"]
        assert act("update_review")["window"]["update"]
        act("update_dismiss")
        act("notification_test", ("queued",))
        assert act("history_open")["window"]["right"] == "history"
        check("history-initial")
        act("history_refresh")
        check("history_refresh")
        act("history_more")
        check("history_more")
        call("ui_action", action="history_more", request_id="no-commits", expect_error=True)
        act("pane_close")
    elif scene == "search":
        pdf = document("outline.pdf", page=1)
        act("pdf_outline_toggle", tab=pdf)
        act("pdf_outline_goto", tab=pdf, line=1)
        check("pdf_outline_goto")
        act("previous_work")
        settled(lambda s: any(t["source"] and t["active"] for t in s["tabs"]))
        act("search_query", query="outline.pdf")
        check("search-ready")
        assert not act("search_open", line=1)["window"]["search"]
        settled(lambda s: any(t["tab"] == pdf and t["active"] for t in s["tabs"]))
        focus(source)
    elif scene == "archive":
        act("chat_new")
        new = active(settled(lambda s: any(t["kind"] == "conversation" and t["active"]
                                          and not t["source"] for t in s["tabs"])), "conversation")
        check("archive-target")
        focus(source)
        act("chat_archive", tab=new)
        db = control / "state/rename-server/conversations.sqlite3"
        with sqlite3.connect(db.as_uri() + "?mode=ro", uri=True) as conn:
            deadline = time.monotonic() + 10
            while not (archived := conn.execute("SELECT thread_id FROM thread_archives").fetchall()):
                assert time.monotonic() < deadline
                time.sleep(.05)
            assert archived == [((control / "archive-id").read_text(),)]
        check("chat_archive")
        act("chat_attachment_dialog", ("confirmation",))
    elif scene == "editor":
        doc = document("cites.tex", line=3, column=12)
        check("citations-ready")
        act("citation_check", ("queued",), tab=doc)
        dialog("citation_select", tab=doc, query="Light", line=2)
        dialog("citation_search", tab=doc, query="star")
        dialog("citation_picker", tab=doc)
        dialog("citation_bibliography", tab=doc, query="star", page=1)
        dialog("citation_key", tab=doc, query="star")
        dialog("citation_locations", tab=doc)
    elif scene == "sync":
        doc = document("cites.tex", line=3, column=12)
        dialog("document_reference_pick", tab=doc)
        act("tex_output_pdf", tab=doc)
        check("reference")
        act("editor_goto", tab=doc, line=2, column=1)
        act("tex_show_pdf", tab=doc)
        check("tex_show_pdf")
        act("tex_inverse", tab=doc, line=2300, column=2400, page=1)
        check("tex_inverse")
        act("document_reference_toggle", tab=doc)
        check("document_reference_toggle")
    elif scene == "connect":
        doc = document("changes.rs", line=1)
        act("document_new_chat", tab=doc)
        check("document_new_chat")
        act("document_reconnect", tab=doc, query=(control / "source-id").read_text())
        check("document_reconnect")
    elif scene == "conflict":
        doc = document("changes.rs", line=1)
        check("conflict")
        act("editor_compare", ("applied",), tab=doc)
        check("editor_compare")
    elif scene == "papers":
        doc = document("atlas.pdf", page=1)
        reader = active(act("file_reader", tab=doc), "files")
        check("library")
        act("reading_rect", tab=reader, page=1, column=1000, line=1200, end_column=4800, end_line=3500)
        act("reading_papers", tab=reader)
        act("supplements_detail", tab=reader, line=1)
        check("supplements_detail")
        act("supplements_link", tab=reader, line=1, text="Fig. 2B", page=1)
        act("supplements_toggle", tab=reader, line=1)
        check("supplements_toggle")
        act("supplements_open", tab=reader, line=1, page=1)
        check("supplements_open")
        act("reading_page", tab=reader, page=2)
        check("away-from-bookmark")
        act("supplements_return", tab=reader)
        check("supplements_return")
        act("supplements_review", ("confirmation",), tab=reader, line=1)
        check("supplements_review")
        act("supplements_import", ("confirmation",), tab=reader)
    elif scene == "chat":
        for action in ("chat_older", "chat_all_history"):
            check("history-suffix")
            act(action, ("queued",))
            check(action)
        check("chat-data")
        for action in ("chat_scroll_up", "chat_scroll_down"):
            act(action, ("applied",))
        for action, query in [("work_todo", "7"), ("work_job", "job-star"),
                              ("work_result", "fixture-result")]:
            assert act(action, query=query)["window"]["right"] == "progress"
            check(action)
        act("document_compare", line=1)
        check("document_compare")
        act("pane_close")
        act("chat_followup", ("confirmation",), line=1, text="Compare the two stars")
        check("chat_followup")
    elif scene == "reading":
        doc = document("reading.md")
        check("reader")
        for action in ("preview_scroll_down", "preview_scroll_up", "preview_back"):
            act(action, ("applied",), tab=doc)
            check(action)
        doc = document("glasswing.pdf", page=1)
        reader = active(act("file_reader", tab=doc), "files")
        check("reader-page")
        act("reading_rect", tab=reader, page=1, column=1200, line=1500, end_column=4200, end_line=4500)
        assert any(t["dirty"] and t["tab"] == reader for t in
                   act("annotation_edit", ("confirmation",), tab=reader)["tabs"])
    elif scene == "research":
        act("research_questions")
        check("questions")
        act("research_create", query="Measure starlight?", text="Check the spectrum")
        check("question-created")
        act("research_preview", ("confirmation",), line=1)
        check("research_preview")
        act("research_note", ("confirmation",))
        check("research_note")
    elif scene == "plans":
        document("structure.md")
        focus(source)
        act("workspace_home")
        check("plan-fixtures")
        dialog("research_dissolve_review", line=1)
        def plan(name, **args):
            act(name, **args)
            check(name)

        def open_plan(group=1):
            check("fresh-plan")
            plan("plan_open", line=group)

        open_plan()
        plan("plan_reload")
        plan("plan_artifact", line=4)
        plan("plan_back")
        plan("plan_configure")
        plan("plan_pick", line=1)
        plan("plan_role", query="heavy")
        plan("plan_chat", line=1)
        plan("plan_prepare")
        for action, line in [("plan_delete_review", 1), ("plan_submit_review", 1), ("plan_review", 3)]:
            open_plan()
            plan(action, line=line)
        open_plan()
        plan("plan_goal")
        open_plan()
        plan("plan_step", line=5)
        plan("plan_dependency", line=1)
        plan("plan_link", line=1)
        plan("plan_todo", line=1)
        open_plan()
        plan("plan_chats")
        plan("plan_todos", line=1)
        plan("plan_todo_step", line=1)
        open_plan()
        plan("plan_import", text=json.dumps([dict(title="Star", output="Table", criteria="Complete", after=[])]))
        open_plan()
        plan("plan_visit_chat", line=2)
        act("workspace_home")
        open_plan()
        plan("plan_move", line=1, column=2)
        open_plan(2)
        plan("plan_book")
        plan("plan_book_role", query="writer", text="bulk")
        open_plan(2)
        plan("plan_structure", line=2)
        open_plan(2)
        plan("plan_draft", line=1)
        plan("plan_pdf_list")
        plan("plan_pdf", line=1)
        act("plan_field", line=2, text="Star")
        plan("plan_search")
        plan("plan_continue")
        call("ui_action", action="plan_continue", request_id="end-of-book", expect_error=True)
        act("plan_field", line=3, text="1")
        plan("plan_read_page", query="text")
        plan("plan_cite", line=1)
        plan("plan_open_page", line=1)
        plan("plan_supplements")
        plan("plan_supplement", line=1, query="visual")
        open_plan(2)
        plan("plan_visit", line=1)
        focus(source)
        act("workspace_home")
        open_plan()
        plan("plan_ask")
        plan("plan_request")
    else:
        raise AssertionError(scene)
    (control / f"done-{scene}").touch()
