#!/usr/bin/env python3
"""Build a local Fuzukue index using an explicitly trusted lit.py."""
import argparse
from collections.abc import Mapping
from contextlib import redirect_stderr, redirect_stdout
from datetime import date
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import sys
import tempfile
from urllib.parse import urlsplit
from uuid import uuid4

SUFFIX = ".fuzukue-literature.json"
CATALOG_LIMIT = 4 * 1024 * 1024
DETAIL_LIMIT = 512 * 1024
ENTRY_LIMIT = 20_000
BUCKET = 100
GROUPS = ("supports", "against", "null", "context")
CLASSES = {"common", "conditional", "conflict", "single", "gap"}
REVIEWS = {"pass", "findings", "stale"}
ORIGINAL_EXTS = {".pdf", ".txt", ".md", ".png", ".jpg", ".jpeg", ".gif", ".webp"}


class ExportError(Exception):
    pass


def relative(value):
    return isinstance(value, str) and len(value.encode()) <= 1024 and all(
        part and not part.startswith(".") and not part.endswith((" ", "."))
        and not any(char in '\\:?#%<>"|*' or ord(char) < 32 for char in part)
        for part in value.split("/")
    )


def local_path(root, value, extensions):
    if relative(value) and Path(value).suffix.lower() in extensions:
        path = root / value
        try:
            if path.resolve(strict=True) == path and path.is_file():
                return value
        except (OSError, RuntimeError):
            pass
    return None


def card_path(root, card, folder):
    try:
        name = (root / card.path).relative_to(root).as_posix()
    except ValueError:
        return None
    return local_path(root, name, {".md"}) if name.startswith(folder + "/") else None


def utf8_prefix(value, limit):
    return value.encode("utf-8")[:limit].decode("utf-8", "ignore")


def label(value, limit=DETAIL_LIMIT):
    if isinstance(value, date):
        value = value.isoformat()
    if isinstance(value, Mapping):
        value = "; ".join(f"{key}: {label(item, limit)}" for key, item in
                          sorted(((key, item) for key, item in value.items() if isinstance(key, str)))
                          if label(item, limit))
    elif isinstance(value, (list, tuple)):
        value = " / ".join(filter(None, (label(item, limit) for item in value)))
    elif isinstance(value, bool):
        value = str(value)
    elif isinstance(value, (int, float)):
        value = str(value)
    if not isinstance(value, str):
        return ""
    value = value.replace("\x00", "")
    if len(value.encode("utf-8")) > limit:
        raise ExportError("A display field exceeds its byte limit")
    return value


def mapping(value):
    return dict(value) if isinstance(value, Mapping) else {}


def keyed(value):
    if isinstance(value, (list, tuple)):
        return {item["id"]: item for item in value if isinstance(item, Mapping) and "id" in item}
    return mapping(value)


def identifier(value):
    if not isinstance(value, str) or not value or len(value.encode()) > 256 or any(
        ord(char) < 32 for char in value
    ):
        raise ExportError("An entry has an invalid identifier")
    return value


def field(data, *keys):
    return next((text for key in keys if (text := label(data.get(key)))), "")


def terms_url(value):
    text = label(value)
    try:
        url = urlsplit(text)
        if url.scheme in ("http", "https") and url.hostname and not (
            url.username or url.password or url.query or url.fragment
        ) and not any(char.isspace() or ord(char) < 32 for char in text):
            return text
    except ValueError:
        pass
    return ""


def source_info(root, sid, card, closure=None, project=None):
    fm = mapping(card.fm) if card is not None else {}
    extra = mapping(closure)
    originals = []
    for key in ("originals", "original", "local", "local_path", "pdf"):
        values = fm.get(key, ())
        if isinstance(values, str):
            values = [values]
        for value in values if isinstance(values, (list, tuple)) else ():
            if (path := local_path(root, value, ORIGINAL_EXTS)) and path not in originals:
                originals.append(path)
    if len(originals) > 32:
        raise ExportError("A source has more than 32 local originals")
    canonical_depth = None
    if project is not None and callable(getattr(project, "depth", None)):
        canonical_depth = project.depth(sid)
    return {
        "id": sid, "title": field(fm, "title", "name") or sid,
        "card": card_path(root, card, "src") if card is not None else None,
        "originals": originals,
        "depth": label(canonical_depth) or field(extra, "depth") or field(fm, "depth"),
        "license": field(extra, "license") or field(fm, "license"),
        "terms_url": terms_url(extra.get("terms_url") or fm.get("terms_url")),
    }


