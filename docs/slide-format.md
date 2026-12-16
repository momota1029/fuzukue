# 編集用スライド v1

正本は UTF-8 の `*.slides.json`。例は[架空の潮位観測](../crates/fuzukue-reading/tests/fixtures/tide.slides.json)。原稿と出力は個人用として扱う。JSON と Beamer のコメントには、発表画面に現れないノート、出典、利用条件、画像の元バイト列、追加のメタデータも含まれる。トリミングした領域の外側も残る。配布には別途、権利と内容の確認が必要になる。

## 読み書きと編集

`fuzukue_reading::deck` の関数はメモリ内で動作し、失敗時に `anyhow::Error` を返す。外部入力には検証を含む `parse` を使う。

```rust
use fuzukue_reading::deck::{self, Alignment, Editor, Item, Slide};

fn edit(input: &str) -> anyhow::Result<(String, deck::BeamerBundle)> {
    let mut editor = Editor::new(deck::parse(input)?)?;
    editor.add_slide(Slide::new("review", "復習"))?;
    let mut label = Item::new("label", "text", [40., 32., 480., 60.]);
    label.text = "測定位置をそろえたか".into();
    editor.add_item("review", label)?;
    editor.add_item("review", Item::new("box", "rect", [48., 120., 400., 200.]))?;
    let ids = &["label", "box"];
    editor.align_items("review", ids, Alignment::Left)?;
    editor.group_items("review", ids, "question")?;
    editor.move_items("review", ids, 12., 8.)?;
    editor.scale_items("review", ids, 1.1, 1.1)?;
    editor.undo()?;
    editor.redo()?;
    let deck = editor.into_deck();
    Ok((deck::to_json(&deck)?, deck::to_beamer_with_assets(&deck)?))
}
```

- 空の原稿は `Deck::new(title)` で作る。追加は末尾。`reorder_slide(id, index)` と `reorder_item(slide, id, index)` の添字は移動後の位置で 0 始まり。削除は `remove_slide` と `remove_item`。ID は呼び出し側が決め、移動や削除で振り直さない。
- 複数選択には対象 ID を明示する。グループは選択の復元用で、空文字を指定すれば解除できる。整列は回転前の選択範囲の左・中央・右、上・中央・下に合わせる。拡縮は左上を固定し、各枠の位置と寸法に反映する。文字サイズは維持する。画像の切り抜きは `editor.crop("s", "photo", Some([0.1, 0., 0., 0.2]))?`、解除は `None`。
- 公開フィールドを直接編集できる。履歴に残す場合は `Editor::change` に `&mut Deck` を受け取って `Result<()>` を返す処理を渡す。検証に失敗した変更は反映しない。履歴は前後合わせて 50 件・64 MiB まで。保存時には含めない。

## JSON

```json
{"version":1,"title":"例","slides":[{"id":"s1","title":"目的","notes":"","background":"#FFFFFF","items":[{"id":"label","kind":"text","x":36,"y":24,"w":840,"h":64,"text":"潮位を比べる"}]}]}
```

全体の必須キーは `version`（整数 1）、`title`、`slides`。スライドの必須キーは `id` と `items`。省略時の `title` と `notes` は空文字、`background` は白。スライド名は管理用。紙面に出す見出しも独立した項目として置く。全体、スライド、項目の追加フィールドはそれぞれ `extra` に保持し、保存時に元の階層に戻す。組み込みキーとの衝突はエラー。

|項目のキー|内容|
|---|---|
|`id`, `kind`|必須。ID は空白だけを除く 1～256 バイトの文字列。スライド ID は原稿内、項目 ID はスライド内で一意。種類は `text`, `image`, `rect`, `arrow`, `note`, `math`, `raw`, `highlight`。項目の `note` は紙面に出す注釈。|
|`x`, `y`, `w`, `h`|必須。960 × 540 ポイント、左上原点、右・下が正。位置は ±4096 以内、幅・高さは 0.01～4096。配列の後ろほど手前。|
|`text`, `font_size`, `bold`, `align`|既定は空文字、20 ポイント（1～512）、false、`left`。ほかに `center`, `right`。|
|`color`, `fill`, `rotate`|色は `#RRGGBB`。既定は黒、塗りなしの `none`、中心回り時計方向に 0 度（±36000 以内）。|
|`group`, `link`, `source`|既定は空文字。グループ ID、HTTP(S) URL（8192 バイト以内）、人が読める出典・位置。|
|`src`, `crop`|画像だけに指定できる。`data:image/png;base64,...` または `data:image/jpeg;base64,...`。未添付は省略可。切り抜きは元画像から除く左・上・右・下の割合。各値は 0 以上、対辺の和は 1 未満。|

JSON は 32 MiB、深さ 32、配列とオブジェクトの合計 50,000、構造記号のカンマとコロンの合計 600,000 まで。最大 512 枚、各 1,024 項目、全体 10,000 項目。タイトル、ノート、本文、出典は各 256 KiB まで。画像は復号後 8 MiB、各辺 8,192 px、16,777,216 画素まで。型・コンテナ・寸法を検査する。画素の完全な復号や付随データの除去は行わない。

