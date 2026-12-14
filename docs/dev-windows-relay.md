# Windows 開発版から同じ WSL の会話を開く

対象は HNO3 の Windows と WSL2 で動く [fuzukue Dev](dev-self-build.md) と、ZnO の専用クライアント 1 台です。既定は無効です。**実機への配置、登録、起動、疎通確認は TODO 148** で、ZnO の接続準備ができたと本人から連絡を受けた後に行います。

## 動作と権限

- HNO3 の Windows 版 Dev をビルドすると、同じコミットから WSL のサービス、Windows クライアント、中継用 EXE ができます。監督プロセスは各ビルド ID と SHA-256 を検証します。ローカルのクライアントが接続を報告した後で、登録済みの開発版に限り中継を開始します。常駐タスクは作りません。
- Windows は登録した自機の Tailscale IPv4 とポートだけで待ち受けます。有効な登録が 1 件で、指定したホスト、stable ID、ログイン、鍵 ID、世代、公開鍵、TLS pin と一致することが条件です。接続ごとに実ソケットの WhoIs と、TLS 1.3 に結び付いた使い切りの所持証明を確認します。接続中も登録と端末を再確認し、失効、照合失敗、期限切れで切断します。
- WSL の同じ `fuzukue-server` が通常のローカル接続に加えて、本起動専用のループバックポートを開きます。起動ごとの秘密は監督プロセスから子の標準入力だけに渡ります。TLS pin、接続ごとの TLS exporter、制御用とデータ用の区別、端末情報を使って双方を照合します。通常のローカルポートに中継する経路はありません。
- ZnO からは HNO3 の `~/.fuzukue-dev/server` にある既存の会話を閲覧・編集でき、通常の認証済みリモート利用と同じ操作ができます。読み取り専用ではありません。所有者用の稼働状況、更新状態、更新の購読・取得、管理更新は利用できません。Dev のクライアントは配布用の更新を監視しません。
- ローカルウィンドウの終了、サービスの終了、監督プロセスとのパイプ切断、WSL との制御接続の切断で中継を終了します。ビルド切替時は中継を先に閉じてから処理の完了を待ちます。次の起動は新しいポートと鍵を使用します。非対応の旧ビルドへのロールバックではローカルだけが動作します。

## 配置前の条件

1. HNO3 に Windows x64 MSVC、Windows SDK、WSL2 と localhost 転送、両側のビルド環境が必要です。開発版の停止時に信頼した checkout からインストーラーを再実行し、監督スクリプトも更新します。新しいビルドで一度ローカル接続に成功し、Dev を閉じて処理が終了するのを待ちます。
2. Windows 側の Tailscale CLI と各ユーザーの CurrentUser DPAPI が必要です。両機の stable ID、ZnO のログイン、自機ごとの Tailscale IPv4 を照合します。ホスト名や IP だけで端末を選びません。Dev 専用の未使用ポートを決め、tailnet と Windows の受信規則を ZnO から HNO3 の該当ポートへの通信に限定します。
3. 初回のファイルと SHA-256 の照合に、本人が確認した管理経路を使います。秘密鍵、既存の登録、プロファイル、配布フィード、署名鍵はコピーしません。dogfood のインストーラー、receiver、自己更新、ポート転送は使いません。

## HNO3 で書き出す

WSL の次の操作は、検証済みの current から Windows の `%LOCALAPPDATA%\fuzukue-dev\zno-<ビルドID>-…` へローカルに書き出すだけです。起動、配送、登録は行いません。

```sh
~/.fuzukue-dev/fuzukue-dev --prepare-zno-client
```

表示されたコミットと両 EXE のハッシュを記録します。Windows PowerShell で書き出し先に移り、以下の変数を照合済みの値に設定します。`$devEndpoint` は HNO3 の `IPv4:ポート` です。

```powershell
$tool = Join-Path $PWD 'fuzukue-dev-relay.exe'
& $tool prepare $hno3Node $devEndpoint $znoNode $znoLogin
if ($LASTEXITCODE) { throw 'Dev preparation failed' }
```

