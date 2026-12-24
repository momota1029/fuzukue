# TeX のまま試せる 2 ページの原稿

このフォルダーをコピーして、親の `main.tex` と分割原稿の `sections/proof.tex` を同じプロジェクトで開きます。
`distances.sty` には実数全体 `\R` と集合族 `\F` の定義があります。

## 紙面を見る

VS Code で `sections/proof.tex` を開き、`Yumark: Open Live Preview` を実行します。
Zed では［PDF プレビュー］、Neovim では `:YumarkPreview` を使います。
1 ページ目に定理 1.1 と式 (1)、2 ページ目に証明と式 (1) への参照があれば成功です。
元の TeX はそのままで、同期用のファイルも作りません。

## 一語だけ編集して同期する

1. `main.tex` で同期します。隣に `main.yu`、対応表、比較用のスナップショットができます。
2. `main.yu` で `Interchanging` を `Swapping` に替え、保存して同期します。
   TeX 側の変更は `sections/proof.tex` の一語だけです。すぐ上のコメントも残ります。
3. 今度は `sections/proof.tex` で `nearest point` を `closest point` に替えて保存します。
   変更を取り込むと、`main.yu` では `Swapping` と `closest point` の両方を読めます。

## コマンドラインから試す

このフォルダーで、Fuzukue 付属のサーバーを使います。PDF の出力先には新しい名前を指定します。

```sh
fuzukue-v3-server --tex-preview --root . --output preview.pdf sections/proof.tex
fuzukue-v3-server --tex-sync --root . main.tex
# main.yu を編集し、書き戻すファイルを確認してから同期
fuzukue-v3-server --tex-sync --root . --check main.yu
fuzukue-v3-server --tex-sync --root . main.yu
```

[準備と競合の解決方法](https://github.com/momota1029/fuzukue/blob/main/docs/tex-sync.md)
