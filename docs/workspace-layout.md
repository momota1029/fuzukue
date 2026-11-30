# 仕事場の記録の保存先と移行

新しく作成した仕事場では、会話と作業記録を `.fuzukue/` に保存する。`.fuzukue/` 内の会話や作業記録と旧配置の記録用ディレクトリは、仕事場の `.gitignore` で除外される。原稿カードの正本 `.fuzukue/tojihimo/` は Git の管理対象となる。移行済みかどうかは `.fuzukue/layout-version` の `1` で判別する。既存の仕事場の登録やサーバー起動で配置を移行することはない。

| 記録 | 保存先 |
| --- | --- |
| 会話 Markdown、分割セグメント、保存用の隠しディレクトリ、TODO、方針、ツール出力のサイドカー | `.fuzukue/threads/` |
| 仕事場の受信箱、チャットへのファイル添付 | `.fuzukue/inbox/` |
| メールの下書き | `.fuzukue/outbox/` |
| レシピ実行ログ | `.fuzukue/recipe-logs/` |
| 個人用メモとメモ内の添付 | `~/.fuzukue/memos/` |
| 個人の日記の配置 | `~/.fuzukue/diary/` |

資料や整理済みの添付は、仕事場の `references/` や利用者が選んだデッキに保存する。サーバーの状態ディレクトリは時系列ログ、認証、ゴミ箱、既存のアップロード、フォルダー添付の保管に引き続き使う。チャットのファイル添付 ID は、保存先にかかわらず `inbox/YYYY-MM-DD/ファイル名` である。

## 確認してから移行する

書き込みが競合しないよう、適用・切り戻し・バックアップの前にサーバーと仕事場を操作する他のプログラムを停止する。作業済みの対応版のサーバーでも、途中の移行が残る仕事場は開けない。旧サーバーにはこの確認がない。アーカイブの作成には GNU tar が必要。仕事場の外にアーカイブ用の空き容量を確保し、新しい名前を指定する。

```sh
secretaire workspace-layout plan /path/to/workspace
secretaire workspace-layout apply /path/to/workspace /path/to/backups/before-layout.tar
secretaire workspace-layout backup /path/to/workspace /path/to/backups/current-layout.tar
```

`plan` は移動元、移動先、SHA-256、Git が追跡している対象を表示する。適用は元ファイルを複製し、チェックサムを照合し、tar の内容を検証してから元の記録を移す。バックアップには非公開の記録を含むため、アクセス権のある保管先を選ぶ。既存の `.gitignore` にルールを追記する。追跡済みの項目は表示する。適用時に Git のインデックスや履歴を変更する処理はない。移動した追跡済みファイルは作業ツリー上で削除と表示される。

中断した場合は `plan` で保留中の操作を確認し、同じサブコマンド、同じアーカイブ名で再実行する。内容が変わったファイル、同名の移動先、シンボリックリンクや特殊ファイルがある場合は停止する。片方を上書きせずに、元の配置とアーカイブを確認してから競合を解消する。移動は同一ファイルシステム内の名前変更を使う。別マウントが混在する仕事場では移動が停止することがある。

## 配置とバイナリを切り戻す

```sh
secretaire workspace-layout plan /path/to/workspace rollback
secretaire workspace-layout rollback /path/to/workspace /path/to/backups/before-rollback.tar
```

切り戻しは現在の記録を旧配置へ戻す。移行後に追加したファイルも対象になる。退避した旧スナップショットで上書きする必要はない。`segmented-1` に対応しないサーバーへ戻すときは、対応するサーバーで先に [スレッドを結合](thread-split.md) する。サーバー状態を含む復旧のためには、サービスを停止したうえでサーバー状態ディレクトリも別途保管する。

最新のバックアップは、表示された SHA-256 を `sha256sum` で照合し、空の復旧用ディレクトリに `tar -xf` で展開できる。稼働中の保存先に直接展開すると現在の記録との競合が起きる。確認した復旧用のデータを、サーバーを停止してから配置する。

## 個人用メモ

新しいメモはユーザーのホームに保存され、資料庫は仕事場をまたいで個人用メモを検索する。各メモの保存区画に作成元の仕事場のパスを記録する。メモ本体は仕事場の Git で版管理されない。共有したいメモは、資料庫の操作で仕事場のデッキへ移せる。分離された作業役や自動取り込みは、仕事場をまたぐ個人用メモ検索へアクセスできない。

旧来の `memos/<ID>/card.md` 構成は明示的に移行できる。同じ ID のメモが既に移動先にある場合は内容を確認してから対処する。メモ用デッキの設定ファイルと、従来のメモ形式に該当しないファイルは残る。

```sh
secretaire workspace-layout memo-plan /path/to/workspace
secretaire workspace-layout memo-apply /path/to/workspace /path/to/backups/before-memos.tar
secretaire workspace-layout memo-backup /path/to/workspace /path/to/backups/all-home-memos.tar
```

`memo-backup` は全仕事場のホームメモをまとめて保管する。切り戻す場合は対象の仕事場ごとに `memo-plan /path/to/workspace rollback` で確認し、`memo-rollback /path/to/workspace /path/to/backups/before-memo-rollback.tar` を実行する。移行後に作ったメモも、作成元の仕事場へ戻る。日記と既存の `~/diary` は、仕事場とメモの移行・バックアップ・切り戻しの対象外である。
