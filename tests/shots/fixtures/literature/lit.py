"""Trusted synthetic adapter for the fictional Lantern Library."""
import json
from datetime import date


class Card:
    def __init__(self, path, fields, kind):
        self.path, self.fm, self.kind = path, fields, kind

    def get(self, key, default=None):
        return self.fm.get(key, default)


class Project:
    def __init__(self, root):
        data = json.loads((root / "catalogue.toml").read_text(encoding="utf-8").split("\n", 1)[1][2:])
        self.cfg = {"project": {"title": "灯台図書館"}, "internal_token": "omit-this-field"}
        self.schema = data.get("schema", {})
        self.sources = {sid: Card(root / item["path"], item, "source") for sid, item in data["sources"].items()}
        self.claims = {cid: Card(root / item["path"], item, "claim") for cid, item in data["claims"].items()}
        record_file = root / "pool/records/reading.yaml"
        records = json.loads(record_file.read_text(encoding="utf-8"))
        self.records = {record["id"]: record for record in records}
        self.record_file = {rid: record_file for rid in self.records}
        self.searches = {"search-cards": {"date": date(2025, 3, 10), "hits": 12, "screened": 8}}
        self.diagrams = json.loads((root / "diagram/maps.yaml").read_text(encoding="utf-8"))
        self.routes = {
            path.parent.name: json.loads(path.read_text(encoding="utf-8"))
            for path in sorted(root.glob("route/*/route.yaml"))
        }
        self.items = data.get("items", [])
        self.sections = self.points = {}
        self.data = data
        self.root = root


def classify(project, fm):
    return fm["class"]


def review_state(project):
    return {cid: card.get("review") for cid, card in project.claims.items()}


def closure(project, cid):
    if project.data.get("mutate"):
        (project.root / "pool/claims/reader.md").write_text("Concurrent edit\n", encoding="utf-8")
    return {
        "records": [{"id": "survey", "conditions": "雨の日"}],
        "sources": [{"id": "log", "depth": "primary", "license": "CC0",
                     "terms_url": "https://example.invalid/terms"}],
        "searches": ["search-cards"],
    }
