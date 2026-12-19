# fuzukue v3 を試す

2026-12-20 時点の独立した試作。従来のクライアントと受付の設定・会話は移行しない。
Yulang の作業版 `26904666c3e700a55274f8db6239b4f70cec40fb` の `yumark-app desk-v3` と
`yumark_canvas` を使う。手元のアプリ定義は [studio.yu](../../crates/fuzukue/src/v3/studio.yu) を参照。

## Windows のデモ

Rust と Windows SDK が使える x64 Developer PowerShell で fuzukue のルートから実行する。
`-Fonts` のフォルダには `latinmodern-math.otf`、`HaranoAjiMincho-Regular.otf`、
`HaranoAjiGothic-Medium.otf` を置く。

```powershell
.\scripts\fuzukue-v3.ps1 Build -Yulang C:\src\yulang
.\scripts\fuzukue-v3.ps1 Demo -Yulang C:\src\yulang -Fonts C:\yumark\fonts
```

起動ごとに `%LOCALAPPDATA%\Fuzukue-v3\demo` の下に新しいフォルダができる。
サーバーはループバックで動き、ウィンドウを閉じると停止する。編集した見本は
表示されたフォルダの `documents` に残る。デモの会話には外部の LLM を使わない。

1. 左の縦タブで「観察ノート.yu」と「曲線.yu」を切り替える。［＋］から文書やスライドを新規作成できる。
2. 紙面の本文をクリックして編集する。［ソース］で同じバッファを開く。
   スライドの数値指定の図をドラッグし、Ctrl+Z で戻せる。計算式の配置はソースで編集する。
3. 右下の［ノート］でメモと校正待ちの件数を変更する。ここは Yulang アプリの操作で更新する。
4. 中央下にマウスを置いて［アプリ］を選び、`「校正待ち」を「確認待ち」に置換` と送る。
   右に担当ごとの進捗が出たら［変更案を見る］で差分と全文を確認し、［この端末で有効化］を選ぶ。
   左下から元の［執筆］に戻れる。別の版を元にした提案は全文で確認する。
5. ［雑談］で Markdown、数式やコードを含む文を送る。Ctrl+Enter でも送れる。
   質問から返答まで選択してコピーできる。コード欄には原文をコピーするボタンがある。
6. 右下の［記憶］で会話やメモを検索し、結果を開いて本文をコピーできる。［＋ メモ］で記録を追加する。
7. ［PDF］または［TeX］でサーバーの保存済み原稿を書き出す。原稿・組版用テキストの版を照合し、
   端末の「名前を付けて保存」で指定した場所に置く。出力先のパスは端末にだけ渡す。

## ZnO と HNO3 を同時に使う構成

HNO3 の原稿フォルダに対して一つのサーバーを立て、両端末から同じアドレスへ直接接続する。
WSL の別フォルダを扱うときはその場所で別のサーバーを起動する。クライアントは一つの接続先ごとに起動する。
プロキシと旧版 Toryo への接続はこの試作の対象外。

ループバック外では相互 TLS が必須。Bash と OpenSSL を使える環境で専用の新しいフォルダに発行する。

```sh
bash scripts/v3-identity.sh "$HOME/v3-pair"
```

`server` はサーバー、`client` は HNO3 のクライアント、`client-2` は ZnO のクライアント用。
各ディレクトリには `ca.pem`、`cert.pem`、`key.pem` が入る。各機器に必要な組だけを安全に移し、
秘密鍵をリポジトリ、原稿フォルダ、チャットに入れない。発行用の鍵は処理後に削除する。
このグループ内のクライアントは同じ権限で全原稿・会話・記憶を扱う。パスキー登録や利用者別の権限、
個別端末の失効処理は未実装。信頼する端末だけで試し、鍵を紛失した場合は一式を再発行する。

