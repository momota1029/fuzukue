# Toryo Core v0 の macOS 接続権限の受け入れチェック

[API v0 の接続権限](toryo-core-api-v0.md)を、`macos-15` で公開 API から検証する。表は期待値を示す。ネイティブ CI の観測は全行未取得。特に Mac ホストのループバック到達性は、同じホストのループバックに対する Seatbelt の `localhost:*` 規則からの推定であり、ネイティブ CI の観測が出るまで保留とする。[Codex の固定版にあるループバック規則](https://github.com/openai/codex/blob/b5f14a17b37bfe554022d900ba130227377fc5f1/codex-rs/sandboxing/src/seatbelt.rs#L265-L276)

| 受け入れ項目 | `allow_network` | `allow_local_connections` | 仕事内の TCP サーバー (IPv4 / IPv6) | Mac ホストの TCP サーバー (IPv4 / IPv6) | 通常の非ループバック TCP 宛先 |
|---|---|---|---|---|---|
| [ ] オフ | `false` | `false` | 拒否 | 拒否 | 拒否 |
| [ ] ローカルのみ | `false` | `true` | 接続 | 接続 | 直接接続を拒否 |
| [ ] フル | `true` | `false` | 接続 | 接続 | 接続 |

- 仕事内のサーバーは、隔離された命令が `127.0.0.1` または `::1` の空きポートで待ち受ける。オフの場合、仕事内のテストサーバーとのループバック通信も拒否される。ホスト側のサーバーは、テスト本体が別の空きポートに用意する。
- 通常の宛先は CI の `TORYO_TEST_OUTBOUND_ADDRESS` で指定する。テストはホスト側の待ち受けと通常の宛先に隔離の外から接続できることを先に確認する。仕事の標準出力には接続、OS の権限拒否、その他の失敗を宛先ごとに記録する。
- 各項目で、承認前にワークスペースを開く操作と、接続権限が異なるポリシーの承認を拒否する。承認後は管理領域を開き直し、設定と承認が残ることを確認してから仕事を実行する。
- ローカルのみとフルの承認時には、Mac ホストのループバックで待ち受けるサービスへ接続でき、ローカルプロキシが外部へ通信を中継し得ることを表示する。ポート単位の権限はこの段階の対象外とする。

[CI の実行手順](../../.github/workflows/toryo-core.yml)と同じ確認を macOS で実行するには、隔離の外から到達できる TCP 宛先を指定する。

```sh
TORYO_TEST_OUTBOUND_ADDRESS=1.1.1.1:443 \
  cargo test --locked -p toryo-core --test platform macos_native::macos_network_ -- --ignored --nocapture
```
