#!/usr/bin/env python3
"""Card-based paper harness: ids and facts in cards, prose by the author.

See ../SKILL.md and ../references/cards.md. Every path comes from the harness
directory (the one holding harness.toml), found by --root or by walking up from
the current directory.

    python3 cards.py init DIR          # scaffold a new harness from the template
    python3 cards.py check             # schema, ids, cycles, stale prose, structure
    python3 cards.py status            # status ladder counts and open questions
    python3 cards.py graph             # export the knowledge-dependencies graph
    python3 cards.py render [--sections N] [--out NAME]
    python3 cards.py html              # static card viewer
    python3 cards.py read              # reading page (paper order, large type, comments)
    python3 cards.py impact ID...      # facts and prose to recheck after a change
    python3 cards.py anchor ID         # record current fingerprints in a prose card
    python3 cards.py terms [FILE] [--assumed PROFILE.json]
    python3 cards.py build [--no-pdf]  # check, TeX, PDF, viewer and reading page in one go
    python3 cards.py new KIND ID [--title T] [--requires A,B] [--explains X,Y]
"""
import argparse
import hashlib
import html as _html
import json
import re
import shutil
import subprocess
import sys
import tomllib
from pathlib import Path

import yaml

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
import pipeline  # noqa: E402

SKILL = Path(__file__).resolve().parents[1]
TEMPLATE = SKILL / 'assets' / 'template'
FACT_KINDS = {'definition', 'theorem', 'proposition', 'lemma', 'corollary', 'remark'}
PROP_KINDS = FACT_KINDS - {'definition', 'remark'}
STATUS = ['stated', 'drafted', 'gap-free', 'verified', 'lean']
ROLES = {'motivation', 'proof', 'remark', 'transition', 'intro'}
PROOF_MODES = {'fact', 'author', 'omit', 'appendix', 'later'}
ID_RE = re.compile(r'^[a-z][a-z0-9-]*$')
DEFAULT_MATHJAX = 'https://cdn.jsdelivr.net/npm/mathjax@3.2.2/es5/tex-svg-full.js'


# ---------------------------------------------------------------- harness location and settings

class Harness:
    def __init__(self, root):
        self.root = Path(root).resolve()
        p = self.root / 'harness.toml'
        self.cfg = tomllib.loads(p.read_text(encoding='utf-8')) if p.exists() else {}
        ws = self.cfg.get('workspace')
        if ws:
            self.workspace = (self.root / ws).resolve()
        else:
            ancestors = (self.root, *self.root.parents)
            self.workspace = next(
                (directory for directory in ancestors if (directory / 'fuzukue.toml').is_file()),
                next((directory for directory in ancestors if (directory / '.git').exists()), self.root),
            )

    def path(self, key, default):
        return self.root / (self.cfg.get(key) or default)

    cards_dir = property(lambda s: s.path('cards_dir', 'cards'))
    language = property(lambda s: s.cfg.get('language', 'en'))

    def rel(self, p):
        p = Path(p).resolve()
        try:
            return p.relative_to(self.workspace).as_posix()
        except ValueError:
            return p.as_posix()


def find_root(start=None):
    d = Path(start or Path.cwd()).resolve()
    for c in [d, *d.parents]:
        if (c / 'harness.toml').exists():
            return c
    sys.exit('no harness.toml here or above; pass --root or run `cards.py init DIR`')


# ---------------------------------------------------------------- loading

class Card:
    def __init__(self, path, text=None):
        self.path = path
        text = path.read_text(encoding='utf-8') if text is None else text
        m = re.match(r'^---\n(.*?)\n---\n?(.*)$', text, re.S)
        if not m:
            raise ValueError(f'{path.name}: missing YAML front matter')
        self.meta = yaml.safe_load(m.group(1)) or {}
        if not isinstance(self.meta, dict):
            raise ValueError(f'{path.name}: front matter is not a mapping')
        self.body = m.group(2)
        self.sections = {}
        cur = None
        for line in self.body.splitlines(keepends=True):
            h = re.match(r'^## (.+?)\s*$', line)
            if h:
                cur = h.group(1)
                self.sections[cur] = ''
            elif cur is not None:
                self.sections[cur] += line

    id = property(lambda s: s.meta.get('id'))
    kind = property(lambda s: s.meta.get('kind'))
    is_fact = property(lambda s: s.kind in FACT_KINDS)
    requires = property(lambda s: list(s.meta.get('requires') or []))

    def sec(self, name):
        return self.sections.get(name, '').strip()

    def fingerprint(self):
        norm = ' '.join((self.sec('Statement') + '\n' + self.sec('Proof')).split())
        return hashlib.sha256(norm.encode()).hexdigest()[:8]


def load_cards(h):
    cards, errors = {}, []
    for p in sorted(h.cards_dir.glob('*/*.md')):
        try:
            c = Card(p)
        except Exception as e:  # noqa: BLE001 - report every unreadable card
            errors.append(str(e))
            continue
        if not c.id or not ID_RE.match(str(c.id)):
            errors.append(f'{h.rel(p)}: bad or missing id')
            continue
        if c.id in cards:
            errors.append(f'{h.rel(p)}: duplicate id {c.id}')
            continue
        if p.stem != c.id:
            errors.append(f'{h.rel(p)}: file name differs from id {c.id}')
        cards[c.id] = c
    return cards, errors


def load_structure(h):
    p = h.path('structure', 'structure.yaml')
    return yaml.safe_load(p.read_text(encoding='utf-8')) if p.exists() else None


def structure_items(st):
    """Yield (section_index, section_title, card_id, options) in reading order."""
    for i, sec in enumerate(st.get('sections') or []):
        for it in sec.get('items') or []:
            if isinstance(it, str):
                yield i, sec['title'], it, {}
            elif 'subsection' in it:
                yield i, sec['title'], '', {'_subsection': it['subsection'], '_label': it.get('label')}
            elif 'proof_of' in it:
                yield i, sec['title'], it['proof_of'], {'_proof_only': True}
            else:
                it = dict(it)
                cid = it.pop('card')
                yield i, sec['title'], cid, it
    for it in st.get('appendix') or []:
        if isinstance(it, str):
            yield None, 'Appendix', it, {}
        else:
            yield None, 'Appendix', it['card'], {k: v for k, v in it.items() if k != 'card'}


# ---------------------------------------------------------------- checks

def placement_warnings(cards, pos, proof_pos):
    """A lemma stands just before its first use: warn when that use is in another section.

    Allowed: a result used in several sections (a shared tool stays before the first),
    a result used by two or more results of the section holding the proof of a theorem
    (a tool of the main proof, kept in the devices section), and the last result of a
    section when a theorem uses it (the closing result of a section of devices for the
    main proof). Remarks citing a result are not uses."""
    def at(u):
        return proof_pos.get(u, pos[u])
    proof_secs = {at(u)[1] for u in pos if cards[u].kind == 'theorem'}
    out = []
    for cid, (n, si) in pos.items():
        c = cards[cid]
        if c.kind not in PROP_KINDS - {'theorem'}:
            continue
        label = card_label(c)
        users = [u for u in pos if u != cid and (si is None or at(u)[0] > n)
                 and cards[u].kind != 'remark' and cards[u].meta.get('role') != 'remark'
                 and (cid in cards[u].requires or
                 re.search(r'\\[cC]?ref\{[^}]*\b' + re.escape(label) + r'\b', cards[u].body))]
        if not users:
            continue
        first = min(users, key=lambda u: at(u)[0])
        if at(first)[1] == si and si is not None:
            continue
        if len({at(u)[1] for u in users}) > 1:
            continue
        if len(users) > 1 and {at(u)[1] for u in users} <= proof_secs:
            continue
        last = max((m for m, (k, s2) in pos.items() if s2 == si and cards[m].kind in PROP_KINDS),
                   key=lambda m: pos[m][0])
        if last == cid and any(cards[u].kind == 'theorem' for u in users):
            continue
        out.append(f'PLACEMENT {cid} is first used by {first} in another section; place it just before that use')
    return out


