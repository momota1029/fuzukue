# toryo-core v0 CI と受け入れチェックの対応

[第1段階の受け入れチェック](toryo-core-v0-first-stage-acceptance.md)と [Toryo core v0 workflow](../../.github/workflows/toryo-core.yml) の対応を示す。候補は `0e17e298d7a67f4db4bbfb71503aeaf14000dc4a` を基点とする。workflow は候補の同一 SHA を各 OS で検証する。

| ジョブ | 対象 | 保存する証拠 |
| --- | --- | --- |
| `shared` Ubuntu / Windows / macOS | build と全 core test。登録、認可、開閉、固定入力、結果と保存成果・ログの認可済み読み取り、枠、再送、回復、再起動後の待機中の方針照合。 | `build.log`、`tests.log`、`identity.txt`、`toolchain.txt`。制御 runner の成功はライフサイクルの証拠。 |
| `shared` Windows | 公開 API の AppContainer ゲート 1 件。承認、子の制約、合成 credential、DPAPI と保存、既定拒否と承認後の外向き TCP を `1.1.1.1:443` への接続だけで照合する。全テストには読み取り専用、子孫停止および再起動時の結果回復を含む。 | `windows-public.log` と `tests.log`。外向き宛先への到達性障害もゲートの失敗になる。 |
| `shared` macOS | Seatbelt launcher の書き込みゲート 1 件。公開 API のネットワークゲート 3 件は、既定、ループバックのみ、通常の IP とループバックで、子の開始、仕事内とホストの IPv4 / IPv6 ループバック、外向き TCP を確認する。 | `macos-launcher.log`、`macos-network.log`、`tests.log`。両ゲートの後で失敗時も成果物を保存する。 |
| `linux-isolation` | 実 Bubblewrap と開始前 `SandboxUnavailable` のゲートが各 1 件。別のゲートは `TORYO_REQUIRE_BUBBLEWRAP=1` で `linux_syscalls` の全 5 件を実行する。既定と `Full` の両方で syscall 制約を確認し、ネットワーク許可の検査にホスト NIC の TCP listener を使い、filter 導入に失敗した場合の起動拒否を確認する。 | `bubblewrap.log`、`linux-syscalls.log`、`unavailable.log`、`identity.txt`、`toolchain.txt`。 |

各成果物は checkout SHA、event SHA、run と attempt、OS・アーキテクチャ、ツールチェーンに結び付く。PR の実行では head と base も記録する。ネイティブ試験の証拠と先行報告は [対象 revision の実測記録](toryo-core-v0-first-stage-acceptance.md) を参照。

macOS のネットワークと書き込み制限は候補 SHA の native CI で観測する。macOS の独立セッションへ離脱した子孫、Windows の Job 外起動・監督側消失、Windows 標準ユーザーの対話デスクトップは別の検証を要する。ワークスペース外の広い読み取りと認証情報の残存リスクは [API 契約](toryo-core-api-v0.md#実行境界と承認) に開示する。承認文の UI 表示、差分、イベント、サーバーと MCP は後段で扱う。
