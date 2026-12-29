"""Exercise the packaged editor compiler without fonts or a TeX installation."""
import argparse
import json
from pathlib import Path
import re
import subprocess


PREAMBLE = """use std::mark::format::*
use std::mark::typeset::*
use std::mark::*
"""
THEOREM = 'my result = newtheorem("Result", "result", "document")\n'
SAMPLES = {
    "article": r"""use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*
use std::mark::print::*

my accent = textcolor(22, 54, 82)
write_article manuscript::get()

...

\title: Survey

# Observations

A note on \accent[Explicit] data.
""",
    "amsart": PREAMBLE + "use std::mark::ams::article::*\n" + THEOREM + r"""amsart(layout="yumark", page_breaks="tex", display_breaks="tex", hyphen_patterns="ams", manuscript::get())

...

\result:
    \enumerate:
        1. A bound is $ n + 1 $.

        2. The bound is attained.
""",
    "jsarticle": PREAMBLE + "use std::mark::js::*\n" + THEOREM + r"""jsarticle(manuscript::get())

...

\result: 上界は $ n + 1 $ である。
""",
    "beamer": "use std::mark::beamer::theme::*\n" + PREAMBLE + r"""use std::mark::beamer::*
beamer(manuscript::get())

...

\frame[First]{A bound.}
""",
}


def check(canvas):
    # Use the same request as the editor's two-buffer TeX sync. This
    # imports the embedded class definitions, including the theorem APIs.
    for name, text in SAMPLES.items():
        payload = json.dumps(dict(entry="main.yu", sources=[text, text])).encode()
        reply = subprocess.run([canvas, "--latex-source"], input=payload, capture_output=True, timeout=120)
        if reply.returncode:
            detail = (reply.stderr or reply.stdout).decode("utf-8", "replace")
            raise SystemExit(f"Canvas failed loading {name}\n{detail}")
        response = json.loads(reply.stdout)
        if "error" in response:
            raise SystemExit(f"Canvas failed loading {name}\n{response['error']}")
        pair = response.get("sources")
        if not isinstance(pair, list) or len(pair) != 2 or pair[0] != pair[1]:
            raise SystemExit(f"Canvas exported inconsistent {name} buffers")
        document = pair[0]
        # The article template uses navy for its preview. The explicit
        # color in the manuscript has exactly the same RGB value.
        markers = {
            "article": (r"\title{Survey}", r"\section{Observations}",
                        r"\textcolor[RGB]{22,54,82}{Explicit}"),
            "beamer": (r"\begin{frame}",),
        }.get(name, (r"\newtheorem",))
        if (not re.search(r"\\documentclass(?:\[[^\]]*\])?\{" + name + r"\}", document)
                or any(marker not in document for marker in markers)):
            raise SystemExit(f"Missing {name} structure in exported TeX\n{document[:500]}")
        print(f"{name} export OK", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("canvas", type=Path)
    check(parser.parse_args().canvas.resolve(strict=True))
