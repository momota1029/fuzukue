#!/usr/bin/env python3
"""Fit editable Yumark clusters to matching lines of a TeX PDF.

Input on stdin is the native --measure-layout report. Output contains
positions and a count of matches, never PDF strings, fonts or operations.
No TeX compilation or source lookup takes place.
"""
from bisect import bisect_left
from collections import Counter, defaultdict
from dataclasses import dataclass, field
from difflib import SequenceMatcher
from itertools import groupby
import json
from pathlib import Path
import re
import statistics
import sys

try:
    import pymupdf
except ImportError:
    raise SystemExit("--reference requires PyMuPDF (python3 -m pip install PyMuPDF)")


def mp(value):
    return round(value * 1000)


def japanese(s):
    return len(s) == 1 and ("ぁ" <= s <= "ヿ" or "㐀" <= s <= "鿿"
                            or "豈" <= s <= "﫿" or s in "々〇〆、。，．「」『』（）【】：；")


@dataclass(frozen=True)
class Point:
    page: int
    x: int
    y: int
    size: int


@dataclass
class Reference:
    pages: int = 0
    letters: list = field(default_factory=list)
    tags: dict = field(default_factory=dict)
    rules: dict = field(default_factory=dict)
    strokes: dict = field(default_factory=lambda: defaultdict(list))
    math: dict = field(default_factory=lambda: defaultdict(Counter))
    panels: dict = field(default_factory=lambda: defaultdict(list))


def title_date(path):
    """Use a creation day only if the first page prints that exact date."""
    from datetime import datetime
    if not path.is_file() or path.stat().st_size > 128 * 1024 * 1024:
        raise ValueError("Expected a local PDF up to 128 MiB")
    with pymupdf.open(path, filetype="pdf") as pdf:
        if not pdf.is_pdf or pdf.needs_pass or not 1 <= len(pdf) <= 512:
            raise ValueError("Expected an unencrypted PDF of up to 512 pages")
        raw = (pdf.metadata or {}).get("creationDate", "")
        try:
            d = datetime.strptime(raw.removeprefix("D:")[:8], "%Y%m%d")
        except (AttributeError, ValueError):
            return None
        variants = {f"{d.year}年{d.month}月{d.day}日", f"{d:%B}{d.day},{d.year}"}
        if any("".join(line.split()) in variants for line in pdf[0].get_text().splitlines()[:32]):
            return d.date().isoformat()
        return None