DISPLAY_RE = re.compile(r'\\\[(.*?)\\\]|\\begin\{(equation|align|gather|multline)\*?\}(.*?)\\end\{\2\*?\}', re.S)
DISPLAY_TEXT_RE = re.compile(r'\\text(?:up|rm)?\{([^{}]*)\}')
DISPLAY_WORDS = 4


def display_text_warnings(cards):
    """Prose stays out of displays: a display line keeps at most a short qualifier."""
    out = []
    for c in cards.values():
        for m in DISPLAY_RE.finditer(c.body):
            for line in (m.group(1) or m.group(3) or '').split('\\\\'):
                texts = DISPLAY_TEXT_RE.findall(line)
                n = sum(len(re.findall(r'[A-Za-z]+(?:\.[A-Za-z]+)*', x)) for x in texts)
                if n > DISPLAY_WORDS:
                    words = ' '.join(x.strip() for x in texts)
                    out.append(f'DISPLAYTEXT {c.id}: "{words}" puts {n} words of prose in a display; '
                               'move the condition into the sentence')
    return out


SYMDEF_RE = re.compile(r'((?:\\[A-Za-z]+|[A-Za-z])(?:_\{[^{}]*\}|_\\[A-Za-z]+|_[A-Za-z0-9])?)'
                       r'\s*(?:\([^()]*\))?\s*\\coloneqq')
TOOL_RE = re.compile(r"\b(?:[A-Z][a-z]+(?:--[A-Z][a-z]+)?(?:'s)? (?:theorem|lemma|inequality|formula|principle)"
                     r"|the [a-z-]+ (?:convergence|selection|fixed-point|closed graph) theorem"
                     r"|(?:Fubini|Tonelli|Fatou)'s (?:theorem|lemma))")
SENT_RE = re.compile(r'(?<=[.!?])\s+(?=[A-Z\\$])')


def proof_symbols(proof):
    """Symbols a proof names with \\coloneqq: (symbol, position, uses other than the definition, named ahead).

    A symbol is named ahead when its defining expression has not appeared earlier in the proof and
    its first use comes two or more sentences later: the reader carries a name whose purpose is not
    yet visible (a candidate for reading, not a verdict)."""
    out = []
    for m in SYMDEF_RE.finditer(proof):
        sym = m.group(1)
        pat = re.escape(sym) + (r'(?![A-Za-z])' if sym[-1].isalpha() else '')
        uses = len(re.findall(pat, proof)) - 1  # a 'where' clause may name an expression after its use
        rhs = re.sub(r'\s+', '', re.split(r'\$|\\\]|\\quad|,\s|\.\s', proof[m.end():], maxsplit=1)[0])[:12]
        before = re.sub(r'\s+', '', proof[:m.start()])
        later = [u.start() for u in re.finditer(pat, proof) if u.start() > m.end()]
        gap = len(SENT_RE.findall(proof[m.end():later[0]])) if later else 0
        used_before = re.search(pat, proof[:m.start()]) is not None  # a 'where' clause names after use
        ahead = bool(rhs) and rhs not in before and gap >= 2 and not used_before
        out.append((sym, m.start(), uses, ahead))
    return out


def proof_load(c):
    """Indicators of the cognitive load of a proof (rules on deriving before naming, live symbols, tools)."""
    proof = c.sec('Proof') or ''
    if not proof.strip():
        return None
    syms = proof_symbols(proof)
    first = SENT_RE.split(proof.strip(), 1)[0]
    return {
        'id': c.id,
        'words': len(re.findall(r'[A-Za-z]+', re.sub(r'\$[^$]*\$|\\\[.*?\\\]', ' ', proof, flags=re.S))),
        'displays': len(DISPLAY_RE.findall(proof)),
        'symbols': [(s, u) for s, _, u, _ in syms],
        'named_ahead': [s for s, _, _, ah in syms if ah],
        'tools': sorted(set(TOOL_RE.findall(proof))),
        'opens_by_naming': '\\coloneqq' in first,
    }


def proof_load_warnings(cards):
    out = []
    for c in cards.values():
        if c.kind not in PROP_KINDS:
            continue
        ld = proof_load(c)
        if not ld:
            continue
        if ld['opens_by_naming']:
            out.append(f'NAMEFIRST {c.id}: the proof opens by naming an object; derive it first, then name it')
        for s, u in ld['symbols']:
            if u <= 1:
                out.append(f'ONCESYMBOL {c.id}: {s} is named but used {u} time(s) besides its definition; write the expression instead')
    return out


def cmd_load(h, a):
    cards, _ = load_cards(h)
    rows = [ld for c in cards.values() if c.kind in PROP_KINDS for ld in [proof_load(c)] if ld]
    rows.sort(key=lambda r: (len(r['symbols']) + len(r['tools']), r['words']), reverse=True)
    if a.json:
        print(json.dumps(rows, ensure_ascii=False, indent=1))
        return 0
    once = {r['id']: [s for s, u in r['symbols'] if u <= 1] for r in rows}
    for r in rows:
        syms = ', '.join(f'{s}×{u}' for s, u in r['symbols']) or '-'
        print(f"{r['id']}: {r['words']} words, {r['displays']} displays, "
              f"{len(r['symbols'])} named [{syms}], {len(r['tools'])} tools [{'; '.join(r['tools']) or '-'}]"
              + (f" NAMEAHEAD [{', '.join(r['named_ahead'])}]" if r['named_ahead'] else '')
              + (f" ONCESYMBOL [{', '.join(once[r['id']])}]" if once[r['id']] else '')
              + (' NAMEFIRST' if r['opens_by_naming'] else ''))
    return 0


