# Yumark プレビュー

編集可能な `.yu` の主原稿を開き、ツールバーの［Yumark プレビュー］を選びます。左は通常のソースエディターで、右は読み取り専用の組版結果です。矢印でページを移動できます。紙面が小さいときは［100%］を押し、上下左右にスクロールして読みます。［幅に合わせる］で元の表示に戻ります。［Yumark プレビュー］をもう一度押すとプレビューを閉じます。下書き、選択範囲、取り消し履歴はエディターに残ります。保存は従来どおり［保存］で行います。

## クライアント側の準備

Yumark は任意の外部ツールです。クライアントと同じ OS・CPU 向けの、信頼できる Yulang / Yumark 拡張機能の `dist` ディレクトリを用意します。VSIX を展開した場合は `extension/dist` です。Windows 版クライアントには Windows 版の `yumark_canvas.exe` が必要です。原稿の置き場所が WSL の場合も同様です。

- `FUZUKUE_YUMARK_CANVAS` に実行ファイルの絶対パスを指定するか、そのディレクトリを `PATH` に追加します。
- 既定では実行ファイルと同じ場所にある `fonts` ディレクトリを使います。別の場所を使う場合は `YUMARK_FONTS` に絶対パスを指定します。
- エンジンと同じ配布物のフォントを一緒に使います。現行のソースでは `HaranoAjiMincho-Regular.otf`、`HaranoAjiGothic-Medium.otf`、`latinmodern-math.otf` を読み込みます。旧版で `STIXTwoMath-Regular.otf` が同梱されている場合は、そのまま旧版のエンジンと組み合わせます。

設定した環境からクライアントを起動します。環境変数の変更後はクライアントを再起動します。実行ファイルやフォントが見つからない場合もソースの編集は続けられます。ファイルを補った後にプレビューを開き直します。

拡張機能を使わずにビルドする場合は Yulang のルートで次を実行します。既定の出力先は `target/release/examples` です。上記のフォントは別に用意し、`YUMARK_FONTS` で指定します。エンジンの `build` / `view` は拡張機能用の内部プロトコルなので、互換性のある版を使用してください。

```sh
cargo build --locked --release -p yu-core --features syntax,pdf --example yumark_canvas
```

## 更新範囲

主原稿のプレビューを開いたまま、同じウィンドウの別のタブで章原稿や参考文献を編集できます。主原稿のタブが背面にある間も組版が進みます。例えば、`main.yu` で読み込む `chapter.yu` と `refs.bib` を順に書き換え、どちらも保存せずに `main.yu` に戻ると、両方の変更を反映した紙面を確認できます。

- 対象は同じ作業環境・文書ルートで、主原稿と同じフォルダー直下の `.yu`、`.bib`、`.toml`、`.txt`、`.csv` です。サブフォルダーや別の作業環境にある同名のファイルは対象外です。関連ファイルは文書サービスで通常のテキストとして読めるものに限り、合計 512 ファイル、16 MiB までです。
- 編集中はタブの下書きを優先します。別の端末が同じファイルを保存しても、下書きが残る間はその内容を使います。下書きを破棄して閉じると、その時点の保存版に戻ります。保存中に追加で入力した分も引き続き下書きとして扱います。プレビュー自体はファイルに書き込みません。
- 保存版の変更は文書サービスの版の通知で検出します。タブを閉じたファイルも対象です。ファイルの追加・削除は約 2 秒ごとに一覧で確認します。別ウィンドウや別端末の変更は保存後に反映されます。

短い間隔で入力をまとめ、変更のない関連ファイルは再利用します。常駐エンジンには変更分を送り、古い応答は画面に反映しません。エラーの間は最後に成功した紙面を残し、エンジンから位置情報が得られた場合はファイル名と行番号を表示します。原稿の修正や読み込みの復旧後は自動的に再組版します。主原稿のプレビューやタブを閉じると監視と組版を終了します。

[実際のサンプル原稿を使った Linux 画面検証](headless.md#yumark-の原稿と組版結果を並べる)

## Runtime setup

Use the `dist` directory from a trusted Yulang / Yumark extension build for the **desktop client’s** platform. A VSIX contains it under `extension/dist`. Set `FUZUKUE_YUMARK_CANVAS` to the absolute executable path or add the directory to `PATH`. Keep the matching `fonts` directory next to the executable or set `YUMARK_FONTS` to its absolute path. For example, with `YUMARK_DIST` set to the extracted directory, launch the client from the same shell after running the appropriate command.

```sh
export FUZUKUE_YUMARK_CANVAS="$YUMARK_DIST/yumark_canvas"
```

```powershell
$env:FUZUKUE_YUMARK_CANVAS = Join-Path $env:YUMARK_DIST 'yumark_canvas.exe'
```

Open the entry manuscript and toggle **Yumark preview**. Use **100%** for a closer look and **Fit width** to return. Keep the preview open while you edit a chapter or bibliography in another tab of the same window. It updates in the background. A draft takes precedence over external saves until you save or discard it. Discarding a draft restores the latest saved text. After a tab closes, saved changes still reach the preview.

The client tracks readable `.yu`, `.bib`, `.toml`, `.txt` and `.csv` files directly beside the entry in the same workspace and document root, up to 512 companion files and 16 MiB in total. Revision notifications refresh saved files. A directory check about every two seconds picks up additions and removals. The preview keeps its last good page on errors and updates again after a correction. You can continue editing without the optional runtime.
