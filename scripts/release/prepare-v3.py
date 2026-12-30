"""Stage preview assets offline from preview-* and optional cards-* artifacts.

Pass a flat input directory, a new output directory and the tag. This command
never creates a tag, contacts GitHub or publishes a release.
"""

import argparse
import gzip
import hashlib
import re
import shutil
import struct
import tarfile
import unicodedata
import zipfile
from itertools import accumulate
from pathlib import Path

HERE = Path(__file__).resolve().parent
WINDOWS_SETUP = "Fuzukue-Setup.exe"
ARCHIVES = {
    "WINDOWS": "fuzukue-v3-windows-wsl-x64.zip",
    "ARM64": "fuzukue-v3-macos-arm64.tar.gz",
    "INTEL": "fuzukue-v3-macos-x86_64.tar.gz",
    "WSL": "fuzukue-v3-wsl-x64.tar.gz",
}
CARD_ARCHIVES = {
    "ARM64": "fuzukue-cards-macos-arm64.tar.gz",
    "INTEL": "fuzukue-cards-macos-x86_64.tar.gz",
}
CARD_RESOURCES = {
    "カードを編集.command": HERE / "cards.command",
    "TeXを移行.command": HERE / "migrate.command",
    "TeXを一括移行.command": HERE / "migrate-all.command",
    "使い方.txt": HERE / "cards-ja.txt",
    "open-v3-card-copy.py": HERE.parent / "open-v3-card-copy.py",
    "diagnose-v3-migration.py": HERE.parent / "diagnose-v3-migration.py",
}
PROGRAMS = ("fuzukue-v3-client", "fuzukue-v3-server", "yumark-app", "yulang-lsp", "yumark_canvas")
RESOURCES = (
    "scripts/start-v3-linux.sh",
    "fonts/latinmodern-math.otf",
    "fonts/HaranoAjiMincho-Regular.otf",
    "fonts/HaranoAjiGothic-Medium.otf",
    "fonts/LatinModernMath-LICENSE.txt",
    "fonts/HaranoAji-LICENSE.txt",
    "examples/yumark_structure/main.yu",
    "examples/yumark_slides/main.yu",
    "licenses/yulang/LICENSE-MIT",
    "licenses/yulang/LICENSE-APACHE",
    "licenses/fuzukue/LICENSE-MIT",
    "licenses/fuzukue/LICENSE-APACHE",
    "licenses/fuzukue/NOTICE",
    "licenses/fuzukue/THIRD_PARTY_NOTICES",
)
APP_SKILLS = tuple(f"skills/v3-{name}/SKILL.md" for name in ("manuscript", "writing", "research", "book", "reading")) + (
    "licenses/fuzukue-apps/LICENSE-MIT",
    "licenses/fuzukue-apps/LICENSE-APACHE",
    "licenses/fuzukue-apps/NOTICE",
)
TEX_FONTS = tuple("fonts/" + n for n in (HERE / "tex-fonts.txt").read_text(encoding="utf-8").splitlines())
# Keep older complete font sets installable after adding new optical designs.
ITALIC = tuple(f"fonts/lmroman{n}-italic.otf" for n in (7, 8, 9, 10, 12))
MONO = tuple(f"fonts/lmmono{n}-regular.otf" for n in (8, 9, 10, 12))
OBLIQUE = tuple(f"fonts/lmsans{n}-oblique.otf" for n in (8, 9, 10, 12, 17))
TERMES = tuple(f"fonts/texgyretermes-{face}.otf" for face in ("regular", "italic"))
TINY = ("fonts/lmroman5-regular.otf",)
FOOTNOTE = ("fonts/lmroman6-regular.otf",)
SMALL_BOLD = ("fonts/lmroman8-bold.otf", "fonts/lmroman9-bold.otf")
SCRIPT_BOLD = ("fonts/lmroman7-bold.otf",)
# tex-fonts.txt grows by complete groups. Preserve exactly the historical
# prefixes, including separate builds with 5pt and 6pt Roman.
BASE_TEX_FONTS = TEX_FONTS[:TEX_FONTS.index(ITALIC[0])]
TEX_VERSIONS = tuple(accumulate((
    BASE_TEX_FONTS, ITALIC, MONO, OBLIQUE, TERMES, TINY, FOOTNOTE, SMALL_BOLD, SCRIPT_BOLD,
)))
if TEX_VERSIONS[-1] != TEX_FONTS:
    raise ValueError("Add each new TeX font group to the installer and archive manifests")
ROMAN = (
    "fonts/lmroman10-regular.otf",
    "fonts/lmroman10-bold.otf",
    "fonts/lmroman8-regular.otf",
    "fonts/lmromancaps10-regular.otf",
    "fonts/lmroman7-regular.otf",
    "fonts/LatinModern-LICENSE.txt",
)


