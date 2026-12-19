# fuzukue v3 を試す

2026-12-20 時点の独立した試作。従来のクライアントと受付の設定・会話は移行しない。
Yulang の作業版 `ba374bb4e55dfa51efc27b03b3b821165625aa31` の `yumark-app desk-v3` と
`yumark_canvas` を使う。手元のアプリ定義は [studio.yu](../../crates/fuzukue/src/v3/studio.yu) を参照。

## Windows のデモ

起動用フォルダがある場合は `Start.cmd` をダブルクリックする。ソースから作る場合は次の手順を使う。

Rust と Windows SDK が使える x64 Developer PowerShell で fuzukue のルートから実行する。
`-Fonts` のフォルダには `latinmodern-math.otf`、`HaranoAjiMincho-Regular.otf`、
`HaranoAjiGothic-Medium.otf` を置く。

```powershell
.\scripts\fuzukue-v3.ps1 Build -Yulang C:\src\yulang
.\scripts\fuzukue-v3.ps1 Demo -Yulang C:\src\yulang -Fonts C:\yumark\fonts
# 起動用フォルダを作る場合。Destination は新しいパスを選ぶ。
.\scripts\fuzukue-v3.ps1 Package -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Destination "$env:USERPROFILE\Downloads\Fuzukue-v3"
```

起動ごとに `%LOCALAPPDATA%\Fuzukue-v3\demo` の下に新しいフォルダができる。
サーバーはループバックで動き、ウィンドウを閉じると停止する。編集した見本は
表示されたフォルダの `documents` に残る。デモの会話には外部の LLM を使わない。

1. 左の縦タブで「観察ノート.yu」と「曲線.yu」を切り替える。［＋］から文書やスライドを新規作成できる。
2. 紙面の本文をクリックして編集する。右上のコード記号で同じバッファを開く。スライドでは数値で配置した枠がポインターを追い、本文が後から回り込み直す。ボタンを放すと座標が一度だけ変わる。Esc で中止し、確定後は Ctrl+Z で戻せる。計算式の配置はソースで編集する。
3. 左下の記号は順に対話、執筆、読解、本、研究、アプリ一覧。記号にポインターを置くと名前が出る。[各アプリの手順と内蔵の手引き](../../crates/fuzukue/src/v3/apps/README.md)も参照。右下のタブは TODO、材料、アプリ固有のパネル。TODO で各担当の進捗と提案を見られる。
4. 執筆のノートでメモや校正待ちの件数を変更する。中央下にポインターを置いて入力欄にフォーカスを移すと、中央が会話に切り替わる。Ctrl+Enter で送信、Esc または［原稿に戻る］で編集に戻る。質問から返答までまとめて選択してコピーできる。
5. 執筆の会話で `「校正待ち」を「確認待ち」に置換` と送る。［変更案を見る］で差分と全文を確認し、［この端末で有効化］で別のアプリとして登録する。左下の吹き出しから開く対話は原稿と独立しており、`読書記録アプリを作って` も試せる。
6. 読解で［材料］からテキストの全文か一部を追加し、［解説を生成］を押す。差分を見て［原稿に反映］を押して初めて本文が変わる。Ctrl+Z で元に戻せる。元の原稿の版が変わったときはそのまま適用できない。全体の記憶はタイトルバーの歯車から検索、追加できる。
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

- 同じ原稿名に一つの会話を保存する。基本の対話は独立した会話。今回の投稿と直近の履歴をモデルに渡す。
- 投稿時に選択中のアプリの定義と、端末で追加した材料の選択テキストがサーバーへ届く。原稿フォルダの材料はファイル名と版、必要に応じて UTF-8 のバイト範囲で指定する。古い版や文字境界をまたぐ範囲は拒否する。選択は作業領域やアプリを替えるか解除するまで有効。入力したノートも保存後に参照可能となる。
- サーバーはその依頼の原稿・アプリ定義・ノート・選択した材料を固定する。モデルは必要に応じて読み取り専用 MCP の `workspace_list` と `workspace_read` を使う。基本の対話ではアプリの見本だけを公開する。会話履歴や共通の記憶に残った引用は、後の会話でも再び渡ることがある。
- 材料は最大 64 件、選択本文は合計 4 MiB。端末のテキストは 1 MiB 以内。端末の PDF は 32 MiB までで、PATH の `pdftotext` で抽出し、ページ番号を含む 1 MiB までのテキストを使用する。画像だけの PDF の文字認識には対応していない。
- 変更案は一回につき原稿かアプリ定義のいずれか。提案の本文はサーバーに保存する。原稿は通常の編集履歴へ反映し、アプリの有効化は端末ごとに行う。[原稿カードと校合の検討](yumark-cards.md)も参照。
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
タイトルバーの歯車から［GitHub］を開くと、アカウントを確認できる。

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
- 入力直後の本文は端末で仮に折り返す。端末に組版プログラムと書体のフォルダを指定すると、そのまま端末で組版する。指定がそろっていない場合は保存後のサーバーの組版結果を使う。
  接続ごとに組版子プロセスと字形を再利用し、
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
python3 scripts/test-v3-apps.py
python3 scripts/test-v3-workspace.py "$V3SERVER"
python3 scripts/test-v3-memory.py "$V3SERVER"
python3 scripts/test-v3-tls.py "$V3SERVER"
bash scripts/shot.sh --fuzukue-v3 /tmp/v3-shots
```

追加で、Codex CLI がある Unix 環境では `python3 scripts/test-v3-codex-mcp.py "$V3SERVER"` で
実際の CLI と MCP の接続を確認できる。試験用のホームとローカルの模擬モデルを使い、
最初の依頼に含まれない原稿の文字列が `workspace_read` 後に届くことを検査する。
上のクライアントのテストに `-- --ignored` を付けると、実際の画像の移動と PDF のページ選択も検査する。
こちらは `yumark_canvas`、書体、`pdftotext` が必要。
