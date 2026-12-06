# fuzukue v2 に向けた環境・プロセス上の教訓

以下は、2026-12-06 に最初の Dogfood 更新を進める中で繰り返し発生した環境およびプロセス上の障害と、v2 に向けた設計ルールの提案である。

1. **作業ディレクトリ名と特殊文字**
   - **症状:** Worker の作業ディレクトリは `~/.local/state/fuzukue/home%momota1029%fuzukue/worker-XXXX` のような名前であり、`%` が linker、`TMPDIR`、Ghostscript の処理を壊した。`latex_book_pdfs_match` は `%` を含むパスの一時ディレクトリでは失敗し、含まない場合は成功した。
   - **原因・証拠:** パス中の `%` が複数のツールや環境変数で異なる意味に解釈された。
   - **提案ルール:** 作業ディレクトリ名には `%` など、解釈の分岐を生む文字を使わない。

2. **参照中の作業領域の prune**
   - **症状:** Worker の作業ツリー `worker-UT3Rq7`、`worker-2mFS9b`、`worker-gfd146` と、`audit-checkpoint.md` が、参照が残っている間に prune された。
   - **原因・証拠:** 実行中または引き継ぎ待ちの job が使う領域を、prune 対象から保護する仕組みがなかった。
   - **提案ルール:** 実行中または引き継ぎ待ちの job が参照する領域は prune から保護する。

3. **Cargo target の共有**
   - **症状:** 共有 Cargo target (`worker-shared`) に不正な `CACHEDIR.TAG` があり、cleanup と build が壊れた。並行 build では `rust-lld` の出力先が見つからない問題も発生した。
   - **原因・証拠:** 複数 job が同じ target とその管理ファイルを共有し、cleanup/build が干渉した。
   - **提案ルール:** Cargo target は job ごとの private なディレクトリに分ける。

4. **Worker から読めない状態ディレクトリ**
   - **症状:** state ディレクトリは Worker の fs ツールから読めず、そこに保存した checkpoint を引き継ぎに使えなかった。
   - **原因・証拠:** checkpoint の保存先が Worker の読み取り可能範囲に含まれていなかった。
   - **提案ルール:** Worker が読み書きできる、job 所有の永続 checkpoint 領域を用意する。

5. **Dispatch と計画の対応付け**
   - **症状:** dispatch 検証は agent と prompt の完全一致で照合し、plan revision や step ID を持たない。dispatch 後、start 前に計画を立て直すと step が拒否される (`planner.rs` の `validate_step`)。queued assignment を編集した場合も start 前に拒否された（`cards/design/dogfood-2026-11-21.md` の Dogfood backlog item 129）。
   - **原因・証拠:** 計画ステップを安定して識別する ID と revision がなく、編集時の扱いも定義されていなかった。
   - **提案ルール:** dispatch に stable step ID と plan revision を含め、dispatch 後の編集時に再検証・更新・拒否のどれを行うか定義する。

6. **共有検証記録の上書き**
   - **症状:** job が共有の検証記録を上書きし、1,034 行が失われた。
   - **原因・証拠:** job ごとの出力先ではなく、複数 job が書き込む共有記録を使っていた。
   - **提案ルール:** 共有記録は append-only とし、各 job はそれぞれ新しいファイルに記録する。

7. **ツール引数と上限の不一致**
   - **症状:** exec の timeout 上限（120000 ms）、`fs_search` の引数名、limit の範囲（1–50）を誤り、Worker のターンを浪費した。
   - **原因・証拠:** 呼び出し側が機械可読な仕様を参照できず、実行前に引数を検証する仕組みもなかった。
   - **提案ルール:** ツール仕様を機械可読にし、呼び出し前に引数と上限を検証する。

8. **広範囲テストの遅さと逐次的な失敗発見**
   - **症状:** workspace 全体のテストには数分かかり、失敗が一度に一つずつ明らかになった。integration の調査は、`%` パスの PDF テスト、未使用 translation key、validator 関連 fixture の3件が続き、約1時間かかった。toryo の mock-process test も一度 flaky になった。
   - **原因・証拠:** 変更範囲に沿った高速テストを先に行って失敗をまとめる手順がなく、既知の環境依存失敗も区別されていなかった。
   - **提案ルール:** 変更範囲に合う高速テストで先に検証し、失敗を集約してから全体 suite を実行する。既知の環境依存失敗を記録する。

## 既知の非回帰

- `latex_book_pdfs_match` は `%` を含むパスで失敗する。
- toryo の mock-process test は一度 flaky になった。
