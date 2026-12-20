# fuzukue

日本語: [README.ja.md](README.ja.md)

fuzukue is a workbench for writing mathematics and doing research with AI agents. The GPUI desktop app (`fuzukue-client`) brings conversations, notes, drafts and PDFs together. `fuzukue-server` runs the desk and delegates project work to Toryo.

## Try the v3 preview

[Download Fuzukue v3 for Windows, WSL or Mac](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.3).
The [preview](docs/experiments/fuzukue-v3.md) includes an editable Yumark article and slides, four starter apps and a local server. At launch, choose offline demo chat or sign in to the Codex CLI and choose Codex. Usage charges may apply. The preview keeps its own workspace. The UI defaults to Japanese. Set `FUZUKUE_V3_LANGUAGE=en` for English desktop controls.

## Get started

Follow the [Dev setup guide](docs/bootstrap-dev.md) for macOS, Linux or Windows with WSL2. Install and sign in to Codex CLI or Claude Code on the server host. See [Mac setup](docs/install-mac.md), [Dev builds](docs/dev-self-build.md), [signed releases](docs/v2-github-release.md) and [testing](docs/testing.md).

## Research tools

Open an editable `.yu` manuscript and select **Yumark preview** to typeset your unsaved draft beside the source. The preview follows edits to chapters and bibliographies in other tabs in the same folder. See [Yumark runtime setup](docs/yumark.md#runtime-setup).

Select [Lounge](docs/research-desk.md#lounge-navigation) in the top bar or press Ctrl+Shift+H for the overview. Group code and tests, a proof and its sources, or chapters of a book. Use Ctrl+Tab to return to your work. You can write and review drafts without starting a chat.

Build the server with `cargo build --locked -p fuzukue-server`. On Linux, WSL or macOS, run the following from the checkout. Use a new directory name for the skill export.

```sh
target/debug/fuzukue-server research-harness --help
target/debug/fuzukue-server research-harness export-skills ./research-skills
target/debug/fuzukue-server pdf-audit /path/to/project paper.pdf
```

The [research harness](docs/research-harness-port.md) includes writing and method commands, templates and the HTML comment layer. The [PDF audit](docs/pdf-audit.md) checks links, bookmarks and SyncTeX. The desk also supports [mail](docs/mail.md), [read-only folder grants](docs/folder-grants.md) and [GitHub issue intake](docs/issue-intake.md).

## Contributing

Use [GitHub Issues](https://github.com/momota1029/fuzukue/issues) for bug reports, suggestions, and questions from users and contributors. The maintainer tracks project plans in the [roadmap deck](roadmap/README.md). See the [contribution guide](CONTRIBUTING.md) or the [guide to opening a PR with AI (Japanese)](docs/contributing-with-ai.md).

## Security

GitHub private vulnerability reporting is enabled for this repository. Submit reports through GitHub’s [private reporting form](https://github.com/momota1029/fuzukue/security/advisories/new).

## License

fuzukue’s own code is dual-licensed under `MIT OR Apache-2.0`. You may choose the [MIT License](LICENSE-MIT) or the [Apache License 2.0](LICENSE-APACHE). Bundled third-party code and assets are covered by their respective licenses. [Third-party notices](THIRD_PARTY_NOTICES)
