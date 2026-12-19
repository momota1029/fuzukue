# fuzukue v3 を試す

2026-12-20 時点の独立した試作。従来のクライアントと受付の設定・会話は移行しない。
[Yulang の固定版](https://github.com/momota1029/yulang/commit/d990a682ca563821bda85c3f678e5b50a7f1a1b1) の `yumark-app desk-v3` と
`yumark_canvas` を使う。手元のアプリ定義は [studio.yu](../../crates/fuzukue/src/v3/studio.yu) を参照。

ZnO と HNO3 を別々に更新する場合は、先に[新旧の接続検査と互換性の設計案](fuzukue-v3-compatibility.md)を参照。
旧サーバーでは無題の下書きを作成できない。旧版の「本」は新版で［書き方］を保存したノートを開けない。

## プレリリースを試す

[Windows・WSL・Mac 用 v3.0.0-preview.1](https://github.com/momota1029/fuzukue/releases/tag/v3.0.0-preview.1) は、
見本の原稿とスライド、書体、ローカルサーバー、執筆・読解・本・研究の4アプリを含む。
起動するとこの端末内だけでサーバーが立ち上がる。デモの会話は定型応答で、LLM の契約も GitHub ログインも不要。
［執筆］で見出しをクリックして書き換え、PDF を書き出すところから試せる。

導入スクリプトは版ごとに取得する。配布ファイルの SHA-256 を照合してから展開する。版ごとにスクリプトに記録した値を使い、後から追加した Intel 版は同じ Release の `SHA256SUMS-intel` を使う。
Windows 版には Authenticode 署名がない。Mac 版はアドホック署名で、Developer ID 署名と Apple の公証はない。
組織のポリシーなどで実行できない場合は、設定を変えずにソースからのビルドを検討する。

### Mac と WSL から導入する

macOS 15 以降の Apple Silicon または Intel、または x86-64 の WSL で、ターミナルから実行する。
WSL でウィンドウを表示するには WSLg などの GUI 環境が必要。ビルドには Ubuntu 24.04 を使用している。

```sh
curl -fsSL https://github.com/momota1029/fuzukue/releases/download/v3.0.0-preview.1/install-v3.sh | bash
```

- Mac は Finder でホームの「アプリケーション」から「Fuzukue v3」を開く。
  ターミナルなら `open "$HOME/Applications/Fuzukue v3.app"` でも起動できる。
  既存の同名コマンドがなければ `~/.local/bin/fuzukue` にリンクも作る。
  見本と下書きは `~/Library/Application Support/Fuzukue-v3/desk` に残る。
- WSL は `~/.local/bin/fuzukue` を実行する。ユーザーのアプリ一覧にも「Fuzukue v3」を登録する。
  以前のコマンドや管理外の配置がある場合は上書きせず中止する。
- `~/.local/bin` が PATH に入っていれば両方とも `fuzukue` で起動できる。

### Windows から導入する

Windows x64 の PowerShell で実行する。WSL を使わず Windows だけでも起動できる。

```powershell
$p = Join-Path $env:TEMP ("fuzukue-" + [guid]::NewGuid() + ".ps1")
curl.exe -fsSL https://github.com/momota1029/fuzukue/releases/download/v3.0.0-preview.1/install-v3.ps1 -o $p
if ($LASTEXITCODE -eq 0) { & $p }
```

スタートメニューの「Fuzukue v3」で起動する。ターミナルを開き直すと `fuzukue` でも起動できる。
`fuzukue --wsl` で Windows と WSL の両方の原稿を開ける。既存のショートカットは残す。

### 配布ファイルから手動で導入する

Mac は自分の CPU 用のアーカイブを展開し、`Fuzukue v3.app` をホームの「アプリケーション」に置く。
Windows と WSL はダウンロードした ZIP または tar.gz を展開し、`Fuzukue-v3` に移動する。

Windows は配布フォルダで PowerShell を開いて実行する。

```powershell
powershell -NoProfile -File .\Install.ps1
```

ユーザーの `%LOCALAPPDATA%\Programs\Fuzukue-v3` に配置し、その場所をユーザーの PATH に加える。
ターミナルを開き直して `fuzukue` で起動する。WSL 版のサーバーを含む配布物では
`fuzukue --wsl` で Windows と WSL の両方に接続できる。PATH を変更しない場合は
`-NoPath` を付け、表示された `fuzukue.cmd` を起動する。

Linux クライアントも含む配布物では、WSL の端末で配布フォルダに移動して
`bash Install.sh` を実行する。Linux x86-64、GNU coreutils、find、flock と GUI 環境が必要。
`~/.local/lib/fuzukue-v3` に版ごとに配置し、`~/.local/bin/fuzukue` が起動先を指す。
PATH に含まれていなければ直接実行する。`fuzukue --connect IP:PORT --tls DIR`
で既存のサーバーに接続することもできる。

いずれも従来のコマンドや管理外の配置を検出すると場所を示して中止する。
インストール済みの内容に変更がある場合も自動で置き換えない。
インストールせず試すには配布フォルダから直接起動する。

## 開発版でチャットを選ぶ

この選択画面は preview.1 の後に加えたもの。公開済みの preview.1 のショートカットはデモを起動する。

1. チャットを実行する側に Codex CLI を用意し、`codex login` でログインする。
   CLI が見つからない場合は、環境変数 `FUZUKUE_SERVER_CODEX` に実行ファイルの絶対パスを指定する。
   Windows ではネイティブの `codex.exe` を使う。
2. 開発版のショートカットまたは `fuzukue` を開き、［Codex で開く］か［デモで開く］を選ぶ。
   選択は起動ごとに行い、選択画面を閉じるとサーバーを起動せずに終了する。
   Windows と WSL を一緒に使う場合はそれぞれで CLI を探し、使える側を表示する。CLI のない側はデモになる。
   Mac と WSL の端末では `--codex` または `--demo` を付けて直接起動できる。
3. 原稿下の入力欄か独立した対話から送信する。画面上部に現在のモードを示す。
   既存の原稿と履歴を引き継ぎ、回答には送信時のモードと明示したモデル・推論の強さを記録する。
   モードを記録していない旧版の回答には「fuzukue」と表示する。

Codex では契約に応じて利用料がかかる。投稿すると依頼文に加え、直近の会話と関連する記憶を使う。
原稿内の依頼では、原稿、アプリ定義、選んだ資料、ノートなどをその投稿専用の読み取り用 MCP から参照できる。
変更案は差分を確認してから反映する。デモは Codex を呼ばない。既存のサーバーに接続するときは接続先のモードに従う。

## Windows のデモ

起動用フォルダがある場合は `Start.cmd` をダブルクリックする。ソースから作る場合は次の手順を使う。

Rust と Windows SDK が使える x64 Developer PowerShell で fuzukue のルートから実行する。
`-Fonts` のフォルダには `latinmodern-math.otf`、`HaranoAjiMincho-Regular.otf`、
`HaranoAjiGothic-Medium.otf` を置く。

```powershell
.\scripts\fuzukue-v3.ps1 Build -Yulang C:\src\yulang
.\scripts\fuzukue-v3.ps1 Start -Yulang C:\src\yulang -Fonts C:\yumark\fonts
# 起動用フォルダを作る場合。Destination は新しいパスを選ぶ。
.\scripts\fuzukue-v3.ps1 Package -Yulang C:\src\yulang -Fonts C:\yumark\fonts -Destination "$env:USERPROFILE\Downloads\Fuzukue-v3"
```

Windows と WSL の両方で試す場合は、Package に `-WslServer C:\build\linux\fuzukue-v3-server`
と `-WslCanvas C:\build\linux\yumark_canvas` を加える。既定の WSL で動く Linux バイナリを
Windows から読める場所に用意しておく。生成された `Start-WSL.cmd` から起動し、
左上のフォルダで［WSL］→［原稿］→［数学］→［月までの距離.yu］を選ぶ。
［講義］にはスライドがある。このデモには WSL の localhost 経由の接続が必要。
WSL にもコマンドを入れたいときは、さらに `-WslClient C:\build\linux\fuzukue-v3-client`
と `-WslApp C:\build\linux\yumark-app` を加える。

Windows は `%LOCALAPPDATA%\Fuzukue-v3\desk`、WSL は `~/.local/share/fuzukue-v3/desk`
を再利用する。見本は初回だけコピーする。以前の版のフォルダは移動しない。
原稿は `documents`、講義用スライドは WSL の `course`、無題の原稿は `server/drafts` に残る。
サーバーはループバックで動き、ウィンドウを閉じると停止する。
同じ保存先でサーバーを二つ起動できないため、WSL 版と `Start-WSL.cmd` は交互に使う。
デモの会話には外部の LLM を使わない。

1. 左の縦タブで「観察ノート.yu」と「曲線.yu」を切り替える。［＋］から文書やスライドを新規作成できる。
   選択中のサーバーの下書きに自動保存する。タブの × または Ctrl+W は原稿を残して閉じる。
   Ctrl+Shift+T で直前のタブを開き直す。左上の［下書き・閉じたタブ］にサーバーの下書きと
   このウィンドウで閉じたタブが並ぶ。起動し直しても下書きはここから再開できる。
   下書きで Ctrl+S を押し、同じサーバーで未使用の名前を付けると、ノート、画像、会話、
   変更案を引き継ぐ。ほかの端末で開いていた古い下書きは閉じて新しい名前の原稿を開く。
2. 紙面の本文や標準の見出しの題をクリックして編集する。右上の紙面とコードのアイコンで表示を切り替える。スライドでは数値で配置した枠がポインターを追い、本文が後から回り込み直す。ボタンを放すと座標が一度だけ変わる。Esc で中止し、確定後は Ctrl+Z で戻せる。計算式の配置はソースで編集する。
3. 左下の記号は順に対話、執筆、読解、本、研究、アプリ一覧。記号にポインターを置くと名前が出る。[各アプリの手順と内蔵の手引き](../../crates/fuzukue/src/v3/apps/README.md)も参照。右下のタブは TODO、材料、アプリ固有のパネル。TODO で各担当の進捗と提案を見られる。
4. 執筆のノートでメモや校正待ちの件数を変更する。中央下の入力欄をクリックするか Ctrl+L でフォーカスを移すと、中央が会話に切り替わる。ポインターを置くだけなら紙面のまま。Ctrl+Enter で送信、Esc または［原稿に戻る］で編集に戻る。質問から返答までまとめて選択してコピーできる。
5. 執筆の会話で `「校正待ち」を「確認待ち」に置換` と送る。［変更案を見る］で差分と全文を確認し、［この端末で有効化］で別のアプリとして登録する。左下の吹き出しから開く対話は原稿と独立しており、`読書記録アプリを作って` も試せる。
6. 読解で［材料］からテキストの全文か一部を追加し、［解説を生成］を押す。差分を見て［原稿に反映］を押して初めて本文が変わる。Ctrl+Z で元に戻せる。元の原稿の版が変わったときはそのまま適用できない。全体の記憶はタイトルバーの歯車から検索、追加できる。
7. ［PDF］または［TeX］でサーバーの保存済み原稿を書き出す。原稿・組版用テキストの版を照合し、
   ［この端末］または選択したサーバーの公開フォルダに保存する。

## 紙面とコード

紙面とコードを両方表示すると、左がコード、右が紙面になる。片方を隠すともう片方が中央全体を使う。
最後の一つを隠す操作で反対側に切り替わる。どの表示でも原稿と取り消し履歴は一つ。
紙面を隠している間はプレビューの更新を休む。コードの変更は保存され、紙面を開き直すと追いつく。

紙面の本文をクリックした後の ↑ と ↓ は、編集できる行のうち元の横位置に近い所へ移る。
Shift を押しながら動かすと選択を拡張する。文書は次のページや前のページへ進み、
スライドはそのページ内で止まる。数式だけの行など、本文の入力位置がない行は飛ばす。
コードをクリックするとエディタの通常の行移動に戻る。

紙面画像はペインの幅と画面の拡大率に合わせて描き、上限を横 2,700、縦 3,840 ピクセルとする。
ウィンドウのリサイズだけなら直前の組版結果を使う。入力直後の仮組みは周囲の文字のサイズと
ベースラインを使う。紙面とコードのどちらに入力した場合も、変換中は下線付きの本文を
端末上で仮組みする。変換を取り消せば元の状態に戻り、確定した変更だけが保存と再組版に進む。
プリアンブル、生成された文字、画像を重ねて仮組みできないスライドなどは確定後の組版で反映する。

## この端末とサーバーのファイルを選ぶ

左の場所一覧で接続先を選ぶ。サーバーの［公開フォルダ］では、例えば `研究/論文/main.yu` のように
公開名から始めて `/` で区切る。［この端末］では上のパス欄でフォルダを移動し、下のファイル名欄には
絶対パスも入力できる。端末の保存先のパスはサーバーに渡さない。

| 操作 | 選べる場所 | ファイルの扱い |
| --- | --- | --- |
| ［原稿を開く］ | サーバー | 選んだ `.yu` をその場所で編集する。別の接続先なら新しいウィンドウが開く。 |
| ［原稿に名前を付けて保存］ | サーバー | 保存済みの `.yu` 一つをコピーして開く。章や画像、ノート、会話履歴はコピーしない。 |
| ［資料を開く］、［材料］からの追加 | この端末、サーバー | 選んだテキストや PDF を端末に読み込み、投稿時に選択範囲を会話先へ渡す。 |
| ［PDF］、［TeX］ | この端末、サーバー | 保存済みの版を原稿のサーバーで組版し、出力を端末経由で選んだ場所へ保存する。 |

PDF と TeX の拡張子は省くと自動で補う。既存の同名ファイルには上書きの確認が出る。
確認中に保存先の内容が変わった場合は保存を中止する。保存先を確認し直してからやり直す。

### サーバーにフォルダを追加する

サーバーの `--root` は［原稿］に対応する。`--folder 公開名=ディレクトリ` を繰り返すと、
一つのサーバーで既存のフォルダを複数扱える。次の例では三つのフォルダをあらかじめ用意する。
組版に使う環境変数は下の「Linux のデモと回帰検査」を参照。

```sh
fuzukue-v3-server --demo --listen 127.0.0.1:39741 \
  --root "$HOME/documents" --home "$HOME/v3-history" \
  --folder "研究=$HOME/papers" --folder "教材=$HOME/lessons"
```

同じサーバーに接続する端末は、すべての公開フォルダでファイルを読み、原稿や出力を保存できる。
親子関係にあるフォルダの重複登録はできない。
共有してよいファイルだけを置き、履歴と鍵は公開範囲の外に置く。公開フォルダ内のリンクや
`..` はたどれない。同じ `--home` を使う限り、過去に登録した公開名は別の場所に付け替えられない。
`研究/論文/main.yu` と `教材/論文/main.yu` は、会話やノートも別々になる。
従来の `--root` 直下の原稿は以前の履歴を引き継ぐ。

別のサーバーも選択肢に加えるには、クライアントの `--connect` に `--name 手元` などの表示名を付け、
`--server WSL=127.0.0.1:39742` などを追加する。追加先がループバック外なら
`--server-tls WSL=/path/to/client` のように同じ表示名で証明書の場所も渡す。
会話やモデル設定はウィンドウが接続しているサーバーに属する。

### Windows で見本以外の原稿を開く

同梱版の場合は `Start.cmd` のあるフォルダから PowerShell を二つ開く。
一つ目では原稿を置く既存フォルダを指定する。履歴用の `-Home` はこのサーバー専用にする。

```powershell
.\data\scripts\fuzukue-v3.ps1 Server -Yulang .\data -Fonts .\data\fonts -Home "$env:LOCALAPPDATA\Fuzukue-v3\server" -Root C:\papers -Folder '資料=C:\reading','教材=C:\lessons'
```

二つ目から同じサーバーに接続する。次の例では、WSL 側でも先に Linux の手順で
`--listen 127.0.0.1:39742` を指定してサーバーを起動しておく。Windows 単独なら `-Peer` を省く。

```powershell
.\data\scripts\fuzukue-v3.ps1 Client -Yulang .\data -Fonts .\data\fonts -Profile "$env:LOCALAPPDATA\Fuzukue-v3\client" -Name 手元 -Peer 'WSL=127.0.0.1:39742'
```

サーバーを起動するときに `-Codex` で利用可能な Codex CLI の実行ファイルを指定すると、
そのサーバーの会話にモデルを使える。未指定なら会話はデモのまま。

## 原稿の対話と独立した対話

執筆では原稿単位で会話を続ける。推敲、アプリの改善、雑談を同じ欄に入力できる。
右下の［執筆方針］に想定読者と目的、論調と文体、用語と表記を原稿ごとに記録する。
以前のメモと校正待ちの件数は引き継ぐ。［資料を貼り付け］ではクリップボードのテキストを
右側で確認してから、会話に使う範囲を選ぶ。追加した資料は投稿時にサーバーに渡る。
デモでは「執筆方針を確認」と送ると保存内容を読める。

左下の吹き出しで原稿から独立した対話に入る。左上の［＋］でスレッドを作り、縦タブで切り替える。
最初の投稿の先頭行から名前が付き、［名前を変更］で付け直せる。
同じサーバーの端末で一覧と履歴を共有する。未送信の下書きはウィンドウを閉じるまで各端末のメモリに残る。
以前の独立した対話も一つのスレッドとして開ける。記憶の検索対象はスレッドをまたぐ。

デモでは次の二つの入力を別々に送って試せる。先頭行はそのままにして、次の行から
一日分の予定、または宛名・件名・本文を書く。デモは時刻順の整理と定型の下書きを行う。
Codex を有効にした場合は、自由な文章でも相談できる。いずれも外部のカレンダーや
メールボックスへの接続、予定の登録、メールの送信は行わない。

```text
予定を整理
14:00 面談
9:00 読書
```

```text
メールの下書き
青木様
打合せの日程
候補日は火曜日です。
```

## 依頼ごとにモデルを選ぶ

開発版ではタイトルバーの歯車から［使用モデル］を開く。［受付・既定］で、接続先の Codex CLI の
モデル一覧と、各モデルがサポートする推論の強さから選択する。既定のままなら CLI に任せる。
モデルを変更すると強さは既定に戻る。いつも同じ設定でよければ、この欄だけを変えて［保存］を押す。

［＋ 条件を追加］では対象を［全体］、［対話］、個別のアプリから選ぶ。軽い作業・重い作業・相談・
大量処理に加えて、執筆・推敲・校正・要約・調査を選択できる。
例えば［本］→［推敲］→ 使用モデル →［高］の順に選び、［保存］を押す。
［詳細］で条件やモデル名を直接編集できる。上限は 1 行 256 文字、32 件。
デモや候補が得られない環境ではモデル名を直接入力する。preview.1 には条件とモデル名の直接入力だけがある。

| 対象 | 条件の例 |
| --- | --- |
| 全体 | 短い質問や表記の確認など、軽い作業をするとき |
| 全体 | 長い文書を何本も比較し、大量の情報から要点を拾うとき |
| 執筆 | 章の構成を見直し、論旨が伝わるように推敲するとき |
| 対話 | 一日の予定を整理するとき |

［全体］と使用中のアプリに該当する行が一つでもあれば、既定のモデルを選択のために一回追加で呼ぶ。
この段階で渡すのは依頼文、アプリの識別子、条件の説明だけ。依頼の作業量や目的に最も近い候補を
選び、複数の条件にまたがるときは登録済みの中間の候補も選べる。判断できない場合や選択の失敗時は
既定を使う。選ばれたモデルがその投稿の回答、分担作業、統合を担当する。明示したモデル名は会話に残る。
デモでは設定の保存だけを試せる。

新しいサーバーは旧クライアントにもモデル名と条件を返す。推論の強さを設定している間は、強さを
扱えない旧クライアントからの設定変更を拒否する。旧サーバーへの接続では強さの欄を隠す。
保存先では従来の `models.json` と、設定内容に対応した `reasoning-*.json` を使う。
旧サーバーで条件やモデルを変更すると、異なる設定の推論の強さは引き継がない。

設定はサーバーごとに共有され、保存後の新しい投稿から有効になる。別の端末が先に変更していた場合は
上書きしない。必要な入力を控え、［変更を破棄して再読込］で最新の内容を読み直してから編集する。

## ZnO と HNO3 を同時に使う構成

HNO3 の原稿フォルダに対して一つのサーバーを立て、両端末から同じアドレスへ直接接続する。
WSL の別フォルダを扱うときはその場所で別のサーバーを起動する。別のサーバーの原稿を選ぶと別ウィンドウで開く。
Windows の起動用スクリプトでは、Server の `-Folder '研究=C:\研究','教材=C:\教材'` で
公開フォルダを、Client の `-Name 手元 -Peer 'WSL=127.0.0.1:39742'` で接続先を追加する。
追加先に相互 TLS を使う場合は `-PeerTls 'WSL=C:\keys\wsl'` も指定する。
`-Peer` と `-PeerTls` は `-Folder` と同様に配列を受け取る。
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

- 公開フォルダ内の原稿のパスごとに一つの会話を保存する。基本の対話はスレッドごとに履歴と提案を保存する。今回の投稿と直近の履歴をモデルに渡す。
- 投稿時に選択中のアプリの定義と、端末で追加した材料の選択テキストがサーバーへ届く。原稿フォルダの材料はファイル名と版、必要に応じて UTF-8 のバイト範囲で指定する。古い版や文字境界をまたぐ範囲は拒否する。選択は作業領域やアプリを替えるか解除するまで有効。入力したノートも保存後に参照可能となる。
- サーバーはその依頼の原稿・アプリ定義・ノート・選択した材料を固定する。モデルは必要に応じて読み取り専用 MCP の `workspace_list` と `workspace_read` を使う。基本の対話ではアプリの見本だけを公開する。原稿のノートは従来の `notes` と、空欄と改行を保持した配列 `notes.json` を参照できる。会話履歴や共通の記憶に残った引用は、後の会話でも再び渡ることがある。
- 材料は最大 64 件、選択本文は合計 4 MiB。読み込むテキストは 1 MiB 以内。PDF は端末からは 32 MiB、公開フォルダからは 20 MiB まで。PATH の `pdftotext` で抽出し、ページ番号を含む 1 MiB までのテキストを使用する。画像だけの PDF の文字認識には対応していない。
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
インストール済みなら Windows と WSL のいずれも `fuzukue --github-login` で同じログインを行える。

### 標準アプリをまとめて連携する

1. 左下のアプリ一覧の［標準アプリの連携］または設定の［GitHub］を開く。
   この操作で初めてログイン先と [公開元](https://github.com/momota1029/fuzukue-apps) を問い合わせる。
   ［今は連携しない］なら内蔵版を使い続けられる。
2. 送り先を確かめる。［公開 Fork を作成して連携］で4アプリ共通の公開 Fork を一つだけ作る。
   すでに作っていれば［既存の Fork と連携］を選ぶ。公開元の所有者自身は［公開元と連携］を選ぶ。
   確定前に4ファイルの内容とログイン先を照合する。一つでも版が違えば中止する。
3. 連携先と基準の版を端末のプロファイル内の `starter-links.json` に残す。
   アプリの名前・実装・ノートはそのまま使う。［＋ Issue］や変更案の［Draft PR］で投稿内容を確認できる。
   公開元が進んだら［連携する版を更新］で照合し直す。
   同梱の 4 本が公開元の現在版と一致しないときは連携を更新せず、内蔵アプリをそのまま使う。
   ［この端末の連携を解除］は GitHub の Fork を削除しない。
   複数のウィンドウで同じプロファイルを開いている場合、ほかのウィンドウは開き直す。

### 個別のアプリを取得する

- 左下のアプリ一覧から［GitHub から追加］を開き、公開リポジトリの `owner/repo` を入力する。
  公開例は [momota1029/fuzukue-apps](https://github.com/momota1029/fuzukue-apps)。
  ［取得］は直接取得する。［Fork を確認］はログイン先と既存の公開 Fork を調べる。
  新規なら［公開 Fork を作成して有効化］で既定ブランチの公開 Fork ができる。
  既存の Fork を選んでも、取得元で確認した版を使い、既存ブランチは変更しない。
  既定ブランチから選べる `.yu` の全文を確認し、必要なものだけを有効化する。
  CLI では同じ `--profile DIR` を付けて `--fetch owner/repo`、`--enable owner/repo path/to/app.yu` を順に使う。
  今は単一ファイルで動くアプリ用。取得や閲覧だけではアプリを実行しない。
  実行時間・メモリの完全な隔離はないため、信頼できる定義だけを有効化する。
- GitHub から選んだアプリには［＋ Issue］がある。投稿先、件名、本文を確認して送る。
  取得版に対するチャットの変更案からは［Draft PR］を選べる。
  取得時点のコミットと対象ファイルを照合し、送信ボタンを押した端末の `gh` で
  新しいブランチを作り、取得元に Draft PR を送る。Fork を選んだときは自分の Fork に、
  直接取得したときは書き込み権限のある取得元にブランチを作る。Issue の宛先は取得元。
  PR 作成だけが失敗した場合は作成済みブランチを残す。ローカルで有効化した案には公開先を引き継がない。
- アプリの実行は端末内の `yumark-app` が担う。`\workspace` にある `\editor("manuscript", "")` は
  ネイティブの原稿編集面に結び付く。`\inbox` ごとに右下のタブが増える。
  ボタンやエディタの操作は Yulang の関数と handler が扱う。アプリの状態は原稿のパスとアプリの版ごとに
  サーバーに保存する。新しいアプリのノートは空から始まり、元のアプリに戻すと元のノートが開く。

## 紙面と同期の制約

- 原稿は公開フォルダ内の UTF-8 の `.yu`（最大 1 MiB）。同じ階層の他の `.yu`、`.bib`、`.toml`、
  `.txt`、`.csv` は組版用にまとめて端末にも渡す。UTF-8 以外のファイルと単体で 4 MiB を超えるファイルは除く。
  組版用に渡す上限は合計 4 MiB、256 件。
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
撮影には Xvfb、XTest、xsel、ImageMagick の `import` と `compare` が必要。

```sh
cargo test --locked -p fuzukue-v3 -p fuzukue-v3-chat -p fuzukue-v3-server
bash scripts/worker-cargo.sh test --locked --manifest-path crates/fuzukue/Cargo.toml --features headless-shot --bin fuzukue-v3-client
python3 scripts/test-v3.py "$V3SERVER"
python3 scripts/test-v3-apps.py
python3 scripts/test-v3-workspace.py "$V3SERVER"
python3 scripts/test-v3-drafts.py "$V3SERVER"
python3 scripts/test-v3-folders.py "$V3SERVER"
python3 scripts/test-v3-models.py "$V3SERVER"
python3 scripts/test-v3-memory.py "$V3SERVER"
python3 scripts/test-v3-tls.py "$V3SERVER"
bash scripts/shot.sh --fuzukue-v3 /tmp/v3-shots
# 2 台の試験サーバーで設定の分離、編集と取り消し、別サーバーへの原稿・PDF・TeX 保存を検査する。
V3_SHOT_SERVERS=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-servers
# 見出しの入力、下書き、閉じたタブ、名前の競合、読者ごとの書き方
V3_SHOT_TABS=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-tabs
# 標準アプリ4本の一括連携。gh の代役を使い、外部には送信しない
V3_SHOT_STARTERS=1 bash scripts/shot.sh --fuzukue-v3 /tmp/v3-starters
```

追加で、Codex CLI がある Unix 環境では `python3 scripts/test-v3-codex-mcp.py "$V3SERVER"` で
実際の CLI と MCP の接続を確認できる。試験用のホームとローカルの模擬モデルを使い、
最初の依頼に含まれない原稿の文字列が `workspace_read` 後に届くことを検査する。
上のクライアントのテストに `-- --ignored` を付けると、実際の画像の移動、PDF のページ選択、紙面の行移動も検査する。
こちらは `yumark_canvas`、書体、`pdftotext` が必要。

開発版では `scripts/test-v3-models.py` に `--previous-server 旧サーバーのパス` を渡すと、
旧サーバーで同じ設定を開いてから新サーバーに戻す検査を行う。GUI の検査には
`V3_SHOT_MODELS=1 bash scripts/shot.sh --fuzukue-v3` と
`V3_SHOT_CHAT=1 bash scripts/shot.sh --fuzukue-v3` を使う。
後者はインストール済みの Codex CLI、空の一時ホーム、ループバック上の模擬応答を使う。
外部のモデルに原稿は送信しない。

## 次のプレビューで確かめること

- スライドを開いたときに PPTX の書き出しボタンを表示する。紙面の段階表示、配置した画像、編集できる文字を含む見本で、保存したファイルを開き直して検査する。

## プレビューの配布物を作る

[Build fuzukue v3 preview](../../.github/workflows/v3-demo.yml) を対象のコミットで手動実行する。
Yulang のコミットは同ファイルの `YULANG_REV` に固定している。ビルドには公開権限を渡さない。
Intel 版だけを再検査する場合は `intel-only` を選ぶ。
Windows と WSL をまとめた ZIP、Apple Silicon と Intel のアプリを含む tar.gz がそれぞれ
`preview-*` の成果物に入る。Mac はアーカイブを展開した後にも署名を確認する。

配布担当者はビルドの対象コミット、実行結果、各成果物のダイジェストを確認する。
3 ファイルを空のディレクトリ `input` に置き、Linux で次を実行する。例のタグは対象の版に合わせる。

```sh
python3 -B scripts/release/test-prepare-v3.py
python3 -B scripts/release/prepare-v3.py input staged v3.0.0-preview.1
(cd staged && sha256sum -c SHA256SUMS)
```

WSL 専用の tar.gz は Windows 用 ZIP の中から Linux に必要なファイルだけを取り出して作る。
各導入スクリプトには対象タグとアーカイブの SHA-256 が入る。
Intel 版の完成を待たずに他の環境を配布するときは、`prepare-v3.py` に `--defer-intel` を付ける。
この場合は先に 6 ファイルを添付する。後から Intel の成果物の検査が通ったら、入力ディレクトリで
`sha256sum fuzukue-v3-macos-x86_64.tar.gz > SHA256SUMS-intel` を実行する。
アーカイブを添付してから `SHA256SUMS-intel` を追加する。既に配布したファイルは変更しない。
この照合で検出できるのは、取得したアーカイブとスクリプトに記録された値の不一致である。
`prepare-v3.py` はタグ作成、アップロード、公開を行わない。
公開するときはビルドしたコミットにタグを付け、`staged` のファイルをプレビューの Release に添付する。