中継の登録先は HNO3 の `%LOCALAPPDATA%\fuzukue-dev-relay` に固定です。初回に専用 TLS 鍵を作成し、DPAPI で保護します。ホストの鍵で、対象、TLS pin、ビルド ID、クライアントの SHA-256 を含む招待状に署名します。クライアントのハッシュが書き出し時と同じことを確認します。**ZnO へ渡すのは `client` 内の `fuzukue-dev-client.exe` と `dev-invitation.json` のみ**です。中継 EXE と書き出し元は HNO3 に残します。

## ZnO の初回登録

ZnO の利用者が Windows に対話ログオンした状態で、`%LOCALAPPDATA%\fuzukue-dev-zno` に上記 2 ファイルをそのまま配置します。初回は新規の専用フォルダーを使います。実行前に HNO3 側の記録と照合します。`$clientHash` と `$inviteHash` は信頼した経路で入手した SHA-256、`$znoIPv4` は ZnO の Tailscale IPv4 です。

```powershell
$root = Join-Path $env:LOCALAPPDATA 'fuzukue-dev-zno'
$exe = Join-Path $root 'fuzukue-dev-client.exe'
if ((Get-FileHash $exe).Hash -ne $clientHash) { throw 'Wrong Dev client' }
if ((Get-FileHash (Join-Path $root 'dev-invitation.json')).Hash -ne $inviteHash) { throw 'Wrong invitation' }
$p = Start-Process -FilePath $exe -ArgumentList '--enroll-dev',$inviteHash,$znoIPv4 -Wait -PassThru
if ($p.ExitCode) { throw 'Dev enrollment failed' }
Get-FileHash (Join-Path $root 'identity\dev-device.json')
```

ZnO のユーザーが端末鍵を生成します。秘密鍵は同じユーザーの DPAPI で保護し、`identity` に保存します。受信用ポートは開きません。**公開情報の `identity\dev-device.json` だけ**を HNO3 に戻し、SHA-256 を照合します。`device-key.bin` は移しません。

## HNO3 の登録と有効化

先ほどの PowerShell で、`$deviceFile` を戻したファイルのパス、`$deviceHash` を ZnO で確認したハッシュにします。

```powershell
& $tool register $deviceFile $deviceHash
if ($LASTEXITCODE) { throw 'Dev registration failed' }
```

表示された鍵 ID を保存します。登録後、同じ公開ファイルを WSL に置く操作が有効化の指定です。`$device_file` は WSL から見たファイルのパスです。既存の指定があれば先に内容と登録を確認します。

```sh
install -m 600 -- "$device_file" "$HOME/.fuzukue-dev/zno-relay.json"
```

次回の通常の Dev 起動で `~/.fuzukue-dev/run-*/relay.log` に `Dev relay ready` と専用アドレスが出ることを確認します。ZnO では専用 EXE を引数なしで開きます。専用設定を読み込めなければ停止します。設定は `%LOCALAPPDATA%\fuzukue-dev-zno\profile` に保存します。

実機では同じ会話 ID の閲覧とテスト会話での相互反映、再接続、他端末からの拒否、終了・切替後の待ち受け停止、旧接続の終了、失効、他のインストールへの影響がないことを確認します。Windows との相互運用、標準入力の EOF、DPAPI、WhoIs、ファイアウォールは Linux の模擬試験では確認できません。

## 停止、失効、更新

- 次回から無効にするには Dev 終了後に WSL の `zno-relay.json` を別名に退避します。即時に失効させるには HNO3 の同じ Windows ユーザーで `& $tool revoke $keyId` を実行します。失効後の再登録は新しい書き出しと招待状を使い、ZnO では旧 `identity` を安全に退避してから新しい鍵を作ります。
- ZnO の更新は手動です。互換性がある間は HNO3 のビルド切替後も同じ登録を使えます。クライアントを更新するときは新しい current から書き出し、ハッシュを照合した専用 EXE のみを終了中に交換します。更新用のサービスやフィードは追加しません。
- 起動に失敗したら同じ run の `server.log`、`relay.log` と監督プロセスの出力を確認します。照合失敗時に認証なしで再試行する経路はありません。設定を直し、次の Dev 起動で再試行します。

## 実機に接続しないテスト

```sh
bash scripts/test-dev-self-build.sh
cargo test --locked -p fuzukue-server --features dev-relay --lib dev_relay
```

一時ホーム、模擬プロセス、メモリー上の双方向ストリームと一時 DB を使います。実機の登録情報や Tailscale、実ポートは不要です。
