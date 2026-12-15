# Mac で fuzukue を使う

既存の原稿や PDF を移す前に、[形式別の対応範囲と容量の事前確認](format-support.md)を参照してください。

## fuzukue Dev を Mac で使う

**開発版を使う場合はここだけで完了します。** macOS 15 以降、Xcode と Command Line Tools、Git、Python 3.11 以上、Rust（rustup、Cargo）、ログイン済みの Codex CLI または Claude Code を用意します。初めて取得する場合は [初回セットアップ](bootstrap-dev.md) から進めます。保存先は書類やデスクトップを避け、ホーム直下の `~/fuzukue` を推奨します。GitHub でフォークを作成する場合だけ、アカウントと作成先を確認して同意します。

### 既に開発版を使っている場合

修正を含むコミットが手元のブランチに入っていることが前提です。診断だけなら起動中でも実行できます。再インストールの前に仕事の終了を待ち、Dev を閉じます。作業ツリーに変更があれば先に整理します。以下は既定の保存先の例です。

```sh
cd "$HOME/fuzukue"
sh scripts/doctor-mac.sh
git status --short --branch
sh scripts/install-dev.sh --trusted-checkout "$(pwd -P)" --no-launch &&
  open "$HOME/Applications/fuzukue Dev.app"
```

インストーラーは手元の HEAD を使います。自動で更新を取得したり push したりしません。アプリ内の自己ビルドだけでは、インストール済みの起動スクリプトと初回設定は更新されません。

### 初回の確認

1. **会話用 CLI**。自分のターミナルで `codex login` または `claude auth login` を済ませます。インストーラーはログイン状況の終了コードを確認し、両方使える場合は Codex を選びます。ログインの結果やトークンをチャットに貼る必要はありません。Finder 用に CLI と Node のあるディレクトリも保存します。導入先を変更したときは上の再インストールを行います。
2. **Toryo**。対話端末で選んだ checkout を開発版の既定の作業先として使います。表示されたパスと ReadOnly・Writable の制約を読み、両方に同意する場合だけ `yes` を入力します。作業コピーへの書き込みを許可し、通常のコマンドは「編集のみ」の範囲内で実行できます。コマンドの外部 IP 通信とループバックは許可しません。モデル自体の通信は別です。Mac の Seatbelt はホスト上のファイルや認証情報の読み取りを完全に隔離できず、すべての子プロセスの停止も保証できません。信頼できないコードには許可しないでください。
3. 空欄・拒否・非対話時には新しい実行許可を与えません。初回はチャットだけで使えます。閉じた作業先の記録が残る場合があります。再設定するには対話端末から同じインストーラーを実行します。同じ作業先・ホスト・実行方針なら再承認は不要です。方針変更や Seatbelt の起動失敗時は自動許可せず、既定の作業先を無効にします。別のフォルダーに許可を引き継ぎません。ローカルの Toryo 接続用の鍵は起動ごとに自動作成され、端末の追加登録やペアリングは不要です。

**最初の動作確認**。新しいチャットで「既定の作業先で Toryo に README の見出しを調べさせて、結果を返して。変更と push は不要」と頼み、仕事が完了して結果が会話に戻ることを確認します。モデルが使えないときは「全体設定」で受付と作業役の両方に、そのアカウントで使えるモデルを選びます。

- 新しいチャットの初期値は「編集のみ」です。「全体設定」→「既定の権限モード」で今後の既定値を変更できます。今の会話では受付の応答終了後に歯車の「チャット設定」を開き、一番上の権限を変更します。既存の会話と設定はそのまま残ります。
- 「確認」では個別の承認が増えます。「プランのみ」と読み取り専用の接続では書き込めません。開始済みの仕事の書き込み範囲は広がりません。変更が必要なら権限を選び直して新しい仕事として頼みます。
- 通常の編集はチャットで重ねて承認する必要はありません。対象や公開先が不明な場合、破壊的な操作、隔離範囲を超える操作などは確認が残ります。既定の作業先での Toryo の push は宛先・ブランチ・コミットの承認カードを確認します。チャットでの「はい」はカードの代わりになりません。「全て許可」への変更は不要です。

