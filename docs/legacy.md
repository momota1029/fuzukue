# 旧版のソースを参照する

v3 を標準にする直前の [fuzukue のツリー](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3) に v2 のクライアント、サーバー、Toryo v0、配布スクリプトと当時の検査がある。過去の配布物は [Releases](https://github.com/momota1029/fuzukue/releases) から取得できる。
v3 は別のプロファイルを使う。旧版の原稿や会話を自動で移行しない。
旧版の対話ファイルが見つからなくても、Claude Code のログが残っていれば、
[質問と回答を確認して新しい対話に取り込める](experiments/project-dialogue.md#旧版の対話を-claude-code-の履歴から取り込む)。

次の操作で旧版のコードを別の場所に開ける。確認後は変更を保存した上で `git worktree remove ../fuzukue-legacy` で片付ける。

```sh
git worktree add --detach ../fuzukue-legacy e1c5d8d96bd2ff4536261d870863f7bb32868bf3
```

## v3 のビルドに残っていた依存

[整理前の配布ビルド](https://github.com/momota1029/fuzukue/actions/runs/50676289388)では
Windows のデスクトップを作るときに `fuzukue-server` と `toryo-core` もコンパイルしていた。
4 環境とも `gpui-pdf` と `fuzukue-server-protocol` を含んでいた。
[整理後の配布ビルド](https://github.com/momota1029/fuzukue/actions/runs/50679282175)では
この 4 パッケージがいずれもデスクトップの依存から外れている。

| 対象 | 整理前のパッケージ数 | 整理後のパッケージ数 | 整理前の時間 | 整理後の時間 |
| --- | ---: | ---: | ---: | ---: |
| Windows x64 | 575 | 479 | 13分46秒 | 12分58秒 |
| Linux x64（WSL） | 651 | 590 | 12分01秒 | 9分40秒 |
| Mac（Apple Silicon） | 559 | 490 | 8分04秒 | 5分45秒 |
| Mac（Intel） | 562 | 493 | 22分20秒 | 15分33秒 |

時間は各ビルドログのデスクトップ用 `cargo build --release` が報告した値で、各 1 回。
整理前の Windows はこの後の Yulang のビルドで失敗した。
実行マシン、ビルド順、共有するコンパイル済みの依存が異なるため、
時間差には旧コード削除以外の影響も含まれる。

パッケージ数は各版のデスクトップ本体と通常依存・ビルド依存をバージョン別に数えた。
`target` を `x86_64-pc-windows-msvc`、`x86_64-unknown-linux-gnu`、`aarch64-apple-darwin`、
`x86_64-apple-darwin` に切り替えて確認できる。

```sh
target=x86_64-pc-windows-msvc
cargo tree --locked --manifest-path crates/fuzukue/Cargo.toml \
    --prefix none --edges normal,build --target "$target" --format '{p}' |
    sed 's/ (\*)$//' | LC_ALL=C sort -u | wc -l
```

## 旧版を扱う設計カードの参照先

### agent-backends

- [`crates/toryo-core/src/agent/claude.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/toryo-core/src/agent/claude.rs)

### agent-co-op

- [`crates/toryo-core/src/agent/codex.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/toryo-core/src/agent/codex.rs)

### appearance

- [`crates/fuzukue/src/client/appearance.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/appearance.rs)

### artifact-views

- [`crates/fuzukue/src/client/main.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/main.rs)
- [`vendor/gpui-pdf/`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/vendor/gpui-pdf/)
- [`vendor/gpui-pdf/VENDORED.md`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/vendor/gpui-pdf/VENDORED.md)

### card-files

- [`crates/fuzukue/src/client/main.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/main.rs)

### chat-markdown

- [`crates/fuzukue/src/client/main.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/main.rs)

### chat-scroll

- [`crates/fuzukue/src/client/main.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/main.rs)

### hook-leak

- [`crates/toryo-core/src/agent/claude.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/toryo-core/src/agent/claude.rs)

### inline-links

- [`crates/fuzukue/src/client/main.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/main.rs)

### issue-queue

- [`crates/fuzukue-server/src/github.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/github.rs)

### issue-threads

- [`tests/shots/issue-threads.json`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/tests/shots/issue-threads.json)

### mail

- [`crates/fuzukue-server/src/mail.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail.rs)
- [`crates/fuzukue-server/src/mail/imap.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail/imap.rs)
- [`crates/fuzukue-server/src/mail/thread.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail/thread.rs)
- [`crates/fuzukue-server/src/mail/auth.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail/auth.rs)
- [`crates/fuzukue-server/src/mail/mime.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail/mime.rs)
- [`crates/fuzukue-server/src/mail/draft.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail/draft.rs)
- [`crates/fuzukue-server/src/desk/memory.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/desk/memory.rs)
- [`crates/fuzukue-server/src/mail/tools.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/src/mail/tools.rs)

### pdf-to-card

- [`vendor/gpui-pdf/src/lib.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/vendor/gpui-pdf/src/lib.rs)
- [`crates/fuzukue/src/client/main.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/main.rs)

### review-loop

- [`crates/toryo-core/src/agent/claude.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/toryo-core/src/agent/claude.rs)

### server-client-split

- [`crates/fuzukue-server/`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue-server/)

### theme-chocolate-mint

- [`crates/fuzukue/src/client/appearance.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/appearance.rs)
- [`vendor/gpui-pdf/src/lib.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/vendor/gpui-pdf/src/lib.rs)

### usage-awareness

- [`crates/toryo-core/src/agent/claude.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/toryo-core/src/agent/claude.rs)

### windows-launch

- [`crates/fuzukue/src/client/wire.rs`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/crates/fuzukue/src/client/wire.rs)
- [`scripts/install-dev.ps1`](https://github.com/momota1029/fuzukue/tree/e1c5d8d96bd2ff4536261d870863f7bb32868bf3/scripts/install-dev.ps1)