def evidence_fingerprints(h, ns, cache):
    """Read fingerprints from a local method harness or an explicit JSON snapshot."""
    if ns in cache:
        return cache[ns]
    try:
        evidence = h.cfg.get("evidence", {})
        conf = evidence.get(ns) if isinstance(evidence, dict) else None
        if not isinstance(conf, dict) or set(conf) not in ({"method_root"}, {"fingerprints"}):
            raise ValueError(f"set method_root or fingerprints in [evidence.{ns}]")
        if "method_root" in conf:
            script = SKILL.parent / "method-harness/scripts/method.py"
            root = (h.root / conf["method_root"]).resolve()
            if not root.is_relative_to(h.workspace):
                raise ValueError("method_root must stay inside the workspace")
            out = subprocess.run(
                [sys.executable, "-B", str(script), "--root", str(root), "fingerprints"],
                cwd=h.root, capture_output=True, encoding="utf-8", check=True, timeout=60,
            )
            data = json.loads(out.stdout)
        else:
            snapshot = (h.root / conf["fingerprints"]).resolve()
            if not snapshot.is_relative_to(h.workspace):
                raise ValueError("fingerprints must stay inside the workspace")
            data = json.loads(snapshot.read_text(encoding="utf-8"))
        if not isinstance(data, dict) or any(
            not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{8}", value)
            for value in data.values()
        ):
            raise ValueError("expected an object mapping card IDs to 8-digit fingerprints")
        cache[ns] = (data, None)
    except (OSError, ValueError, TypeError) as error:
        cache[ns] = (None, f"evidence source {ns} failed: {error}")
    except subprocess.SubprocessError as error:
        detail = (getattr(error, "stderr", "") or "").strip().splitlines()
        cache[ns] = (None, f"evidence source {ns} failed: {detail[-1] if detail else error}")
    return cache[ns]


def check_evidence(h, cards, errors, warn):
    """Reverse staleness: prose or facts that cite code, runs or figures kept by another harness."""
    cache = {}
    for c in cards.values():
        refs = c.meta.get('evidence', [])
        if not isinstance(refs, list):
            errors.append(f'{c.id}: evidence must be a list of ns:id')
            continue
        anchors = c.meta.get('evidence_anchors', {})
        if not isinstance(anchors, dict):
            errors.append(f'{c.id}: evidence_anchors must be a mapping')
            continue
        for ref in refs:
            ns, _, rid = ref.partition(':') if isinstance(ref, str) else ("", "", "")
            fps, err = evidence_fingerprints(h, ns, cache) if rid else (None, f'evidence {ref} must be ns:id')
            if err:
                errors.append(f'{c.id}: {err}')
            elif rid not in fps:
                errors.append(f'{c.id}: evidence {ref} not found')
            elif ref not in anchors:
                warn.append(f'{c.id}: no anchor for evidence {ref} (run anchor)')
            elif anchors[ref] != fps[rid]:
                warn.append(f'STALE {c.id}: evidence {ref} changed since this text was written')


def check(h, cards, errors):
    errors, warn = list(errors), []
    check_evidence(h, cards, errors, warn)
    for c in cards.values():
        k = c.kind
        if k == 'explanation':
            if c.meta.get('role') not in ROLES:
                errors.append(f'{c.id}: role must be one of {sorted(ROLES)}')
            anchors = c.meta.get('anchors') or {}
            for x in c.meta.get('explains') or []:
                if x not in cards or not cards[x].is_fact:
                    errors.append(f'{c.id}: explains unknown fact card {x}')
                elif x not in anchors:
                    warn.append(f'{c.id}: no anchor for {x} (run anchor)')
                elif anchors[x] != cards[x].fingerprint():
                    warn.append(f'STALE {c.id}: {x} changed since this text was written')
        elif k in FACT_KINDS:
            status = c.meta.get('status')
            if status not in STATUS:
                errors.append(f'{c.id}: status must be one of {STATUS}')
            if not c.sec('Statement'):
                errors.append(f'{c.id}: empty Statement')
            if k in PROP_KINDS and status not in (None, 'stated') and not c.sec('Proof'):
                errors.append(f'{c.id}: status {status} but no Proof')
            lean = c.meta.get('lean')
            if lean is not None and not (isinstance(lean, list) and all(isinstance(x, str) and x for x in lean)):
                errors.append(f'{c.id}: lean must be a list of declaration names')
            if status == 'lean' and not lean:
                errors.append(f'{c.id}: status lean but no lean declarations')
            for r in c.requires:
                if r in cards:
                    continue
                ns, _, rid = r.partition(':')
                ext = (h.cfg.get('external_harnesses') or {}).get(ns) if rid else None
                if ext is None:
                    errors.append(f'{c.id}: requires unknown card {r}')
                elif not any((h.root / ext / 'cards').glob(f'*/{rid}.md')):
                    errors.append(f'{c.id}: requires {r}, but {ext}/cards has no card {rid}')
        else:
            errors.append(f'{c.id}: unknown kind {k}')
    # hard cycles among fact cards
    seen, stack, cycles = {}, [], []

    def visit(u):
        seen[u] = 1
        stack.append(u)
        for v in cards[u].requires:
            if v not in cards:
                continue
            if seen.get(v) == 1:
                cycles.append(stack[stack.index(v):] + [v])
            elif v not in seen:
                visit(v)
        stack.pop()
        seen[u] = 2

    for u in sorted(cards):
        if cards[u].is_fact and u not in seen:
            visit(u)
    errors += ['cycle: ' + ' -> '.join(cy) for cy in cycles]
    st = load_structure(h)
    if st:
        pos, proof_pos, later = {}, {}, set()
        for n, (si, _, cid, opt) in enumerate(structure_items(st)):
            if opt.get('_subsection'):
                continue
            if cid not in cards:
                errors.append(f'structure: unknown card {cid}')
                continue
            if opt.get('_proof_only'):
                if cid in proof_pos:
                    errors.append(f'structure: proof of {cid} appears twice')
                proof_pos[cid] = (n, si)
                continue
            if opt.get('proof') == 'later':
                later.add(cid)
            if cid in pos:
                errors.append(f'structure: {cid} appears twice')
            pos[cid] = (n, si)
            if opt.get('proof') and opt['proof'] not in PROOF_MODES:
                errors.append(f'structure: {cid}: proof must be one of {sorted(PROOF_MODES)}')
        for cid in sorted(later - set(proof_pos)):
            errors.append(f'structure: {cid} has proof: later but no {{proof_of: {cid}}} item')
        for cid in sorted(set(proof_pos) - later):
            errors.append(f'structure: {{proof_of: {cid}}} needs {{card: {cid}, proof: later}}')
        for cid in sorted(set(proof_pos) & later):
            if cid in pos and proof_pos[cid][0] < pos[cid][0]:
                errors.append(f'structure: the proof of {cid} comes before its statement')
        external = set(st.get('external') or [])
        for cid, (n, _) in pos.items():
            if cid in proof_pos:
                n = proof_pos[cid][0]
            for r in cards[cid].requires:
                if r in external:
                    continue
                if r not in pos:
                    warn.append(f'MISSING {cid} needs {r}, which is not in the structure')
                elif pos[r][0] > n:
                    warn.append(f'FORWARD {cid} uses {r} ({"appendix" if pos[r][1] is None else "later"})')
        warn += placement_warnings(cards, pos, proof_pos)
        unused = sorted(c for c in cards if cards[c].is_fact and c not in pos)
        if unused:
            warn.append(f'UNUSED fact cards ({len(unused)}): ' + ', '.join(unused))
    known = {card_label(c) for c in cards.values() if c.is_fact} | set(cards)
    warn += _xref().warnings(cards, st, known)
    warn += _exemplar().warnings(h, cards)
    warn += display_text_warnings(cards)
    return errors, warn


# ---------------------------------------------------------------- commands