### 別の作業先と実行許可の取り消し

「全て許可」でチャットから直接依頼した仕事は、この Mac 上で別のフォルダーを初めて使う場合も、作業先の承認カードを出さずに開始できます。対象は、Seatbelt が利用でき、コマンドの外部 IP 通信とループバックをどちらも許可しない編集用の作業コピー（Writable）です。自動許可はその仕事に限り、履歴に記録されます。フォルダーの実行許可としては保存されません。Mac 上のファイルや認証情報の読み取り、子プロセスの停止に関する制約は同じです。信頼できるフォルダーでのみ使ってください。

他の権限モード、読み取り専用の仕事、通信を許可した作業先、リモート接続、自動通知から始まった仕事、実行許可を取り消した作業先では、引き続き必要な承認を求めます。統合時にも実行するテストを指定した仕事は、作業終了後も実行許可が必要なため、従来どおり確認します。push の確認方法も変わりません。

承認カードが表示されたら、作業コピーを作る前に、チャットの「承認が必要」で **実際のパス、読み取り専用か作業コピーの編集か、通信範囲、隔離できない操作**を確認します。信頼できる場合だけ「承認」を選ぶと、元の仕事が続きます。「却下」でその仕事は取り消されます。隔離機能そのものが使えないときは、承認で先に進むことはできません。

導入時や承認カードで明示的に与えた許可は、同じホスト・ユーザー・作業先・モード・実行方針で続きます。取り消すには仕事の終了を待ち、Dev を閉じます。導入時の表示または承認カードから、対象の `workspace-…` を含む行をコピーしてターミナルで実行します。次の番号は例です。

```sh
"$HOME/.fuzukue-dev/fuzukue-dev" --revoke-workspace workspace-0000000000000001
```

その ID の両モードの実行許可を取り消します。ファイル・作業結果は残ります。既定の作業先を取り消した場合、再設定するまでチャットだけで起動できます。既定の作業先の再設定には上のインストーラーを使います。

### macOS の確認と切り分け

