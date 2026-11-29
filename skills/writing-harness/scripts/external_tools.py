"""Resolve external programs for the Python commands still in the release."""
import os
from pathlib import Path
import platform
import shutil
import sys


class MissingTool(FileNotFoundError):
    """A request for a program that cannot be executed on this host."""


def tool_environment():
    env = os.environ.copy()
    if sys.platform == "darwin":
        paths = env.get("PATH", os.defpath).split(os.pathsep)
        local = ["/opt/homebrew/bin", "/usr/local/bin"]
        if platform.machine() == "x86_64":
            local.reverse()
        if prefix := env.get("HOMEBREW_PREFIX"):
            local.insert(0, str(Path(prefix) / "bin"))
        paths.extend([*local, "/Library/TeX/texbin"])
        env["PATH"] = os.pathsep.join(dict.fromkeys(paths))
    return env


def tool_command(argv, *, language="en", cwd=None):
    name = argv[0]
    env = tool_environment()
    path = Path(name)
    search = env.get("PATH", os.defpath)
    if cwd is not None:
        if not path.is_absolute() and os.path.dirname(name):
            name = str(Path(cwd) / path)
        search = os.pathsep.join(str(Path(cwd) / entry) for entry in search.split(os.pathsep))
    resolved = shutil.which(name, path=search)
    if resolved:
        return [os.path.abspath(resolved), *argv[1:]], env
    tool = path.name
    package = {
        "pandoc": "Pandoc (brew install pandoc)" if sys.platform == "darwin" else "Pandoc",
        "pdftotext": "Poppler (brew install poppler)" if sys.platform == "darwin" else "Poppler",
        "pdftoppm": "Poppler (brew install poppler)" if sys.platform == "darwin" else "Poppler",
        "latexmk": "MacTeX" if sys.platform == "darwin" else "TeX Live (latexmk)",
        "lualatex": "MacTeX" if sys.platform == "darwin" else "TeX Live (LuaLaTeX)",
        "pdflatex": "MacTeX" if sys.platform == "darwin" else "TeX Live (pdfLaTeX)",
        "xelatex": "MacTeX" if sys.platform == "darwin" else "TeX Live (XeLaTeX)",
        "tectonic": "Tectonic (brew install tectonic)" if sys.platform == "darwin" else "Tectonic",
    }.get(tool, tool)
    if language == "ja":
        raise MissingTool(f"`{argv[0]}` が見つかりません。{package} をインストールし、PATH を確認してください。")
    raise MissingTool(f"`{argv[0]}` was not found. Install {package} and check PATH.")
