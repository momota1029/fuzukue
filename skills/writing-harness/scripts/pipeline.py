"""Keep every output of a harness in step with its cards.

Called by the standalone writing preview.

- A *source hash* covers everything the outputs are made from (cards, structure,
  harness.toml, preamble, macros, bibliography).
- Each output (`tex:<name>`, `pdf:<name>`, `html`, `read`) records the source hash it
  was made from under `<paper_dir>/.build-stamps/`. `check` reports an output whose hash
  differs as OUTDATED, so a forgotten rebuild is visible.
"""
import hashlib
import json
import os
import shlex
import subprocess
import sys
import tempfile
from datetime import datetime

from external_tools import tool_command

# ---------------------------------------------------------------- source hash and stamps

def source_files(h):
    files = sorted(h.cards_dir.glob('*/*.md'))
    for key, default in (('structure', 'structure.yaml'), (None, 'harness.toml'), ('preamble', None),
                         ('macros', 'macros.tex'), ('bibliography', None)):
        name = h.cfg.get(key) if key else None
        name = name or default
        if name:
            p = h.root / name
            if p.is_file():
                files.append(p)
    return files


def source_hash(h):
    d = hashlib.sha256()
    for p in source_files(h):
        d.update(str(p.relative_to(h.root) if p.is_relative_to(h.root) else p).encode())
        d.update(b'\0')
        d.update(p.read_bytes())
        d.update(b'\0')
    return d.hexdigest()[:16]


def paper_dir(h):
    return h.path('paper_dir', 'paper')


def read_stamps(h):
    outputs = {}
    for stamp in (paper_dir(h) / '.build-stamps').glob('*.json'):
        try:
            data = json.loads(stamp.read_text(encoding='utf-8'))
            if isinstance(data, dict) and isinstance(data.get('output'), str):
                outputs[data['output']] = data
        except (OSError, ValueError):
            continue
    return {'outputs': outputs}


def write_stamp(h, output, src=None, **extra):
    directory = paper_dir(h) / '.build-stamps'
    directory.mkdir(parents=True, exist_ok=True)
    key = hashlib.sha256(output.encode('utf-8')).hexdigest()
    data = {'output': output, 'source': src or source_hash(h),
            'time': datetime.now().isoformat(timespec='seconds'), **extra}
    with tempfile.NamedTemporaryFile(mode='w', encoding='utf-8', dir=directory, delete=False) as stream:
        temporary = stream.name
        try:
            json.dump(data, stream, ensure_ascii=False)
            stream.close()
            os.replace(temporary, directory / f'{key}.json')
        finally:
            if os.path.exists(temporary):
                os.unlink(temporary)


def outdated(h):
    """Outputs whose recorded source hash differs from the current one (or that failed)."""
    outs = read_stamps(h).get('outputs', {})
    cur = source_hash(h) if outs else None
    res = []
    for name, rec in sorted(outs.items()):
        if rec.get('ok') is False:
            res.append(f'OUTDATED {name}: the last build failed ({rec.get("time")})')
        elif rec.get('source') != cur:
            res.append(f'OUTDATED {name}: built {rec.get("time")} from older cards (run cards.py build)')
    return res


# ---------------------------------------------------------------- the build itself

def tex_targets(h):
    """[(file name, sections or None)] from [build] tex (default: cards.tex)."""
    out = []
    for t in (h.cfg.get('build') or {}).get('tex') or ['cards.tex']:
        if isinstance(t, str):
            out.append((t, None))
        else:
            out.append((t['out'], t.get('sections')))
    return out


def pdf_command(h, tex):
    """Command list that turns paper/<tex> into a PDF, or None when PDFs are off or no builder exists."""
    b = h.cfg.get('build') or {}
    if b.get('pdf') is False:
        return None
    cmd = b.get('pdf_command')
    if cmd is None:
        return None
    if isinstance(cmd, str):
        cmd = shlex.split(cmd)
    texp = (paper_dir(h) / tex).resolve()
    return [c.replace('{tex}', str(texp)).replace('{python}', sys.executable)
             .replace('{harness}', str(h.root)) for c in cmd]


def build(h, pdf=True, log=print):
    """check -> render every TeX target -> PDF -> card viewer -> reading page. Returns 0 on success."""
    import argparse
    import cards as C   # noqa: PLC0415 - cards.py imports this module
    src = source_hash(h)
    cards, errors0 = C.load_cards(h)
    errors, warn = C.check(h, cards, errors0)
    for e in errors:
        log(f'error: {e}')
    if errors:
        log(f'build stopped: {len(errors)} errors in the cards (outputs left as they were)')
        return 1
    status = 0
    for tex, sections in tex_targets(h):
        C.cmd_render(h, argparse.Namespace(out=tex, sections=sections))
        if not pdf:
            continue
        if (h.cfg.get('build') or {}).get('pdf') is False:
            continue
        cmd = pdf_command(h, tex)
        if cmd is None:
            log(f'pdf:{tex}: skipped (set [build] pdf_command in harness.toml)')
            continue
        command, env = tool_command(cmd, language=h.language, cwd=h.workspace)
        r = subprocess.run(command, env=env, cwd=h.workspace, capture_output=True, encoding='utf-8', errors='replace')
        tail = (r.stdout + r.stderr).strip().splitlines()[-15:]
        if r.returncode:
            status = 1
            log(f'pdf:{tex}: FAILED ({" ".join(cmd[:3])} ...)\n  ' + '\n  '.join(tail))
            write_stamp(h, f'pdf:{tex}', src, ok=False)
        else:
            log(f'pdf:{tex}: ' + (tail[-1] if tail else 'built'))
            write_stamp(h, f'pdf:{tex}', src, ok=True)
    C.cmd_html(h, argparse.Namespace())
    C.cmd_read(h, argparse.Namespace())
    if source_hash(h) != src:
        log('note: the cards changed during the build; build again')
    return status
