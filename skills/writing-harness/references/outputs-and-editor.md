# Build the writing preview

Use `fuzukue-server research-harness writing build --no-pdf` with an existing author-led harness or create one with `init`. The build checks the cards before writing TeX, a card viewer and the reading page. It records input fingerprints so `check` can report `OUTDATED` after edits. Native fuzukue decks use `build_paper` for manuscript production.

For a standalone PDF, configure a local build command. Install MacTeX on
macOS to supply `latexmk` and its engines. The preview checks PATH, the
standard Homebrew binary directories, and `/Library/TeX/texbin`.

```toml
[build]
tex = ["cards.tex"]
pdf_command = ["latexmk", "-pdf", "{tex}"]
```

Use the engine matching the preamble. The command can substitute `{tex}`, `{harness}` and `{python}`. The last placeholder calls `python3` and requires it only when you configure a Python builder. Review any configured command before running a build. Open the generated `html/read.html` from a private location. Edit the source cards and rebuild when incorporating comments.
