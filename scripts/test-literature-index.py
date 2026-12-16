#!/usr/bin/env python3
"""Test the offline literature contract, or prepare the headless catalogue."""
import json
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
FIXTURE = ROOT / "tests/shots/fixtures/literature/lit.py"
EXPORTER = ROOT / "scripts/export-literature-index.py"


def catalogue():
    return {
        "sources": {
            "log": {"path": "src/log.md", "title": "巡回図書館の記録",
                    "originals": ["originals/reading.txt", "../outside.txt",
                                  "originals/escape.txt", "originals/view.html", "/outside.txt"],
                    "private_field": "omit-this-field"},
            "memo": {"path": "src/memo.md", "title": "貸出窓口の調査"},
        },
        "claims": {
            "reader": {"path": "pool/claims/reader.md", "title": "巡回図書館の利用",
                       "class": "conflict", "review": "stale", "conditions": "週末",
                       "supports": ["survey"], "against": [{"record": "counter", "condition": "平日"}],
                       "null": ["counter"], "context": ["dangling"]},
            "waiting": {"path": "pool/claims/waiting.md", "title": "予約待ちの期間",
                        "class": "gap", "review": "pass"},
        },
    }


def fixture(root, *, claims=True, extra_records=0, mutate=False):
    data = catalogue()
    if not claims:
        data["claims"] = {}
    data["mutate"] = mutate
    data["items"] = [
        {"id": "ledger-item", "name": "Loan ledger", "src": "log"},
        {"id": "desk-item", "name": "Loan desk"},
        {"id": "waiting", "name": "予約待ちの期間"},
    ]
    if claims:
        data["claims"]["waiting"]["tags"] = {"medium": "catalogue"}
    records = [
        {"id": "survey", "src": "log", "loc": "p. 4", "about": "週末の利用は増えた", "direction": "supports"},
        {"id": "counter", "src": "memo", "about": "平日の利用は同程度", "direction": "against", "item": "desk-item"},
        {"id": "missing-source", "src": "unknown", "about": "資料の記録なし"},
    ] + [{"id": f"entry-{i:04}", "src": "log", "about": f"貸出 {i}"} for i in range(extra_records)]
    files = {
        # The synthetic adapter reads only the fixture payload from a TOML comment.
        "catalogue.toml": "# Synthetic adapter fixture\n# " + json.dumps(data, ensure_ascii=False),
        "src/log.md": "---\ntitle: 巡回図書館の記録\n---\nSource notes unique to the card.\n",
        "src/memo.md": "# 窓口調査\n",
        "pool/claims/reader.md": "---\nclass: conflict\n---\n雨の日の週末に利用が増える。\n",
        "pool/claims/waiting.md": "---\nclass: gap\n---\n予約期間を示す記録が不足。\n",
        "pool/records/reading.yaml": json.dumps(records, ensure_ascii=False),
        "diagram/maps.yaml": json.dumps({
            "topic": {"title": "貸出の話題"},
            "loans": {"title": "貸出の領域", "region_of": "overview"},
            "internal": {"source_only": True},
            "overview": {
                "title": "図書館の全体像",
                "nodes": {
                    "library": {"label": "図書館", "xy": [20, 30], "region": "desk"},
                    "reader": {"label": "利用", "xy": [300, 130], "sub": "週末", "desc": "巡回図書館"},
                    "unknown": {"label": "未確認", "xy": ["invalid", 10]},
                },
                "edges": [
                    {"id": "study", "from": "library", "to": "reader", "type": "relationship",
                     "basis": "survey", "label": "比較", "claim": "reader",
                     "evidence": ["survey", {"record": "counter"}], "status": "stale"},
                    {"id": "possible", "from": "reader", "to": "unknown",
                     "via_map": "topic", "status": "unconfirmed"},
                ],
                "regions": [{"id": "desk", "label": "貸出", "xy": [0, 10],
                             "size": [160, 100], "map": "loans", "jump": "loans"}],
            },
        }, ensure_ascii=False),
        "route/main/route.yaml": json.dumps({
            "title": "図書館を読む",
            "sections": [
                {"id": "z", "title": "利用を比較", "lead": "週末の調査", "diagram": "overview",
                 "items": ["reader", {"card": "waiting"}], "after": "次は予約へ"},
                {"id": "a", "title": "欠落資料", "items": ["unknown"]},
            ],
        }, ensure_ascii=False),
        "pool/tags.yaml": json.dumps({
            "medium": {"label": "媒体", "values": {"ledger": "記録簿", "memo": "メモ",
                                                   "catalogue": "目録"},
                       "untagged": "タグなし",
                       "items": {"ledger-item": "ledger", "desk-item": "memo", "waiting": "memo"}},
        }, ensure_ascii=False),
        "originals/reading.txt": "Original loan log, page 4.\n",
        "originals/view.html": "<p>Unrelated fixture</p>\n",
    }
    for name, contents in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")
    (root / "originals/escape.txt").symlink_to(root.parent / "outside.txt")
    (root.parent / "outside.txt").write_text("Synthetic boundary sentinel\n", encoding="utf-8")