def read_pdf(path, data):
    if not path.is_file() or path.stat().st_size > 128 * 1024 * 1024:
        raise ValueError("Expected a local PDF up to 128 MiB")
    ref = Reference()
    em = data["em"]
    with pymupdf.open(path, filetype="pdf") as pdf:
        if not pdf.is_pdf or pdf.needs_pass or not 1 <= len(pdf) <= 512:
            raise ValueError("Expected an unencrypted PDF of up to 512 pages")
        steps = data.get("steps")
        if steps and (len(steps) != data["pages"] or sum(steps) != len(pdf)):
            raise ValueError("Reference PDF has different Beamer frames or overlay counts")
        ref.pages = len(steps) if steps else len(pdf)
        if ref.pages != data["pages"] and (not data.get("movable") or abs(ref.pages - data["pages"]) > 1):
            raise ValueError("Page count differs and these pages cannot be safely redistributed")
        flags = pymupdf.TEXTFLAGS_RAWDICT & ~pymupdf.TEXT_PRESERVE_IMAGES
        last = -1
        for i in range(ref.pages):
            # The last overlay shows all the objects on a cumulative slide.
            last += steps[i] if steps else 1
            page = pdf[last]
            if page.rotation or abs(mp(page.rect.width) - data["width"]) > 1000 or abs(
                    mp(page.rect.height) - data["height"]) > 1000:
                raise ValueError(f"Page {i+1} has a different size or rotation")
            # Running heads and page numbers already follow the output book.
            top, bottom = data["top"] - 500, data["top"] + data["depth"] + em
            if steps:
                top, bottom = 0, data["height"]
            total = 0
            for block in page.get_text("rawdict", flags=flags)["blocks"]:
                for line in block.get("lines", ()):
                    if abs(line["dir"][0] - 1) > 0.001:
                        continue
                    for span in line["spans"]:
                        chars = span["chars"]
                        total += len(chars)
                        if total > 75000 or len(ref.letters) > 250000:
                            raise ValueError("PDF text exceeds the measurement limit")
                        if not chars or not top <= mp(span["origin"][1]) <= bottom:
                            continue
                        size = mp(span["size"])
                        text = "".join(c["c"] for c in chars).strip()
                        if not text:
                            continue
                        x, y = map(mp, span["origin"])
                        if x > data["left"] + data["measure"] * 0.75 and re.fullmatch(
                                r"\([0-9a-zA-Z.\-]+\)", text):
                            ref.tags[i, text] = Point(i, x, y, size)
                        if em * 0.85 < size < em * 1.6 and any(c in "=<>≤≥∈≈±→∼≔∥" for c in text):
                            ref.math[i][y] += 1
                        for c in chars:
                            if japanese(c["c"]) or (steps and slide_letter(c["c"])):
                                cx, cy = map(mp, c["origin"])
                                ref.letters.append((c["c"], Point(i, cx, cy, size)))
            for drawing in page.get_drawings():
                r = drawing["rect"]
                if steps and drawing.get("fill") and r.width > 2 and r.height > 4:
                    color = tuple(round(255 * c) for c in drawing["fill"])
                    if color in ((35, 56, 77), (14, 27, 42)) and r.width < page.rect.width - 2:
                        ref.panels[i].append((color, *map(mp, (r.x0, r.y0, r.width, r.height))))
                thick = mp(drawing.get("width") or r.height)
                if (0 < thick < em * 0.2 and mp(r.width) > 0.3 * data["measure"]
                        and top <= mp(r.y0) <= bottom and mp(r.height) <= em * 0.2):
                    ref.strokes[i].append((mp(r.y0) - (thick // 2 if drawing.get("width") else 0), thick))
                if (0 < thick < em * 0.2 and abs(mp(r.width) - data["measure"]) < em
                        and top < mp(r.y0) < top + 6 * em):
                    ref.rules.setdefault(i, Point(i, mp(r.x0), mp(r.y0) + (
                        thick // 2 if drawing.get("width") else thick), thick))
    return ref


@dataclass
class Paragraph:
    rows: list
    chars: list = field(default_factory=list)
    natural: list = field(default_factory=list)
    locations: dict = field(default_factory=dict)
    anchors: dict = field(default_factory=dict)

    def __post_init__(self):
        for row in self.rows:
            for i in range(len(self.chars), row["a"]):
                size = row["glyphs"][0][4]
                self.chars.append([" ", "text", 0, size // 3, size, 0, 0, 0, 0])
                self.natural.append(size // 3)
                self.locations[i] = row
            for i, g in enumerate(row["glyphs"], row["a"]):
                self.locations[i] = row
                self.chars.append(g)
                k = i - row["a"]
                end = row["glyphs"][k+1][2] if i+1 < row["b"] else row["end"]
                self.natural.append(max(0, end - g[2]))

    @property
    def role(self):
        return self.rows[0]["role"]

    @property
    def index(self):
        return self.rows[0]["p"]


def matches(a, b):
    """Ordered unique substrings bound the work on repeated Japanese text."""
    length = 12
    def unique(s):
        index = {}
        for i in range(len(s)-length+1):
            token = s[i:i+length]
            index[token] = i if token not in index else -1
        return index

    # Longest increasing subsequence of unique matches. Select disjoint
    # seeds, then align only the short, possibly edited stretches between.
    names = unique(b)
    tails, ends, chain = [], [], []
    for word, i in unique(a).items():
        j = names.get(word, -1)
        if min(i, j) < 0:
            continue
        k = bisect_left(tails, j)
        chain.append((i, j, ends[k-1] if k else -1))
        if k < len(tails):
            tails[k], ends[k] = j, len(chain)-1
        else:
            tails.append(j)
            ends.append(len(chain)-1)
    seeds = []
    k = ends[-1] if ends else -1
    while k != -1:
        i, j, k = chain[k]
        if not seeds or (i+length <= seeds[-1][0] and j+length <= seeds[-1][1]):
            seeds.append((i, j))
    left = right = 0
    budget = 24_000_000
    for i, j in [*reversed(seeds), (len(a), len(b))]:
        x, y = a[left:i], b[right:j]
        if x == y and x:
            yield left, right, len(x)
        elif x and y and len(x)*len(y) <= min(budget, 4_000_000):
            budget -= len(x)*len(y)
            for u, v, count in SequenceMatcher(None, x, y, autojunk=False).get_matching_blocks():
                if count and (count > 1 or x.count(x[u]) < 3):
                    yield left+u, right+v, count
        if i < len(a):
            yield i, j, length
        left, right = i+length, j+length


def match(ps, ref, movable):
    """Align an ordered body, retaining page boundaries when required."""
    sources = defaultdict(list)
    targets = defaultdict(list)
    for p in ps:
        if p.role not in ("Picture", "Rule", "Display"):
            for i, g in enumerate(p.chars):
                if japanese(g[0]) and g[1] == "text":
                    sources[0 if movable else p.locations[i]["page"]].append((g[0], p, i))
    for c, point in ref.letters:
        targets[0 if movable else point.page].append((c, point))
    total = matched = 0
    for page, src in sources.items():
        dst = targets[page]
        total += len(src)
        if not dst:
            continue
        a, b = ("".join(r[0] for r in s) for s in (src, dst))
        for n, m, size in matches(a, b):
            for offset in range(size):
                _, p, j = src[n+offset]
                point = dst[m+offset][1]
                if movable:
                    if abs(p.locations[j]["page"] - point.page) > 1:
                        continue
                elif abs(p.locations[j]["y"] - point.y) > 130000:
                    continue
                if abs(p.chars[j][4] - point.size) > point.size * 0.22:
                    continue
                p.anchors[j] = point
                matched += 1
    if total < 4 or matched < max(4, 0.6 * total) or matched < 0.5 * len(ref.letters):
        raise ValueError("PDF and source do not have enough matching Japanese body text")
    return total, matched


def line_anchors(p):
    clusters = []
    for i, pt in sorted(p.anchors.items()):
        if clusters:
            previous = next(reversed(clusters[-1].values()))
            if pt.page == previous.page:
                if pt.y < previous.y - 550:
                    continue
                if abs(pt.y - previous.y) < 550:
                    if pt.x > previous.x + 300:
                        clusters[-1][i] = pt
                    continue
        clusters.append({i: pt})
    # A character in the preceding illustration can match the beginning
    # of a paragraph. Discard it if the next full line has room for that
    # character and the putative first line floats far above it.
    if len(clusters) > len(p.rows) and len(clusters[0]) == 1:
        a, b = min(clusters[0]), min(clusters[1])
        first, following = clusters[0][a], clusters[1][b]
        left = p.rows[0]["x"]
        x = following.x - p.chars[b][7] - sum(p.natural[:b])
        if (a == 0 and b == 1 and first.page == following.page
                and first.x > left + 3 * first.size
                and following.y - first.y > 3 * first.size
                and abs(x - left) <= first.size):
            del p.anchors[a]
            clusters.pop(0)
    return clusters


def split_at(p, before, after):
    """Choose which side of a break owns intervening inline expressions."""
    a, b = max(before), min(after)
    if a+1 == b:
        return b
    next_x = after[b].x - p.chars[b][7]
    left = min(row["x"] for row in p.rows)
    original = {row["a"] for row in p.rows}
    pen = next_x - sum(p.natural[a+1:b])
    scores = []
    for k in range(a+1, b+1):
        score = abs(pen - left)
        if k in original:
            score -= 1200
        if p.chars[k][0] == " ":
            score += 5000
        if p.chars[k-1][0].isascii() and p.chars[k-1][0].isalnum() and (
                p.chars[k][0].isascii() and p.chars[k][0].isalnum()):
            score += 40000
        scores.append((score, k))
        pen += p.natural[k]
    return min(scores)[1]


@dataclass
class Line:
    p: Paragraph
    a: int
    b: int
    page: int
    baseline: int
    start: int
    widths: list
    fixed: bool = False
    cells: list = field(default_factory=list)
    layer: tuple = ()


def minimum(g, normal):
    c, kind, _, advance, size = g[:5]
    if c == " ":
        return min(normal, size // 10)
    if kind == "glue":
        return 0
    if kind != "text":
        return advance
    if c in "，、）』」】．。":
        return min(normal, size // 2)
    if c == "　":
        return size // 2
    return min(normal, round(advance * 0.965))


def widths(p, a, b, x, anchors):
    """Preserve object bounds. Allocate any adjustment to whitespace first."""
    steps = p.natural[a:b]
    pen = x
    last = 0
    for j, point in anchors.items():
        end = j - a
        if end <= last:
            continue
        want = point.x - p.chars[j][7] - pen
        diff = want - sum(steps[last:end])
        if diff > 0:
            elastic = [i for i in range(last, end) if p.chars[a+i][0] == " "]
            elastic = elastic or [end-1]
            diff = min(diff, max(20000, 2500 * len(elastic)))
            for k, i in enumerate(elastic):
                steps[i] += (diff + k) // len(elastic)
        elif diff < 0:
            # Never cover an adjacent symbol in order to hit an anchor.
            for group in (True, False):
                for i in range(end-1, last-1, -1):
                    g = p.chars[a+i]
                    if group != (g[0] in (" ", "　") or g[1] == "glue"):
                        continue
                    cut = max(0, min(-diff, steps[i] - minimum(g, steps[i])))
                    steps[i] -= cut
                    diff += cut
                    if diff == 0:
                        break
                if diff == 0:
                    break
        pen += sum(steps[last:end])
        last = end
    return steps

def append_cell(page, p, r, ref, data):
    """Keep a table row together, including wraps and booktabs rules."""
    table = r["table"]
    a, b = r["a"], r["b"]
    start = r["x"]
    cells = {i: pt for i, pt in p.anchors.items() if a <= i < b
             and (data.get("movable") or abs(pt.y - r["y"]) < 90000)
             and abs(pt.x-p.chars[i][2]) < 2 * data["em"]}
    baseline = r["y"]
    if cells:
        point = cells[min(cells)]
        baseline = point.y
        cells = {i: pt for i, pt in cells.items() if abs(pt.y-baseline) < 500}
        if min(cells) == a and abs(point.x-p.chars[a][7]-start) < 1000:
            start = point.x-p.chars[a][7]
    steps = widths(p, a, b, start, cells)
    if start+sum(steps) > r["end"]+data["em"]//2:
        steps = p.natural[a:b]
    item = Line(p, a, b, r["page"], baseline, start, steps, bool(cells))
    if table["start"] or not page or page[-1].p.role != p.role:
        estimates = []
        for top, thick in table["rules"]:
            if thick:
                estimates.extend(y-top for y, h in ref.strokes[r["page"]]
                                 if abs(h-thick) < 25 and abs(y-top-baseline) < data["em"])
        if estimates:
            item.baseline = min(estimates, key=lambda y: abs(y-baseline))
            item.fixed = True
        if p.role == "Cell" and not item.fixed and page and page[-1].p.role == "Cell" and page[-1].fixed:
            prior = page[-1]
            item.baseline += prior.baseline-prior.p.locations[prior.a]["y"]
        page.append(item)
    else:
        leader = page[-1]
        if not leader.fixed and cells:
            leader.baseline = baseline - table["offset"]
            leader.fixed = True
        leader.cells.append((item, table["offset"]))


def expand_tables(page):
    for row in page:
        yield row
        for child, offset in row.cells:
            child.fixed = child.fixed and abs(child.baseline - row.baseline - offset) < 50
            child.baseline = row.baseline + offset
            yield child


def rows_for(p, ref, data):
    anchors = line_anchors(p)
    original = p.rows
    if p.role in {"Display", "Rule", "Picture"} or not anchors or (
            len(anchors) < len(original) - max(2, len(original) // 3)
            and min(anchors[0]) < original[0]["b"]):
        for row in original:
            page, a, b = row["page"], row["a"], row["b"]
            pt = None
            if p.role == "Rule":
                pt = ref.rules.get(page)
            elif row["label"]:
                pt = ref.tags.get((page, row["label"]))
            if pt and abs(pt.y - row["y"]) > 110000:
                pt = None
            yield Line(p, a, b, page, pt.y if pt else row["y"], row["x"],
                       p.natural[a:b], pt is not None)
        return
    # A bibliography entry may start with several lines of Latin text.
    # Keep complete unmatched lines if the first anchor would otherwise
    # put the start of the paragraph far to the left of the text block.
    first = min(anchors[0])
    prefix = 0
    while prefix + 1 < len(original) and original[prefix+1]["a"] <= first:
        x = anchors[0][first].x - p.chars[first][7] - sum(p.natural[original[prefix]["a"]:first])
        if x >= data["left"] - 2 * data["em"]:
            break
        prefix += 1
    bounds = [original[prefix]["a"]] + [split_at(p, l, r) for l, r in zip(anchors, anchors[1:])] + [len(p.chars)]
    # A long inline formula can straddle two lines in TeX even when it
    # is an indivisible object in the target. Keep the native wrap in
    # that case, and use the anchors that are still on their own lines.
    overflow = any(sum(p.natural[a:b]) > data["width"] for a, b in zip(bounds, bounds[1:]))
    if overflow or (not data.get("movable") and
                    {r["page"] for r in original} != {next(iter(m.values())).page for m in anchors}):
        assignments = []
        for row in original:
            a, b = row["a"], row["b"]
            candidates = [{j: pt for j, pt in group.items() if a <= j < b} for group in anchors]
            matching = max(candidates, key=len)
            if not data.get("movable") and matching and next(iter(matching.values())).page != row["page"]:
                matching = {}
            assignments.append((a, b, matching))
    else:
        assignments = [(r["a"], r["b"], {}) for r in original[:prefix]]
        assignments.extend(zip(bounds, bounds[1:], anchors))
    for i, (a, b, matching) in enumerate(assignments):
        if not matching:
            line = original[i]
            yield Line(p, a, b, line["page"], line["y"], line["x"], p.natural[a:b])
            continue
        while a < b and p.chars[a][0] == " ":
            a += 1
        while a < b and p.chars[b-1][0] == " ":
            b -= 1
        if a == b:
            continue
        first = min(matching)
        pt = matching[first]
        start = pt.x - p.chars[first][7] - sum(p.natural[a:first])
        if start < data["left"] - 1.5 * data["em"]:
            start = original[min(i, len(original)-1)]["x"]
        start = max(0, start)
        steps = widths(p, a, b, start, matching)
        right = data["left"] + data["measure"]
        if start + sum(steps) > right + data["em"]:
            steps = p.natural[a:b]
            start = min(start, max(data["left"], right - sum(steps)))
        if sum(steps) + start > data["width"]:
            start = max(0, data["width"] - sum(steps))
        if sum(steps) > data["width"]:
            raise ValueError("PDF line exceeds the paper width")
        yield Line(p, a, b, pt.page, pt.y, start, steps, True)


def vertical(lines, ref, data):
    """Interpolate unlabelled displays and diagrams between measured baselines."""
    if not lines:
        return
    top, bottom = data["top"], data["top"] + data["depth"]
    page = lines[0].page
    em = data["em"]
    for i, line in enumerate(lines):
        if not line.fixed:
            continue
        for j in range(i-1, -1, -1):
            if lines[j].fixed:
                if lines[j].baseline + (i-j) * 600 > line.baseline:
                    line.fixed = False
                    line.baseline = line.p.locations[line.a]["y"]
                break
    fixed = [-1] + [i for i, line in enumerate(lines) if line.fixed] + [len(lines)]
    for a, b in zip(fixed, fixed[1:]):
        if a+1 == b:
            continue
        prev = top if a == -1 else lines[a].baseline
        nxt = bottom if b == len(lines) else lines[b].baseline
        # The number of text lines before and after an equation may change.
        # Favor the closest anchored edge and require ordered baselines.
        old_a = top if a == -1 else lines[a].p.locations[lines[a].b-1]["y"]
        old_b = bottom if b == len(lines) else lines[b].p.locations[lines[b].a]["y"]
        last = prev
        for i in range(a+1, b):
            line = lines[i]
            gap = min(em // 2, max(1, (nxt-prev)//(b-a)))
            low, high = last + gap, nxt - (b-i) * gap
            if old_b <= old_a or not old_a <= line.baseline <= old_b:
                y = prev + (nxt-prev)*(i-a)/(b-a)
            else:
                y = prev + (nxt-prev)*(line.baseline-old_a)/(old_b-old_a)
            if line.p.role == "Display" and low <= high:
                options = [v for v in ref.math[page] if low <= v <= high and abs(v-y) < em]
                if options:
                    y = min(options, key=lambda v: abs(v-y))
            line.baseline = max(last, min(high, max(low, round(y))))
            last = line.baseline


def ink_profile(row, em):
    """Vertical ink bounds at each horizontal position in the new line.

    Adjacent tall expressions can occupy different columns. Two line-wide
    bounding boxes alone would then add space even with no risk of contact.
    """
    cell = max(1000, em // 3)
    profile = {}
    if row.p.role in ("Cell", "Node"):
        r = row.p.locations[row.a]
        # The row box includes complete struts, wrapped cells and rules.
        # Keep a uniform pitch across the full table.
        return {None: (r["up"], r["down"])}
    x = row.start
    for i, (c, kind, _, advance, size, h, d, offset, *_) in enumerate(row.p.chars[row.a:row.b]):
        left = max(0, x+offset)
        right = max(left+1, x+offset+advance)
        x += row.widths[i]
        if kind == "glue" or c.isspace():
            continue
        if h+d == 0:
            if kind == "text" and japanese(c):
                h, d = round(size * 0.88), round(size * 0.12)
            else:
                h, d = round(size * 0.73), round(size * 0.20)
        for j in range(left // cell, (right-1) // cell + 1):
            up, down = profile.get(j, (0, 0))
            profile[j] = max(up, h), max(down, d)
    if not profile:
        return {None: (0, 0)}
    if row.p.role == "Box":
        up, down = (max(v) for v in zip(*profile.values()))
        if row.a == 0:
            up += 6974
        if row.b == len(row.p.chars):
            down += 6974
        return {None: (up, down)}
    return profile


def separate(lines, top, bottom, em):
    """Find the nearest baselines subject to non-overlapping ink boxes.

    Subtracting the minimum baseline offsets gives a bounded isotonic
    regression. Pool only conflicting neighbours. An extra wrapped line
    must not run into a heading at its desired reference position.
    """
    if not lines:
        return True
    offsets = []
    lows = {None: top}
    y = floor = top
    for i, row in enumerate(lines):
        profile = ink_profile(row, em)
        pad = max(200, em // 24) if i else 0
        if i and row.p.role == lines[i-1].p.role == "Cell":
            pad = 0
        # Full-width material reserves its entire vertical extent. Keep
        # text lines in order even if they occupy disjoint x ranges.
        y = max(y + (em // 3 if i else 0), max(
            (floor if col is None else max(lows[None], lows.get(col, top))) + pad + h
            for col, (h, _) in profile.items()))
        offsets.append(y)
        for col, (_, d) in profile.items():
            lows[col] = max(lows.get(col, top), y + d)
            floor = max(floor, lows[col])
    if floor > bottom:
        return False
    slack = bottom-floor
    pools = []
    for i, (row, offset) in enumerate(zip(lines, offsets)):
        w = 16 if row.fixed else 1
        if row.p.role in ("Rule", "Unit"):
            w *= 8
        pools.append((i, i+1, w*(row.baseline-offset), w))
        while len(pools) > 1:
            a, _, first, u = pools[-2]
            _, b, second, v = pools[-1]
            if first*v <= second*u:
                break
            pools[-2:] = [(a, b, first+second, u+v)]
    for a, b, total, weight in pools:
        value = max(0, min(slack, round(total/weight)))
        for i in range(a, b):
            row = lines[i]
            baseline = offsets[i]+value
            if row.baseline != baseline:
                row.fixed = False
            row.baseline = baseline
    return True


def encode(row):
    parts = [str(n) for n in (row.p.index, row.a, row.b, row.baseline, row.start)]
    if row.layer:
        parts[0] += "~" + "~".join(map(str, row.layer))
    for width, items in groupby(row.widths):
        count = sum(1 for _ in items)
        if count >= 2:
            parts.append(f"{width}~{count}")
        else:
            parts.append(str(width))
    return ".".join(parts)


def repartition(pages):
    """Move only line breaks. Never omit or duplicate an unanchored display."""
    rows = [r for page in pages for r in page]
    result = [[] for _ in pages]
    last = 0
    for r in rows:
        if r.fixed and r.page < last:
            r.fixed = False
        if r.fixed:
            last = r.page
    following = len(pages)-1
    for row in reversed(rows):
        if row.fixed:
            following = row.page
        row.page = min(following, row.page)
    last = 0
    for row in rows:
        row.page = max(last, row.page)
        result[row.page].append(row)
        last = row.page
    return result


def slide_letter(text):
    return len(text) == 1 and (text.isascii() and text.isalnum() or "À" <= text <= "ÿ")


def slide_matches(pages, ref, data):
    """Match the editable text of each logical frame independently."""
    refs = defaultdict(list)
    for letter, point in ref.letters:
        refs[point.page].append((letter, point))
    total = matched = 0
    for i, ps in enumerate(pages):
        # Footers are drawn before the body by the importer. The reference
        # PDF often draws them last. Separate these short repeated strings.
        def part(y):
            return 0 if y < 14000 else 2 if y > data["height"]-11500 else 1

        for band in range(3):
            src = [(g[0], p, j) for p in ps for j, g in enumerate(p.chars)
                   if g[1] == "text" and (japanese(g[0]) or slide_letter(g[0]))
                   and part(p.locations[j]["y"]) == band]
            dst = [(c, q) for c, q in refs[i] if part(q.y) == band]
            a, b = ("".join(x[0] for x in seq) for seq in (src, dst))
            for u, v, n in matches(a, b):
                for k in range(n):
                    _, p, j = src[u+k]
                    q = dst[v+k][1]
                    origin = p.locations[j]
                    if abs(origin["y"] - q.y) > (86000 if n >= 4 else 36000):
                        continue
                    if abs(p.chars[j][4] - q.size) > q.size * 0.35:
                        continue
                    if n <= 2 and abs(p.chars[j][2]-q.x) > 70000:
                        continue
                    p.anchors[j] = q
                    if band == 1:
                        matched += 1
            if band == 1:
                total += len(src)
    if total < 4 or matched < max(4, 0.60*total):
        raise ValueError("Reference PDF does not match the slide text")
    return total, matched


def slide_layer(first, ref):
    """Only resize an existing panel. Never import a PDF drawing."""
    spec = first.p.rows[0]["slide"]
    original = spec["layer"]
    if not original:
        return ()
    x, y, width, height = original
    box = spec["zone"] in ("Left", "Right", "Panel")
    palette = (35, 56, 77) if box else (14, 27, 42)
    first_y = first.p.rows[0]["y"]
    predicted = y + first.baseline - first_y
    candidates = [(a, b, w, h) for color, a, b, w, h in ref.panels[first.page]
                  if color == palette and abs(a-x) < 2000 and abs(w-width) < 2500
                  and abs(b-predicted) < 12000 and abs(height-h) < 50000]
    return min(candidates, key=lambda p: abs(p[1]-predicted), default=())


def slide_panel(ps, ref, data):
    def unchanged():
        return [Line(p, r["a"], r["b"], r["page"], r["y"], r["x"],
                     p.natural[r["a"]:r["b"]]) for p in ps for r in p.rows]

    original = ps[0].rows[0]
    spec = original["slide"]
    # Vector art already has a coordinate system. Do not use nearby text
    # as a reason to move or stretch that geometry.
    if not any(p.anchors for p in ps):
        return unchanged()
    limits = dict(data, left=0, measure=data["width"], movable=False)
    lines = [line for p in ps for line in rows_for(p, ref, limits)]
    if not lines:
        return unchanged()
    layer = slide_layer(lines[0], ref)
    top, bottom = 0, data["height"]
    if layer:
        top, bottom = layer[1], layer[1]+layer[3]
        if top < 0 or bottom > data["height"]:
            return unchanged()
    elif spec["layer"]:
        _, top, _, depth = spec["layer"]
        bottom = top+depth
    if len(lines) > 1:
        # Interpolate vertical space only *inside* one independently
        # placed panel. Keep columns and fixed decorations independent.
        em = round(statistics.median(
            g[4] for p in ps for g in p.chars if g[1] == "text"))
        if spec["zone"] != "Fixed":
            vertical(lines, ref, dict(limits, em=em, top=top, depth=bottom-top))
        if not separate(lines, top, bottom, em):
            return unchanged()
    if any(not (top <= l.baseline <= bottom) or l.start < 0 or
           l.start + sum(l.widths) > data["width"]+500 for l in lines):
        return unchanged()
    if any(a.baseline >= b.baseline for a, b in zip(lines, lines[1:])):
        return unchanged()
    if layer:
        lines[0].layer = layer
    return lines


def fit_slides(data, ref):
    groups = [[] for _ in range(data["pages"])]
    for _, chunk in groupby(data["lines"], key=lambda r: r["p"]):
        rows = [r for r in chunk if r["a"] < r["b"]]
        if not rows:
            continue
        if rows[0]["slide"]["display"]:
            for row in rows:
                row["role"] = "Display"
        groups[rows[0]["page"]].append(Paragraph(rows))
    total, matched = slide_matches(groups, ref, data)
    pages = []
    for ps in groups:
        out = []
        for _, panel in groupby(ps, key=lambda p: p.rows[0]["slide"]["panel"]):
            out.extend(slide_panel(list(panel), ref, data))
        pages.append(out)
    payload = data["key"] + "|" + "|".join(",".join(map(encode, page)) for page in pages)
    return {"guides": payload, "native_pages": sum(data["steps"]), "pages": sum(data["steps"]),
            "frames": ref.pages, "matched": matched, "compared": total,
            "lines": sum(map(len, pages)), "fixed": sum(l.fixed for p in pages for l in p),
            "panels": sum(bool(l.layer) for p in pages for l in p)}


def fit(data, path):
    if not data or "key" not in data or not data["lines"] or data.get("guided"):
        raise ValueError("Expected new --measure-layout output")
    body = [r for r in data["lines"] if not r.get("bottom", False)]
    ps = [Paragraph(list(rows)) for _, rows in groupby(body, lambda r: r["p"])]
    ref = read_pdf(path, data)
    if data.get("steps"):
        return fit_slides(data, ref)
    movable = data.get("movable", False)
    total, matched = match(ps, ref, movable)
    if ref.pages != data["pages"] and matched < 0.9 * max(total, len(ref.letters)):
        raise ValueError("Page count differs and too little text matches to move lines")
    pages = [[] for _ in range(ref.pages)]
    flow = [] if movable else None
    last_page = 0
    for p in ps:
        if all(r.get("table") for r in p.rows):
            for row in p.rows:
                if not movable and row["page"] < last_page:
                    raise ValueError("Unexpected table order")
                last_page = row["page"]
                append_cell(flow if movable else pages[last_page], p, row, ref, data)
            continue
        for row in rows_for(p, ref, data):
            if movable:
                flow.append(row)
                continue
            if row.page < last_page:
                raise ValueError("Unexpected page order")
            last_page = row.page
            pages[row.page].append(row)
    if movable:
        pages[0] = flow
        pages = repartition(pages)
    limits = [data["top"]+data["depth"]] * len(pages)
    for row in data["lines"]:
        if row.get("bottom"):
            number = row["page"]
            limits[number] = min(limits[number], row["y"]-row["up"]-data["em"]//3)
    for i, page in enumerate(pages):
        vertical(page, ref, data)
        if not separate(page, data["top"], limits[i], data["em"]):
            if ref.pages != data["pages"]:
                raise ValueError(f"Page {i+1} does not fit without overlapping content")
            if movable:
                return fit(dict(data, movable=False), path)
            # Native pagination has already validated its own line boxes.
            # Keep this page intact if the proposed breaks do not fit.
            pages[i] = [
                Line(p, row["a"], row["b"], i, row["y"], row["x"],
                     p.natural[row["a"]:row["b"]])
                for p in ps for row in p.rows if row["page"] == i
            ]
        else:
            pages[i] = list(expand_tables(page))
    payload = data["key"] + "|" + "|".join(",".join(map(encode, lines)) for lines in pages)
    return {"guides": payload, "native_pages": data["pages"], "pages": ref.pages,
            "matched": matched, "compared": total,
            "lines": sum(map(len, pages)), "fixed": sum(r.fixed for page in pages for r in page)}


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--title-date":
        print(title_date(Path(sys.argv[2])) or "")
        raise SystemExit(0)
    if len(sys.argv) != 2:
        raise SystemExit("usage: fit-tex-layout.py REFERENCE.pdf <measurements.json")
    try:
        json.dump(fit(json.load(sys.stdin), Path(sys.argv[1])), sys.stdout, separators=(",", ":"))
    except (KeyError, ValueError, RuntimeError, OSError) as exc:
        raise SystemExit(f"Cannot measure reference PDF: {exc}")
