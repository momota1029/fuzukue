In **Chat**, open **Work folders** → **＋ Select folder**. Commands start in the first folder. Use **Plan only** to investigate. To delegate edits and commands, check the folder and choose **Auto** on a connection with Codex. Edits survive cancellation. In a Git repository, check **Git diff** before and after the task.

For an app written in Yulang, save `pub twice (x: int) = x + x` in `calc.yu`. Call it from `main.yu` in the same folder.

```yulang
mod calc;
use calc::twice

say: twice 21
```

Try asking “Check the function type with `yulang check --types calc.yu`, verify that `yulang run main.yu` prints 42, and add a test for negative numbers.” The execution environment needs the Yulang CLI.

To work on Yulang itself, choose the root of its repository. Ask “Read `AGENTS.md`, `spec/`, and `syntax-reference/`. Reproduce the issue with a minimal example and add a regression test in the affected component.” For the CLI test runner, a focused check is `cargo test -p yu-core --features syntax --test cli_test_runner`.

See `/help development` for permissions and Git workers.
