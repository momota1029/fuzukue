# TeX 移行用の組版エンジン

[固定した Yulang](https://github.com/momota1029/yulang/tree/9334673fe91be5d892ad3f9c80764bfda1b858db) の Git アーカイブに `math.patch`、`engine.patch` を順に適用し、追加ソースを `src/` から取り込む。配布ビルドとローカルの再現には [同じスクリプト](../../scripts/build-tex-layout.py) を使う。元の Yulang の作業コピーには書き込まない。元のコードには同リポジトリの MIT / Apache-2.0 ライセンスが適用される。

```sh
python3 -B scripts/build-tex-layout.py --source-only --yulang ../yulang --out /tmp/yulang-tex
```

出力先には存在しないパスを指定する。通常のローカルビルドでは `--source-only` を外し、必要に応じて `--release` と `--fonts` を指定する。実際の配布版では [フォントの収集処理](../../scripts/release/tex-fonts.py) により配布許諾文と一緒に書体を用意する。`metrics.py` は TeX Live の TFM から寸法を取得し、`ams_symbols.py` は AMS の記号から改名した補助書体を作る。原稿内の TeX コマンドやスクリプトは実行しない。

組版の照合方法、元 PDF を使う場合の制約は [プロジェクトの対話と移行](../../docs/experiments/project-dialogue.md) を参照。