`192.0.2.10` は例示用のアドレス。実際の HNO3 のアドレスに置き換える。
`-Root` は既存の専用フォルダ、`-Home` はこのフォルダ専用の履歴・記憶の保存先。
他のクライアントから読まれてよいファイルだけを `-Root` に置く。

```powershell
# HNO3
.\scripts\fuzukue-v3.ps1 Server -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Root C:\papers -Home C:\data\v3-server -Listen 192.0.2.10:39741 -Tls C:\keys\server
# HNO3 の別ターミナル
.\scripts\fuzukue-v3.ps1 Client -Yulang C:\src\yulang -Connect 192.0.2.10:39741 -Profile C:\data\v3-client -Tls C:\keys\client -Fonts C:\yumark\fonts
# ZnO
.\scripts\fuzukue-v3.ps1 Client -Yulang C:\src\yulang -Connect 192.0.2.10:39741 -Profile C:\data\v3-client -Tls C:\keys\client-2 -Fonts C:\yumark\fonts
```

サーバーは既定でデモ応答を使う。実際にモデルを呼ぶときだけ、サーバーにログイン済みの
ネイティブ Codex CLI を用意して `-Codex C:\path\to\codex.exe` を追加する。
[会話の処理](../../crates/fuzukue-v3-chat/README.md)は担当が直接応答するか、複雑な依頼を最大4人に分けて
並列に調べ、報告をまとめる。モデル呼び出しごとに利用料や利用枠が発生し得る。

- 同じ原稿名に一つの会話を保存する。今回の投稿と直近の履歴がモデルの入力になる。
  ［アプリ］では選択中のアプリ定義も渡す。原稿本文やノート、材料を自動添付する処理はない。
  変更案はサーバーに保存し、有効化は端末ごとに行う。チャットから原稿は直接変更しない。
- サーバーは成功した会話の質問と返答を記憶に保存する。モデル利用時は他の原稿の会話も検索対象となり、
  関連する抜粋や最近のメモを合わせて最大5件、3 KiB まで担当に渡す。作業担当への専用の記憶欄は空にする。
  発言やメモに含まれる内容は同期先やモデルにも伝わり得る。
- 端末の記憶は `<Profile>/peers/<サーバーの識別子>/memory`。約10秒ごとに ID 一覧を照合し、
  欠けた記録だけを最大16件ずつ交換する。片方がオフラインでも次回の同期で受け取れる。
  記録は追記式で削除は伝播しない。キャッシュと履歴は端末上の通常のファイルなのでアクセス範囲に注意する。

### MCP から記憶を使う

```sh
fuzukue-v3-server memory-mcp --home /path/to/memory-home
fuzukue-v3-server memory-sync --home /path/to/memory-home --connect 192.0.2.10:39741 --tls /path/to/client
```

`memory-mcp` は標準入出力で `memory_search`、`memory_read`、`memory_save` を提供する。
`--home` は `memory` の親を指定する。サーバー本体の履歴ディレクトリ、または端末の対象サーバー用の
ディレクトリを指定すればその記録を使える。独立したメモを交換する場合は接続先専用の保存先を用意し、
`memory-sync` で一回同期する。指定した保存先の全記録が交換対象になる。

## GitHub とアプリ

Git と GitHub CLI を端末に用意する。GitHub の操作はその端末のアカウントで行う。
`fuzukue-v3-client --github-login` は `gh auth login --hostname github.com --web` を実行する。
左下の［GitHub］でアカウントを確認できる。

- 左下のアプリ一覧から［GitHub から追加］を開き、公開リポジトリの `owner/repo` を入力する。
  既定ブランチから選べる `.yu` の全文を確認し、必要なものだけを有効化する。
  CLI では同じ `--profile DIR` を付けて `--fetch owner/repo`、`--enable owner/repo path/to/app.yu` を順に使う。
  今は単一ファイルで動くアプリ用。取得や閲覧だけではアプリを実行しない。
  実行時間・メモリの完全な隔離はないため、信頼できる定義だけを有効化する。
