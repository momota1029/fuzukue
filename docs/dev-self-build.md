# 手元の checkout から fuzukue v2 開発版を使う

本家のメンテナーとフォークの開発者が、同じインストーラーと画面で手元の変更を試せます。開発版の起動中だけ、左上のメニュー（☰）に「開発版」が追加されます。配布版の署名付き更新と、管理者が `origin/main` を揃えるペア更新は変更しません。開発版で `scripts/self-update.sh` は使いません。

## 初回インストール（#140）

インストールは開発版を起動していない状態で行います。公式版・従来版の事前インストールや管理者権限は不要です。スクリプトは指定した checkout の現在の HEAD だけを使います。自動で clone、fetch、マージ、push は行いません。Cargo の依存取得にはネット接続が必要な場合があります。

### 必要なもの

- 共通で Git、Python 3.11 以上、Rust stable（Cargo と rustc）、C/C++ ビルド環境を用意します。会話や仕事に使う CLI はサーバー側でログインを済ませます。
- **macOS 15 以降**では Xcode と Command Line Tools を用意します。`xcrun --find clang` と `command -v codesign` が成功することを確認します。開発版はローカルでアドホック署名します。[Mac の Toryo 初回許可と診断](install-mac.md#fuzukue-dev-を-mac-で使う) も参照してください。
- **ネイティブ Linux** では X11 または Wayland のデスクトップと Vulkan ドライバーを用意します。Debian / Ubuntu 系のビルド依存の例は `sudo apt install build-essential git python3 pkg-config libssl-dev libfontconfig1-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev` です。Rust は別途用意します。
- **Windows x64 + WSL2** では Windows 側に x64 PowerShell、Rust stable（`x86_64-pc-windows-msvc`）、Visual Studio Build Tools の C++ デスクトップ開発環境、Windows SDK を用意します。WSL2 の Ubuntu 側にも Git、Python 3.11 以上、Rust stable、`build-essential pkg-config libssl-dev` が必要です。WSL のシェルで `cargo --version`（Linux）、`cargo.exe --version`（Windows）、`powershell.exe -NoProfile -Command '$env:LOCALAPPDATA'` を確認します。相互運用と localhost 転送を有効にします。

### 手元のブランチと取得元を確認する（#141）

ビルドスクリプトと実行ファイルは自分の権限で動きます。内容を確認した checkout だけを指定してください。インストーラーのプレビューと「開発版」メニューには、既存のリモート設定から選んだ本家の取得元が表示されます。

| checkout | 表示と動作 |
| --- | --- |
| 本家の clone（`origin` が `momota1029/fuzukue`） | `origin/main → momota1029/fuzukue`。同じ本家の `upstream` もある場合は `origin` を優先します。 |
| 自分のフォークが `origin`、本家が `upstream` | `upstream/main → momota1029/fuzukue`。取り込み先は今いる作業ブランチです。 |
| 自分のフォークが `origin`、`upstream` は未登録 | 「手元の HEAD のみ」。インストールとローカルビルドが可能です。取り込みボタンは無効です。 |

本家の URL は `https://github.com/momota1029/fuzukue.git`、`git@github.com:momota1029/fuzukue.git`、`ssh://git@github.com/momota1029/fuzukue.git` などを使えます。登録済みの `upstream` が別のリポジトリを指す場合、取得 URL が複数ある場合、Git の URL 置換で実際の宛先が変わる場合は停止します。リモートやブランチの追跡設定は変更しません。

Mac、Linux または WSL のシェルで次を実行します。例の `~/fuzukue-fork` は自分の checkout に置き換えます。メンテナーが本家の `~/fuzukue` を使う場合も同じ手順です。

```sh
cd "$HOME/fuzukue-fork"
git remote -v
git status --short --branch
git branch -vv
git rev-parse HEAD
pwd -P
```

作業ブランチを選び、未コミット・未追跡ファイルや途中の Git 操作がないことを確認します。初回の確認ではパス、ブランチ、SHA、取得元、保存先が意図どおりか確認します。プレビューはビルドもインストール先の作成も行いません。

### macOS / Linux

checkout のルートで実行します。

```sh
sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --dry-run
sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)"
```

初回はインストーラーが「fuzukue Dev」を登録して開きます。登録だけで終了するには、2 行目の末尾に `--no-launch` を追加します。

### Windows x64 + WSL2

Windows の x64 PowerShell で実行します。`wsl.exe --list --verbose` の NAME と VERSION（2）を確認し、次の `Ubuntu` を実際の NAME に、`/home/alice/fuzukue-fork` を WSL で確認した `pwd -P` の出力に置き換えます。パスは Linux 形式の絶対パスです。

```powershell
wsl.exe --list --verbose
$distro = 'Ubuntu'
$checkout = '/home/alice/fuzukue-fork'
$installer = "\\wsl.localhost\$distro" + $checkout.Replace('/', '\') + '\scripts\install-dev.ps1'
& $installer -Distro $distro -TrustedCheckout $checkout -WhatIf
& $installer -Distro $distro -TrustedCheckout $checkout
```

初回はスタートメニューに「fuzukue Dev」を登録して開きます。登録だけで終了するには、最後の行に `-NoLaunch` を追加します。Windows 側でクライアントを、同じディストリビューション内でサーバーと Toryo を動かします。UNC パスのスクリプトを実行できない環境では、内容を確認した同じ `install-dev.ps1` を Windows 側のローカルフォルダーにコピーし、`$installer` にそのパスを指定できます。

HNO3 で Dev を起動している間だけ ZnO の専用クライアントから同じ会話を開く場合は、[Windows 開発版の認証付き中継](dev-windows-relay.md) を参照してください。通常のインストールでは中継は無効です。登録済みの ZnO から HNO3 のローカル HEAD をビルドして両端末を更新する場合は、[初回の移行とアプリ内での操作](dev-windows-relay.md#登録済みの-zno-から両方を更新する)に進んでください。

### 初回起動と次回からの開き方（#143）

初回のビルドと検証が成功すると、インストーラーが現在のユーザー専用の「fuzukue Dev」を登録します。デスクトップにログイン中なら、登録したランチャーから一度だけ起動します。インストーラーを呼ぶセットアップ用スクリプトで、別途ショートカットを作成したり起動コマンドを追加したりする必要はありません。

| 環境 | 次回からの起動方法 | 登録先 |
| --- | --- | --- |
| Windows x64 + WSL2 | スタートメニューで「fuzukue Dev」を検索 | ユーザーの「プログラム」フォルダー内の `fuzukue Dev.lnk` |
| macOS | Finder でホームの「アプリケーション」から開く | `~/Applications/fuzukue Dev.app` |
| Linux | アプリケーションメニューから開く | `$XDG_DATA_HOME/applications/fuzukue-dev.desktop`。既定は `~/.local/share/applications/fuzukue-dev.desktop` |

どの入口も `~/.fuzukue-dev/fuzukue-dev` を使います。Windows のリンクは専用の GUI ランチャー `%LOCALAPPDATA%\fuzukue-dev\fuzukue-dev.exe` を経由し、インストール時の WSL ディストリビューションとユーザーを指定します。既存のリンクは以前の起動先・引数・説明が一致する場合に移行します。ビルドを切り替えたり前の版に戻したりしても入口は同じです。通常版の「fuzukue」とは別に登録されます。

- `--dry-run` / `-WhatIf` は登録も起動も行いません。ビルドや検証に失敗した場合も起動しません。
- 再実行時は同じ入口を再利用し、削除された入口は再作成します。再実行、ロールバック、既存の動作版への追加登録では自動起動しません。
- 同名の別アプリやリンクがあると上書きせず停止します。登録先と既存のリンク先を確認し、自分で区別できる名前に整理した後で再実行してください。
- SSH、CI、デスクトップのない環境や自動起動を省いた場合も、ランチャーは登録されます。画面のあるセッションに戻ってメニューから開くか、次の手動起動コマンドを使います。自動起動後にもう一度実行する必要はありません。

```sh
# macOS / Linux または指定した WSL 内
"$HOME/.fuzukue-dev/fuzukue-dev"
```

```powershell
# Windows の PowerShell。Ubuntu をインストール時の名前に置き換える
wsl.exe -d Ubuntu --exec /bin/sh -c 'exec ~/.fuzukue-dev/fuzukue-dev'
```

### Mac 開発版でウィンドウを閉じた後も仕事を続ける

Finder や Dock から開くと、画面を持たない起動用アプリが監督プロセスに起動を依頼します。画面を表示するのは別のクライアントです。起動用アプリがすぐに終了してもサーバーの監督は続きます。

**表示 → 全体設定** で[ウィンドウを閉じた後の常駐とログイン時の起動](install-mac.md#ウィンドウを閉じて仕事を続ける)を別々に設定できます。どちらも初期値はオフです。「常駐する」の設定は開発版の `~/.fuzukue-dev/resident-server` に保存します。常駐中は最後のウィンドウを閉じても、⌘Q でクライアントを終了しても、サーバー、受付、Toryo、実行中の仕事は動き続けます。Finder や Dock の「fuzukue Dev」から開き直すと、同じセッションに接続します。

- **今回だけ停止する**には下書きや原稿を保存し、「全体設定」→「Dev を停止…」→「完了を待って停止」を選びます。ターミナルからは `"$HOME/.fuzukue-dev/fuzukue-dev" --stop` に `yes` と答え、開いている画面を閉じます。再インストール、作業先の許可の取り消し、`--start` による手動復旧の前には、停止後に `sh scripts/doctor-mac.sh` で Toryo が終了したことを確認します。
- **常駐とログイン時の起動を両方とも解除する**には、それぞれの設定をオフにします。従来のコマンド `"$HOME/.fuzukue-dev/fuzukue-dev" --resident off` でも両方を解除できます。ログイン時の起動だけを変更する場合は [ログイン時の起動と解除](install-mac.md#ログイン時の起動と解除) を参照してください。
- **アプリ内で更新する**ときは「新版で再起動」または「前の版に戻す」を選んでからウィンドウを閉じます。常駐中も作業を終えてから切り替わります。「HEAD をビルド」だけでは切り替わりません。切り替え待ちの版はログイン時の自動起動では試さず、Finder から開いたときに接続を確認します。

**既存の Mac Dev への導入**には、この変更を含むコミットと、起動スクリプトの更新が必要です。アプリ内の自己ビルドだけではランチャーは更新されません。仕事が終わってから開発版を完全に停止し、変更のない信頼済み checkout で以下を実行します。古いランチャーで常駐機能がない場合は、クライアントを閉じて終了を待ちます。

```sh
cd "$HOME/fuzukue"
git status --short --branch
sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --no-launch
```

成功したら Finder で「fuzukue Dev」を開きます。以前のインストーラーが作った起動先と一致する場合だけ、アプリの入口を更新します。ログイン時の起動の登録に失敗した場合は、ホームの LaunchAgents フォルダーと同名ファイルを確認します。別のファイルを削除したり、配布版のサービスを停止したりする必要はありません。

Finder から開けない場合は `~/.fuzukue-dev/launcher.log` を確認します。監督プロセスが異常終了した場合は、残っている開発版の画面を閉じてから開き直します。前回のサーバーと Toryo が残っていれば、作業完了を待ってから新しく起動します。復旧時に終了待ちが 60 秒を超えると、その回の起動を中止します。仕事が終わってからもう一度開いてください。ロックファイルを手動で削除する必要はありません。[Mac 実機での確認項目](install-mac.md#mac-実機での常駐の確認)も参照してください。

### メンテナーが既存版と並行して試す手順（#141）

以下は空の状態で試す手順です。Windows dogfood の履歴を選択して引き継ぐ場合は、初回起動前に [選択移行の手順と制限（B / #145）](dev-history-import.md) を読み、初回インストールに `-NoLaunch` を指定します。通常のインストールでは履歴を移しません。

1. 現在の起動方法と作業中のジョブを確認し、既存のショートカット、自動起動、更新設定を残します。Windows の `%LOCALAPPDATA%\fuzukue` と WSL の `~/.local/state/fuzukue` はそのままにします。移行スクリプトは実行しません。
2. 未 push のコミットがある側を唯一のビルド元にします。例えば WSL の `~/fuzukue` が先行していれば PowerShell で `$checkout = '/home/alice/fuzukue'` を指定します。Windows 側が先行していれば、同じディストリビューションから見える `/mnt/c/Users/alice/fuzukue` などを指定します。WSL の Git からも状態がクリーンで、意図した SHA が見えることを確認してください。二つの checkout の HEAD を揃える必要はありません。
3. 上のプレビューで本家の `origin/main` とローカルの SHA を照合し、開発版だけをインストールします。すでに #140 の開発版を使っている場合は、その終了後に同じ checkout で再実行し、起動用スクリプトも更新します。初回起動後は「HEAD をビルド」で先行コミットを試せます。取得・push・`upstream` の追加は不要です。WSL のサーバーと Toryo、Windows のクライアントには同じ SHA の追跡ファイルをローカルで展開・コピーし、ビルド ID を照合します。
4. 開発版の表示と SHA を確認し、新規のテスト用会話で動作を試します。開発版は専用の状態と接続先を使います。会話 DB、鍵、ジョブ、設定をコピーしたり共有したりしません。同じ checkout を両方の環境から同時に編集・統合しないでください。
5. 既存版に戻るには、開発版の下書きを保存して閉じ、作業の終了を待ってから、元の画面または従来のショートカットを使います。開発版のデータは残ります。下記のロールバックは開発版内だけの切替です。既存のペア更新には引き続き [本家の origin/main に揃える手順](self-update-reenrollment.md) を使い、未 push の SHA を渡さないでください。

### 再実行とロールバック

手動でターミナルから起動したときは、そのターミナルを開いたままにします。初回は検証済みの候補で起動し、接続の確認後に現行版として記録します。その後はアプリ内のボタンが使えます。

インストーラーを再実行する前に、開発版を閉じ、サーバーと Toryo の作業が終わるのを待ちます。同じ HEAD の現行版または候補に必要な実行ファイルが揃っていればハッシュを照合して再利用します。再利用できない場合は次回起動用の候補を作成し、作業データと現行版を残します。初回ビルドで失敗した場合は原因を解消して再実行してください。

**Mac の研究用 CLI**。新しい Mac Dev は `fuzukue-client` と同じ版別ディレクトリに `fuzukue-server` を置きます。この実行ファイルの `research-harness --help` で Method・Writing・Book・Slide・Literature の各コマンドを確認できます。`research-harness export-skills 新しいディレクトリ` でスキルを書き出すと、各スキルの `fuzukue-server-path.txt` に書き出し元の実行ファイルが記録されます。

新しい版では研究 CLI をサーバーに統合し、`method_cli` に `fuzukue-server` を記録します。単独の `secretaire` を含む旧版と、それ以前の 4 本構成にも戻せます。現在の版別ディレクトリに旧 CLI を手動で追加すると検証に失敗します。別途導入した [研究用ランチャー](research-harness-port.md) は、統合後の版を認識するものに更新します。

まだ起動していない新版への切替を取り消すか、切替済みなら直前に動作した別のコミットを次回起動するには、次のいずれかを実行し、上記の起動コマンドを使います。切替の取り消し以外で、戻せる別のコミットがない場合は停止します。

```sh
# macOS / Linux の checkout のルート
sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --rollback --dry-run
sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --rollback
```

```powershell
# Windows の上記 PowerShell セッション
& $installer -Distro $distro -TrustedCheckout $checkout -Rollback -WhatIf
& $installer -Distro $distro -TrustedCheckout $checkout -Rollback
```

## 開発版の操作（#138）

1. 左上のメニュー（☰）から「開発版」を開き、パス、作業ブランチ、HEAD、本家を確認します。ビルド中は同じ checkout で別の Git 操作をしないでください。
2. **HEAD をビルド**は取得や統合をせず、コミット済みの内容を使います。**origin/main を取り込んでビルド**または **upstream/main を取り込んでビルド**は、表示中の取得元を再確認して本家の main を取得し、表示した作業ブランチ自体を早送り、分岐していればマージします。自分のコミットも残ります。取得結果は `FETCH_HEAD` から読み取り、`refs/remotes/*` は更新しません。push、rebase、reset、stash は行いません。マージコミットには Git の名前とメール設定が必要です。
3. 確定した SHA の追跡ファイルだけを専用の一時領域に取り出し、サーバー、Toryo、クライアントを作成してビルド ID を照合します。Mac では 4 本すべてをアドホック署名して署名を検証します。`fuzukue-server` は `research-harness method run --help` でプレビューと承認の両オプションを確認します。利用者のコマンドは実行しません。各実行ファイルの SHA-256 を記録します。「開発版」メニューを閉じてもビルドは続きます。再び開くと進行状況を確認できます。Windows はコンソールを開かず、画面にビルドの段階、コンパイル件数とエラー件数を表示します。他の OS では Cargo の詳細をターミナルで確認できます。
4. **新版で再起動**の SHA を確認して押します。終了の案内が出たら、下書きや文書を保存し、開発版のウィンドウを通常の方法で閉じます。サーバーと Toryo が処理を終えるのを待ち、再検証して起動します。接続したクライアントの SHA が一致してから現行版を更新します。**前の版に戻す**も同じ手順です。作業中のプロセスを強制終了しません。

**HEAD をビルド**を続けて押しても、今回の起動中に同じ操作で作った同一コミットの切替候補があれば、再検証して使います。切替後や起動に失敗して現行版に戻った後は、同じ HEAD をもう一度ビルドできます。ZnO と操作が重なったときの扱いは[両端末の更新手順](dev-windows-relay.md#hno3-と-zno-で同時に-head-のビルドを選んだとき)を参照してください。

**前の版に戻す**には、起動中の版と異なるコミットの SHA が表示されます。初回や、旧版で同じコミットが二重に記録されていた場合は「戻せる別のコミットがありません」と表示され、選択できません。この変更を既存の開発版に反映するには、開発版を閉じて仕事の終了を待ち、変更を取り込んだ checkout で `scripts/install-dev.sh` を一度再実行して監督スクリプトを更新します。Windows では [WSL の手順](dev-windows-relay.md#初回だけ必要な切替)を使います。

## 保存先と復旧

モデル候補はサーバー側の Codex / Claude CLI から取得します。Windows 版 Dev の場合は同じ WSL ディストリビューションとユーザーで CLI を用意し、ログインします。デスクトップからの起動ではシェルの初期化が省かれるため、Dev のサーバーと Toryo は起動時の `PATH` に加えて `~/.local/bin` も探します。既存の Dev でこの変更を反映するには、終了後にインストーラーを再実行して起動スクリプトも更新します。

開発版は Mac、Linux または WSL の `~/.fuzukue-dev` を使います。実行ファイルは ID 別、会話は `server`、Toryo は `toryo`、ログは `run-*/` に保存します。接続は専用の Unix ソケットと 127.0.0.1 の自動割当ポートです。クライアント設定は Mac と Linux で同じルートの `profile`、Windows で `%LOCALAPPDATA%\fuzukue-dev\profile` に入ります。配布版の履歴や作業先は移行されません。

`versions.json` の `current` は動作確認済みの現行版、`previous` は直前に動作した別のコミット、`pending` は切替候補です。切り戻し先は従来どおり 1 件に絞り、旧監督スクリプトと同じ保存形式を使います。たとえば A → B → B と切り替えると、ビルド ID や実行ファイルの SHA-256 が変わっても、現行版は最後の B、戻り先は A です。ここで A に戻すと、最後の B が戻り先になります。旧版ですでに失われた戻り先は残存ファイルから推測しません。次に別のコミットへ切り替えると、再び戻り先が記録されます。

アプリ内でビルドしただけでは、次回も現行版が起動します。切替を選ぶと、終了の案内が出る前に `versions.json` の `next` に選択が保存されます。終了待ちの間に監督プロセスが中断した場合は、旧版の終了後にいつもの入口から開くと選択した版を再検証して起動します。成功すると `current` が切り替わり、`pending` と `next` が空になります。

- **未コミット・未追跡・操作中**の場合は `git status` を確認し、自分で整理します。detached HEAD は作業ブランチに戻します。画面表示後にブランチや HEAD が変わった場合は新しい表示を確認して再実行します。
- **リモートエラー**の場合は `git remote -v` を確認します。表示された取得元と上の表を照合してください。HTTPS または GitHub の SSH URL を一つずつ登録します。URL の書き換えや複数の取得先は使えません。
- **競合**が起きたらビルドは始まりません。表示と `git status` で対象を確認し、解消後に `git add <ファイル>`、`git commit`、**HEAD をビルド**の順に進めます。取り込みを中止するには対象の checkout で `git merge --abort` を実行します。
- **ビルド失敗**時は現行版を使い続けられます。成功した Git の統合は残ります。依存関係やエラーを直し、必要な変更をコミットして再実行します。
- **起動・切替失敗**で接続できないウィンドウが残った場合は手動で閉じます。現行版に戻ったら「開発版」メニューに表示される失敗箇所と、該当する `run-*/server.log`、`toryo.log` を確認します。失敗した候補は自動で再試行しません。手動復旧は開発版の終了を待ち、Mac、Linux または WSL 内で `~/.fuzukue-dev/fuzukue-dev` に `--start current` または `--start previous` を追加します。切替は実行ファイルだけが対象です。データ形式を変える変更を試す前には終了後に開発用データをバックアップしてください。
- **別の checkout** を使うには開発版の完全終了後に上記の開発用ルートを別名で退避し、改めて初回の手順を実行します。

## オフライン検証

`bash scripts/test-dev-self-build.sh` は一時リポジトリと模擬プロセスで検証します。対話式セットアップからインストーラーに渡すパスも検証します（PowerShell のテストには pwsh が必要です）。#141 では本家とフォークの両方で、未 push の HEAD、取得元の再確認、追跡設定の維持、Windows と WSL の同一 SHA を確かめます。#143 では一時ホームと模擬デスクトップで、登録先・初回起動の回数・同名ファイルの保護・自動起動を省く条件を確認します。Linux の `bash scripts/shot.sh --fuzukue-client-restart` は架空のビルド中・切替可能・競合画面を撮影します。実機では Windows と WSL 間のパス変換・接続、Mac と Linux の起動、各 OS での実ビルドと作業完了待ち、復旧を別途確認します。