| 止まるところ | 対処 |
| --- | --- |
| ダウンロードしたアプリの起動時 | 自分が信頼できるソースからビルドしたものか確認し、「システム設定」→「プライバシーとセキュリティ」で対象の「このまま開く」を使います。開発版の実行ファイルはアドホック署名です。[Apple の案内](https://support.apple.com/ja-jp/guide/mac-help/mh40617/mac) |
| 「書類」「デスクトップ」「ダウンロード」へのアクセス時 | 「システム設定」→「プライバシーとセキュリティ」→「ファイルとフォルダ」で、要求したアプリ（導入時のターミナル、起動時の fuzukue Dev など）に checkout を置いた場所だけを許可します。フルディスクアクセスは不要です。[Apple の案内](https://support.apple.com/ja-jp/guide/mac-help/-mchld5a35146/mac) |
| キーチェーンの確認時 | 自分が起動した CLI とそのアカウントの項目か確認します。心当たりがなければ拒否します。繰り返す場合は同じ CLI をターミナルで再ログインし、Finder 用の起動スクリプトを再作成します。パスワードを fuzukue に入力する必要はありません。 |
| 作業が始まらない | 起動中に `sh scripts/doctor-mac.sh` を実行します。`Toryo listening` はソケットの応答、`default project True` は作業先の設定を示します。終了後のソケット不在は正常です。`sandbox-exec` 不在や実行方針の拒否は隔離を無効にして回避しません。ターミナルで再設定し、表示される理由を確認します。 |
| Codex の設定確認で `could not stop Codex process group` | CLI の終了処理で発生するため、モデル名の変更やアクセス権の追加は不要です。修正版を導入し、同じモデルで確認します。モデルが一覧にない場合は利用できるモデルを選びます。 |
| 保存・名前変更で競合 | 読み込み後に内容が変わったときは最新のファイルと比較します。復旧用のパスが表示された場合は、そのコピーを確認してから編集を続けます。名前変更先に既存のファイルがあるときは別の名前を選びます。 |
| 従来版の TeX ビルドで `Operation not permitted` | 起動・標準出力・標準エラー・終了待ち・停止のどの段階かと、表示された作業ディレクトリを確認します。TeX ビルドは Toryo の Seatbelt を通りません。`[build]` は対象の `papers/example/deck.toml` などに置きます。`fuzukue.toml` では反映されません。[エンジンの指定例](mac.md#tex-のビルド) |

隔離属性が疑われるときは、**自分で作ったショートカットに限り**次の順で調べます。属性の一覧に `com.apple.quarantine` があり、中身を確認できた場合だけ最後の行を実行します。ホーム、checkout、開発版の状態フォルダー全体には適用しません。破損やマルウェアの警告がある場合は中止します。

```sh
app="$HOME/Applications/fuzukue Dev.app"
xattr "$app"
xattr -d com.apple.quarantine "$app"
```

実行ファイル単体の場合は、自分でビルドした対象の絶対パスを `exe` に設定し、`codesign --verify "$exe"` と `xattr "$exe"` を確認した後、そのファイルだけに `xattr -d com.apple.quarantine "$exe"` を使います。

診断はログ、鍵、会話、アカウント情報の出力や登録の変更を行いません。既定値は新規チャット用です。診断を共有する場合も内容を見直し、設定ファイルやログ一式は添付しないでください。[従来版のフォルダー許可](folder-grants.md) は別の読み取り機能です。Dev の初回設定でホーム全体を許可する手順はありません。

## v2 の配布版

macOS 15 以降の Apple Silicon・Intel Mac が対象です。インターネット接続と、ログイン済みの Codex CLI または Claude Code を用意します。両方ある場合は Codex を優先します。Rust、ソースの取得、ビルド、sudo は不要です。

**公開準備中です。** [v2 の配布手順](v2-github-release.md) に従い、配布担当者が指定した安定版の install.sh を保存して、別経路で入手した SHA-256 と照合します。cryptography を使える Python 3.9 以上の絶対パスを FUZUKUE_V2_PYTHON に設定し、`sh install.sh --v2` を実行します。ソース版には公開鍵が入っていません。

CPU を自動判定し、タグのコミット、サイズ、SHA-256、アドホック署名、ビルド ID を照合します。Apple の公証はありません。`~/Applications/fuzukue-v2.app` にクライアント、サーバー、Toryo が入り、ログイン時にサーバーと Toryo が起動します。接続先は `127.0.0.1:7878`、作業フォルダーは `~/fuzukue-v2-project` です。従来版などが同じポートを使っている場合は先に停止します。起動に失敗したら `~/Library/Logs/fuzukue/v2/desktop-server.err.log` を確認します。

**更新**はサーバー起動時に安定版を自動確認し、検証した候補を次の通常起動で適用します。「再起動して更新」で早めに適用できます。ダウンロードだけで再起動することはありません。作業中や安全を確認できない場合は保留します。手動で再導入する場合は新しいタグの配布スクリプトを照合し、作業を保存してアプリを閉じ、次の行でサーバーを停止してから、上の導入コマンドを再実行します。従来版の更新ボタンは v2 には使えません。削除する場合は `sh "$HOME/Applications/fuzukue-v2.app/Contents/Resources/install.sh" --v2 --uninstall` を実行します。設定と作業フォルダーは残ります。

```sh
launchctl bootout "gui/$(id -u)/com.fuzukue.v2.server"
```

## 従来版（fuzukue と secretaire）

以下は従来版の手順です。macOS 15（Sequoia）以降で「ターミナル」を開き、次の一行を貼り付けて Return を押します。

```sh
curl -fsSL https://raw.githubusercontent.com/momota1029/fuzukue/main/install.sh | sh
```

このコマンドは、Apple Silicon・Intel 用のアプリとサーバーがそろったリリースが公開されてから使えます。公開前に試す場合は、下の[クローンからセットアップする](#クローンからセットアップする)手順を使います。

ホームの「アプリケーション」（`~/Applications`）にアイコン付きの fuzukue が入ります。次回からは Finder で fuzukue をダブルクリックします。Mac にログインするとバックグラウンドでサーバーが起動します。最初の作業フォルダーは `~/fuzukue-project` です。

1. **Git を用意する。** Git が使えない場合は、ターミナルで `y` を入力して Return を押します。macOS の画面が開くので「インストール」を選びます。インストールにはしばらくかかります。Apple の画面が完了したら、ターミナルで上の一行をもう一度実行します。Git がすでに使える Mac ではこの手順を省けます。 [Apple の案内](https://developer.apple.com/documentation/xcode/installing-the-command-line-tools)
2. **GitHub CLI（gh）を用意する。** 使える `gh` があれば、そのまま使います。なければ `y` と Return で公式版 2.105.0 をホームに導入します。インストーラーは Mac の種類に合う ZIP の SHA-256 を照合し、`gh` をホームの Application Support に置きます。この手順に `sudo` や Homebrew は不要です。 [GitHub CLI の配布ファイルと SHA-256](https://github.com/cli/cli/releases/expanded_assets/v2.105.0)
3. **会話用ツールを用意する。** Claude Code と Codex の両方がなければ、どちらかの公式インストーラーを選びます。会話を始めるには、案内に表示されるコマンドをターミナルで実行し、自分のアカウントでログインします。その後、fuzukue を開き直します。
4. **変更履歴に表示する名前を決める。** Git に名前の設定がなければ、ニックネームなどを入力します。メールアドレスの設定がない場合は、この作業フォルダーだけに配達不能な `fuzukue@users.noreply.invalid` を設定します。既存の Git の名前やメール設定は引き続き使います。初回は空のコミットを作り、もともとフォルダーにあったファイルや準備済みの変更はそのままにします。

### 最初に開くとき

インストール後に自動で開かない場合は、Finder のメニュー「移動」→「ホーム」→「アプリケーション」から fuzukue を開きます。ホームの「アプリケーション」は、Mac 全体の「アプリケーション」と別のフォルダーです。アイコンが一般的な白い書類のままなら Finder を開き直して確認し、変わらなければ状況を知らせてください。インストーラーはアイコンファイルとアプリの設定を確認しますが、Finder での表示までは確認できません。

「開発元を検証できない」などと表示されて開けない場合、このベータ版は Apple の公証を受けていないため警告が出ることがあります。入手元と案内された版を確認し、信頼できる場合だけ、次の操作を行います。

1. 警告を閉じ、「システム設定」→「プライバシーとセキュリティ」を開きます。
2. 下へスクロールし、fuzukue についての「このまま開く」が表示されていれば選び、Mac の認証と画面の指示に従います。表示されない場合は、もう一度 Finder から起動を試します。画面の文言や位置は macOS の版によって異なります。 [Apple の案内](https://support.apple.com/ja-jp/102445)

### fuzukue を閉じる

上の一行でインストールした配布版では、最後のウィンドウを閉じるか、アプリのメニューで「fuzukue を終了」を選ぶ（⌘Q）と、既定でサーバーも保存して終了します。作業中は確認画面が表示され、作業に戻ることができます。次にアプリを開くとサーバーは自動で起動します。終了時にサーバーとの接続が切れている場合は、稼働中のサーバーをそのまま残します。

アプリを閉じたあとも作業を続けたい場合は、設定の「クライアントを閉じたらサーバーも保存して終了」をオフにします。この設定を以前に変更していれば、その選択が引き継がれます。

### GitHub へのログインはあとでできる

原稿の編集、会話、ローカルの変更履歴には GitHub へのログインは不要です。GitHub CLI を使って GitHub の要望やプルリクエストを扱うときに、ターミナルの案内からログインの行をコピーします。すでに自分で入れた `gh` がターミナルで使える場合は、次の行でも始められます。

```sh
gh auth login --hostname github.com --git-protocol https --web
```

fuzukue のインストーラーで `gh` を入れた場合は、次の行を使います。

```sh
"$HOME/Library/Application Support/fuzukue/desktop-install/bin/gh" auth login --hostname github.com --git-protocol https --web
```

表示された一時コードを使い、開いたブラウザで自分の GitHub アカウントにログインして GitHub CLI を承認します。別の人のアカウントがブラウザに表示された場合は、自分のアカウントに切り替えます。 [GitHub CLI のログイン手順](https://cli.github.com/manual/gh_auth_login)

### 変更履歴で戻せる範囲

fuzukue の「変更履歴」は、エディタでの保存、記録対象のエージェント作業、サーバー稼働中に検知した外部編集などを、専用のローカル Git 履歴に記録します。差分を開き、対象の変更を取り消せます。既定の保持期間は 90 日で、件数の上限は 2,000 件です。Git の除外設定や生成物の除外も適用されます。

作業フォルダーの通常の Git 履歴には、初期コミットと、明示的な操作やエージェントからの Git 操作で作成したコミットが入ります。保存のたびに通常の Git コミットを作る機能はありません。コミットしていない変更は、記録済みの fuzukue の変更履歴か、作業中のファイルに残ります。エディタで未保存の内容や、サーバー停止中または監視の合間に上書きされ、どちらの履歴にも記録されなかった中間版は履歴から取り戻せません。

### 更新と削除

新しい版があると、会話の上部と設定の「配布」に版番号が表示されます。「アプリとサーバーを更新」を押すと、両方の配布ファイルを取得して検証します。ベータ版を使用中はベータ版と安定版、安定版を使用中は安定版を探します。

実行中や待機中の作業、保留中の承認や質問、未保存の編集がある場合は更新を中止します。作業を終え、ファイルを保存してから押し直してください。更新時にはアプリとサーバーを一緒に切り替え、両方の起動を確認します。起動確認に失敗した場合は以前の版に戻します。作業フォルダー、履歴、設定は引き継がれます。

`v0.1.0-beta.2` からは、更新ボタンのある版が公開されたあと、一度だけ上の一行をターミナルで実行してください。その前に作業を終え、アプリの「サーバーを停止…」でサーバーを安全に停止し、アプリを閉じます。以後の更新はアプリから実行できます。このインストーラーで入れた `gh` は、再実行時に新しい公式版が用意されていれば更新するか尋ねます。もともと入っていた `gh` は、その導入方法で更新します。

「アプリとサーバーの更新を知らせる」は設定の「配布」で切り替えられます。以前の停止設定も引き継ぎます。ターミナルから通知を止める場合は次を実行します。`--resume-auto-update` はインストーラー側の停止設定を解除します。

```sh
sh "$HOME/Applications/fuzukue.app/Contents/Resources/install.sh" --no-auto-update
```

削除するときは fuzukue を閉じて、ターミナルで次を実行します。アプリ、サーバー、起動と更新の登録を削除し、作業フォルダー、履歴、設定、会話用ツール、GitHub CLI は保持します。

```sh
sh "$HOME/Applications/fuzukue.app/Contents/Resources/install.sh" --uninstall
```

配布版の照合には、macOS 標準の `curl`（HTTPS）、`osascript` の JavaScript for Automation（JSON）、`shasum -a 256`（SHA-256）、`stat`（サイズ）、`tar`（展開）、`codesign`（アドホック署名）を使います。`plutil` でアプリと自動起動の設定を確認し、`launchctl` と `open` で起動します。GitHub 上のタグが指すコミットをマニフェストと照合し、サイズ、SHA-256、アドホック署名を検証します。ベータのマニフェストは未署名で、アプリは Apple の公証を受けていません。配布元の認証は HTTPS と公式の GitHub リポジトリ、公開権限を持つアカウントに依存します。GitHub Releases 上のタグ・マニフェスト・配布物を一緒に置き換えられると、これらの照合を通る可能性があります。 [macOS が起動を止めた場合の Apple の案内](https://support.apple.com/ja-jp/102445)

## クローンからセットアップする

Mac にログインし、「ターミナル」を開きます。初めて Git を使うときに macOS が開発ツールの導入を求めたら、Apple の案内に従うか、`xcode-select --install` を実行します。

```sh
cd "$HOME"
git clone https://github.com/momota1029/fuzukue.git
cd fuzukue
sh scripts/setup-unix.sh --dry-run
sh scripts/setup-unix.sh
"$HOME/.local/bin/fuzukue"
```

- プレビューは macOS のバージョンと CPU を表示し、必要なツールを確認します。Apple Silicon では Rosetta を使わないターミナルで実行します。
- このクローンからのセットアップには、macOS SDK と C/C++ コンパイラを含む **Command Line Tools** と、[リポジトリが指定する Rust ツールチェーン](../rust-toolchain.toml)が必要です。`scripts/setup-unix.sh` の実行には Python 3.8 以降も必要です。GPUI Kit の macOS バックエンドは、Rust 1.98.0 で安定化された `Option::map_or_default` を使います。GPUI Kit は `runtime_shaders` を有効にしており、アプリの起動時に macOS の Metal API でシェーダーをコンパイルします。フル版 Xcode と追加の Metal Toolchain のダウンロードは不要です。[Apple の Command Line Tools ガイド](https://developer.apple.com/documentation/xcode/installing-the-command-line-tools)
- セットアップは不足しているツールの導入コマンドを表示します。公式インストーラーを開く、または実行する場合は対話端末で確認します。Rust と Cargo の依存関係の取得にはインターネット接続が必要です。初回のビルドには時間がかかります。
- 既定ではサンプル `examples/lab` を開きます。手元のプロジェクトを使う場合は `sh scripts/setup-unix.sh --project "$HOME/my-project"` のようにホームディレクトリ内の既存フォルダーを渡します。
- サーバーはログインユーザーの LaunchAgent から `127.0.0.1:7878` で起動します。セットアップはクライアントの接続モードを「外部」に設定します。クライアントから同じ Mac のサーバーに接続する際にトークンは不要です。クライアントを開いたまま更新する場合は、次回起動時に新しい実行ファイルが使われます。
- Claude Code と Codex CLI の有無とログイン状態が表示されます。会話を試すには、自分の Mac で `claude auth login` または `codex login` を実行します。状態を再確認するには `sh scripts/install-server.sh --check-agents` を実行します。CLI を確認せずにセットアップするには `--skip-agents` を使います。

クローンから更新するときは、クライアントを閉じて `git pull --ff-only` を実行し、同じ `--project` の指定でセットアップを再実行します。サーバーの起動確認が通ってからクライアントのランチャーを切り替えます。
サーバーのログは `~/Library/Logs/fuzukue/` にあり、LaunchAgent の状態と停止方法は [配布版の接続手順](#3-起動して接続する) と共通です。削除するときはクローンで `sh scripts/install-client.sh --uninstall` と `sh scripts/install-server.sh --uninstall` を実行します。
サーバーのソース自己更新によるサービスの切り替えは Linux の組み込み systemd サービス用です。Mac の自動更新を使うには、以下の手順で公開された配布版へ移行します。

Mac には Linux の Bubblewrap による作業役・レシピのホスト隔離がありません。CLI の通常の確認を使い、最初は専用フォルダーで短い会話とファイルの表示を試します。

## 配布版へ切り替える

クローンから導入済みで作業フォルダーとコマンドラインランチャーを使い続ける場合は、以下の手順で案内されたベータ版へ切り替えられます。新しい一行インストーラーに移る場合は、先に既存のサーバーを停止します。

### 1. 準備する

- 「ターミナル」で `uname -m` と `sw_vers -productVersion` を実行します。Apple Silicon ではネイティブのターミナルを使い、`arm64` と表示されることを確かめます。Intel Mac では `x86_64` です。
- この切り替え手順の `scripts/install-server.sh` には Python 3.8 以降が必要です。配布版の起動と [Rust へ移植済みの研究ハーネスコマンド](research-harness-port.md) は Python なしで使えます。Git などを使うときに macOS から求められた場合は `xcode-select --install` で Command Line Tools を入れます。
- 会話を試すには、Claude Code か Codex CLI のどちらか一つに、自分の Mac の同じユーザーでログインします。サーバーのインストール時に CLI の有無と版、ログインの有無が表示されます。両方がなくても、サーバーの起動とファイルの表示を試せます。

### 2. インストールする

クローンがある場合はクローンのルートから実行します。配布版から始める場合は [GitHub Releases](https://github.com/momota1029/fuzukue/releases) から案内されたプリリリースの **Source code (zip)** を取得し、展開したフォルダーでターミナルを開きます。以下の `v0.2.0-beta.1` は例です。案内されたタグに置き換え、サーバーとクライアントに同じタグを使います。

```sh
export FUZUKUE_CHANNEL=beta FUZUKUE_VERSION=v0.2.0-beta.1
sh scripts/install-server.sh --dry-run
sh scripts/install-client.sh --dry-run
sh scripts/install-server.sh
sh scripts/install-client.sh
export PATH="$HOME/.local/bin:$PATH"
secretaire --version
fuzukue --version
```

サーバーのインストーラーは、現在の PATH と `~/.local/bin`、Homebrew などの一般的な場所で `claude` と `codex` を探します。各 CLI 自身の読み取り専用の状態確認を使い、版とログイン状態だけを表示します。CLI がなければ公式インストーラーの実行コマンドを表示し、対話端末で `y` と答えたものだけを実行します。 `--yes` または `--install-agents` はこの承認をまとめて与えます。確認を含めて省略するには `--skip-agents` を使います。

ログイン操作は本人が行います。

- Claude Code は `claude auth login` を実行し、自分の Claude アカウントでブラウザーの案内に従います。必要なら `claude` 内の `/login` を使います。 [Claude Code の公式セットアップ](https://code.claude.com/docs/en/setup)
- Codex CLI は `codex login` を実行し、自分の ChatGPT アカウントでログインします。 [Codex CLI の公式セットアップ](https://github.com/openai/codex#quickstart)

導入やログインの再確認は、サーバーの再起動をせずに `sh scripts/install-server.sh --check-agents` で行えます。サーバーが古い PATH で起動していて新しく追加したディレクトリが必要な場合は、CLI が見えるターミナルから LaunchAgent の登録コマンドを再実行します。

`--dry-run` は配布物を取得して照合します。インストーラーは GitHub のタグが指すコミット、マニフェスト、ファイルサイズ、SHA-256 を確認します。今のベータ版ではマニフェストへの署名と Apple の公証がまだありません。配布元と案内されたタグを確かめてから実行します。

ランチャーは `~/.local/bin`、版ごとの実行ファイルは `~/Library/Application Support/fuzukue/install/server` と `client` に入ります。 `--version` はランチャーが選んだタグを表示します。`export PATH=…` を新しいターミナルでも使うなら `~/.zshrc` に入れます。フルパスの `"$HOME/.local/bin/secretaire"` と `"$HOME/.local/bin/fuzukue"` でも起動できます。

#### 「開発元を検証できない」と表示されたとき

このベータ版はアドホック署名で配布するため、ダウンロード方法や macOS の設定によって Gatekeeper が起動を止めることがあります。起動を一度試した後、「システム設定」→「プライバシーとセキュリティ」の「このまま開く」が表示される場合は、配布元を確認したうえで選びます。 [Apple の案内](https://support.apple.com/ja-jp/102445)

ターミナルから起動する実行ファイルに隔離属性が付いていた場合は、配布元とハッシュを確認済みのファイルに限って、その属性を取り除けます。次の例はクライアント用です。サーバーの場合は `client` を `server` に、末尾の `fuzukue` を `secretaire` に変えます。

```sh
root="$HOME/Library/Application Support/fuzukue/install/client"
exe="$root/$(readlink "$root/current")"
xattr -p com.apple.quarantine "$exe"
# 上で隔離属性が確認でき、信頼できる配布物だと確認した場合だけ実行
xattr -d com.apple.quarantine "$exe"
```

### 3. 起動して接続する

ターミナルで試用フォルダーを作り、ログイン中の自分のユーザーに LaunchAgent を登録します。LaunchAgent は登録時のターミナルの PATH と一般的な CLI の保存先を使います。独自の場所に CLI や Node.js がある場合は、その場所を先に PATH に通します。作業履歴など Git を使う機能を試す場合は `git init "$HOME/fuzukue-dogfood"` も実行します。

```sh
mkdir -p "$HOME/fuzukue-dogfood"
sh scripts/install-server.sh --launchd "$HOME/fuzukue-dogfood"
```

サーバーを確認して、クライアントを開きます。

```sh
curl -fsS http://127.0.0.1:7878/self-update/health
FUZUKUE_URL=ws://127.0.0.1:7878/ws "$HOME/.local/bin/fuzukue"
```

ヘルスチェックは数字の PID を返します。クライアントの「設定」→「サーバー」は既定の「外部」を使います。同じ Mac のループバック接続では fuzukue の接続トークンは不要です。クライアントに作業フォルダーが表示されたら、会話欄から自分がログインしたバックエンドを選び、短いメッセージを送ります。この手順で登録したソース版の LaunchAgent は、クライアントを閉じても動き続けます。

既存の PDF の表示も試せます。原稿のビルドや逆引きまで試す場合は MacTeX の `latexmk`・`synctex` と、Poppler の `pdfinfo`・`pdftotext` を必要に応じて用意します。前面起動か LaunchAgent の PATH から実行できることを確かめます。 [ソース版の Mac ガイド](mac.md)

ログは `~/Library/Logs/fuzukue/` に出ます。状態は `launchctl print "gui/$(id -u)/com.fuzukue.secretaire"` で確認できます。一時停止には `launchctl bootout "gui/$(id -u)/com.fuzukue.secretaire"` を使います。次回ログイン時には再び起動します。ログインし直さず起動するには、同じインストールコマンドを再実行します。

#### ターミナルで直接起動する

LaunchAgent の登録や CLI の認証で困った場合は、登録済みのサーバーを一時停止してから次を実行します。この起動方法ではインストーラーを手動で再実行して更新します。サーバーを止めるにはターミナルで Ctrl-C を押します。

```sh
FUZUKUE_ADDR=127.0.0.1:7878 "$HOME/.local/bin/secretaire" "$HOME/fuzukue-dogfood"
```

### 4. 更新する・戻す・外す

LaunchAgent で使う場合、自動更新は既定でオンです。ログイン時、起動時とおおむね 1 時間ごとに、公開 GitHub Releases の beta をトークンなしで確認します。初回に指定した `FUZUKUE_VERSION` は初回導入のタグです。更新は今より新しく、両方のパッケージがそろった版を選びます。

作業中はサーバーを切り替えず、次の確認を待ちます。更新時の停止ではサーバーが実行中の処理を終了できるように待機します。新版の起動確認に失敗した場合は直前の版に復旧する処理が走ります。クライアントは切り替わったサーバーと同じ版を次回起動時から使います。動作中の画面はそのまま使えますが、サーバーの更新後に再接続できない場合はクライアントも開き直します。選択中の版はそれぞれ `--version` で確認できます。

両方の自動更新を止めるか再開するには、信頼できるソースを展開したフォルダーで次を実行します。

```sh
sh scripts/install-server.sh --auto-updates off
sh scripts/install-server.sh --auto-updates on
```

手動で更新するときはクライアントを閉じ、手動起動中のサーバーを止めます。新版のソースを展開し、新しいタグを `FUZUKUE_VERSION` に設定して両インストーラーを再実行します。問題が出た場合は、旧版が現在のデータを読めることを確認してから、更新された側を `--rollback` で戻します。

```sh
sh scripts/install-server.sh --rollback
sh scripts/install-client.sh --rollback
```

利用を終えるときはクライアントと手動起動中のサーバーを停止し、LaunchAgent を登録した同じユーザーのターミナルから外します。

```sh
sh scripts/install-client.sh --uninstall
sh scripts/install-server.sh --uninstall
```

登録と実行ファイルを外し、設定、サーバーの状態、ログ、作業フォルダーを残します。設定は通常 `~/Library/Application Support/fuzukue/`、サーバーの状態は `${XDG_STATE_HOME:-$HOME/.local/state}/fuzukue/` にあります。

### 5. 困ったとき

案内を受けた相手に、macOS のバージョン、`uname -m`、両ランチャーの `--version`、止まった手順、表示されたエラーを伝えます。LaunchAgent なら `secretaire.err.log`、手動起動ならターミナルの末尾も添えられます。送る前にトークン、会話や原稿の内容、環境固有のパスを取り除きます。画面が開く場合は、PDF 表示、会話、再起動のうちどこまで通ったかも記録します。
