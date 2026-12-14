# fuzukue v2 開発版の初回セットアップ

本家のソースを試す場合も、個人フォークから PR を送る場合も、まず作業ディレクトリを選びます。セットアップは、選んだ checkout にある開発版インストーラー（#140）に引き継がれます。

## 公開後の起動コマンド

本家の `main` にこのスクリプトと #140 が揃ってから使えます。既存のリポジトリの外で、通常の対話端末から 1 行を実行します。本家の最新のスクリプトを取得して実行するので、配布元と、利用する checkout の内容を信頼できる場合に限って実行してください。スクリプトはメモリに読み込み、標準入力を質問への回答用に残します。パイプや入力リダイレクトは使えません。

### macOS / Linux

Git、curl、POSIX sh が必要です。Mac では先に [開発版の初回設定](install-mac.md#fuzukue-dev-を-mac-で使う) のビルド環境と CLI ログインを用意し、信頼できる checkout だけを選びます。インストールの最後に、この checkout の Toryo 実行方針をまとめて確認します。

```sh
bootstrap=$(curl -fsSL https://raw.githubusercontent.com/momota1029/fuzukue/main/scripts/bootstrap-dev.sh) && sh -c "$bootstrap" bootstrap-dev
```

個人フォークを選ぶ場合は、行末に ` --fork` を追加できます。

### Windows x64 + WSL2

Git for Windows と WSL2 のディストリビューションを用意し、Windows 側の 64 ビット PowerShell で実行します。`wsl.exe -l -v` で既定の行（`*`）の VERSION が 2 か確認できます。

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "& ([scriptblock]::Create([Text.Encoding]::UTF8.GetString((New-Object Net.WebClient).DownloadData('https://raw.githubusercontent.com/momota1029/fuzukue/main/scripts/bootstrap-dev.ps1')).TrimStart([char]65279)))"
```

個人フォークを選ぶ場合は最後の二重引用符の**内側**、閉じ括弧の後に ` -Fork` を追加します。既定以外の WSL2 を使う場合は同じ位置に ` -Distro 'Ubuntu-24.04'` のように追加します。併用時の末尾は `))) -Fork -Distro 'Ubuntu-24.04'"` です。指定した名前はインストーラーにも渡されます。実行ポリシーの指定は起動するプロセスに限られます。

## 端末での選択

| 入力 | 動作 | GitHub CLI（gh） |
| --- | --- | --- |
| 1 | 本家 `momota1029/fuzukue` を HTTPS で新規 clone | 不要 |
| 2 | ログイン中の個人アカウントのフォークを HTTPS で新規 clone | 必要 |
| 3 | 手元の Git 作業ツリーのルートを指定 | 本家の remote がない場合の照合に必要 |

次にパスを入力します。空白を含む場合も引用符は不要です。Enter でホーム直下の `fuzukue` を使います。1 と 2 では、既存の親ディレクトリの下に新しい名前を指定してください。空のディレクトリも再利用しません。3 では信頼できる既存の checkout を指定してください。GitHub の HTTPS または SSH 形式の `origin` を確認し、`origin` か `upstream` が本家ならそのまま使います。それ以外は GitHub API で `origin` のフォーク元を照合します。remote の確認だけではファイルの内容は保証されません。

### フォークを使う場合

- 必要な端末に GitHub CLI を用意します。アカウントを取得できない場合は、同意すると `gh auth login --hostname github.com` が始まります。通信エラーの場合は中止して接続を確認してください。
- `--fork` と `-Fork` はメニューの 2 を選ぶ操作だけを省きます。名前を変更したフォークも、フォーク元が本家なら再利用します。
- フォークがない場合は、アカウント名と作成先 URL を確認します。小文字の `yes` を入力したときだけ作成を要求します。空欄や別の入力で中止できます。同名の別リポジトリがある場合は作成しません。
- 新しい clone では `origin` が個人フォーク、`upstream` が本家になります。フォーク直後に GitHub 側の準備が終わっていない場合は、少し待ってから再実行してください。

## checkout から初回起動まで

1. どの選択肢でも、起動スクリプトは作業ツリーとインストーラーを確認し、選んだルートで #140 のインストーラーを **1 回だけ** 実行します。macOS / Linux では `sh scripts/install-dev.sh`、Windows では `scripts/install-dev.ps1` を使い、選択したルートの絶対パスを `--trusted-checkout` で渡します。Windows では指定または既定の WSL2 環境でパスを取得し、`-Distro` と `-TrustedCheckout` を渡します。[開発版のビルドと復旧](dev-self-build.md)も参照してください。
2. インストーラーが開発版をビルドします。#143 の既定動作では、ビルド成功後にインストーラーが現在のユーザー用の **fuzukue Dev** ショートカットを作成し、開発版を初回起動します。初回は自分でショートカットを開く必要はありません。
3. 起動スクリプトはインストーラーの終了コードをそのまま返します。ショートカットの作成やアプリの起動を重ねて行うことはありません。ビルドが失敗した場合も自動で再試行しません。

次回からは **fuzukue Dev** ショートカットで開発版を起動できます。

## セットアップを再実行する場合

作業ツリーがすでにある場合は 3 を選びます。このスクリプトは既存の remote、ブランチ、未コミットの変更を保持し、ブランチ切り替え、reset、push を行いません。clone の途中で失敗した場合も保存先は自動削除しません。内容を確認し、必要なら別の新しいパスを選んでください。

インストーラーが見つからない場合は停止します。初回起動まで行うには #143 の変更を含む #140 のインストーラーが必要です。古いフォークは自動更新されません。

## オフラインテスト

リポジトリのルートで `bash scripts/test-dev-self-build.sh` を実行します。Git、Python 3.11 以上、疑似端末を使える POSIX 環境が必要です。Linux の CI では `pwsh` の存在も確認してから実行します。手元に `pwsh` がない場合は、PowerShell の単体テスト 12 件と結合テスト 1 件がスキップされます。

最初に `scripts/test-bootstrap-dev.py` がテスト用インストーラーで選択肢や失敗時の終了コードを確認します。続く結合テストは一時 Git リポジトリと一時ホームで、実際の起動スクリプト、インストーラー、ランチャー登録処理を通します。初回だけ起動を要求し、同じ HEAD で再実行するとビルド済みの版を再利用することを確認します。PowerShell では Windows 側と WSL 側で異なる空白入りパスを使い、両方のスクリプトを通して引数を確認します。

WSL2 内の既存の作業ツリーには、WSL 側の対話端末で `sh scripts/bootstrap-dev.sh` を実行し、3 を選んで Linux 側の絶対パスを入力できます。コミット済みのローカル HEAD を使うため、事前の push や Windows 側への別途の clone は不要です。テストでは GitHub、ビルドツール、OS の判定、WSL 連携、デスクトップ操作を模擬します。実機での動作確認や実アプリの起動は含みません。
