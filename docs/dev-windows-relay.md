# Windows 開発版から同じ WSL の会話を開く

対象は HNO3 の Windows と WSL2 で動く [fuzukue Dev](dev-self-build.md) と、ZnO の専用クライアント 1 台です。既定は無効です。登録済みの端末は[両方の更新](#登録済みの-zno-から両方を更新する)から始めます。

## 動作と権限

- HNO3 の Windows 版 Dev をビルドすると、同じコミットから WSL のサービス、Windows クライアント、中継用 EXE ができます。監督プロセスは各ビルド ID と SHA-256 を検証します。ローカルのクライアントが接続を報告した後で、登録済みの開発版に限り中継を開始します。常駐タスクは作りません。
- Windows は登録した自機の Tailscale IPv4 とポートだけで待ち受けます。有効な登録が 1 件で、指定したホスト、stable ID、ログイン、鍵 ID、世代、公開鍵、TLS pin と一致することが条件です。接続ごとに実ソケットの WhoIs と、TLS 1.3 に結び付いた使い切りの所持証明を確認します。接続中も登録と端末を再確認し、失効、端末の不一致、期限切れで切断します。
- WSL の同じ `fuzukue-server` が通常のローカル接続に加えて、本起動専用のループバックポートを開きます。起動ごとの秘密は監督プロセスから子の標準入力だけに渡ります。TLS pin、接続ごとの TLS exporter、制御用とデータ用の区別、端末情報を使って双方を照合します。通常のローカルポートに中継する経路はありません。
- ZnO からは HNO3 の `~/.fuzukue-dev/server` にある既存の会話を閲覧・編集でき、通常の認証済みリモート利用と同じ操作ができます。読み取り専用ではありません。所有者用の稼働状況、通常版の更新状態・購読・取得、管理更新は利用できません。Dev のクライアントは配布用の更新を監視しません。
- ローカルウィンドウの終了、サービスの終了、監督プロセスとのパイプ切断、WSL との制御接続の切断で中継を終了します。ビルド切替時は中継を先に閉じてから処理の完了を待ちます。次の起動は新しいポートと鍵を使用します。非対応の旧ビルドへのロールバックではローカルだけが動作します。

## 登録済みの ZnO から両方を更新する

### 初回だけ必要な切替

すでに更新通知を使える版（例 `17051e80a`）から移る場合は、まず HNO3 の作業を保存し、Dev を閉じて仕事の終了を待ちます。変更を取り込んだ信頼済みのクリーンな checkout で、WSL から次のコマンドを実行します。監督スクリプトとスタートメニューの入口もここで更新します。

```sh
/bin/sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --windows-wsl2 --no-launch
```

スタートメニューの「fuzukue Dev」を開き、目的の版での接続を確認します。ZnO はこれまでの更新通知で一度「再起動して更新」を選びます。登録、鍵、プロファイル、Tailscale 設定はそのまま使います。通知非対応の旧版に限り、下記の専用 EXE の移行手順が必要です。

同じ HEAD の再ビルドで切り戻し先を保持する修正も、HNO3 で上のコマンドを一度実行して監督スクリプトを更新すると有効になります。アプリ内のビルドだけでは監督スクリプトは更新されません。

### HNO3 単独の「新版で再起動」が旧版に戻る場合

切替の選択を保存する修正と、終了待ちを解消する修正の導入には、上のコマンドで監督スクリプトを一度更新する必要があります。旧版の `run-*/server.log` で同じ仕事の `Toryo bridge closed without a complete response` が繰り返されていると、ウィンドウを閉じてもサーバーが終了しないことがあります。旧版が稼働中のままインストーラーを実行したり、ロックや作業データを削除したりしないでください。

修正版では、ウィンドウを閉じた後にサーバー側の仕事の監視や処理がエラーで終了した場合、その再試行を次回起動に持ち越します。進行中の処理や Toryo の実行・統合・push は引き続き終了を待ちます。切替に成功すると `~/.fuzukue-dev/versions.json` の `current.commit` が選択した SHA になり、`pending` と `next` が空になります。ZnO の自動更新への同意は監督プロセスの再起動をまたいで引き継ぎません。

### 次回からの操作

1. ZnO の「☰ → 開発版」で「HEAD をビルドして両方を更新」を押します。この操作が両端末の自動再起動への同意になります。HNO3 の追加承認はありません。HNO3 でローカルのビルドや未切替の候補がある場合は、先にその操作を完了します。
2. HNO3 の監督プロセスが受理時のローカル HEAD を確定し、その追跡ファイルだけからビルドします。取得、同期、ブランチ指定、任意コマンド、管理操作、切り戻しの要求はできません。画面には段階、短いコミット ID、コンパイル件数とエラー件数を表示します。生の出力、環境変数、パス、入力内容は中継しません。
3. 保留中は端末名ごとに理由が表示されます。両端末の下書き、添付、入力変換、文書・メモの編集、保存、送信をそれぞれ確認し、ほかのウィンドウやダイアログは閉じます。共有の会話を開いていてもローカルの入力は別々です。手動圧縮の応答待ちや処理中も、切替を保留します。別の会話に移っても、サーバーは圧縮が終わるまで待ちます。サーバーと Toryo の待機中・実行中の仕事、統合、push も待ちます。更新自体は仕事のキューに入りません。
4. 直前に HEAD と候補を再検証し、短時間だけ新規の作業受付を保留して、ZnO の接続と HNO3 の編集状態を再確認します。切断や新しい編集があれば再び待機します。HNO3 は正常終了とサービスの処理完了を待ち、新版への接続成功後に現行版を記録します。
5. ZnO は再接続後、同じ要求に対応する直後の切替だけを対象に、既存の検証付きダウンロードと復旧機能を使います。ダウンロード中に編集が始まった場合も、終了直前に保留します。別の切替や起動し直したクライアントには同意を引き継ぎません。通常の通知で版を確認して選び直せます。

両端末のアプリは更新中も開いたままにします。切替待ちで ZnO の応答が 1 時間途絶えた場合や、切替後 1 時間以内に自動更新を完了できない場合は、古い要求を失効させます。ビルドに失敗した場合は該当する環境や変更内容を確認し、再度要求します。未保存の内容を自動で破棄したり、実行中の仕事を強制終了したりする機能はありません。

### HNO3 と ZnO で同時に HEAD のビルドを選んだとき

監督プロセスは一度に 1 件だけ処理します。ZnO の要求を先に受け付けた場合、HNO3 でもその進捗を表示し、重なった「HEAD をビルド」で別の候補は作りません。両端末の切替確認はそのまま続きます。

HNO3 の操作を先に受け付けた場合、ZnO には「HNO3 で別のビルドまたは切替候補があります」と表示されます。HNO3 で「新版で再起動」を選び、切替後に ZnO の通常の更新通知を使います。重なった要求への同意で ZnO が自動再起動することはありません。

### ジョブの完了待ちが続くとき

「開発版」メニューと更新通知には、切替を待たせているジョブの ID が 1 件ずつ表示されます。開いている会話に同じ ID があれば、TODO 名か依頼の先頭も表示します。別の会話の依頼文は更新用の通信に含めません。サーバー側の ID は `job-` と 32 桁の英数字で、受付にその ID を伝えると `job_status` で調べられます。Toryo だけが作業中なら `agent-` または `job-` と 16 桁の ID が表示されることがあります。会話や push など、ジョブ ID のない処理では従来の待機理由が表示されます。サーバーの終了待ちも WSL の `~/.fuzukue-dev/run-*/server.log` で `waiting for worker` を検索すると追えます。

Toryo が対象ジョブの不在を返すと、サーバーはその仕事を `cancelled` として記録します。すでに取消要求がある仕事で接続が切れた場合は、1、2、4 秒の間隔で再試行し、計 4 回失敗すると、遠隔側の取消を確認できなかった旨を記録してサーバー側の取消を確定します。理由は `job_status` の `cancellation_reason` で確認できます。旧版で `cancelling` のまま残った仕事も修正版サーバーの次回起動時に同じ手順で処理されます。取消の再送や DB の手動編集は不要です。

取消を求めていない仕事は一時的な切断だけでは終了しません。取消を確定した後も、受付が完了通知を処理している間や、Toryo に実際の実行・統合・push が残っている間は切替を待ちます。別の会話を含む ID 表示には、[初回の切替](#初回だけ必要な切替)で監督スクリプトも更新します。

### 中継が応答しないとき

Tailscale の端末確認がタイムアウトすると、1 秒から最長 30 秒まで間隔を延ばしながら再試行します。認証済みの接続では登録の失効確認と接続期限が引き続き有効です。自機の確認が取れない間は新規接続を受け付けません。中継プロセスが終了した場合は、同じ Dev の起動中に 1、2、4、8、16 秒の間隔で最大 5 回、中継だけを再起動します。サーバーと Toryo はそのまま動きます。

ZnO からの切替は中継の復旧を待ち、両端末と仕事の状態を改めて確認します。切断中の ZnO には接続待ち、HNO3 の「開発版」には再試行や停止の理由が表示されます。試行の記録は HNO3 の WSL の `~/.fuzukue-dev/run-*/relay.log` に残ります。HNO3 単独の「HEAD をビルド」と「新版で再起動」は中継の停止中も使えます。

自動復旧に対応していない版や再起動の上限に達した場合は、次の手順で復旧します。登録や鍵の変更は不要です。

1. 両端末で編集を保存し、待機中・実行中の仕事がなくなるまで待ちます。HNO3 の Windows で Tailscale の接続を確認します。
2. HNO3 の「fuzukue Dev」を通常の操作で閉じ、終了後にスタートメニューから「fuzukue Dev」を開き直します。
3. ZnO で再接続を待ち、「☰ → 開発版 → HEAD をビルドして両方を更新」を選びます。

監督スクリプトはインストールしたコミットに固定されます。自動復旧の導入時は、修正を含む checkout で[初回の切替](#初回だけ必要な切替)を行ってください。

## 配置前の条件

1. HNO3 に Windows x64 MSVC、Windows SDK、WSL2 と localhost 転送、両側のビルド環境が必要です。開発版の停止時に信頼した checkout からインストーラーを再実行し、監督スクリプトも更新します。新しいビルドで一度ローカル接続に成功し、Dev を閉じて処理が終了するのを待ちます。
2. Windows 側の Tailscale CLI と各ユーザーの CurrentUser DPAPI が必要です。両機の stable ID、ZnO のログイン、自機ごとの Tailscale IPv4 を照合します。ホスト名や IP だけで端末を選びません。Dev 専用の未使用ポートを決め、tailnet と Windows の受信規則を ZnO から HNO3 の該当ポートへの通信に限定します。
3. 初回のファイルと SHA-256 の照合に、本人が確認した管理経路を使います。秘密鍵、既存の登録、プロファイル、配布フィード、署名鍵はコピーしません。dogfood のインストーラー、receiver、自己更新、ポート転送は使いません。

## 登録済みの ZnO を 69364d72f から移す

旧クライアントには通知と取得の機能がないため、最初の 1 回だけ専用 EXE を手渡しします。**登録済みなら「初回登録」の操作は不要です。** 招待状、端末鍵、登録ファイル、TLS pin、ネットワーク設定、会話 DB は移動・再作成しません。以下は実際の切替を行うときの手順です。

### HNO3 で監督スクリプトと Dev を更新する

変更を取り込んだ信頼済みのクリーンな Git checkout が必要です。監督スクリプトもインストール時のコミットに固定されるため、既存のメニューでビルドするだけでは更新通知を有効化できません。HNO3 の Dev を閉じ、仕事の完了を待ちます。Windows の x64 MSVC と SDK を使える WSL2 で checkout のルートから実行します。Git Bash の `link.exe` が選択されないことを `where.exe link.exe` で確認します。

```sh
/bin/sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --windows-wsl2 --no-launch
~/.fuzukue-dev/fuzukue-dev
```

ローカルで接続し、目的のコミットが `running` になったことを確認します。いったん閉じてコマンドが戻ってから、同じ WSL で次を実行します。監督プロセスのロックを共有するため、起動中は書き出せません。

```sh
~/.fuzukue-dev/fuzukue-dev --export-zno-update
```

出力のコミットが目的のものと一致することを確認します。失敗して以前の版に戻った場合、目的のビルドは配布できません。出力先は Windows の `%LOCALAPPDATA%\fuzukue-dev\zno-<ビルドID>-…` です。**中の `fuzukue-dev-client.exe` 1 ファイルだけ**を ZnO の一時フォルダーに渡します。出力された `$clientHash` と `$commit` の 2 行は照合できる管理経路で伝えます。HNO3 は通常どおり Dev を開き、中継の起動を確認します。

### ZnO で専用 EXE だけを交換する

作業を保存し、ZnO の Dev を閉じます。登録に使った Windows ユーザーで、受け取った EXE のある一時フォルダーへ移動します。PowerShell に HNO3 で確認した変数の 2 行を貼り、そのまま次を実行します。ハッシュの照合後にビルド ID を検査し、同じフォルダー内で以前の版を退避しながら交換します。

```powershell
$ErrorActionPreference = 'Stop'
Import-Module "$PSHOME\Modules\Microsoft.PowerShell.Utility\Microsoft.PowerShell.Utility.psd1"
$root = Join-Path $env:LOCALAPPDATA 'fuzukue-dev-zno'
$exe = Join-Path $root 'fuzukue-dev-client.exe'
$incoming = Join-Path $PWD 'fuzukue-dev-client.exe'
$backup = Join-Path $root 'before-dev-updates.bak'
if ($clientHash -notmatch '^[a-fA-F0-9]{64}$' -or $commit -cnotmatch '^[0-9a-f]{40}([0-9a-f]{24})?$') { throw 'Check HNO3 values' }
if (Get-Process -Name fuzukue-dev-client,dev-restart -ErrorAction SilentlyContinue) { throw 'Close ZnO Dev first' }
if ((Test-Path -LiteralPath $backup) -or (Test-Path -LiteralPath (Join-Path $root 'dev-switch.bin'))) { throw 'Check previous switch' }
foreach ($file in @($root,$exe,(Join-Path $root 'identity\remote-enrollment.json'),(Join-Path $root 'identity\device-key.bin'))) {
    if ((Get-Item -Force -LiteralPath $file).Attributes -band [IO.FileAttributes]::ReparsePoint) { throw 'Unexpected link' }
}
$stage = Join-Path $root ("bootstrap-" + [guid]::NewGuid() + ".exe")
$probe = "$stage.txt"
try {
    [IO.File]::Copy($incoming,$stage)
    if ((Get-FileHash -LiteralPath $stage -Algorithm SHA256).Hash -ne $clientHash) { throw 'Wrong client hash' }
    $p = Start-Process -FilePath $stage -ArgumentList '--build-id','--dev-update' -RedirectStandardOutput $probe -Wait -PassThru
    if ($p.ExitCode -ne 0 -or (Get-Content -Raw -LiteralPath $probe).Trim() -cne "$commit dev-client-v1") { throw 'Wrong Dev build' }
    $p.Dispose()
    for ($attempt = 0; ; $attempt++) {
        try {
            [IO.File]::Replace($stage,$exe,$backup)
            break
        } catch [IO.IOException] {
            if ($attempt -ge 20 -or (Test-Path -LiteralPath $backup)) { throw }
            Start-Sleep -Milliseconds 250
        }
    }
    if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $clientHash) { throw 'Installed hash mismatch' }
} finally {
    Remove-Item -LiteralPath $stage,$probe -Force -ErrorAction SilentlyContinue
}
Get-FileHash -LiteralPath $exe,$backup -Algorithm SHA256
```

交換が成功したら同じ PowerShell で `Start-Process -FilePath $exe` を実行します。既存の会話と設定を確認します。手動交換後に起動・接続できない場合は、ZnO の Dev を閉じ、退避したハッシュを確認してから同じ PowerShell で戻せます。

```powershell
if (Get-Process -Name fuzukue-dev-client,dev-restart -ErrorAction SilentlyContinue) { throw 'Close ZnO Dev first' }
[IO.File]::Replace($backup,$exe,(Join-Path $root 'failed-bootstrap.bak'))
```

## HNO3 でローカルに切り替えた場合の通知と復旧

- HNO3 はローカルクライアントの接続成功後に `current` を保存します。その後でのみ、監督プロセスが検証した同じビルドの Windows x64 クライアントを中継に公開します。`pending`、失敗した起動、任意のパスや URL は対象外です。中継は専用 EXE の SHA-256 とサイズを検証し、稼働中は書き換え・削除を許しません。
- 同じコミットの再ビルドに切り替えても、切替番号は進み、検証済みの新しいハッシュが記録されます。HNO3 の「前の版に戻す」は、EXE のハッシュが変わっても直前の別のコミットを保持します。該当する版がない場合は選択できません。[保存先と復旧](dev-self-build.md#保存先と復旧)も参照してください。
- ZnO は起動・再接続時と約 30 秒ごとに現在の版を問い合わせます。オフラインの間に何度切り替わっても対象は現在の 1 件です。照合には完全なコミット ID と EXE の SHA-256 を使います。通知には両方の先頭 12 桁を表示します。同じコミットの再ビルドでも実体が変われば通知します。「閉じる」で同じ切替の通知をその起動中は抑止します。再び確認したい場合は ZnO の Dev を開き直します。
- ZnO から両方の更新を要求していない場合、更新は任意です。「再起動して更新」を押すまでダウンロードも再起動も行いません。以前の版への切り戻しや履歴の異なるブランチへの切替は明示し、「このビルドに切り替えて再起動」で選択できます。更新非対応の中継では通知しません。中継自体がない旧版ではリモート接続もできません。
- 認証済みの Dev TLS 接続がメタデータと本体の完全性を保護します。取得と切替の前後にコミット・ハッシュ・サイズ・切替番号・切り戻し表示を再照合します。ホストの切替、破損、中断の際に古い通知を使って更新することはできません。通常の配布フィード、遠隔管理、所有者 API は使えません。
- 未送信の入力、添付、未保存の文書・メモ、保存中の操作やダイアログがある場合は保留します。ダウンロード中の入力も再確認します。作業後に自分で再試行してください。HNO3 側のサービスや進行中の仕事を終了する操作はありません。
- 専用フォルダー内の `dev-restart.exe` が、終了した旧 EXE を退避してから交換します。新しいクライアントが起動して約 60 秒以内に認証・会話一覧取得を完了できない場合や、接続後の版が一致しない場合は、以前の EXE を戻して再起動します。交換中に電源が切れた場合は通常の専用 EXE を開き直します。端末に紐づく DPAPI 保護済みの `dev-switch.bin` と退避版を検証して復旧します。復旧できない場合はファイルを削除せず、専用 EXE のみを信頼済みの書き出しから復元します。`identity` と `profile` は保持してください。

## 未登録の端末向けに HNO3 で書き出す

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

## 停止、失効

- 次回から無効にするには Dev 終了後に WSL の `zno-relay.json` を別名に退避します。即時に失効させるには HNO3 の同じ Windows ユーザーで `& $tool revoke $keyId` を実行します。失効後の再登録は新しい書き出しと招待状を使い、ZnO では旧 `identity` を安全に退避してから新しい鍵を作ります。
- 起動に失敗したら同じ run の `server.log`、`relay.log` と監督プロセスの出力を確認します。照合失敗時に認証なしで再試行する経路はありません。設定を直し、次の Dev 起動で再試行します。

## 実機に接続しないテスト

```sh
bash scripts/test-dev-self-build.sh
cargo test --locked -p fuzukue-server --features dev-relay --lib dev_relay
cargo build --locked -p fuzukue-server --features dev-relay --bin fuzukue-server
FUZUKUE_TEST_DEV_IDLE=1 python3 crates/fuzukue-server/tests/resident_desk.py "${CARGO_TARGET_DIR:-target}/debug/fuzukue-server"
RUST_FONTCONFIG_DLOPEN=1 cargo test --locked --manifest-path crates/fuzukue/Cargo.toml --features dev-relay --bin fuzukue-client dev_update
FUZUKUE_SHOT_DEV_UPDATE=1 FUZUKUE_HARNESS_LANG=ja bash scripts/shot.sh --fuzukue-client /tmp/dev-update-shots
```

一時ホーム、模擬プロセス、メモリー上の双方向ストリームと一時 DB を使います。撮影には Xvfb とループバック接続が必要です。Windows x64 MSVC でもクライアントのテストを実行すると、テスト用の端末 ID に対する DPAPI の照合を検査します。実機の登録情報や Tailscale は不要です。

Windows の PowerShell では、checkout から `& .\scripts\test-dev-launcher.ps1` で GUI 形式、非表示の模擬子プロセス、標準入出力と引数の制限を検査できます。スタートメニューや実際の WSL 起動、実際の 2 台間の更新は行いません。