def record_info(root, rid, record, sources, record_files):
    if record is None:
        return {"id": rid, "missing": True}
    sid = field(record, "src")
    record_file = record_files.get(rid)
    try:
        path = (root / record_file).relative_to(root).as_posix() if record_file else ""
    except (TypeError, ValueError):
        path = ""
    return {
        "id": rid, "source": sid, "source_info": sources.get(sid),
        "file": local_path(root, path, {".yaml", ".yml"}) if path.startswith("pool/records/") else None,
        "loc": field(record, "loc", "locator"), "about": field(record, "about"),
        "direction": field(record, "direction"),
        "conditions": field(record, "conditions", "condition"),
        "comparisons": field(record, "comparisons", "comparison"),
    }


def references(value):
    if isinstance(value, Mapping):
        value = [value] if "id" in value or "record" in value else list(value)
    if isinstance(value, str):
        value = [value]
    for item in value if isinstance(value, (list, tuple)) else ():
        entry = mapping(item)
        rid = entry.get("id", entry.get("record")) if entry else item
        if isinstance(rid, str) and rid:
            yield identifier(rid), field(entry, "conditions", "condition")


def markdown_body(path):
    with path.open("rb") as handle:
        raw = handle.read(DETAIL_LIMIT + 1)
    if len(raw) > DETAIL_LIMIT:
        raise ExportError("A claim card exceeds the detail size limit")
    text = raw.decode("utf-8-sig")
    lines = text.splitlines(keepends=True)
    if lines and lines[0].strip() == "---":
        end = next((i for i, line in enumerate(lines[1:], 1) if line.strip() in ("---", "...")), None)
        if end is not None:
            return "".join(lines[end + 1:])
    return text


def prose_title(body):
    """Choose a descriptive heading, or the first prose in a generic section."""
    generic = {"主", "本文", "概要", "内容", "claim", "statement"}
    in_fence = False
    for raw in body.splitlines():
        line = raw.strip()
        if line.startswith(("```", "~~~")):
            in_fence = not in_fence
            continue
        if in_fence or not line or line.startswith((">", "|", "<!--")):
            continue
        heading = re.match(r"^#{1,6}\s+(.+?)\s*#*\s*$", line)
        if heading:
            candidate = heading.group(1).strip()
            if candidate.lower() not in generic and len(candidate) > 1:
                return utf8_prefix(label(candidate), 512)
            continue
        if line.startswith(("- ", "* ")) or re.match(r"^\d+[.)]\s", line):
            continue
        prose = re.sub(r"\[([^]]+)\]\([^)]*\)", r"\1", line)
        prose = re.sub(r"[*_`]+", "", prose).strip()
        if prose:
            return utf8_prefix(label(prose), 512)
    return ""


def summary_search(*parts):
    seen = set()
    words = []
    for part in parts:
        value = utf8_prefix(label(part), 512)
        if value and value not in seen:
            seen.add(value)
            words.append(value)
    return utf8_prefix(" ".join(words), 192)


