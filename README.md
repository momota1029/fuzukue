# fuzukue

[日本語](README.ja.md)

Fuzukue is a native desktop for writing and research. Edit Yumark articles and slides on the page, work with source materials in the inbox, and keep conversations and files on the server you choose. The desktop uses GPUI. The server can run on the same machine, in WSL, or on another computer.

## Try v3

**[Download Fuzukue for Windows x64 (Fuzukue-Setup.exe)](https://github.com/momota1029/fuzukue/releases/download/v3.0.0-preview.28/Fuzukue-Setup.exe)** · [SHA-256](https://github.com/momota1029/fuzukue/releases/download/v3.0.0-preview.28/SHA256SUMS)

Open the file and select **Install**. The offline installer adds Fuzukue to your Start menu without administrator access. Adding the terminal command to your PATH is optional. Windows may warn you because the installer is unsigned.

[Download the v3 preview for Windows, WSL or Mac](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.28) or follow the [installation guide](docs/experiments/fuzukue-v3.md#プレリリースを試す). The sample article, slides, four apps, Chat, local server and fonts are included. Set `FUZUKUE_V3_LANGUAGE=en` for English controls.

In **Chat**, open **+ → Help and controls** or **+ → Development**. Type `/help en yulang` for a function and a test you can copy, or `/open yulang` to draft a development task.

Upgrade once by hand from preview.6 or earlier on Windows, or preview.4 or earlier on macOS and WSL. After that, installed desktops check GitHub Releases on startup and apply verified updates on exit. **Settings → Memory** also lets you disable updates or opt into successful main builds with the GitHub CLI. Each machine updates separately.

With preview.6 or later on both ends, you can [register remote workspaces](docs/experiments/fuzukue-v3.md#接続先のワークスペースを管理する) when the server enables mutual TLS and `--manage-workspaces`.

Use the offline demo to edit a sample or export a PDF. To use Codex, sign in to the Codex CLI on the server. Charges may apply. Codex can read registered desktop workspaces and selected materials during a conversation.

In **Chat**, select a project and send `/tex papers/talk.tex`. The desktop saves `papers/talk.yu` and its source map next to the original even if some formulas need work. Ask for edits in the same chat. For a preview use `/tex --review papers/talk.tex`. The menu above the composer controls review, editing and command execution per conversation. [Project workflow](docs/experiments/project-dialogue.md)

## Write with LaTeX collaborators

[Preview a TeX manuscript or synchronize two editable files](docs/tex-sync.md).
Open a `.tex` file in VS Code, Zed or Neovim to typeset it
with Yumark, including unsaved changes. Preview leaves the source folder
untouched. To edit either version, sync once and keep the adjacent `.yu` and
`.yu.map.json`. The desktop follows incoming changes to paired manuscripts.
Use **Sync TeX** to send your edits back to the original chapters.

Try the [table example](examples/tex-sync-tables/main.tex) in preview.28.
Sync it and change `spread=80` to `spread=90` in the adjacent Yumark file.
Sync again to update the LaTeX table width. The text and rules keep their size.

In development builds after preview.28, a standard two-column `article` keeps
`twocolumn` on export. The corresponding Yumark setting is `columns=2`.
See [paper sizes and column gaps](docs/tex-sync.md#欧文の-article-を取り込む).
The [appendix example](examples/tex-sync-appendix/main.tex) shows how a heading
can read 付録A while a reference prints A and a lemma is numbered A.1.

Open **Writing → Layout** to change how a manuscript
breaks lines, pages and hyphenated words. The preview updates with each edit.
Download the [offline layout editor](scripts/tex-layout.html) and open it
in a browser to choose line and page breaks separately, paste TeX penalties,
or adjust the settings of an existing Yumark manuscript. The editor saves
a new copy.

[Try the equation example](examples/tex-sync-equations/main.tex). Sync it once,
then put the cursor in `\eqref{eq:sum}` and [jump to the corresponding formula](docs/tex-sync.md#同じ文字や数式をもう一方の原稿で開く)
in VS Code or Neovim. To send a separate manuscript to a coauthor, save it
in **Writing** and choose [**TeX ZIP**](docs/tex-sync.md#共著者に原稿と図をまとめて渡す).
The archive contains `main.tex` and the figures it uses.

## Build from source

In preview.12 and later, [Dialogue](docs/experiments/project-dialogue.md#対話から直接開発する) also opens earlier development conversations. Change permissions in place to run Codex commands. On a local connection, open the work folder panel to select an editable [fuzukue-apps](https://github.com/momota1029/fuzukue-apps) checkout, try changes to apps and skills, and draft a pull request when ready.

The default Cargo packages are the v3 protocol, chat and server. The desktop has a separate lockfile for GPUI. Use a single target directory for both builds.

```sh
cargo build --locked --release --target-dir target
cargo build --locked --release --target-dir target --manifest-path crates/fuzukue/Cargo.toml
```

For the Yulang tools and fonts, see [the build and run guide](docs/experiments/fuzukue-v3.md) and [the pinned build](.github/workflows/v3-demo.yml).

[Contributing](CONTRIBUTING.md) · [Previous versions and source history](docs/legacy.md) · [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE)
