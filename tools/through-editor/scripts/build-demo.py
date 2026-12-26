#!/usr/bin/env python3
"""Build a single-file offline editor using Rust's wasm32-unknown-unknown target."""
import argparse
import base64
import html
import json
import os
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parents[1]
demo = root / "demo"
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--out", type=Path, default=root / "target/through.html")
parser.add_argument("--start", choices=("curves", "graph"), default="curves",
                    help="Pane to show when opening the HTML without a fragment")
args = parser.parse_args()
output = args.out
env = os.environ.copy()
target = Path(env.get("CARGO_TARGET_DIR", root / "target")).resolve()
# Keep local paths out of file names embedded in the WebAssembly binary.
if not env.get("RUSTFLAGS") and not env.get("CARGO_ENCODED_RUSTFLAGS"):
    cargo = Path(env.get("CARGO_HOME", Path.home() / ".cargo"))
    env["CARGO_ENCODED_RUSTFLAGS"] = "\x1f".join([
        f"--remap-path-prefix={cargo}=cargo", f"--remap-path-prefix={root.parents[1]}=through",
    ])
subprocess.run([
    "cargo", "build", "--release", "--locked", "--target", "wasm32-unknown-unknown",
    "--target-dir", target, "--manifest-path", root / "Cargo.toml"
], check=True, cwd=root, env=env)
wasm = (target / "wasm32-unknown-unknown/release/through_demo.wasm").read_bytes()
source = (demo / "index.html").read_text(encoding="utf-8")
source = source.replace("[[START]]", args.start)
source = source.replace("/*[[CONTROLS]]*/", (demo / "controls.js").read_text(encoding="utf-8"))
for name in ("html", "css", "js"):
    source = source.replace(f"[[PLOT.{name}]]", (demo / f"plot.{name}").read_text(encoding="utf-8"))
licenses = (demo / "LICENSES.txt").read_text(encoding="utf-8")
source = source.replace("[[LICENSES]]", html.escape(licenses))
source = source.replace("[[WASM]]", base64.b64encode(wasm).decode("ascii"))
folder = root.parent / "tex-layout"
example = (folder / "through-example.yu").read_text(encoding="utf-8")
library = (folder / "through.yu").read_text(encoding="utf-8")
header = example.split(r'\title:')[0].replace("use std::mark::drawing::*\n", library)
source = source.replace("[[ARTICLE]]", json.dumps(header).replace("<", r"\u003c"))
graph = (folder / "graph.yu").read_text(encoding="utf-8")
plot_header = example.split(r'\title:')[0].replace("use std::mark::drawing::*\n", graph)
source = source.replace("[[PLOT_ARTICLE]]", json.dumps(plot_header).replace("<", r"\u003c"))
previous = (demo / "legacy-prefix.txt").read_text(encoding="utf-8").rstrip("\n") + "\n\n"
source = source.replace("[[LEGACY]]", json.dumps(previous).replace("<", r"\u003c"))
output.parent.mkdir(parents=True, exist_ok=True)
output.write_bytes(source.encode("utf-8"))
print(output)
