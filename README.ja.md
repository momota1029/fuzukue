# fuzukue

English: [README.md](README.md)

fuzukue は、AI エージェントと一緒に数学のノートや原稿を書き、研究を進めるための作業台です。Rust 製のサーバー `secretaire` がプロジェクトを開き、エージェントを動かします。GPUI 製のデスクトップクライアントでは、会話、数式を含むノート、原稿、PDF を一つの作業環境で扱えます。Android クライアントでは、スマートフォンやタブレットから指示を送り、会話を確認し、承認依頼に応答できます。[Android ガイド](android/README.md)

開発初期のプロジェクトです。メンテナーが日々の作業で使いながら開発しており、セットアップや使い方は変わることがあります。

## デスクトップのキーボードショートカット

| 操作 | Windows / Linux | macOS |
| --- | --- | --- |
| ピン留め・通常のスレッドを前後に移動 | Alt+↑ / ↓ | Control+Command+↑ / ↓ |
| 現在のワークスペースも含め、名前順で 1〜9 番目に切り替え | Ctrl+1〜9 | Command+1〜9 |
| このワークスペースで返答・承認待ちの次のスレッドに移動 | Ctrl+Shift+J | Command+Shift+J |
| サイドバーでフォーカス中のスレッドを並べ替え | Ctrl+Shift+↑ / ↓ | Command+Shift+↑ / ↓ |

## Mac にインストールする

macOS 15 以降で、ログイン済みの Codex CLI または Claude Code を用意します。Apple Silicon・Intel 用の v2 配布物が公開されたら「ターミナル」で実行します。

```sh
curl -fsSL https://raw.githubusercontent.com/momota1029/fuzukue/main/install.sh | sh -s -- --v2
```

アプリとローカルサーバーを一緒に導入します。ビルドは不要です。[Mac の導入・更新と従来版の手順](docs/install-mac.md)

## 主な機能

- 定義、定理、証明、ノートをカードとデッキにまとめます。カード間の参照をたどれます。実例はサンプルのワークスペースで確認できます。[カードグラフ](docs/graph.md) · [サンプルのワークスペース](examples/lab/README.md)
- 証明や原稿のレビューで人やエージェントが見つけた指摘を、デッキごとの指摘台帳で追跡します。[指摘台帳](docs/review-findings.md)
- スレッド単位で、エージェントにサーバー上の特定フォルダーの読み取りを許可できます。許可期間を指定でき、許可の確認や取り消しもできます。[フォルダーの読み取り許可](docs/folder-grants.md)
- その場で終わらない依頼や約束をスレッドの TODO に残し、デスクトップで件数の確認と、済みへの切り替えができます。[スレッドの TODO](docs/thread-todo.md)
- 返信の Markdown に埋め込んだ XML 部品を、デスクトップでコールアウト、表、レビュー指摘として表示します。[XML 部品](docs/xml-components.md)
- 研究デッキの探索ツリーを開き、問いや予想を枝ごと、または進捗状況ごとに確認できます。[探索ツリーの例](examples/lab/research/curvature/exploration/tree.json)
- 接続先サーバーからデスクトップ版の更新通知を受け取り、中断したダウンロードを再開できます。[クライアントの配布と更新](docs/update.md)

## ソースから起動する

macOS / Linux では、ホームディレクトリにクローンして、デスクトップにログインした状態でセットアップします。OS と CPU を自動で判定し、クローンからサーバーとクライアントをビルドしてユーザーサービスを起動します。必要なツールはプレビューで確認できます。[Mac のセットアップガイド](docs/install-mac.md)

```sh
cd "$HOME"
git clone https://github.com/momota1029/fuzukue.git
cd fuzukue
sh scripts/setup-unix.sh --dry-run
sh scripts/setup-unix.sh
"$HOME/.local/bin/fuzukue"
```

既定のプロジェクトは `examples/lab` です。ホームディレクトリ内の既存フォルダーを使うには `--project "$HOME/path/to/project"` を付けます。Linux では systemd のユーザーセッションと、Vulkan を使える Wayland または X11 のデスクトップ環境が必要です。更新時はクライアントを閉じ、`git pull --ff-only` のあとで同じプロジェクト指定でセットアップを再実行します。

