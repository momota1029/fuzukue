"""Read canonical book statements and proofs through the fuzukue card graph."""

from dataclasses import dataclass
from functools import cache
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path
import hashlib
import json
import os
import re
import subprocess
import tomllib


WORKSPACE = None  # Tests can provide a different workspace root.
NAME = re.compile(r"[a-z][a-z0-9-]*")
BOOK_VERSION = re.compile(r"sha256:[0-9a-f]{64}")


def find_workspace(root):
    root = Path(root).resolve()
    directories = (root, *root.parents)
    return next(
        (path for path in directories if (path / "fuzukue.toml").is_file()),
        next((path for path in directories if (path / ".git").exists()), root),
    )


@dataclass(frozen=True)
class BookCard:
    id: str
    meta: dict
    text: str


@dataclass(frozen=True)
class BookSelection:
    version: str
    card: BookCard
    proof: BookCard | None


def server_command():
    if executable := os.environ.get("FUZUKUE_SERVER_BIN"):
        return executable
    staged = Path(__file__).resolve().parents[1] / "fuzukue-server-path.txt"
    if staged.is_file():
        return staged.read_text(encoding="utf-8")
    return "fuzukue-server"


class BookReferences:
    def __init__(self, root):
        self.configs = tomllib.loads((Path(root) / "harness.toml").read_text(encoding="utf-8")).get(
            "book_harnesses", {}
        )
        self.snapshots = {}
        self.workspace = WORKSPACE or find_workspace(root)

    def resolve(self, ref):
        namespace, separator, identifier = ref.partition(":")
        if not separator or not NAME.fullmatch(identifier) or namespace not in self.configs:
            raise ValueError(f"未登録の本のカード参照 {ref}")
        config = self.configs[namespace]
        location = config.get("root") if isinstance(config, dict) else None
        if not isinstance(location, str) or not location.strip() or Path(location).is_absolute():
            raise ValueError(f"{namespace}: ワークスペース相対の本の root が必要")
        root = (self.workspace / location).resolve()
        if not root.is_relative_to(self.workspace) or not root.is_dir():
            raise ValueError(f"{namespace}: 本のデッキがワークスペース内に見つからない")
        if namespace not in self.snapshots:
            try:
                result = subprocess.run(
                    [server_command(), "research-harness", "cards", str(self.workspace), str(root)],
                    capture_output=True, encoding="utf-8", check=True, timeout=60,
                )
                self.snapshots[namespace] = json.loads(result.stdout)
            except subprocess.CalledProcessError as error:
                raise ValueError(f"{namespace}: {error.stderr.strip()}") from error
            except (OSError, subprocess.TimeoutExpired) as error:
                raise ValueError(f"{namespace}: fuzukue の本のカードを読めない: {error}") from error

        facts = self.snapshots[namespace]
        data = facts.get(identifier)
        if not data or not data["statement"].strip():
            raise ValueError(f"{ref}: 本のデッキに主張が見つからない")
        card = BookCard(identifier, {"title": data["title"]}, data["statement"])
        proof = None
        if data["proof"].strip():
            proof = BookCard(data["proof_id"], {}, data["proof"])
        # Include the owner and proof identity as well as the text. Changes to
        # line positions or unrelated cards do not invalidate this citation.
        closure, pending = {}, [identifier]
        while pending:
            current = pending.pop()
            if current in closure or current not in facts:
                continue
            closure[current] = facts[current]
            pending.extend(facts[current]["requires"])
        payload = json.dumps([root.relative_to(self.workspace).as_posix(), identifier, closure],
                             ensure_ascii=False, sort_keys=True)
        version = "sha256:" + hashlib.sha256(payload.encode("utf-8")).hexdigest()
        return BookSelection(version, card, proof)


@cache
def external_tools():
    script = Path(__file__).resolve().parents[2] / "writing-harness" / "scripts" / "external_tools.py"
    spec = spec_from_file_location("fuzukue_harness_external_tools", script)
    module = module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def tool_command(argv):
    return external_tools().tool_command(argv, language="ja")


@cache
def book_markdown_html(content: str) -> str:
    command, env = tool_command([
        "pandoc", "--from=markdown+tex_math_single_backslash-raw_html-raw_tex-auto_identifiers",
        "--to=html", "--mathml", "--wrap=none",
    ])
    rendered = subprocess.run(
        command, env=env, input=content, encoding="utf-8", capture_output=True, check=True, timeout=30,
    ).stdout
    return re.sub(r"(?:</?a|<img)\b[^>]*>", "", rendered)


def book_card_html(card: BookCard) -> str:
    """Render canonical text without embedding a link to its local file."""
    text = re.sub(r"\\label\{[^}]*\}", "", card.text)
    return book_markdown_html(text)
