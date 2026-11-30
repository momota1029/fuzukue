# ワークスペースをまたぐ原稿エディターの計測

secretaire は標準出力に `workspace_switch` ターゲットの計測を出す。Linux のユーザーサービスでは、実際に起動しているユニットのログから抽出する。

```sh
journalctl --user -u fuzukue.service --since '10 minutes ago' -o short-precise | rg workspace_switch
```

配布版ユーザーサービスのユニット名は `fuzukue-release.service`。手動起動では端末の出力、macOS の配布版では `~/Library/Logs/fuzukue/secretaire.log` を参照する。

デスクトップは `FUZUKUE_WORKSPACE_SWITCH_TIMING` にログの絶対パスを指定して起動する。例えば Windows の PowerShell では、起動済みのクライアントを終了してから次のように起動する。

```powershell
$env:FUZUKUE_WORKSPACE_SWITCH_TIMING = Join-Path $env:TEMP 'fuzukue-workspace-switch.log'
& 'C:\path\to\fuzukue.exe'
```

値が `1` の場合は標準エラーに出す。クライアントの `t_us` はプロセス内の最初の記録からの経過時間で、`workspace_switch_requested` から始まる UI の段階には切り替え開始からの `elapsed_us` も付く。サーバーの各段階の `elapsed_us` はその処理の経過時間。TeX と source cards は同じ接続のクライアント・サーバー間で `request` を照合できる。

- `workspace_load` の `cached` と `hub_journal_replay`、`thread_index_load`、`watchers_start` で、サーバー内の初回ロードと再訪を見分ける。
- `hub_subscribe`、`deck_artifact_scan`、`initial_transcripts_sent`、`reader_ready` とクライアントの `thread_sync_applied` で購読再開を追う。
- `history_snapshot`、`git_lock`、`git_status`、`deck_summaries_http` と原稿側の段階の時刻を比べる。`slow_reader_request` には、同じ接続で後続の要求を 100 ms 以上待たせた処理の種類が出る。
- `tex_root_detection`、`tojihimo_map_lock`、`tojihimo_scan`、`source_cards_open_to_snapshot` と `wire_encode` で最初の本文が送られるまでを追う。
- `source_cards_received` と `source_card_prepare`、`first_source_card_layout` で受信、本文変換、最初の本文の配置を見分ける。ソース本文の HTTP 取得と準備は `source_http_and_prepare`、PDF の HTTP 取得は `pdf_http` に出る。

このターゲットには定型の段階名と数値だけを記録する。共有時は `workspace_switch` の行を抽出する。
