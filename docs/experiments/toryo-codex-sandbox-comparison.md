# Toryo の命令 API と標準サンドボックスの比較

2026-12-04 のソース調査と先行測定の要約。第1段階では Toryo が Linux Bubblewrap、macOS Seatbelt、Windows AppContainer と Job Object の起動・停止を管理する。Codex の公開ソースを参考にし、`codex sandbox` や Claude Code を命令の runner として呼び出す構成は採らない。命令専用の固定入力、承認、枠、結果の保存、再起動後の照合は [Toryo の API 契約](../design/toryo-core-api-v0.md) に従う。

## ソースとリリース

- Seatbelt の SBPL と Linux seccomp の参照元は [OpenAI Codex の commit `b5f14a17b37bfe554022d900ba130227377fc5f1`](https://github.com/openai/codex/commit/b5f14a17b37bfe554022d900ba130227377fc5f1)。公式 prerelease [`rust-v0.175.0-alpha.27`](https://github.com/openai/codex/releases/tag/rust-v0.175.0-alpha.27) のタグは、その直接の子の release commit [`03b71bbdd8e8be92d574a8be9499c0a879cf5366`](https://github.com/openai/codex/commit/03b71bbdd8e8be92d574a8be9499c0a879cf5366) を指す。Seatbelt の `LICENSE`、`NOTICE` は移植元の表記を維持し、`THIRD_PARTY_NOTICES` に帰属とソースを示す。
- 先行する Linux の比較測定には Codex CLI [`rust-v0.173.0`](https://github.com/openai/codex/releases/tag/rust-v0.173.0)（release commit `fcff6f6317b59220fa4a928b10c8f75cc706960d`）を使用した。alpha.27 の配布バイナリは実行しておらず、比較測定は先行報告の範囲に限る。
- Claude Code の比較は [公式文書](https://code.claude.com/docs/en/sandboxing) と [公開 sandbox-runtime v0.0.83](https://github.com/anthropic-experimental/sandbox-runtime/tree/v0.0.83) を参照した。製品が同梱する runtime の版と製品の各 OS での実効挙動は未検証。

## Toryo の受け入れに関係する観測

| 対象 | 観測と検証範囲 |
| --- | --- |
| Codex CLI の Linux 実行（先行報告） | `:workspace` でホストの一時領域に書き込めた。合成データを置いた環境変数と親から渡したファイル記述子を子が読めた。監督する `codex` プロセスだけを終了すると、試験の子孫が残った。版・プロファイル・停止方法に依存する。 |
| Codex の Windows と macOS（ソース） | Windows の非昇格・昇格・MXC 各経路でネットワークと子孫処理が異なる。昇格方式にはセットアップが必要。Seatbelt は書き込みと読み取りを別の規則で扱い、許可されたループバックはホストとの接続経路になり得る。候補のホスト到達性は Toryo 自身のネイティブゲートで確認する。 |
| Toryo の Linux | Bubblewrap に加え、`AF_VSOCK`、io_uring、`request_key` を seccomp で拒否する。既定は専用 network namespace、ワークスペースで承認した `Full` はホストの network namespace を共有する。両方に同じ syscall 制約を適用する。 |
| Toryo の Windows と macOS | Windows の承認済み `internetClient` は外向き接続用で、ホスト loopback や private network への通行権限を追加しない。macOS では許可した loopback がホストサービスへの接続経路になる。ファイル・認証情報・子孫停止の残る制限は OS ごとの実行方針で開示する。 |

先行した Windows の TCP・承認・保存の観測は [Windows の検証記録](toryo-windows-public-api-verification.md)、Linux の実測と候補の CI 対応は [受け入れチェック](../design/toryo-core-v0-first-stage-acceptance.md) に記録する。

## teBunko との連携候補

Toryo ホストが認可を受けてメモを取得し、命令に固定入力として渡す構成を検討する。この構成では命令からホストのサービスへの直接接続を必要としない。連携方法、認証、配置と接続先は未決定で、第1段階のネットワーク検証の対象には含めない。