def index_entries(lit, project, root, tags):
    records = keyed(project.records)
    record_files = mapping(project.record_file)
    searches = keyed(project.searches)
    sources = {identifier(sid): source_info(root, sid, card, project=project)
               for sid, card in project.sources.items()}
    claims = project.claims
    reviews = mapping(lit.review_state(project)) if claims else {}
    for cid, card in sorted(claims.items()):
        cid = identifier(cid)
        fm = mapping(card.fm)
        classification = lit.classify(project, card.fm)
        if classification not in CLASSES:
            raise ExportError("Unknown claim classification")
        review = reviews.get(cid)
        if review in ("unread", "unreviewed"):
            review = None
        if review is not None and review not in REVIEWS:
            raise ExportError("Unknown review state")
        closure = mapping(lit.closure(project, cid))
        closure_records = keyed(closure.get("records"))
        closure_sources = {
            sid: source_info(root, identifier(sid), project.sources.get(sid), info, project)
            for sid, info in keyed(closure.get("sources")).items()
        }
        groups = {}
        for name in GROUPS:
            groups[name] = []
            for rid, condition in references(fm.get(name)):
                record = records.get(rid)
                extra = mapping(closure_records.get(rid))
                merged = mapping(record) | extra if record is not None else None
                if merged is not None and extra.get("conditions") is not None and record.get("conditions") is not None:
                    merged["conditions"] = [record["conditions"], extra["conditions"]]
                sid = field(merged or {}, "src")
                selected_sources = closure_sources if sid in closure_sources else sources
                evidence = record_info(root, rid, merged, selected_sources, record_files)
                if condition:
                    evidence["group_conditions"] = condition
                groups[name].append(evidence)
        search_details = []
        search_closure = closure.get("searches")
        found_searches = keyed(search_closure)
        if isinstance(search_closure, (list, tuple)):
            found_searches = {sid: {} for sid in search_closure if isinstance(sid, str)} | found_searches
        for sid, info in found_searches.items():
            original = searches.get(sid)
            data = mapping(original.fm if hasattr(original, "fm") else original) | mapping(info)
            search_details.append({
                "id": identifier(sid), "date": field(data, "date", "searched_at"),
                "hits": field(data, "hits"), "screened": field(data, "screened"),
            })
        path = card_path(root, card, "pool/claims")
        body = markdown_body(root / path) if path else ""
        title = field(fm, "title", "claim", "statement") or prose_title(body) or field(fm, "scope") or cid
        conditions = field(fm, "conditions", "condition", "scope")
        keywords = summary_search(conditions, field(fm, "tags", "keywords"),
            *(item["id"] for group in groups.values() for item in group),
            *(item.get("source", "") for group in groups.values() for item in group))
        yield {"id": cid, "kind": "claim", "title": title, "class": classification,
               "review": review, "search": keywords,
               "tags": tags.tags(fm, related=[
                   mapping(records.get(item["id"])) for group in groups.values() for item in group
               ])}, {
            "id": cid, "card": path, "body": body,
            "conditions": conditions, "groups": groups, "searches": search_details,
        }
    for sid, info in sorted(sources.items()):
        yield {"id": sid, "kind": "source", "title": utf8_prefix(info["title"], 512),
               "search": summary_search(field(mapping(project.sources[sid].fm), "tags", "keywords", "author")),
               "tags": tags.tags(mapping(project.sources[sid].fm), source=sid)}, {
            "id": sid, "source_info": info,
        }
    for rid, record in sorted(records.items()):
        rid = identifier(rid)
        info = record_info(root, rid, mapping(record), sources, record_files)
        yield {"id": rid, "kind": "record", "title": utf8_prefix(info["about"], 512) or rid,
               "search": summary_search(*(info[key] for key in ("source", "loc", "direction", "conditions"))),
               "tags": tags.tags(mapping(record), source=info["source"])}, {
            "id": rid, "record": info,
        }


