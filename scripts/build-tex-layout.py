#!/usr/bin/env python3
"""Build the editable TeX migration tools from a fixed Yulang revision.

Only git archive reads the sibling repository. The caller's Yulang checkout
and installed fonts, canvas, compiler and Fuzukue are left untouched.
"""
import argparse
from contextlib import ExitStack
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parent.parent
REVISION = "a2e368dcc934ae0470e23e431a9c0efd1ef1fb44"
FAMILY = (
    "lmroman12-regular", "lmroman9-regular", "lmroman12-bold", "lmroman17-regular",
    "lmsans8-regular", "lmsans9-regular", "lmsans10-bold", "lmsans10-regular",
    "lmsans12-regular", "lmsans17-regular",
)
ITALIC = tuple(f"lmroman{n}-italic" for n in (7, 8, 9, 10, 12))
MONO = tuple(f"lmmono{n}-regular" for n in (8, 9, 10, 12))
OBLIQUE = tuple(f"lmsans{n}-oblique" for n in (8, 9, 10, 12, 17))
TERMES = ("texgyretermes-regular", "texgyretermes-italic")


def extract(repo, dest):
    if os.environ.get("YULANG_REV", REVISION) != REVISION:
        raise SystemExit("YULANG_REV differs from the pinned revision in scripts/build-tex-layout.py")
    # Archive the committed files on every OS, independent of core.autocrlf
    # and of any local edits in the sibling checkout.
    with tempfile.TemporaryFile() as tar:
        subprocess.run(
            ["git", "-C", repo, "archive", "--format=tar", REVISION, "--",
             "Cargo.toml", "Cargo.lock", ".cargo", "rustfmt.toml", "LICENSE-APACHE",
             # Cargo needs manifests of optional path dependencies during
             # resolution, including tools outside the workspace members.
             "LICENSE-MIT", "crates", "apps", "lib", "examples", "web/playground/fonts", "tools",
             "notes/verification/2026-12-16-type-sharing/quotation.yu",
             "notes/verification/yumark-amsmath-fractions.yu", "notes/verification/yumark-fences.yu"],
            stdout=tar, check=True,
        )
        dest.mkdir()
        tar.seek(0)
        subprocess.run(["tar", "-xf", "-"], cwd=dest, stdin=tar, check=True)
    # Standalone articles import drawing. In the bundle the same files
    # extend drawing itself, so omit that import.
    drawing = dest / "lib/std/mark/drawing.yu"
    with drawing.open("a", encoding="utf-8", newline="\n") as library:
        for name in ("through.yu", "graph.yu"):
            extension = (ROOT / "tools/tex-layout" / name).read_text(encoding="utf-8")
            library.write("\n" + extension.removeprefix("use std::mark::drawing::*\n"))


def copy_fonts(src, dest):
    dest.mkdir()
    for item in src.iterdir():
        if item.is_file() and (item.suffix in (".otf", ".ttf") or item.name.endswith(("LICENSE.txt", "-OFL.txt"))):
            shutil.copyfile(item, dest / item.name)
    for stem in (*FAMILY, *ITALIC, *MONO, *OBLIQUE, *TERMES, "lmroman5-regular", "lmroman6-regular",
                 "lmroman8-bold", "lmroman9-bold", "lmroman7-bold"):
        filename = stem + ".otf"
        path = dest / filename
        if path.is_file():
            continue
        lookup = shutil.which("kpsewhich")
        found = subprocess.run([lookup, filename], capture_output=True, text=True) if lookup else None
        if not found or found.returncode or not Path(found.stdout.strip()).is_file():
            if stem not in FAMILY:
                # Older local previews can lack optional families.
                continue
            raise SystemExit(f"Missing Latin Modern font {filename} in {src} and TeX Live")
        shutil.copyfile(found.stdout.strip(), path)
    for name in ("HaranoAjiMincho-Regular", "HaranoAjiGothic-Medium", "latinmodern-math",
                 "lmroman10-regular", "lmroman10-bold", "lmroman8-regular", "lmroman7-regular",
                 "lmromancaps10-regular"):
        if not (dest / (name + ".otf")).is_file():
            raise SystemExit(f"Missing Yumark font {name} in {src}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--yulang", type=Path, default=Path.home() / "yulang")
    parser.add_argument("--fonts", type=Path, default=Path(os.environ.get(
        "YUMARK_FONTS", Path.home() / ".yulang/share/yulang/fonts")))
    parser.add_argument("--out", type=Path, required=True, help="new local tools directory")
    parser.add_argument("--source-only", action="store_true", help="only extract the pinned source")
    parser.add_argument("--cache", type=Path, help="reuse a dedicated Cargo build directory")
    parser.add_argument("--release", action="store_true")
    args = parser.parse_args()
    out = args.out.absolute()
    if out.exists() or out.is_symlink():
        parser.error("--out must be a new directory")
    if args.source_only:
        extract(args.yulang, out)
        return
    with ExitStack() as stack:
        tmp = Path(stack.enter_context(tempfile.TemporaryDirectory(prefix="tex-layout-"))).resolve()
        source = tmp / "yu"
        extract(args.yulang, source)
        bundle = tmp / "bin"
        bundle.mkdir(mode=0o700)
        copy_fonts(args.fonts, bundle / "fonts")
        mode = ["--release"] if args.release else []
        profile = "release" if args.release else "debug"
        target = args.cache.resolve() if args.cache else tmp / "target"
        compiler = target / "yu"
        client = target / "fuzukue"
        env = dict(os.environ, CARGO_TARGET_DIR=str(compiler),
                   CARGO_BUILD_BUILD_DIR=str(compiler), FUZUKUE_WORKER_TARGET_DIR=str(client))
        env.setdefault("CARGO_PROFILE_DEV_DEBUG", "0")
        env.setdefault("CARGO_PROFILE_DEV_OPT_LEVEL", "1")
        subprocess.run(
            ["cargo", "+stable", "build", "--locked", "-p", "yu-core", "--features",
             "pdf syntax", "--bin", "yulang", "--example", "yumark_canvas", *mode],
            cwd=source, check=True, env=env,
        )
        for path in ("yulang", "examples/yumark_canvas"):
            shutil.copy(compiler / profile / path, bundle)
        subprocess.run(
            [sys.executable, "-B", ROOT / "scripts/check-tex-canvas.py", bundle / "yumark_canvas"],
            check=True,
        )
        subprocess.run(
            ["bash", "scripts/worker-cargo.sh", "build", "--locked", "-p", "fuzukue-v3-chat",
             "--example", "tex_to_yumark", *mode], cwd=ROOT, env=env, check=True,
        )
        shutil.copy(client / profile / "examples/tex_to_yumark", bundle)
        launcher = bundle / "tex-to-yumark"
        launcher.write_text("""#!/bin/sh
set -eu
dir=$(CDPATH='' cd -P -- "$(dirname -- "$0")" && pwd)
export FUZUKUE_YUMARK_CANVAS="$dir/yumark_canvas" YUMARK_FONTS="$dir/fonts" PATH="$dir:$PATH"
exec "$dir/tex_to_yumark" "$@"
""", encoding="utf-8")
        launcher.chmod(0o755)
        shutil.copytree(bundle, out)
        print(out / "tex-to-yumark")


if __name__ == "__main__":
    main()