## Beamer

`from_beamer(tex)` は 4 MiB までの一般の TeX を静的に読む。[Slide harness](slide-harness.md) の `\frame{\titlepage}`、`\begin{frame}[fragile]{見出し}`、`\frametitle`、節、本文、箇条書き、書式付き文字、数式、`\href`、`\note` に対応する。フレーム直後のノートもそのページに連結する。`% slide-id:` 以降の項目には ID・リビジョンと `% source:` の位置を付ける。カードの保存先は取り込まず、絶対パスの出典は末尾のファイル名と範囲に絞る。本文や未対応の環境にある一般的な絶対ファイル引数も伏せる。任意の自由文に対する匿名化は保証しない。

本文、太字、リンク、インライン数式は個別に編集できる項目に分け、幅が収まる限り同じ行に置く。原稿の単一の改行は空白として扱う。箇条書きの各項目、空行、明示的な改行、別行立ての数式で行を分ける。字幅は概算で、行に収まらないときは項目の境界で折り返す。長い単独の項目や複雑な数式は枠からはみ出すことがある。

オーバーレイの展開はしない。未知のマクロや TikZ などは編集できる `raw` と警告を残す。通常のコメントは除く。壊れた区切り、深さ 64 を超える引数、32 段を超えるリストはエラーになる。読み込みも書き出しも TeX を実行しない。

```rust
let deck = deck::from_beamer_with_resolver(tex, |name| Ok(approved.get(name).cloned()))?;
let bundle = deck::to_beamer_with_assets(&deck)?;
assert_eq!(deck::from_beamer(&bundle.tex)?, deck);
```

`approved` は事前に利用を認めた画像名と `Vec<u8>` の対応表。コールバックに渡すのは単純な相対 PNG / JPEG 名だけ。許可済み画像の合計は 20 MiB まで。ファイルを扱う側でも、ルート外への参照、シンボリックリンク、過大な読み込みを防ぐ。`None` や既定の読み込みでは未添付を表示する。ネットワーク取得やパスの自動読み込みはない。

- `to_beamer(&deck)` の戻り値は単一の文字列。画像は未添付表示になり、復元用コメントには元データが残る。画像を組版するときは `to_beamer_with_assets` を使い、`tex` と `assets` の各ファイルを同じ新規ディレクトリに保存する。ファイル名は SHA-256 から生成し、同一画像はまとめる。既存ファイルは上書きしない。
- 日本語 upLaTeX / dvipdfmx 用。Beamer、bxdpx-beamer、pxjahyper、TikZ が必要。PNG / JPEG は切り抜き前の画素寸法から `graphicx` の `bb` を明記するため、`extractbb` や事前の `.xbb` 作成は不要。通常は `uplatex -no-shell-escape slides.tex` を 2 回通して位置を確定し、`dvipdfmx slides.dvi` で PDF を作る。
- 出力は枠でクリップし、書体や長い行の折り返しは環境で変わる。本文とノートはエスケープする。数式は `$\Delta h=h_1-h_2$` のような標準のギリシャ文字を含む、許可した記号とコマンドだけを組版する。その他の数式と raw は未変換表示になる。
- 本体は 16 MiB、復元コメントを含む入力は 64 MiB まで。末尾の `% fuzukue-slides-v1` 以下は完全な JSON の Base64 と、本体・JSON に対する SHA-256。これは整合性検査用で、署名や暗号化の機能はない。手で TeX を変更して不一致になった場合はエラーになる。元の JSON に変更を反映するか、別の写しでコメント末尾をマーカーから削除して静的に読み直す。後者では生成済みの TikZ も raw 扱いとなる。

## Literature の study v1

`from_study(input)` には [study v1](study-export.md) のフェンスを含む全文を渡す（1 MiB まで）。既存の読書用検証を通し、節ごとに章と見出しを目的欄、出典名と URL を上段、図の注釈と参照箇所・ページを左、講義本文を右、利用条件を下段に置く。図がない場合は参照箇所だけを示す。PDF の読み込み、図の捏造、実験結果の補完は行わない。

長い講義は 1 行 26 文字・11 行を目安に続きのページへ分ける。各ページで出典を維持し、`explanation` の本文を順につなげると元の講義に戻る。見出しや注記の枠は 10 ポイントまで縮小し、収まらない場合はエラーで知らせる。字幅は概算。節 ID は 200 バイト、出典や目的などの見出しは各 4096 バイトまで。

私的印刷と同じ収録許可の明示がある場合だけ、各節の先頭ページでノートを `notes`、原文・引用・対訳を `excerpts` に保持する。収録できない記載があれば除外し、スライドの `warning` に理由を残す。用語集や関連原稿はスライドに展開しない。元の study は別に保管する。
