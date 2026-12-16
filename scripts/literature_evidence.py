"""Bounded, offline projection of explicit cross-corpus references."""
from collections import Counter, defaultdict, deque
from collections.abc import Iterable, Mapping
from itertools import islice
import json
import os
from pathlib import Path
import re

NAMESPACE = re.compile(r"[A-Za-z][A-Za-z0-9_-]{0,47}\Z")
TOKEN = re.compile(r"[^\s:/\\\x00-\x1f\x7f]+\Z")
MAX_CARDS = 20_000
MAX_INPUT = 512 * 1024


def token(value):
    return isinstance(value, str) and len(value.encode()) <= 200 and TOKEN.fullmatch(value)


def qualified(value):
    if not isinstance(value, str):
        return False
    ns, sep, key = value.partition(":")
    return bool(sep and NAMESPACE.fullmatch(ns) and token(key))


def object_fields(value):
    value = getattr(value, "fm", value)
    return value if isinstance(value, Mapping) else {}


def fingerprint(value):
    if isinstance(value, Mapping):
        value = value.get("fingerprint")
    return value if isinstance(value, str) and token(value) else None


def json_object(pairs):
    counts = Counter(key for key, _ in pairs)
    if any(count > 1 for count in counts.values()):
        raise ValueError("Duplicate JSON metadata key")
    return dict(pairs)


def read_json(path):
    with path.open("rb") as handle:
        raw = handle.read(MAX_INPUT + 1)
    if len(raw) > MAX_INPUT:
        raise ValueError("Evidence input exceeds the byte limit")
    return json.loads(raw, object_pairs_hook=json_object)


def metadata(path, parser):
    with path.open("rb") as handle:
        if handle.readline(8).decode("utf-8-sig").strip() != "---":
            return {}
        raw = bytearray()
        while len(raw) < MAX_INPUT:
            line = handle.readline(MAX_INPUT - len(raw) + 1)
            if line.strip() in (b"---", b"..."):
                return object_fields(parser(raw.decode("utf-8")))
            if not line:
                break
            raw.extend(line)
    raise ValueError("Incomplete or oversized card front matter")


def inputs(base, project, specs, fingerprint_specs, parser, relative):
    def scoped(value):
        if not relative(value):
            raise ValueError("Choose a scoped relative evidence input")
        path = base / value
        if path.resolve(strict=True) != path:
            raise ValueError("Evidence inputs may not traverse symlinks")
        return path

    imports = []
    prints = {}
    metadata_bytes = 0
    for spec in fingerprint_specs:
        ns, _, value = spec.partition("=")
        if not NAMESPACE.fullmatch(ns) or ns in prints:
            raise ValueError("Use one fingerprint file per namespace")
        path = scoped(value)
        if path.suffix != ".json" or not path.is_file():
            raise ValueError("Choose a fingerprint JSON file")
        data = read_json(path)
        if not isinstance(data, dict) or any(not token(k) or not isinstance(v, str) or not fingerprint(v) for k, v in data.items()):
            raise ValueError("Expected a JSON object of ID to fingerprint")
        prints[ns] = data

    seen = set()
    roots = []
    def directory_id(path):
        info = path.stat()
        return info.st_dev, info.st_ino

    # Compare identities as well as paths so case aliases cannot change the result.
    project_id = directory_id(project)
    project_ancestors = {directory_id(parent) for parent in project.parents if base in parent.parents}
    for kind, spec in specs:
        ns, _, value = spec.partition("=")
        if not NAMESPACE.fullmatch(ns) or ns in seen:
            raise ValueError("Choose one corpus directory per namespace")
        seen.add(ns)
        root = scoped(value)
        if not root.is_dir():
            raise ValueError("Choose a corpus directory")
        root_id = directory_id(root)
        ancestors = {directory_id(parent) for parent in root.parents if base in parent.parents}
        if root_id == project_id or root_id in project_ancestors or project_id in ancestors:
            raise ValueError("Choose non-overlapping corpus directories")
        roots.append((ns, kind, root, root_id, ancestors))

    for index, (_, kind, root, root_id, ancestors) in enumerate(roots):
        for _, other_kind, other, other_id, other_ancestors in roots[:index]:
            if root_id == other_id:
                raise ValueError("Choose non-overlapping corpus directories")
            if root_id not in other_ancestors and other_id not in ancestors:
                continue
            method, writing = ((root, other) if kind == "method" else (other, root))
            allowed = (kind != other_kind and {kind, other_kind} == {"method", "writing"}
                       and directory_id(writing.parent) == directory_id(method)
                       and writing.name.casefold() not in {"pool", "src", "route", "runs"})
            if not allowed:
                raise ValueError("Choose non-overlapping corpus directories")

    for ns, kind, root, _, _ in roots:
        paths = []
        visited = 0
        for scope in (("cards",) if kind == "writing" else ("pool", "src", "route")):
            parent = root / scope
            if parent.resolve() != parent:
                continue
            for folder, dirs, files in os.walk(parent, followlinks=False):
                visited += 1 + len(dirs) + len(files)
                if visited > MAX_CARDS * 4:
                    raise ValueError("Too many evidence input paths")
                folder = Path(folder)
                if folder.resolve() != folder:
                    dirs.clear()
                    continue
                dirs[:] = [name for name in dirs if relative(name)]
                depth = len(folder.relative_to(root).parts)
                if scope != "pool" and depth >= {"cards": 2, "src": 1, "route": 3}[scope]:
                    dirs.clear()
                if ((scope == "cards" and depth != 2) or
                    (scope == "route" and (depth != 3 or folder.name not in {"card", "map", "finding"}))):
                    continue
                for name in files:
                    path = folder / name
                    rel = path.relative_to(base).as_posix()
                    if path.suffix == ".md" and relative(rel) and path.resolve() == path and path.is_file():
                        paths.append((rel, path))
        for rel, path in sorted(paths):
            fm = metadata(path, parser)
            if token(fm.get("id")):
                fm = {key: fm[key] for key in (
                    "id", "title", "label", "evidence", "evidence_anchors", "anchors",
                    "requires", "realizes", "shows", "produced_by", "references",
                ) if key in fm}
                metadata_bytes += len(json.dumps(fm, default=str).encode())
                if metadata_bytes > 16 * 1024 * 1024:
                    raise ValueError("Evidence metadata exceeds the aggregate byte limit")
                imports.append((ns, kind, rel, fm))
                if len(imports) > MAX_CARDS:
                    raise ValueError("Too many evidence cards")
    return imports, prints


