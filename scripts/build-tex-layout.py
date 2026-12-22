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
import tempfile

ROOT = Path(__file__).resolve().parent.parent
PATCHES = ROOT / "tools/tex-layout"
REVISION = "df8ddf9be0c412dec8a33b09b391a863b7a05385"
FAMILY = (
    "lmroman12-regular", "lmroman9-regular", "lmroman12-bold", "lmroman17-regular",
    "lmsans8-regular", "lmsans9-regular", "lmsans10-bold", "lmsans10-regular",
    "lmsans12-regular", "lmsans17-regular",
)
ITALIC = tuple(f"lmroman{n}-italic" for n in (7, 8, 9, 10, 12))


def extract(repo, dest):
    dest.mkdir()
    with tempfile.TemporaryFile() as tar:
        subprocess.run(
            ["git", "-C", repo, "archive", "--format=tar", REVISION, "--",
             "Cargo.toml", "Cargo.lock", ".cargo", "rustfmt.toml", "LICENSE-APACHE",
             "LICENSE-MIT", "crates", "apps", "lib", "examples", "web/playground/fonts", "tools/xtask",
             "notes/verification/2026-12-16-type-sharing/quotation.yu", "tools/script-time/filtered.yu",
             "notes/verification/yumark-amsmath-fractions.yu", "notes/verification/yumark-fences.yu"],
            stdout=tar, check=True,
        )
        tar.seek(0)
        subprocess.run(["tar", "-xf", "-"], cwd=dest, stdin=tar, check=True)
    # A build directory may be inside another Git work tree. Without this
    # ceiling git apply silently skips paths outside the current prefix.
    env = dict(os.environ, GIT_CEILING_DIRECTORIES=str(dest.parent.resolve()))
    for name in ("math", "engine"):
        subprocess.run(["git", "-c", "core.autocrlf=false", "apply", "--no-index", PATCHES / (name + ".patch")],
                       cwd=dest, env=env, check=True)
    scene = dest / "crates/yu-core/examples/math_pdf/scene.rs"
    if b'line.strip_prefix("layout line ")' not in scene.read_bytes():
        raise SystemExit("TeX layout patch did not apply")
    shutil.copytree(PATCHES / "src", dest, dirs_exist_ok=True)


def copy_fonts(src, dest):
    dest.mkdir()
    for item in src.iterdir():
        if item.is_file() and (item.suffix in (".otf", ".ttf") or item.name.endswith(("LICENSE.txt", "-OFL.txt"))):
            shutil.copyfile(item, dest / item.name)
    for stem in (*FAMILY, *ITALIC):
        filename = stem + ".otf"
        path = dest / filename
        if path.is_file():
            continue
        lookup = shutil.which("kpsewhich")
        found = subprocess.run([lookup, filename], capture_output=True, text=True) if lookup else None
        if not found or found.returncode or not Path(found.stdout.strip()).is_file():
            if stem in ITALIC:
                # Locally installed older previews only ship upright Roman faces.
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
    parser.add_argument("--source-only", action="store_true", help="only extract the patched source")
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