def resources(members, prefix):
    # Packagers either omit the family or include the complete licensed set.
    # Never publish an archive with partial fonts or a missing license.
    extra = tuple(name for name in ROMAN if prefix + name in members)
    if extra and extra != ROMAN:
        raise ValueError(f"Incomplete Latin Modern family in {prefix}")
    tex = tuple(name for name in TEX_FONTS if prefix + name in members)
    if tex and (extra != ROMAN or tex not in TEX_VERSIONS):
        raise ValueError(f"Incomplete TeX layout fonts or licenses in {prefix}")
    skills = tuple(name for name in APP_SKILLS if prefix + name in members)
    if skills and skills != APP_SKILLS:
        raise ValueError(f"Incomplete app skills or licenses in {prefix}")
    return RESOURCES + extra + tex + skills



def checksum(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(block)
    return h.hexdigest()


def check_windows_setup(path, windows, digest):
    # Check the GUI subsystem on either PE32 or PE32+ without running the
    # installer. The optional header starts 24 bytes after the PE signature.
    with path.open("rb") as setup, windows.open("rb") as archive:
        dos = setup.read(64)
        if len(dos) != 64 or dos[:2] != b"MZ":
            raise ValueError(f"Expected Windows GUI executable in {path}")
        pe_offset = struct.unpack_from("<I", dos, 60)[0]
        setup.seek(pe_offset)
        pe = setup.read(24 + 70)
        # IMAGE_FILE_EXECUTABLE_IMAGE must be set, IMAGE_FILE_DLL clear.
        if (pe_offset < 64 or len(pe) != 94 or pe[:4] != b"PE\0\0"
                or struct.unpack_from("<H", pe, 20)[0] < 70
                or (struct.unpack_from("<H", pe, 22)[0] & 0x2002) != 0x0002
                or pe[24:26] not in (b"\x0b\x01", b"\x0b\x02")
                or pe[24 + 68:] != b"\x02\x00"):
            raise ValueError(f"Expected Windows GUI executable in {path}")

        # Raw .NET manifest resources start with their length as a UInt32.
        # Match the ZIP byte-for-byte, keeping its contents out of the
        # metadata search. The compiler may emit the resources in either order.
        prefix = struct.pack("<I", windows.stat().st_size) + b"PK\x03\x04"
        marker = re.compile(b"FUZUKUE_SETUP_ZIP_SHA256=" + digest.encode("ascii") + rb"\r?\n")
        found_zip = found_marker = False
        overlap = b""
        while block := setup.read(1024 * 1024):
            data = overlap + block
            start = data.find(prefix)
            if start < 0:
                found_marker |= marker.search(data) is not None
                overlap = data[-len(marker.pattern):]
                continue
            if found_zip:
                raise ValueError(f"Duplicate Windows ZIP resource in {path}")
            found_marker |= marker.search(data, 0, start) is not None
            setup.seek(start + 4 - len(data), 1)
            while chunk := archive.read(1024 * 1024):
                if setup.read(len(chunk)) != chunk:
                    raise ValueError(f"Windows ZIP resource mismatch in {path}")
            found_zip = True
            overlap = b""
        if not found_zip:
            raise ValueError(f"Missing Windows ZIP resource in {path}")
        if not found_marker:
            raise ValueError(f"Missing or mismatched Windows ZIP hash in {path}")


def check_mac(path):
    with tarfile.open(path, "r:gz") as archive:
        members = {m.name: m for m in archive}
        # The app bundle runs the GUI under its CFBundleExecutable name.
        # A separate client indicates an old launcher-based artifact.
        if "Fuzukue v3.app/Contents/MacOS/fuzukue-v3-client" in members:
            raise ValueError(f"Unexpected second client in {path}")
        for name in ("fuzukue", *PROGRAMS[1:]):
            member = members["Fuzukue v3.app/Contents/MacOS/" + name]
            if not (member.isfile() and member.size and member.mode & 0o111):
                raise ValueError(f"Missing executable {name} in {path}")
        prefix = "Fuzukue v3.app/Contents/Resources/"
        for name in resources(members, prefix):
            if not members[prefix + name].size:
                raise ValueError(f"Empty {name} in {path}")


def mac_files(path, prefix=""):
    # Compare uncompressed signed files. Finder timestamps and the outer
    # directory differ between the two archives from the same Mac job.
    files = {}
    with tarfile.open(path, "r|gz") as archive:
        for member in archive:
            if member.isdir():
                continue
            name = unicodedata.normalize("NFC", member.name.removeprefix(prefix))
            if (not member.name.startswith(prefix) or not member.isfile()
                    or name in files or ".." in name.split("/") or name.startswith("/")):
                raise ValueError(f"Unexpected card archive member {member.name}")
            with archive.extractfile(member) as source:
                digest = hashlib.sha256()
                for block in iter(lambda: source.read(1024 * 1024), b""):
                    digest.update(block)
            files[name] = (digest.hexdigest(), bool(member.mode & 0o111))
    return files


def check_cards(kit, desktop):
    files = mac_files(kit, "Fuzukue Card Editor/")
    for name, source in CARD_RESOURCES.items():
        digest, executable = files.pop(name, (None, False))
        if digest != checksum(source) or (name.endswith(".command") and not executable):
            raise ValueError(f"Missing or mismatched card launcher resource {name}")
    if files != mac_files(desktop):
        raise ValueError(f"Card editor does not contain the matching signed app for {desktop.name}")


def package_linux(windows, linux):
    # Only include the WSL payload. The original zip remains byte-identical
    # to the one that passed the Windows installer test in Actions.
    with zipfile.ZipFile(windows) as source:
        files = {}
        for member in source.infolist():
            path = member.filename.replace("\\", "/")
            if path in files:
                raise ValueError(f"Duplicate path {path}")
            files[path] = member
        if "Fuzukue-v3/data/target/release/fuzukue-v3-client.exe" in files:
            raise ValueError(f"Unexpected second client in {windows}")
        for name in (
            "Install.ps1",
            "Start.exe",
            "Start.cmd",
            "Start-WSL.cmd",
            "data/scripts/fuzukue-v3.ps1",
            "data/target/release/examples/yumark_canvas.exe",
            *(f"data/target/release/{exe}.exe" for exe in PROGRAMS[1:-1]),
        ):
            item = files.get("Fuzukue-v3/" + name)
            if not item or not item.file_size:
                raise ValueError(f"Missing or empty {name}")
        data = resources(files, "Fuzukue-v3/data/")
        names = ["Install.sh", *("data/" + name for name in data)]
        names.extend("data/linux/" + name for name in PROGRAMS)
        with (
            gzip.GzipFile(str(linux), "xb", mtime=0, compresslevel=6) as compressed,
            tarfile.open(fileobj=compressed, mode="w|") as dest,
        ):
            for name in names:
                path = "Fuzukue-v3/" + name
                entry = tarfile.TarInfo(path)
                entry.size = files[path].file_size
                if not entry.size:
                    raise ValueError(f"Empty {path}")
                entry.mode = (
                    0o755
                    if name.startswith("data/linux/") or name.endswith(".sh")
                    else 0o644
                )
                with source.open(files[path]) as data:
                    dest.addfile(entry, data)


def check_update_size(path):
    # Released clients check this limit for both GitHub releases and
    # verified-desktop. Raising it in the new client cannot help them update.
    size = path.stat().st_size
    if not 0 < size <= 192 * 1024 * 1024:
        raise ValueError(f"{path.name}: {size} bytes outside the desktop updater's 1 byte to 192 MiB range")


def prepare(source, output, tag, *, defer_intel=False, cards=False, windows_setup=False):
    if not re.fullmatch(r"v3\.0\.0-preview\.[1-9][0-9]*", tag):
        raise ValueError("Expected a v3.0.0-preview.N tag")
    output.mkdir()
    archives = ARCHIVES.copy()
    if defer_intel:
        del archives["INTEL"]
    for key, name in archives.items():
        if key != "WSL":
            check_update_size(source / name)
            shutil.copyfile(source / name, output / name)
        if key in ("ARM64", "INTEL"):
            check_mac(output / name)
            if cards:
                kit = CARD_ARCHIVES[key]
                shutil.copyfile(source / kit, output / kit)
                check_cards(output / kit, output / name)
    package_linux(output / ARCHIVES["WINDOWS"], output / ARCHIVES["WSL"])
    check_update_size(output / ARCHIVES["WSL"])
    hashes = {key: checksum(output / name) for key, name in archives.items()}
    if windows_setup:
        check_windows_setup(source / WINDOWS_SETUP, output / ARCHIVES["WINDOWS"], hashes["WINDOWS"])
        shutil.copyfile(source / WINDOWS_SETUP, output / WINDOWS_SETUP)
    if defer_intel:
        hashes["INTEL"] = "pending"
    for name in ("install-v3.ps1", "install-v3.sh"):
        script = (HERE / (name + ".in")).read_text(encoding="utf-8")
        for key, value in dict(TAG=tag, **hashes).items():
            script = script.replace(f"@{key}@", value)
        if re.search(r"@[A-Z0-9]+@", script):
            raise ValueError(f"Unexpanded placeholder in {name}")
        (output / name).write_bytes(script.encode("utf-8"))
    manifest = "".join(f"{checksum(p)}  {p.name}\n" for p in sorted(output.iterdir()))
    (output / "SHA256SUMS").write_bytes(manifest.encode("ascii"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("artifacts", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("tag")
    parser.add_argument(
        "--defer-intel",
        action="store_true",
        help="Publish Intel later with SHA256SUMS-intel",
    )
    parser.add_argument("--cards", action="store_true",
                        help="Also include matching Mac card editor and TeX migration kits")
    parser.add_argument("--windows-setup", action="store_true",
                        help="Require the Windows GUI installer containing the matching Windows ZIP")
    args = parser.parse_args()
    prepare(args.artifacts, args.output, args.tag, defer_intel=args.defer_intel,
            cards=args.cards, windows_setup=args.windows_setup)