Windows では、サーバーを WSL2 で、クライアントを Windows で動かします。WSL2 に Ubuntu を用意し、Windows のローカルドライブ上にリポジトリをクローンして、Rust の MSVC ツールチェーンと Visual Studio Build Tools の C++ ワークロードを入れます。Windows 側のクローンから PowerShell でセットアップの内容を確認し、実行します。スクリプトは WSL 側でサーバー、Windows 側でクライアントをビルドし、接続を設定してスタートメニューにショートカットを作成します。[Windows ガイド](docs/windows.md) · [セットアップスクリプト](scripts/setup-windows.ps1)

```powershell
.\scripts\setup-windows.ps1 -WhatIf -Shortcut
.\scripts\setup-windows.ps1 -Shortcut
```

エージェントを使う場合は、`secretaire` を動かす環境に対応する CLI を入れ、自分のアカウントでログインします。

Android のソースビルドと署名済み APK の作成手順は [Android ガイド](android/README.md) を参照してください。リポジトリには [Android のリリーススクリプト](scripts/release-android.sh) があります。

## リリースからインストールする

対応する配布パッケージが公開されたら、Mac では上の一行を、Linux や Windows では[インストールガイド](docs/install.md)の手順を使います。

## 自作スキルを追加する

`<workspace>/skills/<name>/SKILL.md` を作り、付属ファイルも同じスキルのフォルダーに置きます。`SKILL.md` の YAML フロントマターには `description` が必要です。役名は `name` で指定でき、省略するとフォルダー名になります。

```markdown
---
description: 原稿の記号を確認する。
---

各記号が最初に使われる前に定義されているか確認する。
```

スキルはそのワークスペースで読み込まれます。委譲時に作業役として選ぶと、本文がワーカーに渡ります。同名の項目がある場合、標準の読み込み順は組み込み、規則パック、個人用拡張、プロジェクトの拡張、ワークスペース直下のスキルで、後の項目が優先されます。

Claude ワーカーではユーザー設定と Claude Code 固有のスキル読み込みが無効なので、`~/.claude/skills` のスキルはワークスペースの `skills/` や拡張機能に移します。`SKILL.md` 内に Claude Code や Codex 固有のツール名やコマンドがあれば、ワーカーが使えるツールに合わせて書き換えます。

複数のワークスペースで使う、または他の人と共有する場合は、`extension.toml` と `skills/` を含む拡張機能にします。個人用なら `~/.config/fuzukue/extensions.toml`、プロジェクト用なら `fuzukue.toml` に登録し、ローカルパスまたは Git の取得元を指定します。設定手順やその他の使い方は[拡張機能ガイド](docs/extensions.md)を参照してください。

## 個人の好みを設定する

すべてのワークスペースで使う好みは、サーバー上の `~/.fuzukue/rules/` に Markdown で置きます。一つのワークスペースに限る好みは `<workspace>/.fuzukue/rules/` に置きます。登録したい好みだけを書きます。直下の `.md` をファイル名順で、ホーム、ワークスペースの順に読み込みます。食い違う好みはワークスペース側を優先します。同名のファイルがあっても共有ポリシーは適用され、承認・公開の判定も引き続き行われます。

[paper-writing](skills/paper-writing/SKILL.md)、[paper-structure](skills/paper-structure/SKILL.md)、[writing-harness](skills/writing-harness/SKILL.md)、[method-harness](skills/method-harness/SKILL.md) を同梱しています。ラベル参照付きの原稿プレビュー、見本との文体比較、根拠の変更検出、証明・コードの出典・本のカードを論文順にたどる読解に使えます。リリースのバイナリからは `secretaire research-harness export-skills <新しいディレクトリ>` で取り出せます。Writing では Rust コマンドでカードの版を取得し、下書きをプレビューして保存できます。レビューコメントも別ファイルに保存できます。同梱の旧 Python スクリプトには Python 3.11 以上と PyYAML、本のカードの表示には Pandoc が必要です。本のカードは fuzukue のカードグラフから読み込みます。詳細は[移植と依存関係](docs/research-harness-port.md)を参照してください。

