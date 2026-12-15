# リモートクライアントの初回導入を隔離環境で試験（2026-12-08）

[初回導入仕様 §4](../remote-client-spec-2026-12-08.md#4-zno-の初回導入) のうち、配送から最初の所持証明までを Linux 上のテストハーネスで試験した。テスト用コントロールプレーンと DERP/STUN を loopback で起動し、送信側、受信側、同じ login を持つ未登録端末の 3 ノードを接続した。Tailscale CLI 1.106.3 と同バージョンの `tsnet` を使用した。HNO3・ZnO・本番 tailnet・本番署名鍵・公開 feed への接続は行っていない。

## 結果

| 項目 | 試験した動作と結果 |
| --- | --- |
| 配送と送信元 | [現行フォールバック](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/tailnet.rs#L167) と同じ `tailscale file cp <file> <peer>:` で、署名付き起動用 fixture とテスト用 Ed25519 秘密鍵を AES-GCM で封入した配送物を送った。受信側は、別の TLS 接続で受けた配送物の SHA-256 に対する承認を、実ソケットを `WhoIs` で照会して得た device ID と login に結び付けた。同じ login の別端末が同じ暗号文を配送できる状態で、その端末の承認要求と、承認のない配送物を拒否した。 |
| 事前信頼と配置 | テストごとに事前供給した公開署名鍵、TLS 公開鍵 pin、配送暗号化鍵を用いた。不正署名、未信頼署名鍵、起動ファイルの改変、宛先不一致、server pin 不一致、端末鍵 fingerprint 不一致を、鍵配置と起動の前に拒否した。テスト用鍵保護処理への失敗注入でも配置と起動は発生しなかった。 |
| 中断と再試行 | 完了前に送信ストリームを切り、受信キューに完了ファイルが現れず、配置・起動も起きないことを確認した。同一配送 ID・同一バイト列を CLI で再送し、Taildrop が途中オフセットから再開したログと、受信後の完全一致を確認した。再配送後にユーザー限定ファイルへ暗号化済みの鍵を原子的に配置し、fixture を一度自動起動した。同一配送の再送は再起動・再登録を起こさず、同一 ID の別内容を拒否した。 |
| 最初の接続と拒否 | 起動済み fixture は保護ファイルから鍵を読み、事前 pin を照合した TLS 接続で nonce に署名した。テストサーバーは実ソケットの device ID・login、登録公開鍵、署名、nonce を照合し、初回成功後に保護リソースへの要求を許可した。未知鍵、別の鍵による証明、nonce の再利用、未登録端末、他端末からの session 使用、失効後の challenge・証明・既発行 session を拒否した。 |
| 秘密鍵の扱い | テスト端末鍵、署名鍵、TLS 鍵の内容と一般的な符号化表現を、取得した CLI・Tailscale・子プロセスのログ、認証要求本文、共有リリース用 fixture ZIP とその展開内容に照合し、一致がないことを確認した。共有 ZIP の構成は起動ファイル、汎用リリース manifest、その署名の 3 点だった。配送鍵素材は暗号文で転送し、保存した端末鍵も暗号文だった。 |

実行コマンドは `env TS_NO_LOGS_NO_SUPPORT=true go test -mod=mod -p 4 -run '^Test(IsolatedBootstrap|TaildropSmoke)$' -count=3 -v .`。隔離ハーネス内で両テストが 3 回とも成功し、終了コードは 0 だった。テストハーネスは作業用一時ディレクトリの `bootstrap-rehearsal` に置いた。

## 本番導入の条件

Taildrop の完了ファイル API が返すのは名前とサイズであり、受信ファイルのアップロード元 device ID は取得できない。今回確認した送信元は、別の認証済み接続で当該暗号文を承認した端末の identity である。[Tailscale 1.106.3 の `WaitingFile` 定義](https://github.com/tailscale/tailscale/blob/v1.106.3/client/tailscale/apitype/apitype.go#L54-L57)

現行配布フォールバックは CLI を用いるが、製品の配布 UI と通知 API、Windows クライアント EXE・ユーザー単位 DPAPI・ファイル ACL・ログオン起動、製品 HTTP／WebSocket／更新経路の失効、実際の共有リリース ZIP は今回の試験範囲外である。鍵保存と起動は Linux 上のテスト fixture で試験した。

ZnO の本番 provisioning には HNO3 の信頼済みローカル管理経路と、対象 Windows ユーザーの receiver または remote-exec 経路が必要である。仕様は双方が配送接続上で相手の Tailscale node identity を検証することを求める。この検証と権限を実機で確認するまで本番配送・起動を保留する。配送 ID・暗号文ハッシュの別接続での承認は今回の隔離試験の構成である。通常導入時の初回 Windows EXE fingerprint 照合は §3 に従う。[初回導入仕様](../remote-client-spec-2026-12-08.md#4-zno-の初回導入)
