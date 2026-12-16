# reading-companion でスライドを編集する

個人用の正本は UTF-8 の [`*.slides.json` v1](slide-format.md)。元の TeX や study も手元に残す。出力先には既存のディレクトリ内の新しい名前を指定する。上書きはしない。

```sh
reading-companion slides --help
reading-companion slides import talk.tex --images figures --out talk.slides.json
reading-companion slides import lesson.study.md --out lesson.slides.json
reading-companion slides validate talk.slides.json
```

- TeX は静的に読み、組版を近似する。マクロの実行、別原稿の読み込み、通信は行わない。未知の命令や外部パスは `raw` と警告を残し、パスの一部を伏せる。
- `--images figures` は `\includegraphics{plot/a.png}` に対して `figures/plot/a.png` の読み込みを許可する。許可した PNG・JPEG だけを置く。省略時は未添付の枠が残る。指定時に対象が欠けている場合は失敗する。画像は各 8 MiB、合計 20 MiB まで。画像と出力の経路にはシンボリックリンクを使わない。
- study では出典、参照位置、利用条件を保持する。収録許可の明示がない原文・引用・対訳・注記は除外し、該当ページに `warning` を残す。参照 PDF は開かない。

## 人や AI が書くパッチ

スライドと項目の `id` を正本から拾い、同じ組への変更を一つにまとめる。下の例は図の移動・拡縮・切り抜きと結論の書き換えを同時に行う。

```json
{
  "version": 1,
  "edits": [
    {"slide":"measure","item":"bars","x":48,"y":144,"w":432,"h":252,"crop":[0.05,0.08,0.05,0.08]},
    {"slide":"measure","item":"result","text":"8 mm 伸びた"}
  ]
}
```

- `x,y,w,h` は左上原点の 960 × 540 ポイント上の絶対値。`rotate` は時計回りの度数。`crop` は元画像の左・上・右・下から除く割合で、解除は `[0,0,0,0]`。`group` はグループ名、解除は空文字。移動する項目はグループ内でも個別に指定する。
- `text` は `text`・`note`・`math` の本文用。study の出典名・参照位置・利用条件は保護される。省略した値、重なり順、画像、出典、追加メタデータは維持される。
- パッチは 1 MiB、1～10,000 件。未知のキーや ID、同じ対象の重複、空の変更、`null`、不正な寸法などが一つでもあれば全件を破棄し、新規ファイルも作らない。失敗時の終了コードは 1。

## 架空の教材で表示を確認する

リポジトリのルートで実行する。再実行時は別の空の出力先を使う。

```sh
cargo build --offline --locked -p fuzukue-reading --bin reading-companion
bin=target/debug/reading-companion
fixture=crates/fuzukue-reading/tests/fixtures/slides
out=$(mktemp -d ./slides-review.XXXXXX)
"$bin" slides edit "$fixture/growth.slides.json" --patch "$fixture/growth.patch.json" --out "$out/new.slides.json"
"$bin" slides validate "$out/new.slides.json"
for ext in pdf pptx tex; do
  "$bin" slides export "$out/new.slides.json" --out "$out/show.$ext"
done
"$bin" slides import "$out/show.tex" --out "$out/reloaded.slides.json"
echo "$out"
```

1 枚目の棒グラフは橙色の外枠が切れ、矢印の右に「8 mm 伸びた」が見える。下端の出典リンク、PowerPoint での図とラベルのグループ、2 枚目の濃紺の背景と日本語の折り返しも確認する。

`validate` は正本の構造と値を検査する。画像の復号や文字数など[出力先固有の制約](slide-export.md)は書き出し時に検査する。日本語の表示は閲覧環境のフォントにも依存する。

**配布前に権利と内容を確認する。** 切り抜きの外側の画素は残る。発表ノートは PPTX に入り、PDF には入らない。TeX は同じディレクトリに画像を `slide-<SHA256>.png` または `.jpg` で新規作成する。既存の同名画像があれば失敗する。末尾の復元コメントにはノートや画像を含む正本が入る。手修正した TeX は整合性検査で止まるため、変更は正本に反映する。
