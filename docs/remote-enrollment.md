# Windows リモートクライアントの初回導入

HNO3 の Windows 側で `fuzukue-server` を動かす。WSL は更新フィード用のビルドと署名を担当する。ZnO に置くのは `fuzukue-receiver.exe` と、receiver が導入する `fuzukue-client.exe` のみ。ビルドにはブランチの Windows MSVC ツールチェーンを使う。更新フィードにはリモート登録に対応するクライアントを発行する。receiver は Windows 側のチェックアウトで `cargo.exe build --release -p fuzukue-server --bin fuzukue-receiver` からビルドする。

## 起動済みの Windows クライアントに端末鍵を送る

受信する端末で通常の `fuzukue-client.exe` を開く。接続先入力欄に以下を入力し、「接続」を押す。直前の接続先が自動で開く場合は、通常のクライアント EXE に `--choose-connection` を付けて起動する。別のウィンドウが同じ端末で受信中の場合は、そのウィンドウとは異なる空きポートを選ぶ。

```text
receive-key RECEIVER_IP:PORT RECEIVER_NODE SENDER_NODE SENDER_LOGIN
```

`RECEIVER_IP` は受信側 Windows の Tailscale IPv4、`RECEIVER_NODE` と `SENDER_NODE` はそれぞれの Windows ノードの stable ID。`SENDER_LOGIN` は送信ノードの Tailscale 上のログイン名。受信を選んだウィンドウが指定した送信元だけを待ち受ける。

送信側では下記「HNO3 からの配送」に従ってサーバーの登録用ディレクトリを初期化し、そのディレクトリを設定したサーバーを起動する。同じ Windows ユーザーの PowerShell から通常のクライアント EXE を指定して送信する。

```powershell
& $clientExe --send-client-key $serverRoot $receiverNode $receiverLogin `
    $receiverEndpoint $feed $updatePublicKey dogfood
```

`$receiverEndpoint` は受信欄に入力した IP とポート、`$receiverLogin` は受信ノードの Tailscale ログイン名。`$feed` は送信する Windows クライアントの署名済みフィード、`$updatePublicKey` はその公開鍵ファイル。このコマンドは対象ノード専用の鍵を登録し、署名済み EXE とともに配送する。受信後は同じウィンドウが認証接続を開始する。途中で中断した場合は同じ送信引数で再実行する。保留中の配送では元の署名済みパッケージを再利用し、受領と所持証明の両方が済んだ端末については鍵を新規発行しない。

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

配送ポートは HNO3 Windows identity から ZnO identity へ、サーバーポートは ZnO identity から HNO3 Windows identity へそれぞれ限定する。OS の着信規則も受信側の Tailscale インターフェースに限定する。サーバーの `FUZUKUE_REMOTE_ENROLLMENT` に `$serverRoot`、`FUZUKUE_DOGFOOD_TAILSCALE_LISTEN` に HNO3 Windows の Tailscale IPv4 を設定する。初期化、配送、サーバー起動は同じ HNO3 Windows ユーザーで行う。保存先は新規の専用ディレクトリとする。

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
