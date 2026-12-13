"""Generate Install.ps1 with trusted setup helpers and optionally stage a verified local feed."""
import argparse
import hashlib
from pathlib import Path
import tempfile

from bootstrap import metadata, require, verified_files

HERE = Path(__file__).resolve().parent
HELPERS = [HERE / "bootstrap.py"] + [
    HERE.parents[1] / name for name in ("dogfood-wsl.sh", "self-update-state.sh",
                                        "start-self-update-windows.ps1", "self-update-state.ps1")
]


def render(key, index="", tag=""):
    entries = []
    extra = [HERE.parent / "github_v2.py", HERE.parent / "activate_v2.py"] if index else []
    for source in HELPERS + extra:
        text = source.read_text(encoding="ascii")
        require(not any(line.startswith("'@") for line in text.splitlines()),
                f"PowerShell here-string terminator in {source.name}")
        entries.append(f"        '{source.name}' = @'\n{text}\n'@")
    template = (HERE / "Install.ps1.in").read_text(encoding="ascii")
    template = template.replace("__INDEX__", index).replace("__TAG__", tag)
    return template.replace("__PUBLIC_KEY_HEX__", key.hex()).replace(
        "__HELPERS__", "\n".join(entries)).encode("ascii")


def package(output, feed=None, public=None, pin=None):
    require(output.name == "Install.ps1", "Expected an Install.ps1 destination")
    output.parent.mkdir(parents=True, exist_ok=True)
    if feed is None and output.exists():
        require(b"$pinned = ''" in output.read_bytes(), "Refusing to overwrite a release or unrelated script")
    with tempfile.TemporaryDirectory(dir=output.parent) as directory:
        stage = Path(directory)
        key = b""
        if feed is not None:
            key = metadata(public)
            require(len(key) == 32 and hashlib.sha256(key).hexdigest() == pin,
                    "Wrong public key fingerprint")
            for path, data in verified_files(feed, key):
                target = stage / "feed" / path
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
        script = render(key)
        (stage / output.name).write_bytes(script)
        if feed is not None:
            destination = output.parent / "feed"
            require(not destination.exists() and not destination.is_symlink() and not output.exists(),
                    "Use a fresh output directory for a complete release")
            (stage / "feed").rename(destination)
        (stage / output.name).replace(output)
    print(hashlib.sha256(script).hexdigest(), output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--feed", type=Path)
    parser.add_argument("--public-key", type=Path)
    parser.add_argument("--key-sha256")
    args = parser.parse_args()
    inputs = (args.feed, args.public_key, args.key_sha256)
    if any(inputs) and not all(inputs):
        parser.error("Supply --feed, --public-key and --key-sha256 together")
    try:
        package(args.output, *inputs)
    except (OSError, KeyError, ValueError, ImportError, TypeError) as error:
        parser.error(str(error))