def cmd_init(a):
    dest = Path(a.dir).resolve()
    dest.mkdir(parents=True, exist_ok=True)
    clash = [p.name for p in TEMPLATE.iterdir() if (dest / p.name).exists()]
    if clash:
        sys.exit(f'refusing to overwrite in {dest}: {", ".join(sorted(clash))}')
    for p in TEMPLATE.iterdir():
        (shutil.copytree if p.is_dir() else shutil.copy2)(p, dest / p.name)
    for sub in ('def', 'prop', 'expl'):
        (dest / 'cards' / sub).mkdir(parents=True, exist_ok=True)
    print(f'harness created in {dest}')
    return 0


def cmd_check(h, a):
    cards, errors = load_cards(h)
    errors, warn = check(h, cards, errors)
    warn += pipeline.outdated(h)
    if a.json:
        print(json.dumps({'cards': len(cards), 'errors': errors, 'warnings': warn}, ensure_ascii=False, indent=1))
    else:
        for w in warn:
            print('warn:', w)
        for e in errors:
            print('error:', e)
        print(f'{len(cards)} cards, {len(errors)} errors, {len(warn)} warnings')
    return 1 if errors else 0


def cmd_status(h, a):
    cards, _ = load_cards(h)
    by = {}
    for c in cards.values():
        if c.is_fact:
            by.setdefault(c.meta.get('status'), []).append(c.id)
    for s in STATUS:
        print(f'{s:9s} {len(by.get(s, [])):3d}')
    print(f'explanations {sum(c.kind == "explanation" for c in cards.values())}')
    stale_outputs = pipeline.outdated(h)
    outs = pipeline.read_stamps(h).get('outputs', {})
    print('outputs:', 'not built yet (run build)' if not outs else
          'up to date' if not stale_outputs else f'{len(stale_outputs)} outdated (run build)')
    qs = [(c.id, c.meta['questions']) for c in cards.values() if c.meta.get('questions')]
    if qs:
        print('\nopen questions:')
        for cid, xs in qs:
            for x in xs:
                print(f'  [{cid}] {x}')
    return 0


def cmd_graph(h, a):
    """Export fact cards to the knowledge-dependencies schema (version 1)."""
    cards, _ = load_cards(h)
    kinds = {'definition': 'definition', 'lemma': 'lemma'}
    nodes = []
    for c in sorted(cards.values(), key=lambda c: c.id):
        if not c.is_fact:
            continue
        nodes.append(dict(id=c.id, kind=kinds.get(c.kind, 'theorem'),
                          statement=' '.join(c.sec('Statement').split()) or c.id,
                          source=dict(path=h.rel(c.path), locator='## Statement and ## Proof'),
                          requires=sorted(set(r for r in c.requires if r in cards))))
    g = dict(schema_version=1, scope='All fact cards of the harness.',
             coverage=dict(status='partial',
                           note='Generated from card requires lists by cards.py graph; edges are as declared in the cards.'),
             nodes=nodes)
    out = h.path('graph', 'dependencies.yaml')
    out.write_text(yaml.safe_dump(g, allow_unicode=True, sort_keys=False, width=100), encoding='utf-8')
    print(f'{len(nodes)} nodes -> {h.rel(out)}')
    return 0


def dependents(cards, seeds):
    rev = {}
    for c in cards.values():
        for r in c.requires:
            rev.setdefault(r, set()).add(c.id)
    out, todo = set(seeds), list(seeds)
    while todo:
        for v in rev.get(todo.pop(), ()):
            if v not in out:
                out.add(v)
                todo.append(v)
    return out


def cmd_impact(h, a):
    cards, _ = load_cards(h)
    for i in a.ids:
        if i not in cards:
            sys.exit(f'unknown card {i}')
    facts = dependents(cards, a.ids)
    ex = sorted(c.id for c in cards.values() if c.kind == 'explanation' and set(c.meta.get('explains') or []) & facts)
    print('facts to recheck:', ', '.join(sorted(facts)))
    print('explanations to reread:', ', '.join(ex) or '-')
    return 0


def cmd_anchor(h, a):
    cards, _ = load_cards(h)
    c = cards.get(a.id)
    if not c or (c.kind != 'explanation' and not c.meta.get('evidence')):
        sys.exit(f'{a.id} is not an explanation card and cites no evidence')
    text = c.path.read_text(encoding='utf-8')
    m = re.match(r'^---\n(.*?)\n---\n?', text, re.S)
    meta = yaml.safe_load(m.group(1))
    if c.kind == 'explanation':
        meta['anchors'] = {x: cards[x].fingerprint() for x in meta.get('explains') or [] if x in cards}
    if meta.get('evidence'):
        cache, found = {}, {}
        for ref in meta['evidence']:
            ns, _, rid = str(ref).partition(':')
            fps, err = evidence_fingerprints(h, ns, cache)
            if err or rid not in (fps or {}):
                sys.exit(f'{a.id}: cannot anchor evidence {ref}: {err or "not found"}')
            found[ref] = fps[rid]
        meta['evidence_anchors'] = found
        print(f'{a.id}: evidence_anchors', found)
    c.path.write_text('---\n' + yaml.safe_dump(meta, allow_unicode=True, sort_keys=False) + '---\n' + text[m.end():],
                      encoding='utf-8')
    if c.kind == 'explanation':
        print(f'{a.id}: anchors', meta['anchors'])
    return 0


# ---------------------------------------------------------------- render

THEOREMS = r"""\theoremstyle{plain}
\newtheorem{theorem}{Theorem}[section]
\newtheorem{proposition}[theorem]{Proposition}
\newtheorem{lemma}[theorem]{Lemma}
\newtheorem{corollary}[theorem]{Corollary}
\theoremstyle{definition}
\newtheorem{definition}[theorem]{Definition}
\theoremstyle{remark}
\newtheorem{remark}[theorem]{Remark}
"""

HEADS = {
    'en': '% !TeX program = pdflatex\n\\documentclass[11pt]{amsart}\n'
          '\\usepackage{amsmath,amssymb,amsthm,mathtools}\n\\usepackage{enumitem}\n\\usepackage[hidelinks]{hyperref}\n',
    # upLaTeX + dvipdfmx, the usual engine for Japanese mathematical manuscripts
    'ja': '% !TeX program = uplatex\n\\documentclass[uplatex,dvipdfmx,11pt]{jsarticle}\n'
          '\\usepackage{amsmath,amssymb,amsthm,mathtools}\n\\usepackage{enumitem}\n\\usepackage[dvipdfmx,hidelinks]{hyperref}\n',
}


def preamble(h, title):
    if h.cfg.get('preamble'):
        return h.path('preamble', '').read_text(encoding='utf-8').rstrip() + '\n'
    head = HEADS.get(h.language)
    if head is None:
        sys.exit(f'no built-in preamble for language {h.language!r}; set preamble = "FILE" in harness.toml')
    macros = h.path('macros', 'macros.tex')
    extra = macros.read_text(encoding='utf-8') if h.cfg.get('macros') or macros.exists() else ''
    author = h.cfg.get('author', '')
    return head + '\n' + THEOREMS + '\n' + extra + f'\n\\title{{{title}}}\n\\author{{{author}}}\n\\date{{\\today}}\n'


def card_label(c):
    return c.meta.get('label') or f'card:{c.id}'


