"""Project the trusted adapter's navigation data into the literature index."""
from collections.abc import Mapping


def fields(value):
    return value if isinstance(value, Mapping) else getattr(value, "fm", {})


def sequence(value):
    return value if isinstance(value, (tuple, list)) else ()


def ids(value, *keys):
    if isinstance(value, (str, Mapping)):
        value = [value]
    for item in sequence(value):
        if isinstance(item, Mapping):
            item = next((item[k] for k in (*keys, "id") if k in item), None)
        if isinstance(item, str) and item and len(item.encode()) <= 256 and not any(
            ord(c) < 32 for c in item
        ):
            yield item


def xy(value):
    if isinstance(value, Mapping):
        value = [value.get("x"), value.get("y")]
    if len(sequence(value)) == 2 and all(
        type(n) in (int, float) and -1e9 <= n <= 1e9 for n in value
    ):
        return list(value)
    return None


def documents(project, field):
    buckets = [[], [], []]
    for did, raw in fields(getattr(project, "diagrams", {})).items():
        data = fields(raw)
        kind = field(data, "kind", "type", "role")
        if not list(ids(did)) or "source_only" in (did, kind) or data.get("source_only"):
            continue
        nodes = [{
            "id": nid, "label": field(node, "label") or nid, "xy": xy(node.get("xy")),
            "sub": field(node, "sub"), "desc": field(node, "desc"),
            "region": field(node, "region"),
        } for nid, raw_node in fields(data.get("nodes")).items()
           if list(ids(nid)) for node in [fields(raw_node)]]
        edges = [{
            **{key: field(edge, key) for key in
               ("id", "from", "to", "type", "basis", "label", "status")},
            "claims": list(ids(edge.get("claim"), "claim")),
            "evidence": list(ids(edge.get("evidence"), "record")),
            "maps": list(ids(edge.get("via_map"))),
        } for edge in map(fields, sequence(data.get("edges")))]
        regions = [{
            "id": field(region, "id"), "label": field(region, "label", "id"),
            "xy": xy(region.get("xy")), "size": xy(region.get("size")),
            "maps": list(ids(region.get("map"))) + list(ids(region.get("maps"))),
            "jump": field(region, "jump"),
        } for region in map(fields, sequence(data.get("regions")))]
        parent = field(data, "region_of")
        overview = data.get("overview")
        rank = 0 if overview is True or (overview is None and (kind == "overview" or did == "overview")) else 1 if parent else 2
        buckets[rank].append((did, field(data, "title", "label") or did, {
            "nodes": nodes, "edges": edges, "regions": regions, "region_of": parent,
        }))
    routes = []
    for rid, raw in fields(getattr(project, "routes", {})).items():
        if not list(ids(rid)):
            continue
        route = fields(raw)
        sections = [{
            **{key: field(section, key) for key in ("id", "title", "lead", "diagram", "after")},
            "claims": list(ids(section.get("items"), "claim", "card")),
        } for section in map(fields, sequence(route.get("sections", raw)))]
        routes.append((rid, field(route, "title", "label") or rid, {"sections": sections}))
    return [entry for group in buckets for entry in group], routes


class Tags:
    def __init__(self, project, field, raw):
        self.field = field
        self.subject = fields(getattr(project, "schema", {})).get("subject")
        self.facets = []
        self.rules = []
        facets = {key: dict(fields(value)) for key, value in fields(raw).items()}
        known = {value for facet in facets.values() for value in fields(facet.get("values"))}
        free = {}
        for card in fields(getattr(project, "claims", {})).values():
            direct = fields(card).get("tags")
            if not isinstance(direct, Mapping):
                free.update({value: value for value in ids(direct) if value not in known})
                continue
            for key, values in direct.items():
                if not list(ids(key)) or not (values := list(ids(values))):
                    continue
                facet = facets.setdefault(key, {})
                labels = dict(fields(facet.get("values")))
                for value in values:
                    labels.setdefault(value, value)
                facet["values"] = labels
        if free:
            facets[None] = {"values": free}
        for key, data in facets.items():
            if key is not None and not list(ids(key)):
                continue
            data = fields(data)
            values = fields(data.get("values"))
            assignments = fields(data.get("items"))
            keys = list(dict.fromkeys([*ids(list(values)), *ids(list(assignments.values()))]))
            positions = {value: i for i, value in enumerate(keys)}
            captions = [field(values, value) or value for value in keys]
            untagged = field(data, "untagged")
            empty = len(captions) if untagged else None
            if untagged:
                captions.append(untagged)
            if captions:
                self.facets.append({"label": field(data, "label") or key or "", "values": captions})
                self.rules.append((key, positions, assignments, empty))
        self.source_items = {}
        for item in map(fields, sequence(getattr(project, "items", ()))):
            for sid in ids(item.get("src"), "source"):
                self.source_items.setdefault(sid, set()).update(ids(item.get("id")))

    def linked(self, data, source):
        linked = (set(ids(data.get("item"), "item")) | set(ids(data.get("items"), "item"))
                  | set(ids(data.get("item_id"), "item")))
        subject_present = False
        if isinstance(self.subject, str) and self.subject:
            for container in ("about", "scope"):
                value = data.get(container)
                if isinstance(value, Mapping) and self.subject in value:
                    subject_present = True
                    linked.update(ids(value[self.subject]))
        if not linked and not subject_present:
            source_items = self.source_items.get(source, set())
            if len(source_items) == 1:
                linked.update(source_items)
        return linked

    def tags(self, data, source="", related=()):
        item_ids = self.linked(data, source)
        for record in related:
            item_ids |= self.linked(record, self.field(record, "src"))
        direct = data.get("tags")
        result = []
        for facet, (key, positions, assignments, empty) in enumerate(self.rules):
            values = set(ids(fields(direct).get(key)))
            if not isinstance(direct, Mapping):
                values.update(ids(direct))
            values.update(value for iid in item_ids for value in ids(assignments.get(iid)))
            matched = sorted(positions[value] for value in values if value in positions)
            result.extend([facet, value] for value in matched or ([] if empty is None else [empty]))
        return result