def run_export(root, trusted=FIXTURE, *options):
    return subprocess.run(
        [sys.executable, "-I", "-B", str(EXPORTER), "--project-root", str(root), "--trusted-lit", str(trusted), *options],
        text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, check=False,
    )



IMPORT_OPTIONS = ("--writing", "writing=Manuscript", "--method", "method=Method",
                  "--fingerprints", "method=Method/fingerprints.json")


def evidence_fixture(root):
    def card(path, metadata):
        path = root.parent / path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text("---\n" + json.dumps(metadata) + "\n---\nSynthetic manuscript body sentinel\n",
                        encoding="utf-8")

    card("Manuscript/cards/book/chapter.md", {
        "id": "chapter", "title": "Loan chapter",
        "evidence": ["method:estimate", "lit:reader", "lit:absent", "other:absent", "reader"],
        "evidence_anchors": {"method:estimate": "old", "lit:reader": "v1"},
    })
    card("Method/route/loan/finding/estimate.md", {
        "id": "estimate", "title": "Loan estimate", "evidence": ["lit:survey"],
        "requires": [{"card": "writing:chapter"}, "duplicate", "unverified"],
        "references": {"card": "listed"},
        "anchors": {"lit:survey": "v1", "unverified": "old", "listed": "old"},
    })
    card("Method/src/duplicate.md", {"id": "duplicate"})
    card("Method/pool/test/duplicate.md", {"id": "duplicate"})
    card("Method/pool/test/unverified.md", {"id": "unverified"})
    (root.parent / "Method/fingerprints.json").write_text(
        '{"estimate":"v2","listed":"new"}', encoding="utf-8",
    )
    (root.parent / "Method/src/escape.md").symlink_to(root.parent / "outside.txt")


def payload(root):
    manifest = root.with_name(root.name + ".fuzukue-literature.json")
    data = json.loads(manifest.read_bytes())
    shards = root.with_name(root.name + ".literature-" + data["generation"])
    return data, shards


class IndexTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve() / "Lantern"
        self.trusted = self.root.parent / "lit.py"
        self.trusted.write_text(
            FIXTURE.read_text(encoding="utf-8") + '\nprint("Synthetic adapter diagnostic")\n',
            encoding="utf-8",
        )

    def test_bidirectional_evidence_and_guarded_fingerprints(self):
        fixture(self.root)
        evidence_fixture(self.root)
        with self.trusted.open("a", encoding="utf-8") as adapter:
            adapter.write("""
def fingerprint(self, key):
    assert ':' not in key, 'external fingerprint call escaped'
    return 'v1'
Project.fingerprint = fingerprint

def deps(self, key):
    assert self.fingerprint('method:estimate') == 'v2'
    assert self.fingerprint('unapproved:missing') is None
    return {'method:estimate'} if key == 'reader' else set()
Project.deps = deps

_original_review = review_state
def review_state(project):
    assert project.fingerprint('method:estimate') == 'v2'
    return _original_review(project)
""")
        result = run_export(self.root, self.trusted, *IMPORT_OPTIONS)
        self.assertEqual(result.returncode, 0, result.stderr)
        data, shards = payload(self.root)
        nodes = {node["id"]: (i, node) for i, node in enumerate(data["evidence"])}

        def links(key, direction):
            i, _ = nodes[key]
            detail = json.loads((shards / f"evidence-{i}.json").read_bytes())
            self.assertEqual((detail["id"], detail["generation"]), (key, data["generation"]))
            return {link["id"]: link["status"] for link in detail[direction]}

        self.assertEqual(links("writing:chapter", "links"), {
            "method:estimate": "changed", "lit:reader": "current",
            "lit:absent": "missing", "other:absent": "unsupported", "reader": "unsupported",
        })
        self.assertEqual(links("method:estimate", "incoming")["writing:chapter"], "changed")
        self.assertEqual(links("lit:survey", "incoming")["method:estimate"], "current")
        self.assertEqual(links("method:estimate", "links")["method:duplicate"], "ambiguous")
        self.assertEqual(links("method:estimate", "links")["method:unverified"], "unknown")
        self.assertEqual(links("method:estimate", "links")["method:listed"], "changed")
        self.assertTrue(nodes["writing:chapter"][1]["impacted"])
        self.assertTrue(nodes["lit:reader"][1]["impacted"])
        self.assertEqual(nodes["lit:reader"][1]["review"], "stale")
        self.assertEqual(nodes["writing:chapter"][1]["path"], "Manuscript/cards/book/chapter.md")
        self.assertNotIn("Synthetic manuscript body sentinel", json.dumps(data))
        self.assertNotIn(str(self.root.parent), json.dumps(data))
        self.assertNotIn("method:escape", nodes)

    def test_route_anchors_and_referenced_search_records(self):
        fixture(self.root)
        with self.trusted.open("a", encoding="utf-8") as adapter:
            adapter.write("""
_init = Project.__init__
def init(self, root):
    _init(self, root)
    self.anchors = {
        'main/z': {'reader': 'v1', 'lit:waiting': 'v1', 'other:waiting': 'irrelevant'},
        'main.z': {'reader': 'wrong-key'},
        'reader': {'search-cards': 'v1'},
    }
    self.searches['search-cards']['query'] = 'Synthetic query body sentinel'
    self.searches['unused-search'] = {}
Project.__init__ = init

def deps(self, key):
    return ['search-cards', 'missing-search'] if key == 'reader' else []
Project.deps = deps

def fingerprint(self, key):
    if key not in {'reader', 'waiting', 'search-cards'}:
        raise KeyError(key)
    version = self.root / 'version.toml'
    return version.read_text().strip() if key != 'reader' and version.exists() else 'v1'
Project.fingerprint = fingerprint
""")
        def check(status):
            index, shards = self.run_ok()
            nodes = {node["id"]: (i, node) for i, node in enumerate(index["evidence"])}

            def links(key, direction="links"):
                return json.loads((shards / f"evidence-{nodes[key][0]}.json").read_bytes())[direction]

            self.assertEqual(links("lit:main.z"), [
                {"id": "lit:reader", "status": "current"},
                {"id": "lit:waiting", "status": status},
            ])
            self.assertEqual(nodes["lit:main.z"][1].get("impacted", False), status == "changed")
            self.assertEqual(nodes["lit:search-cards"][1]["kind"], "search")
            self.assertEqual(links("lit:search-cards", "incoming"), [{"id": "lit:reader", "status": status}])
            self.assertIn({"id": "lit:missing-search", "status": "missing"}, links("lit:reader"))
            self.assertNotIn("lit:missing-search", nodes)
            self.assertNotIn("lit:unused-search", nodes)
            self.assertNotIn("Synthetic query body sentinel", json.dumps(index))

        check("current")
        (self.root / "version.toml").write_text("v2", encoding="utf-8")
        check("changed")

    def test_nested_evidence_roots_are_explicit_and_disjoint(self):
        fixture(self.root)
        evidence_fixture(self.root)
        base = self.root.parent
        nested = base / "Books/Demo"
        nested.mkdir(parents=True)
        for name in ("Manuscript", "Method"):
            (base / name).rename(nested / name)
        method = nested / "Method"
        (method / "src/inside.md").symlink_to(self.root / "src/log.md")
        (method / "src/deep").mkdir()
        (method / "src/deep/bad.md").write_text('---\n{"id":"bad-layout"}\n---\n', encoding="utf-8")
        (method / "pool/.hidden").mkdir()
        (method / "pool/.hidden/card.md").write_text('---\n{"id":"hidden"}\n---\n', encoding="utf-8")
        unapproved = nested / "Unapproved/src"
        unapproved.mkdir(parents=True)
        (unapproved / "card.md").write_text('---\n{"id":"unapproved"}\n---\n', encoding="utf-8")
        (base / ".hidden").mkdir()
        (base / "linked").symlink_to(nested, target_is_directory=True)
        result = run_export(self.root, self.trusted, "--writing", "writing=Books/Demo/Manuscript",
                            "--method", "method=Books/Demo/Method")
        self.assertEqual(result.returncode, 0, result.stderr)
        nodes = {node["id"]: node for node in payload(self.root)[0]["evidence"]}
        self.assertEqual(nodes["writing:chapter"]["path"], "Books/Demo/Manuscript/cards/book/chapter.md")
        self.assertEqual(nodes["method:estimate"]["path"], "Books/Demo/Method/route/loan/finding/estimate.md")
        self.assertTrue({"method:inside", "method:bad-layout", "method:hidden", "method:unapproved"}.isdisjoint(nodes))
        for path in (".", ".hidden", "Books/../Lantern", "Lantern/src", "linked/Method", "Books", "Books/Demo/Method"):
            with self.subTest(path=path):
                result = run_export(self.root, self.trusted, "--method", "method=Books/Demo/Method",
                                    "--writing", f"writing={path}")
                self.assertNotEqual(result.returncode, 0)

    def test_method_with_immediate_writing_child(self):
        fixture(self.root)
        evidence_fixture(self.root)
        base = self.root.parent
        (base / "Books").mkdir()
        (base / "Method").rename(base / "Books/Demo")
        method = base / "Books/Demo"
        (base / "Manuscript").rename(method / "Manuscript")
        (method / "Nearby/cards/book").mkdir(parents=True)
        (method / "Nearby/cards/book/ignored.md").write_text(
            '---\n{"id":"unapproved"}\n---\n', encoding="utf-8")
        (base / "literature-fingerprints.json").write_text(
            '{"survey":"v1"}', encoding="utf-8")
        options = (("--method", "method=Books/Demo", "--writing", "writing=Books/Demo/Manuscript"),
                   ("--writing", "writing=Books/Demo/Manuscript", "--method", "method=Books/Demo"))
        for order in options:
            with self.subTest(order=order):
                result = run_export(self.root, self.trusted, *order,
                                    "--fingerprints", "method=Books/Demo/fingerprints.json",
                                    "--fingerprints", "lit=literature-fingerprints.json")
                self.assertEqual(result.returncode, 0, result.stderr)
                data, shards = payload(self.root)
                nodes = {node["id"]: (i, node) for i, node in enumerate(data["evidence"])}
                self.assertEqual(nodes["method:estimate"][1]["path"],
                                 "Books/Demo/route/loan/finding/estimate.md")
                self.assertEqual(nodes["writing:chapter"][1]["path"],
                                 "Books/Demo/Manuscript/cards/book/chapter.md")
                self.assertNotIn("method:unapproved", nodes)
                self.assertNotIn("writing:unapproved", nodes)

                def links(key, direction):
                    index = nodes[key][0]
                    detail = json.loads((shards / f"evidence-{index}.json").read_bytes())
                    return {link["id"]: link["status"] for link in detail[direction]}

                self.assertEqual(links("writing:chapter", "links")["method:estimate"], "changed")
                self.assertEqual(links("method:estimate", "incoming")["writing:chapter"], "changed")
                self.assertEqual(links("method:estimate", "links")["lit:survey"], "current")
                self.assertEqual(links("lit:survey", "incoming")["method:estimate"], "current")
                self.assertEqual(nodes["method:duplicate"][1]["kind"], "ambiguous")

        for child in ("pool", "src", "route", "runs", "POOL", "Src", "ROUTE", "Runs"):
            (method / child).mkdir(exist_ok=True)
            with self.subTest(child=child):
                for order in (("--method", "method=Books/Demo", "--writing", f"writing=Books/Demo/{child}"),
                              ("--writing", f"writing=Books/Demo/{child}", "--method", "method=Books/Demo")):
                    self.assertNotEqual(run_export(self.root, self.trusted, *order).returncode, 0)
        for writing, method_path in (("Books", "Books/Demo"),
                                     ("Books/Demo/Manuscript", "Books/Demo/Manuscript"),
                                     ("Books/Demo", "Books/Demo/Manuscript")):
            with self.subTest(writing=writing, method=method_path):
                self.assertNotEqual(run_export(self.root, self.trusted, "--writing", f"writing={writing}",
                                                "--method", f"method={method_path}").returncode, 0)

    def test_evidence_import_rejects_path_escape_and_processes(self):
        fixture(self.root)
        evidence_fixture(self.root)
        self.assertNotEqual(run_export(self.root, self.trusted, "--writing", "writing=../Manuscript").returncode, 0)
        (self.root.parent / "alias").symlink_to(self.root.parent / "Method", target_is_directory=True)
        self.assertNotEqual(run_export(self.root, self.trusted, "--method", "method=alias").returncode, 0)
        with self.trusted.open("a", encoding="utf-8") as adapter:
            adapter.write("\nimport subprocess\nsubprocess.run(['must-not-run'])\n")
        result = run_export(self.root, self.trusted)
        self.assertIn("attempted network or process access", result.stderr)

    def run_ok(self):
        result = run_export(self.root, self.trusted)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.strip(), "Lantern.fuzukue-literature.json")
        self.assertEqual(result.stderr, "")
        return payload(self.root)

    def test_contract_conflict_gaps_and_reviews(self):
        fixture(self.root)
        before = {p.relative_to(self.root): p.read_bytes()
                  for p in self.root.rglob("*") if p.is_file() and not p.is_symlink()}
        index, shards = self.run_ok()
        self.assertEqual(index["version"], 1)
        self.assertEqual(index["title"], "灯台図書館")
        claim, gap = index["entries"][:2]
        self.assertEqual((claim["class"], claim["review"]), ("conflict", "stale"))
        self.assertEqual((gap["class"], gap["review"]), ("gap", "pass"))
        detail = json.loads((shards / "0/0.json").read_bytes())
        self.assertEqual(detail["body"], "雨の日の週末に利用が増える。\n")
        self.assertEqual(detail["card"], "pool/claims/reader.md")
        groups = detail["groups"]
        self.assertEqual(groups["supports"][0]["loc"], "p. 4")
        self.assertEqual(groups["supports"][0]["file"], "pool/records/reading.yaml")
        self.assertEqual(groups["supports"][0]["conditions"], "雨の日")
        self.assertEqual(groups["against"][0]["group_conditions"], "平日")
        self.assertEqual(groups["against"][0]["loc"], "")
        self.assertEqual(groups["null"][0]["id"], "counter")
        self.assertEqual(groups["context"], [{"id": "dangling", "missing": True}])
        support = groups["supports"][0]["source_info"]
        self.assertEqual((support["depth"], support["license"], support["terms_url"]),
                         ("primary", "CC0", "https://example.invalid/terms"))
        self.assertEqual(detail["searches"], [
            {"id": "search-cards", "date": "2025-03-10", "hits": "12", "screened": "8"}
        ])
        self.assertEqual(before, {p.relative_to(self.root): p.read_bytes()
                                  for p in self.root.rglob("*") if p.is_file() and not p.is_symlink()})

    def test_navigation_sidecars_use_authored_order_and_explicit_relationships(self):
        fixture(self.root)
        index, shards = self.run_ok()
        self.assertEqual([entry["id"] for entry in index["maps"]], ["overview", "loans", "topic"])
        graph = json.loads((shards / "maps-0.json").read_bytes())
        self.assertEqual(graph["generation"], index["generation"])
        self.assertEqual(graph["nodes"][0]["xy"], [20, 30])
        self.assertIsNone(graph["nodes"][2]["xy"])
        self.assertEqual(graph["regions"][0]["maps"], ["loans"])
        self.assertEqual(graph["edges"][0]["evidence"], ["survey", "counter"])
        self.assertEqual(graph["edges"][0]["status"], "stale")
        self.assertEqual(graph["edges"][1]["claims"], [])
        self.assertEqual(graph["edges"][1]["maps"], ["topic"])
        route = json.loads((shards / "routes-0.json").read_bytes())
        self.assertEqual([section["id"] for section in route["sections"]], ["z", "a"])
        self.assertEqual(route["sections"][0]["claims"], ["reader", "waiting"])
        self.assertEqual(route["sections"][0]["after"], "次は予約へ")
        self.assertEqual(index["facets"][0]["values"], ["記録簿", "メモ", "目録", "タグなし"])
        entries = {entry["id"]: entry for entry in index["entries"]}
        self.assertEqual(entries["reader"]["tags"], [[0, 0], [0, 1]])
        self.assertEqual(entries["waiting"]["tags"], [[0, 2]])
        self.assertEqual(entries["survey"]["tags"], [[0, 0]])
        self.assertEqual(entries["counter"]["tags"], [[0, 1]])
        self.assertEqual(entries["missing-source"]["tags"], [[0, 3]])
        self.assertEqual(json.loads((shards / "0/0.json").read_bytes())["groups"]["supports"][0]["id"], "survey")

    def test_subject_tags_do_not_spread_across_a_shared_source(self):
        fixture(self.root)
        config = self.root / "catalogue.toml"
        data = json.loads(config.read_text(encoding="utf-8").split("\n", 1)[1][2:])
        data["schema"] = {"subject": "branch"}
        data["items"].extend([
            {"id": "east", "src": "log"},
            {"id": "west", "src": "log"},
            {"id": "untagged", "src": "log"},
        ])
        data["claims"]["reader"].pop("supports")
        data["claims"]["reader"].pop("against")
        data["claims"]["reader"].pop("null")
        data["claims"]["reader"]["scope"] = {"branch": "east"}
        data["claims"]["reader"]["supports"] = ["survey"]
        data["claims"]["reader"]["against"] = ["counter"]
        data["claims"]["waiting"].pop("tags")
        data["claims"]["waiting"]["scope"] = {"branch": ["untagged"]}
        config.write_text("# fixture\n# " + json.dumps(data, ensure_ascii=False), encoding="utf-8")
        tags = self.root / "pool/tags.yaml"
        facets = json.loads(tags.read_text(encoding="utf-8"))
        facets["medium"]["values"].update({"east": "東", "west": "西"})
        facets["medium"]["items"].update({"east": "east", "west": "west"})
        tags.write_text(json.dumps(facets, ensure_ascii=False), encoding="utf-8")
        path = self.root / "pool/records/reading.yaml"
        records = json.loads(path.read_text(encoding="utf-8"))
        records[0]["about"] = {"branch": ["east"], "note": "東の調査"}
        records[1].pop("item")
        records[1]["about"] = {"branch": "west", "note": "西の調査"}
        records.append({"id": "untagged-branch", "src": "log", "about": {"branch": "untagged"}})
        records.append({"id": "no-branch", "src": "log", "about": "所属未記録"})
        path.write_text(json.dumps(records, ensure_ascii=False), encoding="utf-8")
        index, _ = self.run_ok()
        entries = {entry["id"]: entry for entry in index["entries"]}
        self.assertEqual(entries["survey"]["tags"], [[0, 3]])
        self.assertEqual(entries["counter"]["tags"], [[0, 4]])
        self.assertEqual(entries["reader"]["tags"], [[0, 3], [0, 4]])
        self.assertEqual(entries["waiting"]["tags"], [[0, 5]])
        self.assertEqual(entries["untagged-branch"]["tags"], [[0, 5]])
        self.assertEqual(entries["no-branch"]["tags"], [[0, 5]])

    def test_overview_flag_orders_arbitrary_map_ids(self):
        fixture(self.root)
        path = self.root / "diagram/maps.yaml"
        maps = json.loads(path.read_text(encoding="utf-8"))
        maps["topic"]["overview"] = False
        maps["wide-view"] = maps.pop("overview")
        maps["wide-view"]["overview"] = True
        maps["another-view"] = {"overview": True}
        maps["overview"] = {"overview": False}
        path.write_text(json.dumps(maps, ensure_ascii=False), encoding="utf-8")
        index, _ = self.run_ok()
        self.assertEqual([entry["id"] for entry in index["maps"]],
                         ["wide-view", "another-view", "loans", "topic", "overview"])

    def test_privacy_and_malicious_references(self):
        fixture(self.root)
        data, shards = self.run_ok()
        content = json.dumps(data) + "".join(p.read_text(encoding="utf-8") for p in shards.rglob("*.json"))
        for forbidden in ("omit-this-field", "Source notes unique", "Original loan log",
                          "outside.txt", "escape.txt", "view.html", str(self.root)):
            self.assertNotIn(forbidden, content)
        self.assertIn("originals/reading.txt", content)
        self.assertFalse((self.root / ".fuzukue-literature.json").exists())
        self.assertEqual((shards.stat().st_mode & 0o777), 0o700)

    def test_source_and_record_only_large_catalogue(self):
        fixture(self.root, claims=False, extra_records=2120)
        data, shards = self.run_ok()
        self.assertEqual(len(data["entries"]), 2125)
        self.assertEqual({entry["kind"] for entry in data["entries"]}, {"source", "record"})
        self.assertEqual(len([p for p in shards.iterdir() if p.is_dir()]), 22)
        self.assertEqual(len(list((shards / "0").iterdir())), 100)
        index = next(i for i, entry in enumerate(data["entries"]) if entry["id"] == "missing-source")
        detail = json.loads((shards / str(index // 100) / f"{index}.json").read_bytes())
        self.assertIsNone(detail["record"]["source_info"])

    def test_refresh_and_concurrent_source_change(self):
        fixture(self.root)
        first, old = self.run_ok()
        second, fresh = self.run_ok()
        self.assertNotEqual(first["generation"], second["generation"])
        self.assertTrue((old / "0/0.json").exists())
        self.assertTrue((fresh / "0/0.json").exists())
        cfg = self.root / "catalogue.toml"
        cfg.write_text(cfg.read_text(encoding="utf-8").replace('"mutate": false', '"mutate": true'), encoding="utf-8")
        failed = run_export(self.root)
        self.assertEqual(failed.returncode, 1)
        self.assertIn("changed during export", failed.stderr)
        self.assertEqual(payload(self.root)[0], second)

    def test_oversize_atomic_failure_and_destination_symlink(self):
        fixture(self.root)
        first, _ = self.run_ok()
        (self.root / "pool/claims/reader.md").write_text("x" * (512 * 1024 + 1), encoding="utf-8")
        self.assertEqual(run_export(self.root).returncode, 1)
        self.assertEqual(payload(self.root)[0], first)
        other = self.root.parent / "Other"
        fixture(other)
        destination = other.with_name(other.name + ".fuzukue-literature.json")
        destination.symlink_to(self.root.parent / "outside.txt")
        self.assertEqual(run_export(other).returncode, 1)
        self.assertEqual(destination.read_text(encoding="utf-8"), "Synthetic boundary sentinel\n")

    def test_generic_heading_structured_evidence_and_japanese_search(self):
        fixture(self.root)
        config = self.root / "catalogue.toml"
        data = json.loads(config.read_text(encoding="utf-8").split("\n", 1)[1][2:])
        data["claims"]["reader"].pop("title")
        data["claims"]["reader"].pop("conditions")
        data["claims"]["waiting"].pop("title")
        data["claims"]["reader"]["scope"] = {"region": "北部", "count": 0, "active": False,
                                                 "rules": ["雨天", {"age": 12}]}
        config.write_text("# fixture\n# " + json.dumps(data, ensure_ascii=False), encoding="utf-8")
        (self.root / "pool/claims/reader.md").write_text("# 主\n\n週末は巡回図書館の利用が増える。\n", encoding="utf-8")
        (self.root / "pool/claims/waiting.md").write_text("# 主\n\n予約待ちは長期化する。\n", encoding="utf-8")
        records = self.root / "pool/records/reading.yaml"
        items = json.loads(records.read_text(encoding="utf-8"))
        items[0].update(about={"outcome": "貸出増", "count": 0}, conditions={"rain": False},
                        comparisons=[{"group": "平日", "value": 12}], locator="p. 7")
        items[0].pop("loc")
        records.write_text(json.dumps(items, ensure_ascii=False), encoding="utf-8")
        index, shards = self.run_ok()
        claims = index["entries"][:2]
        self.assertEqual([entry["title"] for entry in claims],
                         ["週末は巡回図書館の利用が増える。", "予約待ちは長期化する。"])
        self.assertTrue(all("主" not in entry["title"] for entry in claims))
        detail = json.loads((shards / "0/0.json").read_bytes())
        self.assertIn("active: False", detail["conditions"])
        self.assertIn("count: 0", detail["conditions"])
        self.assertIn("age: 12", detail["conditions"])
        evidence = detail["groups"]["supports"][0]
        self.assertEqual(evidence["loc"], "p. 7")
        self.assertIn("貸出増", evidence["about"])
        self.assertIn("rain: False", evidence["conditions"])
        self.assertIn("平日", evidence["comparisons"])
        record = next(entry for entry in index["entries"] if entry["id"] == "survey")
        self.assertIn("貸出増", record["title"])

    def test_snapshot_includes_all_authoritative_folders(self):
        fixture(self.root)
        spec = importlib.util.spec_from_file_location("exporter", EXPORTER)
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        for name in ("search/query.yaml", "pool/reviews.yaml", "pool/anchors.yml",
                     "coverage/status.md", "diagram/maps.yaml", "route/main/route.yaml", "pool/tags.yaml"):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("first\n", encoding="utf-8")
            first = module.snapshot(self.root)
            path.write_text("second\n", encoding="utf-8")
            self.assertNotEqual(first, module.snapshot(self.root), name)

    def test_canonical_depth_and_structured_search_values(self):
        fixture(self.root)
        with self.trusted.open("a", encoding="utf-8") as handle:
            handle.write("\nProject.depth = lambda self, sid: 'canonical-' + sid\n")
            handle.write("_old_init = Project.__init__\n")
            handle.write("def _init(self, root):\n")
            handle.write("    _old_init(self, root)\n")
            handle.write("    self.searches['search-cards']['hits'] = {'total': 0, 'reviewed': False}\n")
            handle.write("Project.__init__ = _init\n")
        _, shards = self.run_ok()
        claim = json.loads((shards / "0/0.json").read_bytes())
        self.assertEqual(claim["groups"]["supports"][0]["source_info"]["depth"], "canonical-log")
        self.assertEqual(claim["searches"][0]["hits"], "reviewed: False; total: 0")
        source = json.loads((shards / "0/2.json").read_bytes())
        self.assertEqual(source["source_info"]["depth"], "canonical-log")

    def test_ten_thousand_structured_records_fit_manifest(self):
        fixture(self.root, claims=False, extra_records=9997)
        with self.trusted.open("a", encoding="utf-8") as adapter:
            adapter.write("\nProject.deps = lambda self, key: []\n")
        path = self.root / "pool/records/reading.yaml"
        records = json.loads(path.read_text(encoding="utf-8"))
        for record in records:
            record["about"] = {
                "調査名": f"移動図書館利用記録 {record['id']}",
                "対象": "巡回地区の児童と保護者、窓口で登録した一般利用者",
                "指標": "月別の貸出件数と予約受付から受け取りまでの日数",
            }
            record["conditions"] = {"天候": "雨", "除外": 0}
        path.write_text(json.dumps(records, ensure_ascii=False), encoding="utf-8")
        index, shards = self.run_ok()
        self.assertEqual(len(index["entries"]), 10002)
        local_nodes = [node for node in index["evidence"] if "entry" in node]
        self.assertEqual(len(local_nodes), 10002)
        self.assertEqual(len({entry["title"] for entry in index["entries"]}), 10002)
        self.assertTrue(all("title" not in node for node in local_nodes))
        self.assertLessEqual(len(self.root.with_name(self.root.name + ".fuzukue-literature.json").read_bytes()),
                             4 * 1024 * 1024)
        self.assertLessEqual(max(p.stat().st_size for p in shards.rglob("*.json")), 512 * 1024)
        ordinal, node = next((i, node) for i, node in enumerate(index["evidence"]) if node["id"] == "lit:entry-0000")
        detail = json.loads((shards / f"evidence-{ordinal}.json").read_bytes())
        self.assertEqual(detail["links"], [{"id": "lit:log", "status": "unanchored"}])
        for node in local_nodes:
            node["title"] = index["entries"][node["entry"]]["title"]
        self.assertGreater(len(json.dumps(index, ensure_ascii=False, separators=(",", ":")).encode()), 4 * 1024 * 1024)


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--shot-fixture":
        root = Path(sys.argv[2])
        fixture(root)
        evidence_fixture(root)
        result = run_export(root, FIXTURE, *IMPORT_OPTIONS)
        if result.returncode:
            raise SystemExit(result.stderr)
    else:
        unittest.main()
