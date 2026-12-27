# 2 本の曲線を TeX と Yumark で編集する

空のフォルダーに [main.tex](main.tex) をコピーします。この作例は図と文献を含む 1 ページの AMS 原稿です。
Fuzukue preview.25 以降で、コピーしたフォルダーを作業場にします。

## 1. 原稿を取り込む

［対話］で `/tex main.tex` を実行し、同じ場所にできた `main.yu` を開きます。
`\proof:` の本文は空白 4 個分下がり、図は `\framed_plot` の中にまとまっています。
初回の変換後は `main.yu.map.json`、`main.yu.tex.snapshot`、`main.yu.bib` も一緒に残します。

## 2. 共著者の変更を取り込む

TeX 側で `ylabel={Height}` を `ylabel={Amplitude}` に直して保存します。
［TeX 同期］を押すと、Yumark の縦軸が `numeric_axis(label = "Amplitude", …)` に変わります。
TeX の変更を自動で取り込む設定が有効なら、保存の後で反映されます。

## 3. Yumark から修正を返す

`main.yu` の青い曲線の `-2.0` を `-3.0` に変え、凡例の `"Narrow"` を `"Narrower"` に変えます。
青い曲線は中央の高さを保ったまま細くなります。保存して［TeX 同期］を押すと、
手順 2 の `main.tex` に対する変更は次の 2 行だけです。

```diff
-      \addplot[blue,very thick] {exp(-2*x^2)};
-      \addlegendentry{Narrow}
+      \addplot[blue,very thick] {exp(-3*x^2)};
+      \addlegendentry{Narrower}
```

［TeX 同期］は元の PGFPlots を維持します。独立した TeX の書き出しでは、曲線の各点を計算して TikZ に出力します。
もう一度［TeX 同期］を押すと、未反映の差分がないことを確かめられます。

元の `main.tex` を手元で組む場合は、pdfLaTeX、BibTeX、pdfLaTeX 2 回の順です。
最初の pdfLaTeX で `curves.bib` が作られます。
対応しているグラフや編集の範囲は[共同編集の手引き](../../docs/tex-sync.md#グラフの式と凡例を編集する)にまとめています。
