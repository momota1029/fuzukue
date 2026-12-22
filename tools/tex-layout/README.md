# TeX 移行用の組版エンジン

[固定した Yulang](https://github.com/momota1029/yulang/tree/a326aa0302ffa42bf347f28744198e0be652a54b) のソースから、対話・執筆・単体変換で使う組版エンジンをビルドする。TeX と Yumark の変換、寸法表、図表の組版と LaTeX 出力は Yulang のリポジトリにある。配布ビルドとローカルの再現には [同じスクリプト](../../scripts/build-tex-layout.py) を使う。元の Yulang の作業コピーには書き込まない。元のコードには同リポジトリの MIT / Apache-2.0 ライセンスが適用される。

```sh
python3 -B scripts/build-tex-layout.py --source-only --yulang ../yulang --out /tmp/yulang-tex
```

指定する Yulang のローカルリポジトリに固定コミットが含まれていることを確かめる。出力先には存在しないパスを指定する。通常のローカルビルドでは `--source-only` を外し、必要に応じて `--release` と `--fonts` を指定する。実際の配布版では [フォントの収集処理](../../scripts/release/tex-fonts.py) により配布許諾文と一緒に書体を用意する。[Yulang の寸法表生成スクリプト](https://github.com/momota1029/yulang/blob/a326aa0302ffa42bf347f28744198e0be652a54b/tools/tex-layout/metrics.py) は TeX Live の TFM から寸法を取得し、`ams_symbols.py` は AMS の記号から改名した補助書体を作る。原稿内の TeX コマンドやスクリプトは実行しない。

jsclasses で使う欧文斜体は Latin Modern Roman Italic の 7・8・9・10・12 ポイント用の書体をまとめて読み込む。
拡大率を適用する前の文字サイズで書体を選ぶ。旧版のフォント一式でも読み込めるように、
追加書体の位置はファイルの有無と PostScript 名から決める。
Computer Modern の文字幅、斜体補正量、単語間の空きと伸縮量は TeX Live の TFM から再生成できる。

    python3 -B /tmp/yulang-tex/tools/tex-layout/metrics.py /tmp/tex-tables
    for file in examples/math_pdf/measure/tex_metrics.rs src/typeset/pdf/mixed/latin/widths.rs
    do
        cmp "/tmp/tex-tables/$file" "/tmp/yulang-tex/crates/yu-core/$file"
    done

元の TeX と照合するときはフォント一式を揃えてから、補正なしでの検査を実行する。
表題の著者・日付が空の場合、節・式の番号、証明の見出し、欧文斜体の書体と直後の文字位置を調べられる。

    python3 -B scripts/test-jsclasses.py target/debug/examples/tex_to_yumark --only undated book-number italic proof

自作 Beamer テーマの段落には `slide-v1` の `flow` で本文領域と整列方法を渡す。
`s` に続く値は段落間隔、リストの深さ、前・中・後の空きと各空きの縮み量、周囲の文字サイズ。
距離は 1/1000 PDF pt、文字サイズは TeX のサイズ指定に従う。
旧形式ではこの列を省略し、段組みの指定または末尾へ進む。行折り返しと段の高さが決まった後に
`slides/tex/flow.rs` が残りの高さを配分する。元 PDF の文字座標は必要ない。

組版の照合方法、元 PDF を使う場合の制約は [プロジェクトの対話と移行](../../docs/experiments/project-dialogue.md) を参照。