REF_COMMAND = 'ref'   # set from harness.toml `ref_command` (e.g. "Cref" with cleveref) at render time


def link_refs(text, cards):
    """Turn bare card labels and bare card ids in running text into \\ref (or the configured command)."""
    labels = {card_label(c) for c in cards.values() if c.is_fact}
    ids = {c.id: c for c in cards.values() if c.is_fact}
    out = re.sub(r'(?<![{A-Za-z0-9_:-])([a-z]+:[a-z0-9-]+)(?![A-Za-z0-9_}-])',
                 lambda m: f'\\{REF_COMMAND}{{{m.group(1)}}}' if m.group(1) in labels else m.group(0), text)
    for cid in sorted(ids, key=len, reverse=True):
        out = re.sub(r'(?<![{A-Za-z0-9_:-])' + re.escape(cid) + r'(?![A-Za-z0-9_}-])',
                     lambda m, c=ids[cid]: '\\' + REF_COMMAND + '{' + card_label(c) + '}', out)
    return out


def _reader():
    sys.path.insert(0, str(SKILL / 'scripts'))
    import reader
    return reader


def render_card(cards, cid, opt, author_proofs):
    c = cards[cid]
    if c.kind == 'explanation':
        return '' if c.meta.get('role') == 'proof' else f'% card {cid}\n{c.body.strip()}\n'
    # braces keep a ']' inside the title (e.g. \cite[...]) out of the optional argument
    title = f'[{{{c.meta["title"]}}}]' if c.meta.get('title') else ''
    out = [f'% card {cid} ({c.meta.get("status")})', f'\\begin{{{c.kind}}}{title}\\label{{{card_label(c)}}}',
           link_refs(_reader().external_steps_display(c.sec('Statement'), opt['_stepped']), cards), f'\\end{{{c.kind}}}']
    if opt.get('_proof_only'):
        body = (author_proofs[cid].body.strip() if cid in author_proofs else link_refs(_reader().external_steps_display(
            _reader().proof_display(cid, c.sec('Proof'), opt['_stepped']), opt['_stepped']), cards))
        ja = {'theorem': '定理', 'proposition': '命題', 'lemma': '補題', 'corollary': '系'}
        head = (f'{{\\{REF_COMMAND}{{{card_label(c)}}}の証明}}' if opt.get('_lang') == 'ja' and REF_COMMAND != 'ref'
                else f'{{{ja.get(c.kind, "")}\\ref{{{card_label(c)}}}の証明}}' if opt.get('_lang') == 'ja'
                else f'{{Proof of {c.kind.capitalize()}~\\ref{{{card_label(c)}}}}}')
        return '\n'.join([f'% proof of {cid}', f'\\begin{{proof}}[{head}]', body, '\\end{proof}']) + '\n'
    if c.kind in PROP_KINDS:
        mode = opt.get('proof') or ('author' if cid in author_proofs else 'fact')
        if mode == 'later':
            return '\n'.join(out) + '\n'
        if mode == 'author' and cid in author_proofs:
            out += ['\\begin{proof}', author_proofs[cid].body.strip(), '\\end{proof}']
        elif mode in ('fact', 'author') and c.sec('Proof'):
            proof = link_refs(_reader().external_steps_display(
                _reader().proof_display(cid, c.sec('Proof'), opt['_stepped']), opt['_stepped']), cards)
            out += [f'% agent reference proof ({cid})', '\\begin{proof}', proof, '\\end{proof}']
        elif mode == 'appendix':
            out += ['\\noindent\\emph{Proof in the appendix.}']
    return '\n'.join(out) + '\n'


def heading_tex(title, plain):
    """A heading that may contain \\Cref{..}: the PDF bookmark gets the resolved number."""
    if not _xref().REF_RE.search(title):
        return title
    return f'\\texorpdfstring{{{title}}}{{{_xref().plain_refs(title, plain)}}}'


def section_head(st, si, stitle, plain=None):
    """\\section with the optional `label:` of that section in structure.yaml."""
    sec = (st.get('sections') or [])[si]
    star = '*' if sec.get('numbered') is False else ''
    label = None if star else sec.get('label')
    return f'\\section{star}{{{heading_tex(stitle, plain or {})}}}' + (f'\\label{{{label}}}' if label else '') + '\n'


def _xref():
    sys.path.insert(0, str(SKILL / 'scripts'))
    import xref
    return xref


def _exemplar():
    sys.path.insert(0, str(SKILL / 'scripts'))
    import exemplar
    return exemplar


def cmd_exemplar(h, a):
    paths = a.paths or [str((h.root / p).resolve()) for p in h.cfg.get('exemplar') or []]
    if not paths:
        print('no exemplar: name files on the command line or set exemplar = [...] in harness.toml')
        return 1
    print(_exemplar().compare(h, load_cards(h)[0], paths, n=a.n, min_count=a.min))
    return 0


def cross_refs(cards, st, author_proofs):
    """Equation numbers and the plain-text targets used for headings (see xref.py)."""
    xref, items = _xref(), list(structure_items(st))
    eqnums, _ = xref.equation_numbers(xref.printed_texts(cards, items, PROP_KINDS, author_proofs))
    plain = {lab: ('Section', n) for lab, n in xref.section_numbers(st).items()}
    plain.update({lab: ('Equation', n) for lab, n in eqnums.items()})
    names = _reader().KIND_NAMES
    plain.update({card_label(cards[c]): (names[cards[c].kind], n)
                  for c, n in _reader().numbering(cards, items, FACT_KINDS).items()})
    return eqnums, plain


def cmd_render(h, a):
    global REF_COMMAND
    REF_COMMAND = h.cfg.get('ref_command', 'ref')
    cards, _ = load_cards(h)
    st = load_structure(h)
    if not st:
        sys.exit('no structure.yaml')
    if (a.out or '') == 'main.tex':
        sys.exit('refusing to write main.tex: it would clash with a hand-written root; choose another name')
    author_proofs = {x: c for c in cards.values() if c.kind == 'explanation' and c.meta.get('role') == 'proof'
                     for x in c.meta.get('explains') or []}
    title = st.get('title') or h.cfg.get('title') or 'Draft'
    stepped = _reader().stepped_ids(cards, _reader().step_references(cards))
    eqnums, plain = cross_refs(cards, st, author_proofs)
    body, cur, appendix = [], object(), False
    for si, stitle, cid, opt in structure_items(st):
        if opt.get('_subsection') and (a.sections is None or (si is not None and si < a.sections)):
            if si != cur:
                body.append(section_head(st, si, stitle, plain))
                cur = si
            sub_label = f'\\label{{{opt["_label"]}}}' if opt.get('_label') else ''
            body.append(f'\\subsection{{{heading_tex(opt["_subsection"], plain)}}}{sub_label}\n')
            continue
        if cid not in cards or (a.sections is not None and (si is None or si >= a.sections)):
            continue
        if cid == h.cfg.get('abstract_card'):
            continue
        if si is None and not appendix:
            body.append(f'\\appendix\n\\section{{{h.cfg.get("appendix_title", "Deferred proofs")}}}\n')
            appendix = True
        elif si is not None and si != cur:
            body.append(section_head(st, si, stitle, plain))
            cur = si
        body.append(render_card(cards, cid, {**opt, '_stepped': stepped, '_lang': h.language}, author_proofs))
    bib = ''
    if h.cfg.get('bibliography'):
        bibfile = h.path('bibliography', '').resolve()
        bib = f'\n\\bibliographystyle{{amsplain}}\n\\bibliography{{{bibfile.with_suffix("").as_posix()}}}\n'
    out = h.path('paper_dir', 'paper') / (a.out or 'cards.tex')
    out.parent.mkdir(parents=True, exist_ok=True)
    ab = cards.get(h.cfg.get('abstract_card') or '')
    abstract = f'\\begin{{abstract}}\n{link_refs(ab.body.strip(), cards)}\n\\end{{abstract}}\n' if ab else ''
    out.write_text(preamble(h, title) + '\\begin{document}\n' + abstract + '\\maketitle\n\n' + _xref().tag_displays('\n'.join(body), eqnums) + bib + '\\end{document}\n',
                   encoding='utf-8')
    pipeline.write_stamp(h, f'tex:{out.name}')
    print(f'-> {h.rel(out)}')
    return 0


