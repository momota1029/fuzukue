Yulang で整数を 2 倍にする関数を書いてみましょう。次の内容を `main.yu` に保存します。

```yulang
pub twice (x: int) = x + x
my n = twice 21
say n

mod test numbers:
    my answer = 42 assert_eq (twice 21)
```

`pub` は外から使える定義、`my` はその場で使う定義です。`x: int` で引数を整数に指定すると、戻り値の型は Yulang が推論します。`twice 21` で関数を呼び、`say` で結果を表示します。

保存したフォルダで、次の順に試してください。

1. `yulang check --types main.yu` で型を検査します。`twice: int -> int` は整数を受け取って整数を返す関数です。
2. `yulang run main.yu` で `42` が出ます。
3. `yulang test main.yu` で `mod test` 内の期待値を検証します。`42` を `41` に変えると、実行結果が同じでもテストは失敗します。

Fuzukue には組版用のツールと言語サーバーが付属します。上のコマンドを使うには、実行する環境に [Yulang CLI](https://github.com/momota1029/yulang/releases) を別途用意してください。

文書や数式を書く例は `/help yumark`、複数ファイルを使う開発例は `/help yu-dev` で確認できます。