論文ごとの好みは専用のメモに書きます。同じワークスペースの `memos/<ID>/card.md` にあるメモの ID を使い、論文のデッキ設定に `writing_memo = "2026-11-28-writing-style"` のように指定します。論文を会話に添付し、添付された論文が一つで、依頼に別の論文への参照が見つからないときにメモの本文を使います。通常の委譲ジョブは依頼時に選んだ論文を使います。方針では作成時の論文を記録し、その論文だけが添付され、作業の対象にも合う間に限りメモを使います。作業役の進捗をまとめて受付に届けるときは、すべてのジョブで選ばれた論文が一致する場合に限りメモを使います。

利用者が始めた信頼できるターンでは、受付と通常の作業役に好みを渡します。外部入力のターン、GitHub・Issue・ワークショップのセッション、ブラインド査読には新しい好みの本文を渡しません。Claude と Codex の受付にはターンの入力として渡し、Codex の作業役には一時スレッドの開発者指示として渡します。以前に渡した本文は会話の文脈に残ります。Codex の受付ではローカルの会話履歴にも残ります。好みが変わらない場合は最後に送信を確認できた本文を参照し、ターンの失敗、新しいバックエンド接続、会話の圧縮の後は本文を送り直します。

各ディレクトリの上限は Markdown 32 ファイル、本文合計 24 KiB です。各ファイルや論文メモは 8 KiB までです。設定ディレクトリがない場合は空として扱い、読み込みの失敗、シンボリックリンク、上限超過を検出すると警告します。ホームとワークスペースのどちらでも、Git が追跡する好みの Markdown ファイルは読み込まずに警告します。ワークスペースの個人用ファイルは、ローカルの Git 除外設定に `/.fuzukue/` を追加して管理できます。

作業役のファイル書き込みツールでは、両方の好みのディレクトリと論文に紐づいた執筆メモのフォルダが保護されます。変更が必要な場合は受付に依頼してください。ファイルツールによる誤操作を防ぐ仕組みで、シェル経由の書き込みを完全に防ぐものではありません。

## 別の端末から接続する

ローカルでは、デスクトップクライアントから `ws://127.0.0.1:7878/ws` にループバックで接続できます。Tailscale は任意です。

リモート接続には Tailscale を推奨します。サーバーとクライアントを同じ tailnet に参加させ、サーバーが自身の Tailscale IP で待ち受けるように設定し、クライアントの Tailscale ログインを許可します。クライアントのリモート接続設定には、サーバーの Tailscale IP を使います。

tailnet 外の端末は、HTTPS リバースプロキシと端末ごとのトークンで接続できます。両方のリモート接続の設定は [リモート接続ガイド](docs/remote.md) を参照してください。

## 更新

サーバーの運用者は `secretaire` にデスクトップ版のビルドを登録できます。サーバーが接続中のデスクトップクライアントに新版を通知し、クライアントはダウンロードして再起動すると更新できます。ダウンロードが中断した場合は、受信済みの続きから再開できます。更新前に、ファイルサイズと SHA-256 を検証します。[デスクトップ版の更新ガイド](docs/update.md)

Android 版は署名済み APK を使い、アプリ内から更新を確認できます。[Android 版の更新ガイド](android/README.md#配布と更新)

## 報告・質問・貢献

本家の clone またはフォークから v2 を試す場合は、[開発版のビルドと復旧](docs/dev-self-build.md) を参照してください。

利用者やコントリビューターからの不具合報告、提案、質問は [GitHub Issues](https://github.com/momota1029/fuzukue/issues) で受け付けます。メンテナーの開発計画は [ロードマップのデッキ](roadmap/README.md) で管理します。Issue やプルリクエストを開く前に、[貢献ガイド](CONTRIBUTING.ja.md) と [AI と一緒に PR を送る手順](docs/contributing-with-ai.md) を参照してください。

## セキュリティ

このリポジトリでは、GitHub の非公開の脆弱性報告が有効です。GitHub の [非公開の報告フォーム](https://github.com/momota1029/fuzukue/security/advisories/new) から報告してください。

## ライセンス

fuzukue の自作コードは `MIT OR Apache-2.0` で公開します。[MIT License](LICENSE-MIT) または [Apache License 2.0](LICENSE-APACHE) のどちらかを選べます。同梱する第三者のコードや素材には、それぞれのライセンスが適用されます。[第三者ライセンス](THIRD_PARTY_NOTICES)