# ---------------------------------------------------------------- html viewer

def tex_to_html(text, label_map, ids):
    t = _html.escape(text.strip(), quote=False)
    t = re.sub(r'\\label\{[^}]*\}', '', t)

    def ref(m):
        lab = m.group(2)
        cid = label_map.get(lab) or (lab if lab in ids else None)
        return f'<a href="#{cid}">{lab}</a>' if cid else f'<code>{lab}</code>'

    t = re.sub(r'\\(ref|eqref|Cref|cref)\{([^}]*)\}', ref, t)
    for env, tag in (('enumerate', 'ol'), ('itemize', 'ul')):
        t = re.sub(r'\\begin\{' + env + r'\}(\[[^\]]*\])?', f'<{tag}>', t)
        t = t.replace(r'\end{' + env + '}', f'</li></{tag}>')
    t = re.sub(r'<(ol|ul)>\s*\\item', r'<\1><li>', t)
    t = re.sub(r'\\item\b', '</li><li>', t)
    t = re.sub(r'\\emph\{([^{}]*)\}', r'<em>\1</em>', t)
    t = re.sub(r'\\textbf\{([^{}]*)\}', r'<strong>\1</strong>', t)
    t = t.replace('~', ' ')
    for cid in sorted(ids, key=len, reverse=True):
        t = re.sub(r'(?<![A-Za-z0-9_#-])' + re.escape(cid) + r'(?![A-Za-z0-9_-])', f'<a href="#{cid}">{cid}</a>', t)
    return ''.join(f'<p>{x.strip()}</p>' for x in re.split(r'\n\s*\n', t) if x.strip())


def cmd_html(h, a):
    cards, errors0 = load_cards(h)
    st = load_structure(h) or {}
    ids = set(cards)
    label_map = {c.meta['label']: c.id for c in cards.values() if c.meta.get('label')}
    rev, explained = {}, {}
    for c in cards.values():
        for r in c.requires:
            rev.setdefault(r, []).append(c.id)
        if c.kind == 'explanation':
            for x in c.meta.get('explains') or []:
                explained.setdefault(x, []).append(c.id)
    errors, warn = check(h, cards, errors0)
    stale = {w.split()[1].rstrip(':') for w in warn if w.startswith('STALE')}
    order, seen, toc = [], set(), []
    for _, stitle, cid, opt in (structure_items(st) if st else []):
        if cid in cards and cid not in seen and not opt.get('_proof_only'):
            if not toc or toc[-1][0] != stitle:
                toc.append((stitle, []))
            toc[-1][1].append(cid)
            order.append(cid)
            seen.add(cid)
    rest = sorted(c for c in cards if c not in seen)
    if rest:
        toc.append(('Not in structure', rest))
        order += rest

    def chip(cid):
        c = cards.get(cid)
        return f'<a class="chip s-{c.meta.get("status", c.kind) if c else "x"}" href="#{cid}">{cid}</a>'

    out = []
    for cid in order:
        c = cards[cid]
        status = c.meta.get('status', 'explanation')
        head = f'<span class="kind">{c.kind}</span> <span class="badge s-{status}">{status}</span>'
        if cid in stale:
            head += ' <span class="badge stale">STALE</span>'
        title = c.meta.get('title') or ''
        meta = []
        if c.meta.get('label'):
            meta.append(f'label <code>{c.meta["label"]}</code>')
        if c.meta.get('source'):
            meta.append(f'source <code>{_html.escape(str(c.meta["source"]))}</code>')
        if c.meta.get('lean'):
            meta.append('lean ' + ' '.join(f'<code>{_html.escape(x)}</code>' for x in c.meta['lean']))
        meta.append(f'file <code>{_html.escape(h.rel(c.path))}</code>')
        if c.is_fact:
            meta.append(f'fingerprint <code>{c.fingerprint()}</code>')
        body = []
        if c.kind == 'explanation':
            body.append(f'<div class="sec expl">{tex_to_html(c.body, label_map, ids)}</div>')
        else:
            for name in ('Statement', 'Proof', 'Shortcuts', 'Notes'):
                if c.sec(name):
                    cls = 'stmt' if name == 'Statement' else name.lower()
                    body.append(f'<div class="sec {cls}"><h4>{name}</h4>{tex_to_html(c.sec(name), label_map, ids)}</div>')
        if c.meta.get('questions'):
            body.append('<div class="sec questions"><h4>Open questions</h4><ul>' +
                        ''.join(f'<li>{_html.escape(str(x))}</li>' for x in c.meta['questions']) + '</ul></div>')
        rel = []
        if c.requires:
            rel.append('uses: ' + ' '.join(chip(x) for x in c.requires))
        if rev.get(cid):
            rel.append('used by: ' + ' '.join(chip(x) for x in sorted(rev[cid])))
        if explained.get(cid):
            rel.append('explained in: ' + ' '.join(chip(x) for x in sorted(explained[cid])))
        if c.kind == 'explanation' and c.meta.get('explains'):
            rel.append('explains: ' + ' '.join(chip(x) for x in c.meta['explains']))
        search = _html.escape((cid + ' ' + title + ' ' + c.body).lower())
        out.append(f'<article id="{cid}" class="card" data-search="{search}">'
                   f'<header><h3>{cid}</h3><div class="title">{_html.escape(title)}</div><div>{head}</div></header>'
                   f'<div class="meta">{" · ".join(meta)}</div>{"".join(body)}<div class="rel">{"<br>".join(rel)}</div></article>')
    nav = ''.join(f'<details open><summary>{_html.escape(t)}</summary>' +
                  ''.join(f'<a class="nav s-{cards[c].meta.get("status", "explanation")}" href="#{c}">{c}</a>' for c in cs) +
                  '</details>' for t, cs in toc)
    counts = {}
    for c in cards.values():
        k = c.meta.get('status', 'explanation')
        counts[k] = counts.get(k, 0) + 1
    summary = ' '.join(f'<span class="badge s-{k}">{k} {v}</span>' for k, v in sorted(counts.items()))
    warn_html = ''.join(f'<li>{_html.escape(w)}</li>' for w in errors + warn)
    macros = json.dumps(h.cfg.get('mathjax_macros') or {})
    links = ' · '.join(f'<a href="{_html.escape(str(l.get("href", "")))}">{_html.escape(str(l.get("text", "")))}</a>'
                       for l in h.cfg.get('html_links') or [])
    page = (PAGE.replace('%TITLE%', _html.escape(st.get('title') or h.cfg.get('title') or 'Cards'))
            .replace('%LANG%', _html.escape(h.language)).replace('%MATHJAX%', _html.escape(h.cfg.get('mathjax', DEFAULT_MATHJAX)))
            .replace('%MACROS%', macros).replace('%LINKS%', f'<p>{links}</p>' if links else '').replace('%NAV%', nav).replace('%CARDS%', '\n'.join(out))
            .replace('%SUMMARY%', summary).replace('%WARN%', f'<ul class="warn">{warn_html}</ul>' if warn_html else ''))
    outp = h.path('html_out', 'html') / 'index.html'
    outp.parent.mkdir(parents=True, exist_ok=True)
    outp.write_text(page, encoding='utf-8')
    pipeline.write_stamp(h, 'html')
    print(f'-> {h.rel(outp)}')
    idx = h.cfg.get('html_index')
    if idx is not None:
        write_html_index(h, outp.parent.parent, idx if isinstance(idx, dict) else {})
    return 0


