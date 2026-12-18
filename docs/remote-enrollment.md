# Windows リモートクライアントの初回導入

HNO3 の Windows 側で `fuzukue-server` を動かす。WSL は更新フィード用のビルドと署名を担当する。ZnO に置くのは `fuzukue-receiver.exe` と、receiver が導入する `fuzukue-client.exe` のみ。ビルドにはブランチの Windows MSVC ツールチェーンを使う。更新フィードにはリモート登録に対応するクライアントを発行する。receiver は Windows 側のチェックアウトで `cargo.exe build --release -p fuzukue-server --bin fuzukue-receiver` からビルドする。

## 起動済みの Windows クライアントに端末鍵を送る

ZnO で受信用の `fuzukue-client.exe` を通常どおり開く。保存済みの接続先が自動で開いたら、［メニュー］→［接続］→［接続先を選ぶ］で接続先入力欄に戻る。受信に使うウィンドウで以下を入力し、「接続」を押す。同じ端末の別ウィンドウでも受信する場合は、ウィンドウごとに空きポートを割り当てる。

```text
receive-key RECEIVER_IP:PORT RECEIVER_NODE SENDER_NODE SENDER_LOGIN
```

`RECEIVER_IP` は受信側 Windows の Tailscale IPv4、`RECEIVER_NODE` と `SENDER_NODE` はそれぞれの Windows ノードの stable ID。`SENDER_LOGIN` は送信ノードの Tailscale 上のログイン名。受信ウィンドウは指定した送信元を実ソケットの WhoIs で確認し、送信されたパッケージの受信ポートと実行中の EXE のハッシュを照合する。

HNO3 では送信に使うネイティブインストールのウィンドウを選び、［メニュー］→［接続］→［クライアント鍵を送る］を開く。ダイアログに表示されたインストール先を確認し、以下を入力する。`RECEIVER_IP:PORT` は ZnO の受信欄と同じ値、`RECEIVER_LOGIN` は受信ノードの Tailscale ログイン名。

```text
send-key RECEIVER_IP:PORT RECEIVER_NODE RECEIVER_LOGIN
```

送信元は通常起動時のインストールに固定される。パッケージの生成にはそのインストールのチャンネル、記録されたフィード、信頼済み更新公開鍵、および実行中の署名済み EXE を使う。記録されたフィードがない旧インストールでは既存の更新フィード解決規則を使う。フィードが別の EXE を指していれば署名済みハッシュとの照合で配送前に停止する。

同じ Windows ユーザーで、選んだネイティブインストールの `remote-enrollment` サブディレクトリを下記の `remote-enrollment init` で初期化する。ネイティブサーバーは起動時にその登録先の Tailscale エンドポイントを使い、ループバックの起動完了通知とは独立して認証付き待ち受けを始める。従来の `FUZUKUE_REMOTE_ENROLLMENT` で指定した登録先も、インストール専用の登録先がない場合に使える。

受領後は ZnO の同じウィンドウが認証接続を開始する。中断した場合は同じインストールから同じコマンドで再試行する。保留中の配送は元の署名済みパッケージに固定され、受領と所持証明の両方が済んだ端末の鍵は再発行しない。PowerShell からフィードや公開鍵を明示して送る必要がある場合は、従来の `fuzukue-client --send-client-key ROOT NODE LOGIN RECEIVER_ENDPOINT FEED UPDATE_PUBLIC_KEY CHANNEL` も使える。

## Receiver の初期信頼

確認済みの Windows OpenSSH 接続を使い、厳格な host key 検証を有効にして、対象 Windows ユーザーのプロファイルへ receiver と登録スクリプトを配置する。receiver のハッシュは信頼済みのビルド結果から得る。以下の変数は隔離環境または承認済みの実機で、管理経路から照合した値を設定する。

```powershell
.\provision-zno-receiver.ps1 -ReceiverExe $receiverExe -ReceiverSha256 $receiverSha256 `
    -User $targetUser -Root $receiverRoot -ReceiverEndpoint $receiverEndpoint `
    -ReceiverNode $receiverNode -SenderNode $senderNode -SenderLogin $senderLogin
```

登録するタスクのログオン方式は `Interactive`、実行レベルは `Limited`。同じユーザーの対話セッションがあればタスクを開始し、なければ次の対話ログオンで開始する。SSH 上で先に受信だけ行う場合は、同じユーザーで次のコマンドを使う。DPAPI が使える Windows ログオンが必要で、利用できない場合には保存確認を応答しない。

```powershell
& $receiverExe --receive-only $receiverRoot $receiverEndpoint $receiverNode $senderNode $senderLogin
```

## HNO3 からの配送

配送ポートは HNO3 Windows identity から ZnO identity へ、サーバーポートは ZnO identity から HNO3 Windows identity へそれぞれ限定する。OS の着信規則も受信側の Tailscale インターフェースに限定する。ネイティブ起動では `$serverRoot` を対象インストールの `remote-enrollment` にし、`$serverEndpoint` に HNO3 の Tailscale IPv4 とサーバーポートを指定する。従来のサーバー起動を使う場合は `FUZUKUE_REMOTE_ENROLLMENT` に `$serverRoot`、`FUZUKUE_DOGFOOD_TAILSCALE_LISTEN` に HNO3 Windows の Tailscale IPv4 を設定する。初期化、配送、サーバー起動は同じ HNO3 Windows ユーザーで行う。保存先は新規の専用ディレクトリとする。

```powershell
& $serverExe remote-enrollment init $serverRoot $senderNode $serverEndpoint
$keyId = & $serverExe remote-enrollment register $serverRoot $receiverNode $receiverLogin $receiverEndpoint $feed $updatePublicKey dogfood
& $serverExe remote-enrollment deliver $serverRoot $keyId
& $serverExe remote-enrollment list $serverRoot
```

双方が実ソケットに対して WhoIs を確認する。一本目の接続では両ノード ID、配送 ID、パッケージの SHA-256 を承認する。SHA-256 の対象は整形したヘッダー（署名付き更新情報と pin を含む）、EXE の全バイト、端末鍵。二本目の接続では同一の承認を要求し、署名、対象、EXE のサイズとハッシュ、パッケージ全体のハッシュを検証する。receiver は鍵をメモリーで扱い、CurrentUser DPAPI で保護してから、EXE・設定・更新用初期状態と一緒にディレクトリを公開する。

ネットワーク切断時は同じ配送 ID で再実行できる。既に保存した受信側は鍵を再び要求せず、配送 ID と公開鍵の fingerprint を返す。HNO3 は保存確認と、登録公開鍵による最初の所持証明が揃ってから、暗号化した一時保管を削除する。v2 データ接続は pinned TLS 1.3 上でソケットごとに短命な nonce の所持証明を行う。接続の認可は TLS セッションに結び付け、再接続時は新しい所持証明を要求する。

```powershell
& $serverExe remote-enrollment revoke $serverRoot $keyId
```

失効は HNO3 側で処理し、既存の v2 データ接続と転送も終了する。再登録では新しい ID と鍵を発行する。検証中の実機への適用や tailnet ポリシー変更は独立した運用作業として扱う。