def snapshot(root):
    """Fingerprint authoritative text inputs across the export."""
    paths = set(root.glob("*.toml"))
    for folder, patterns in (
        ("src", ("*.md",)), ("pool/claims", ("*.md",)),
        ("pool/records", ("*.yaml", "*.yml")), ("pool/searches", ("*.yaml", "*.yml", "*.md")),
        ("searches", ("*.yaml", "*.yml", "*.md")),
        ("search", ("*.yaml", "*.yml")), ("pool", ("*.yaml", "*.yml")),
        ("coverage", ("*.yaml", "*.yml", "*.md")),
        ("route", ("*.yaml", "*.yml", "*.md")), ("diagram", ("*.yaml", "*.yml", "*.md")),
        ("diagrams", ("*.yaml", "*.yml", "*.md")), ("maps", ("*.yaml", "*.yml", "*.md")),
        ("map", ("*.yaml", "*.yml", "*.md")), ("items", ("*.yaml", "*.yml", "*.md")),
        ("item", ("*.yaml", "*.yml", "*.md")),
    ):
        parent = root / folder
        if parent.resolve() == parent:
            for pattern in patterns:
                paths.update(parent.rglob(pattern))
    state = {}
    for path in sorted(paths):
        if path.resolve() != path or not path.is_file():
            continue
        with path.open("rb") as handle:
            digest = hashlib.sha256()
            for chunk in iter(lambda: handle.read(65536), b""):
                digest.update(chunk)
        stat = path.stat()
        state[path.relative_to(root)] = (digest.digest(), stat.st_mtime_ns, stat.st_ino)
    return state