def write_html_index(h, site, opt):
    """List every sibling viewer (a directory holding index.html) on one page."""
    title = _html.escape(str(opt.get('title', 'Card harness')))
    papers = sorted(d.name for d in site.iterdir() if d.is_dir() and (d / 'index.html').exists())
    items = ''.join(f'<li><a href="{_html.escape(d)}/">{_html.escape(d)}</a></li>' for d in papers)
    back = ''.join(f'<p><a href="{_html.escape(str(l.get("href", "")))}">{_html.escape(str(l.get("text", "")))}</a></p>'
                   for l in opt.get('links') or [])
    out = site / 'index.html'
    out.write_text(f'<!doctype html><html lang="{_html.escape(h.language)}"><meta charset="utf-8">'
                   '<meta name="viewport" content="width=device-width,initial-scale=1">'
                   f'<title>{title}</title><style>body{{font:16px/1.6 system-ui,sans-serif;max-width:700px;'
                   f'margin:40px auto;padding:0 16px}}</style><h1>{title}</h1><ul>{items}</ul>{back}', encoding='utf-8')
    print(f'-> {h.rel(out)} ({len(papers)} viewers)')


PAGE = r"""<!doctype html><html lang="%LANG%"><head><meta charset="utf-8"><title>%TITLE%</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<script>
MathJax = {tex: {inlineMath: [['$','$'],['\\(','\\)']], displayMath: [['\\[','\\]'],['$$','$$']], processEnvironments: true,
  macros: %MACROS%}, options: {skipHtmlTags: ['script','noscript','style','textarea','code']}};
</script>
<script defer src="%MATHJAX%"></script>
<style>
body{margin:0;font:15px/1.6 system-ui,sans-serif;color:#222;background:#fafafa;display:flex}
nav{position:sticky;top:0;height:100vh;overflow:auto;width:300px;flex:none;background:#fff;border-right:1px solid #ddd;padding:10px;box-sizing:border-box;font-size:13px}
nav a.nav{display:block;padding:1px 6px;color:#333;text-decoration:none;border-left:4px solid #ccc;margin:1px 0}
nav summary{font-weight:600;margin-top:8px;cursor:pointer}
main{flex:1;max-width:900px;padding:16px 28px;min-width:0}
input{width:100%;padding:6px;box-sizing:border-box;margin-bottom:6px}
.card{background:#fff;border:1px solid #ddd;border-radius:8px;padding:12px 18px;margin:16px 0}
.card:target{outline:3px solid #f2b400}
header h3{margin:0;font-family:monospace;font-size:15px} header .title{font-weight:600;font-size:17px}
.kind{color:#666;font-size:12px}.meta{color:#777;font-size:12px;margin:4px 0}
.sec h4{margin:10px 0 2px;font-size:13px;color:#555;text-transform:uppercase;letter-spacing:.05em}
.stmt{background:#f4f8ff;border-left:4px solid #5b8def;padding:2px 12px}
.proof{border-left:4px solid #9ad;padding:2px 12px}.notes,.shortcuts{color:#555;font-size:14px}
.questions{background:#fff7e6;padding:2px 12px}.expl{background:#f3fff3;border-left:4px solid #4caf50;padding:2px 12px}
.rel{margin-top:8px;font-size:13px}.chip{display:inline-block;padding:0 6px;margin:1px;border-radius:10px;background:#eee;color:#333;text-decoration:none;font-family:monospace;font-size:12px}
.badge{padding:1px 8px;border-radius:10px;font-size:12px;background:#eee}.stale{background:#e53935;color:#fff}
.s-stated{border-color:#bbb!important}.badge.s-stated{background:#ddd}
.s-drafted{border-color:#f2b400!important}.badge.s-drafted{background:#ffe08a}
.s-gap-free{border-color:#5b8def!important}.badge.s-gap-free{background:#cfe0ff}
.s-verified{border-color:#43a047!important}.badge.s-verified{background:#c8ecc9}
.s-lean{border-color:#7b1fa2!important}.badge.s-lean{background:#e6c8f0}
.s-explanation{border-color:#4caf50!important}
.warn{color:#b00;font-size:13px}
@media (max-width:700px){body{display:block}nav{position:static;width:auto;height:auto}main{padding:8px 16px}}
</style></head><body>
<nav><input id="q" placeholder="search cards"><div>%SUMMARY%</div>%NAV%</nav>
<main>%LINKS%<h1>%TITLE%</h1>%WARN%%CARDS%</main>
<script>
document.getElementById('q').addEventListener('input', e => {
  const q = e.target.value.toLowerCase();
  document.querySelectorAll('.card').forEach(c => c.style.display = c.dataset.search.includes(q) ? '' : 'none');
  document.querySelectorAll('nav a.nav').forEach(a => { const c = document.getElementById(a.getAttribute('href').slice(1)); a.style.display = c && c.style.display === 'none' ? 'none' : ''; });
});
</script></body></html>"""


def cmd_read(h, a):
    """Reading page: the paper in reading order, large type, comments copied to the clipboard."""
    sys.path.insert(0, str(SKILL / 'scripts'))
    import reader
    cards, _ = load_cards(h)
    st = load_structure(h)
    if not st:
        sys.exit('no structure.yaml')
    page = reader.build(h, cards, st, list(structure_items(st)), card_label, PROP_KINDS, FACT_KINDS)
    outp = h.path('html_out', 'html') / 'read.html'
    outp.parent.mkdir(parents=True, exist_ok=True)
    outp.write_text(page, encoding='utf-8')
    pipeline.write_stamp(h, 'read')
    print(f'-> {h.rel(outp)}')
    return 0


# ---------------------------------------------------------------- terms (story harness)

def load_vocab(h):
    p = h.path('vocab', 'vocab.toml')
    return tomllib.loads(p.read_text(encoding='utf-8')).get('term', []) if p.exists() else []


