［対話］の［作業先］→［＋ 作業先を選ぶ］で開発するフォルダを選びます。先頭のフォルダがコマンドの実行場所です。調査は［プランのみ］で始められます。直接編集と実行を任せるときは、Codex を使える接続先で対象を確認し、［自動で許可］を選びます。変更は中断しても残るので、Git 管理下なら作業前後に［Git 差分］で確認してください。

Yulang でアプリを書くなら、同じフォルダの `calc.yu` に `pub twice (x: int) = x + x` を保存し、`main.yu` から呼んでみましょう。

```yulang
mod calc;
use calc::twice

say: twice 21
```

「`yulang check --types calc.yu` で関数の型を確認し、`yulang run main.yu` で 42 が出るか確かめて。負の数のテストも追加して」と頼めます。実行側に Yulang CLI が必要です。

Yulang 本体を直すなら、作業先は Yulang リポジトリのルートです。「`AGENTS.md` と `spec/`、`syntax-reference/` を読み、最小例で再現し、担当箇所に回帰テストを追加して」と頼みます。たとえば CLI のテスト実行機能なら `cargo test -p yu-core --features syntax --test cli_test_runner` で検査できます。

権限や Git 分担の設定は `/help development` で確認できます。