def load_trusted(path):
    spec = importlib.util.spec_from_file_location("_fuzukue_literature_export", path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    old = sys.dont_write_bytecode
    try:
        sys.dont_write_bytecode = True
        # Compile the selected source directly.
        exec(compile(path.read_bytes(), str(path), "exec"), module.__dict__)
        return module
    finally:
        sys.dont_write_bytecode = old
        sys.modules.pop(spec.name, None)


def write_json(path, data, limit):
    raw = json.dumps(data, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()
    if len(raw) > limit:
        raise ExportError(f"{path.name} exceeds the {limit}-byte index size limit")
    with path.open("xb") as handle:
        os.fchmod(handle.fileno(), 0o600)
        handle.write(raw)


def offline_adapter(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn", "os.fork",
                         "os.posix_spawn", "os.system", "os.startfile", "pty.spawn")):
        raise ExportError("The trusted adapter attempted network or process access")


def export(root, trusted, imports=(), fingerprints=(), namespace="lit"):
    root = root.resolve(strict=True)
    trusted = trusted.resolve(strict=True)
    if not root.is_dir() or not relative(root.name) or trusted.suffix != ".py" or not trusted.is_file():
        raise ExportError("Choose a project directory and an explicit trusted Python file")
    manifest = root.with_name(root.name + SUFFIX)
    if manifest.exists() or manifest.is_symlink():
        if manifest.is_symlink() or not manifest.is_file() or manifest.stat().st_size > CATALOG_LIMIT:
            raise ExportError("The manifest destination is occupied")
        try:
            previous = json.loads(manifest.read_bytes())
        except (ValueError, UnicodeError) as error:
            raise ExportError("The manifest destination is occupied") from error
        if not isinstance(previous, dict) or previous.get("format") != "fuzukue-literature":
            raise ExportError("The manifest destination is occupied")

    before = snapshot(root)
    adapter_digest = hashlib.sha256(trusted.read_bytes()).digest()
    lit = load_trusted(trusted)
    evidence = load_trusted(Path(__file__).with_name("literature_evidence.py"))
    yaml = getattr(lit, "yaml", None)

    def parse_header(text):
        try:
            return json.loads(text, object_pairs_hook=evidence.json_object)
        except json.JSONDecodeError:
            if yaml is None or not hasattr(yaml, "SafeLoader"):
                raise ExportError("YAML cards require a trusted adapter exposing PyYAML")

            class UniqueKeysLoader(yaml.SafeLoader):
                def construct_mapping(self, node, deep=False):
                    self.flatten_mapping(node)
                    pairs = self.construct_pairs(node, deep=deep)
                    return evidence.json_object(pairs)

            return yaml.load(text, Loader=UniqueKeysLoader)

    def external_inputs():
        return evidence.inputs(root.parent, root, imports, fingerprints, parse_header, relative)

    imported, prints = external_inputs()
    evidence.guard_fingerprint(lit.Project, prints)
    project = lit.Project(root)
    navigation = load_trusted(Path(__file__).with_name("literature_navigation.py"))
    raw_tags = getattr(project, "tags", None)
    if raw_tags is None and (path := local_path(root, "pool/tags.yaml", {".yaml"})):
        parser = getattr(getattr(lit, "yaml", None), "safe_load", None)
        raw_tags = (parser or json.loads)((root / path).read_text(encoding="utf-8"))
    tags = navigation.Tags(project, field, raw_tags)
    maps, routes = navigation.documents(project, field)
    generation = uuid4().hex
    staging = Path(tempfile.mkdtemp(prefix=".literature-", dir=root.parent))
    published = root.with_name(f"{root.name}.literature-{generation}")
    try:
        detail_folder = staging / "details"
        detail_folder.mkdir(mode=0o700)
        entries = []
        for index, (summary, detail) in enumerate(index_entries(lit, project, root, tags)):
            if index + len(maps) + len(routes) >= ENTRY_LIMIT:
                raise ExportError("The catalogue exceeds the entry limit")
            if len(summary["title"].encode()) > 2048 or len(summary["search"].encode()) > 3072:
                raise ExportError("A search title or summary exceeds the client byte limit")
            bucket = detail_folder / str(index // BUCKET)
            if index % BUCKET == 0:
                bucket.mkdir(mode=0o700)
            detail["kind"] = summary["kind"]
            write_json(bucket / f"{index}.json", detail, DETAIL_LIMIT)
            if not summary["tags"]:
                del summary["tags"]
            entries.append(summary)
        navigation_fields = {"facets": tags.facets}
        for kind, documents in (("maps", maps), ("routes", routes)):
            if len(documents) > ENTRY_LIMIT:
                raise ExportError("Too many navigation documents")
            navigation_fields[kind] = []
            for index, (did, title, document) in enumerate(documents):
                write_json(detail_folder / f"{kind}-{index}.json", {
                    "id": did, "generation": generation, **document,
                }, DETAIL_LIMIT)
                navigation_fields[kind].append({"id": did, "title": title})
        if imports or fingerprints or callable(getattr(project, "deps", None)):
            nodes, links = evidence.graph(
                project, namespace, entries, routes, imported, prints, navigation.ids, keyed(project.searches)
            )
            for ordinal, node in enumerate(nodes):
                write_json(detail_folder / f"evidence-{ordinal}.json", {
                    "id": node["id"], "generation": generation, **links[node["id"]],
                }, DETAIL_LIMIT)
            navigation_fields["evidence"] = nodes
        write_json(staging / "manifest.json", {
            "format": "fuzukue-literature", "version": 1, "generation": generation,
            "title": field(mapping(mapping(project.cfg).get("project")), "title") or root.name,
            "entries": entries, **navigation_fields,
        }, CATALOG_LIMIT)
        if (snapshot(root) != before or external_inputs() != (imported, prints)
                or hashlib.sha256(trusted.read_bytes()).digest() != adapter_digest):
            raise ExportError("Authoritative files changed during export; retry")
        detail_folder.rename(published)
        try:
            os.replace(staging / "manifest.json", manifest)
        except OSError:
            shutil.rmtree(published)
            raise
    finally:
        shutil.rmtree(staging)
    return manifest.name


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--project-root", type=Path, required=True)
    parser.add_argument("--trusted-lit", type=Path, required=True)
    parser.add_argument("--literature-namespace", default="lit")
    parser.add_argument("--writing", action="append", default=[], metavar="NS=SIBLING")
    parser.add_argument("--method", action="append", default=[], metavar="NS=SIBLING")
    parser.add_argument("--fingerprints", action="append", default=[], metavar="NS=RELATIVE_JSON")
    args = parser.parse_args()
    imports = [("writing", spec) for spec in args.writing] + [("method", spec) for spec in args.method]
    sys.addaudithook(offline_adapter)
    try:
        with open(os.devnull, "w") as quiet, redirect_stdout(quiet), redirect_stderr(quiet):
            name = export(args.project_root, args.trusted_lit, imports, args.fingerprints, args.literature_namespace)
        print(name)
    except ExportError as error:
        parser.exit(1, f"Literature export failed: {error}\n")
    except Exception:
        parser.exit(1, "Literature export failed: check the trusted module, input and output permissions.\n")


if __name__ == "__main__":
    main()
