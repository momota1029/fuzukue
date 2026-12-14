# 原稿と資料を fuzukue Dev に移す前に

対象は Toryo 上のファイルを開くデスクトップ版です。容量は保存したファイルのバイト数で、上限と同じ大きさまで含みます。原本は残し、分割や印刷はコピーで試してください。

| 形式 | 開く・読む | 編集・保存 | 1 ファイルの上限 |
| --- | --- | --- | --- |
| Markdown | 本文表示とソース表示。長い原稿はソース表示 | 本文の対応ブロックとソース。閲覧用の文書は読み取り専用 | 編集 64 KiB、閲覧 4 MiB |
| TeX | 原稿表示とソース表示。長い原稿はソース表示 | 原稿とソース。編集に使う `\input`、`\include` 先にも編集上限を適用 | 編集 64 KiB、閲覧 4 MiB |
| プレーンテキスト | ソース表示 | テキストを編集・保存 | 編集 64 KiB、閲覧 4 MiB |
| HTML、HTML スライド | ソース表示。動作やレイアウトの確認は外部ブラウザーで行う | ソースを編集・保存。組み込みの HTML → PDF 変換はなし | 編集 64 KiB、閲覧 4 MiB |
| PDF | ビューアーで閲覧。Toryo でページ範囲のテキストを抽出可能 | 既存 PDF の本文の書き換えと PDF への注釈の保存は非対応 | 全体表示 50 MiB。範囲抽出の条件は下記 |

テキストは NUL 文字を含まない UTF-8 が対象です。64 KiB（65,536 バイト）を超えて 4 MiB（4,194,304 バイト）までのファイルは、読み取り専用で開きます。編集する場合は章ごとに分けます。保存と改訂案の検証には 64 KiB の上限が残ります。書き込みには作業先の権限も必要です。

静的なスライドの配布用 PDF は、ブラウザーの印刷機能で別ファイルに出力できます。対話機能を使う場合は元の HTML と参照先の画像・スクリプトを一緒に保管します。50 MiB（52,428,800 バイト）を超える PDF を画面で見るには、分割したコピーか外部ビューアーを使います。

## 登録前に容量を調べる

Toryo のある端末で、移行元のフォルダーを指定します。サーバーの起動や作業先の登録は不要です。

```sh
toryo preflight "$HOME/research"
```

`files` に上限を超えた項目を 1 件ずつ返します。たとえば次の原稿は読み取り専用で開けます。

```json
{"files":[{"relative_path":"原稿/第1章.md","size":65537,"limit":65536,"reason":"text_edit"}]}
```

- `relative_path` は指定したフォルダーからの相対パスです。`size` と `limit` はバイト単位です。
- `text_edit` は編集、`text_view` は閲覧の上限です。両方を超えた原稿は 2 行になります。`pdf_view` と `image_view` は PDF と画像の全体表示の上限です。
- 容量だけを調べます。PDF、PNG、JPEG、GIF、WebP 以外はエディターと同じくテキスト候補として扱います。文字コードや PDF の内容は検査しません。`.git` とシンボリックリンクを除き、Git の管理外や無視されたファイルも対象です。

## 登録済みの作業先で調べる

以下は [Toryo CLI](toryo-cli.md) の `agent` に標準入力から渡す JSON です。作業先 ID と相対パスは手元の値に置き換えます。

```json
{"op":"preflight_documents","workspace":"workspace-0000000000000001"}
```

`value.files` に一覧が入ります。`value.next_offset` がある間は、その数値を次のリクエストの `offset` に指定します。`owner` の `observe_workspace` でも、作業コピーの対象になったファイルの先頭分を `value.document_limits` に返します。続きがある場合は `preflight_documents` を先頭から実行して全体を確認します。容量の警告でジョブの受け付けは止まりません。

### 長いテキストの一部を読む

```json
{"op":"read_document_range","workspace":"workspace-0000000000000001","relative_path":"原稿/第1章.md","offset":0,"length":32768}
```

`offset` は先頭を 0 とする UTF-8 のバイト位置、`length` は 1～131,072 バイトです。対象は 4 MiB 以下です。応答の `value` に `text`、`offset`、`total_bytes`、`has_more` とファイル全体の `revision` が入ります。末尾が文字の途中になるときは手前で区切ります。先頭が文字の途中の場合や 1 文字も収まらない場合はエラーです。

`has_more` が真なら、返された `offset` に **実際に返された text の UTF-8 バイト数** を足し、同じ `revision` を添えて続けます。`DocumentRevisionChanged` が返ったら、途中までの結果を破棄して先頭から読み直します。

PDF・画像のファイル全体をバイト単位で取得する既存の `read_file_chunk` にも、最初の応答の `revision` を指定できます。転送中に内容が変わると `DocumentRevisionChanged` を返します。

### PDF のページを指定して読む

```json
{"op":"read_pdf_pages","workspace":"workspace-0000000000000001","relative_path":"資料/原著.pdf","first_page":2,"last_page":4}
```

Toryo ホストの PATH に Poppler の `pdftotext` が必要です。macOS で Homebrew を使う場合は `brew install poppler` で導入できます。通常の PDF 閲覧には不要です。

先頭ページは 1 で、両端を含む最大 16 ページを指定できます。`value` はページ順のテキストの配列です。画像だけのページに対する OCR は行いません。50 MiB を超える PDF でも試せます。抽出には 15 秒、デコーダーには 512 MiB、抽出結果には区切りを含めて 128 KiB の上限があります。失敗した場合はページ範囲を狭めるか、分割したコピーを使います。