def load_assumed(path):
    """Assumed vocabulary from an exposition-granularity profile.json."""
    data = json.loads(Path(path).read_text(encoding='utf-8'))
    return {str(r['term']).lower() for r in data.get('assumed', []) if r.get('term')}


def classify_terms(h, text, assumed=()):
    used = {}
    for n, line in enumerate(text.splitlines(), 1):
        for t in re.findall(r'\[\[([^\]]+)\]\]', re.sub(r'`[^`]*`', '', line)):
            used.setdefault(t.strip(), []).append(n)
    index = {}
    for v in load_vocab(h):
        for nm in [v.get('name') or v.get('draft', ''), *v.get('aliases', [])]:
            for part in (x.strip() for x in re.split(r'[/,]', nm) if x.strip()):
                index[part.lower()] = v
    groups = {g: [] for g in ('unregistered', 'undecided', 'decided', 'standard', 'assumed')}
    for t, lines in sorted(used.items()):
        v = index.get(t.lower())
        if v is None:
            groups['assumed' if t.lower() in assumed else 'unregistered'].append((t, lines, ''))
        elif v.get('standard') or v.get('kind') == 'standard':
            groups['standard'].append((t, lines, v.get('note', '')))
        elif v.get('decided') or v.get('decided_name'):
            groups['decided'].append((t, lines, v.get('card') or v.get('where', '')))
        else:
            groups['undecided'].append((t, lines, v.get('card') or v.get('where', '')))
    return used, groups


def cmd_terms(h, a):
    """Check every [[term]] in the story file against vocab.toml (and the assumed vocabulary)."""
    text = (h.root / (a.file or 'story.md')).read_text(encoding='utf-8')
    prof = a.assumed or (h.cfg.get('assumed_profile') and h.path('assumed_profile', ''))
    assumed = load_assumed(prof) if prof else set()
    used, groups = classify_terms(h, text, assumed)
    label = {'unregistered': 'unregistered (no definition)', 'undecided': 'name undecided',
             'decided': 'defined / decided', 'standard': 'standard term',
             'assumed': 'assumed by the corpus (exposition-granularity)'}
    if a.json:
        print(json.dumps({g: [{'term': t, 'lines': ls, 'info': i} for t, ls, i in xs] for g, xs in groups.items()},
                         ensure_ascii=False, indent=1))
    else:
        for g, xs in groups.items():
            if xs:
                print(f'[{label[g]}]')
                for t, lines, info in xs:
                    print(f'  {t}  (line {",".join(map(str, lines))})' + (f'  -- {info}' if info else ''))
        print(f'{len(used)} terms; {len(groups["unregistered"])} unregistered, {len(groups["undecided"])} undecided')
    return 1 if groups['unregistered'] else 0



def cmd_build(h, a):
    return pipeline.build(h, pdf=not a.no_pdf)


KIND_DIRS = {'definition': 'def', 'remark': 'prop', 'explanation': 'expl', **{k: 'prop' for k in PROP_KINDS}}


def card_template(h, kind):
    """Template text for a new card: <harness>/templates/<kind>.md overrides the skill's."""
    lang = 'ja' if h.language == 'ja' else 'en'
    name = 'proposition' if kind in PROP_KINDS else kind
    for p in (h.root / 'templates' / f'{kind}.md', h.root / 'templates' / f'{name}.md',
              SKILL / 'assets' / 'card-templates' / lang / f'{name}.md'):
        if p.exists():
            return p.read_text(encoding='utf-8')
    raise FileNotFoundError(f'no template for {kind}')


def new_card(h, kind, cid, title='', requires=(), explains=()):
    """Create cards/<dir>/<id>.md from the template; returns the path. Never overwrites."""
    if kind not in KIND_DIRS:
        raise ValueError(f'kind must be one of {sorted(KIND_DIRS)}')
    if not ID_RE.match(cid or ''):
        raise ValueError(f'bad id {cid!r}: lowercase letters, digits and hyphens, starting with a letter')
    cards, _ = load_cards(h)
    if cid in cards or any(h.cards_dir.glob(f'*/{cid}.md')):
        raise FileExistsError(f'card {cid} exists')
    for r in [*requires, *explains]:
        if r not in cards and ':' not in r:
            raise ValueError(f'unknown card {r}')
    lst = lambda xs: '[' + ', '.join(xs) + ']'
    anchors = '{' + ', '.join(f'{x}: {cards[x].fingerprint()}' for x in explains) + '}'
    text = (card_template(h, kind).replace('{id}', cid).replace('{kind}', kind)
            .replace('{title}', title.replace("'", "''")).replace('{requires}', lst(requires))
            .replace('{explains}', lst(explains)).replace('{anchors}', anchors))
    Card(h.cards_dir / KIND_DIRS[kind] / f'{cid}.md', text)   # the template must parse
    p = h.cards_dir / KIND_DIRS[kind] / f'{cid}.md'
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text, encoding='utf-8')
    return p


def cmd_new(h, a):
    split = lambda s: [x.strip() for x in (s or '').split(',') if x.strip()]
    try:
        p = new_card(h, a.kind, a.id, a.title or '', split(a.requires), split(a.explains))
    except (ValueError, FileExistsError) as e:
        sys.exit(str(e))
    print(f'-> {h.rel(p)} (add it to structure.yaml to show it in the paper)')
    return 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('--root', help='harness directory (default: nearest harness.toml at or above the cwd)')
    sp = ap.add_subparsers(dest='cmd', required=True)
    sp.add_parser('init').add_argument('dir')
    sp.add_parser('check').add_argument('--json', action='store_true')
    for n in ('status', 'graph', 'html', 'read'):
        sp.add_parser(n)
    p = sp.add_parser('render')
    p.add_argument('--sections', type=int, help='only the first N sections')
    p.add_argument('--out', help='file name under the paper directory (default cards.tex)')
    sp.add_parser('impact').add_argument('ids', nargs='+')
    sp.add_parser('anchor').add_argument('id')
    p = sp.add_parser('terms')
    p.add_argument('file', nargs='?')
    p.add_argument('--assumed', help='exposition-granularity profile.json; its assumed terms are not reported')
    p.add_argument('--json', action='store_true')
    p = sp.add_parser('build')
    p.add_argument('--no-pdf', action='store_true', help='TeX, viewer and reading page only')
    p = sp.add_parser('load', help='cognitive-load indicators of each proof')
    p.add_argument('--json', action='store_true')
    p = sp.add_parser('exemplar', help='compare the prose with the exemplar the author asked to follow')
    p.add_argument('paths', nargs='*')
    p.add_argument('-n', type=int, default=3)
    p.add_argument('--min', type=int, default=3)
    p = sp.add_parser('new')
    p.add_argument('kind', choices=sorted(KIND_DIRS))
    p.add_argument('id')
    p.add_argument('--title')
    p.add_argument('--requires', help='comma-separated card ids')
    p.add_argument('--explains', help='comma-separated fact card ids (explanation cards; anchored now)')
    a = ap.parse_args(argv)
    if a.cmd == 'init':
        return cmd_init(a)
    h = Harness(a.root or find_root())
    return globals()['cmd_' + a.cmd](h, a)


if __name__ == '__main__':
    sys.exit(main())