def guard_fingerprint(project_type, prints):
    original = getattr(project_type, "fingerprint", None)
    if not callable(original):
        return

    def local_or_supplied(self, key, *args, **kwargs):
        if isinstance(key, str) and ":" in key:
            ns, _, card = key.partition(":")
            return prints.get(ns, {}).get(card)
        if token(key):
            return original(self, key, *args, **kwargs)
        return None

    project_type.fingerprint = local_or_supplied


def graph(project, namespace, entries, routes, imports, prints, ids, searches):
    if not NAMESPACE.fullmatch(namespace) or any(row[0] == namespace for row in imports):
        raise ValueError("The literature namespace must be distinct")
    buckets = defaultdict(list)

    def add(ns, key, title, kind, refs, anchors=None, **location):
        if token(key):
            title = title if isinstance(title, str) and len(title.encode()) <= 512 else key
            # Imported labels are metadata. Paths are emitted only in the scoped location.
            if any(part.startswith(("/", "~", "\\")) or ":\\" in part or ":/" in part
                   for part in title.split()) or any(ord(c) < 32 for c in title):
                title = key
            buckets[f"{ns}:{key}"].append((
                {"title": title or key, "kind": kind, **location}, refs, object_fields(anchors),
            ))

    def deps(value, ns=None, *keys):
        for key in ids(value, *keys):
            if qualified(key):
                yield key
            elif ns and token(key):
                yield f"{ns}:{key}"
            elif ns is None:
                yield key if token(key) else "(invalid reference)"

    project_anchors = object_fields(getattr(project, "anchors", {}))
    get_deps = getattr(project, "deps", None)
    get_fingerprint = getattr(project, "fingerprint", None)

    def local_deps(key):
        if not callable(get_deps) or not token(key):
            return []
        try:
            dependencies = get_deps(key)
        except KeyError:
            return []
        if isinstance(dependencies, (set, frozenset)):
            dependencies = sorted(dep for dep in dependencies if isinstance(dep, str))
        elif isinstance(dependencies, Mapping) and "id" not in dependencies:
            dependencies = list(dependencies)
        elif isinstance(dependencies, Iterable) and not isinstance(dependencies, (str, Mapping)):
            dependencies = list(islice(dependencies, MAX_CARDS + 1))
        if isinstance(dependencies, list) and len(dependencies) > MAX_CARDS:
            raise ValueError("Too many dependencies for one evidence entry")
        return list(deps(dependencies, namespace))

    for ordinal, entry in enumerate(entries):
        key, kind = entry["id"], entry["kind"]
        fm = object_fields(getattr(project, kind + "s").get(key))
        refs = list(deps(fm.get("ext")))
        if kind != "source":
            refs.extend(local_deps(key))
        for field in ("supports", "against", "null", "context") if kind == "claim" else ("src",) if kind == "record" else ():
            refs.extend(deps(fm.get(field), namespace, "record", "source"))
        add(namespace, key, entry["title"], kind, refs, project_anchors.get(key),
            entry=ordinal, **({"review": entry.get("review") or "unread"} if kind == "claim" else {}))

    for kind, objects in (("section", getattr(project, "sections", {})),
                          ("point", getattr(project, "points", {}))):
        pairs = ((object_fields(raw).get("id"), raw) for raw in objects) if isinstance(
            objects, (list, tuple)
        ) else object_fields(objects).items()
        for key, raw in pairs:
            fm = object_fields(raw)
            refs = list(deps(fm.get("ext"))) + local_deps(key)
            for field in ("items", "claims", "evidence", "points", "sections", "records"):
                refs.extend(deps(fm.get(field), namespace, "claim", "card", "record", "point", "section"))
            add(namespace, key, fm.get("title", fm.get("label")), kind, refs, project_anchors.get(key))

    for route, _title, payload in routes:
        for section in payload["sections"]:
            key = section["id"]
            if not token(key):
                continue
            add(namespace, f"{route}.{key}", section["title"] or key, "section",
                list(deps(section["claims"], namespace)), project_anchors.get(f"{route}/{key}"),
                route=route)

    for ns, kind, path, fm in imports:
        if kind == "writing":
            refs = list(deps(fm.get("evidence")))
        else:
            refs = [ref for field in ("requires", "evidence", "realizes", "shows", "produced_by", "references")
                    for ref in deps(fm.get(field), ns, "card")]
        anchors = fm.get("evidence_anchors" if kind == "writing" else "anchors")
        add(ns, fm["id"], fm.get("title", fm.get("label")), kind, refs, anchors, path=path)

    # Only project search IDs actually targeted by a graph edge become nodes.
    referenced_searches = set()
    for bucket in buckets.values():
        if len(bucket) == 1:
            for target in bucket[0][1]:
                ns, _, key = target.partition(":")
                if ns == namespace and key in searches:
                    referenced_searches.add(key)
    for key in sorted(referenced_searches):
        add(namespace, key, key, "search", [])

    for ns, values in prints.items():
        for key in values:
            if f"{ns}:{key}" not in buckets:
                add(ns, key, key, "fingerprint", [])
    if len(buckets) > MAX_CARDS:
        raise ValueError("Too many evidence entries")
    nodes = {}
    details = {}
    fingerprints = {}
    for ref, bucket in sorted(buckets.items()):
        ns, key = ref.split(":", 1)
        node = bucket[0][0] if len(bucket) == 1 else {"title": ref, "kind": "ambiguous"}
        nodes[ref] = {"id": ref, **node}
        if "entry" in node and node["title"] == entries[node["entry"]]["title"]:
            del nodes[ref]["title"]
        details[ref] = {"links": [], "incoming": []}
        if len(bucket) == 1:
            actual = prints.get(ns, {}).get(key)
            if (actual is None and ns == namespace and "route" not in node
                    and node["kind"] != "fingerprint" and callable(get_fingerprint)):
                try:
                    actual = get_fingerprint(key)
                except KeyError:
                    pass
            fingerprints[ref] = fingerprint(actual)

    namespaces = {row[0] for row in imports} | set(prints) | {namespace}
    changed = set()
    edge_count = 0
    for ref, bucket in buckets.items():
        if len(bucket) != 1:
            continue
        _, targets, anchors = bucket[0]
        for target in dict.fromkeys(targets):
            edge_count += 1
            if edge_count > 100_000:
                raise ValueError("Too many evidence references")
            actual = fingerprints.get(target)
            ns, _, key = target.partition(":")
            owner = ref.split(":", 1)[0]
            expected = fingerprint(anchors.get(target, anchors.get(key) if ns == owner and nodes[ref]["kind"] != "writing" else None))
            if not qualified(target) or ns not in namespaces:
                status = "unsupported"
            elif target not in nodes:
                status = "missing"
            elif nodes[target]["kind"] == "ambiguous":
                status = "ambiguous"
            elif not expected:
                status = "unanchored"
            elif actual is None:
                status = "unknown"
            else:
                status = "current" if expected == actual else "changed"
            if status == "changed":
                changed.add(ref)
            details[ref]["links"].append({"id": target, "status": status})
            if target in details:
                details[target]["incoming"].append({"id": ref, "status": status})
    pending = deque(sorted(changed))
    while pending:
        ref = pending.popleft()
        nodes[ref]["impacted"] = True
        for edge in details[ref]["incoming"]:
            parent = edge["id"]
            if parent not in changed:
                changed.add(parent)
                pending.append(parent)
    return list(nodes.values()), details