- GitHub から選んだアプリには［＋ Issue］がある。投稿先、件名、本文を確認して送る。
  取得版に対するチャットの変更案からは［Draft PR］を選べる。
  取得時点のコミットと対象ファイルを照合し、送信ボタンを押した端末の `gh` で
  リポジトリ内の新しいブランチと Draft PR を作る。書き込み権限が必要で、自動 fork は行わない。
  PR 作成だけが失敗した場合は作成済みブランチを残す。ローカルで有効化した案には公開先を引き継がない。
- アプリの実行は端末内の `yumark-app` が担う。`\workspace` にある `\editor("manuscript", "")` は
  ネイティブの原稿編集面に結び付く。`\inbox` ごとに右下のタブが増える。
  ボタンやエディタの操作は Yulang の関数と handler が扱う。アプリの状態は原稿名とアプリの版ごとに
  サーバーに保存する。新しいアプリのノートは空から始まり、元のアプリに戻すと元のノートが開く。

## 紙面と同期の制約

- 原稿はフォルダ直下の UTF-8 の `.yu`（最大 1 MiB）。同じ階層の他の `.yu`、`.bib`、`.toml`、
  `.txt`、`.csv` は組版用にまとめて端末にも渡す。合計 4 MiB、256件まで。
- 入力直後の本文は端末で仮に折り返す。［サーバー］は保存後の組版を、［手元］は端末の組版を使う。
  後者は端末にも `yumark_canvas` と書体が必要。接続ごとに組版子プロセスと字形を再利用し、
  同じ文書では変更した入力と紙面の差分を渡す。原稿保存時は全文と元の版を送る。
- 版が違えば最後に共有した原稿、手元の原稿、サーバーの原稿を比較する。異なる部分は統合し、
  重なった箇所は両方を表示して一つずつ選ぶ。差分計算の予算を超えた場合は全文を選択する。
  選択位置は変更後に移すが、外部更新を取り込むと以前の版の Undo 履歴はリセットされる。
  同じフォルダを複数のサーバーや外部エディタから同時に書く運用は検査対象外。
- スライドへの PNG・JPEG のドロップは原稿と同じ場所に別名で保存し、`wrap=false` の
  `\place` を挿入する。取り消しは配置だけを消す。画像は1件 4 MiB、各辺8192ピクセル以内。
  この版の組版エンジンは画像入りスライドの PDF を書き出せない。その場合は画像を原稿の隣に置いて
  ネイティブの `yulang` で出力する。beamer の TeX には画像ファイル名が残る。
  v3 の PDF・TeX 書き出し上限は各 20 MiB。

## Linux のデモと回帰検査

`YULANG_DIR` は上記 Yulang のルート。ビルド済みの `FUZUKUE_YUMARK_APP` と
`FUZUKUE_YUMARK_CANVAS` のフルパス、`YUMARK_FONTS` を環境に設定しておく。

```sh
bash scripts/worker-cargo.sh build --locked -p fuzukue-v3-server
bash scripts/worker-cargo.sh build --locked --manifest-path crates/fuzukue/Cargo.toml --bin fuzukue-v3-client
target=$(bash scripts/worker-cargo.sh --target-path)
export V3SERVER="$target/debug/fuzukue-v3-server"
export V3CLIENT="$target/debug/fuzukue-v3-client"
python3 scripts/demo-v3.py
```

テストは一時フォルダを使う。実際の GitHub 投稿、Codex の呼び出し、他の端末への接続は行わない。
撮影には Xvfb、XTest、xsel、ImageMagick の `import` が必要。

```sh
cargo test --locked -p fuzukue-v3 -p fuzukue-v3-chat -p fuzukue-v3-server
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-v3-client
python3 scripts/test-v3.py "$V3SERVER"
python3 scripts/test-v3-memory.py "$V3SERVER"
python3 scripts/test-v3-tls.py "$V3SERVER"
bash scripts/shot.sh --fuzukue-v3 /tmp/v3-shots
```
