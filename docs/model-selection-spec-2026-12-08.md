# モデル選択仕様（2026-12-08）

## 決定された仕様

1. There are 5 roles: 応対役 (front desk), 軽い作業 (light work), 重い作業 (heavy work), 相談役 (consult), 大量の作業 (bulk work).
2. GLOBAL settings: reached from the app's Settings. For each role there are two pulldowns (`<select>`-like): one for the model, one for the effort. These are the defaults.
3. PER-CHAT settings: the chat's settings pane, opened from the pane, NOT from the chat body. For each role, the user picks "デフォルト" (follow global) or "上書き" (override). Override reveals that role's model and effort pulldowns.
4. Changes apply automatically from the next chat turn or next job. Work already running is not switched.
5. NOTHING about models is shown in the chat view itself: no header selector, no chips.

Keep per-conversation overrides in the server; map the existing per-conversation storage onto this role-based shape.

## 実装方針

- アプリの「設定」で役割ごとの既定値を編集する。チャットの「チャット設定」は右ペインから開く。モデルと推論の強さはプルダウンで選び、チャット本文にはモデル情報を表示しない。
- グローバル設定と会話単位の上書きをサーバーで管理する。設定は変更ごとに保存する。上書きに切り替えた時点では、その役割の既定値を使う。
- ターンやジョブの開始時に設定を解決する。実行中に選択が変わっても、開始済みの処理には影響しない。Codex のモデルまたは推論強度が変わった場合は、履歴を引き継いで新しいセッションを開始する。Claude には次のターンから新しいモデルと推論強度を渡す。
- 選択肢は Codex と Claude の CLI から取得する。モデルを変更したときは、変更先でも利用できる推論強度を引き継ぐ。利用できない場合は CLI の既定値に戻す。

## Fast とモデルの自動選択

全体設定とチャット設定の 5 役で、モデルと推論強度に加えて Fast を選べる。チャットの「継承」は 3 項目をまとめて全体設定に戻す。初期値と旧版の保存値は「使わない」。Fast は通常より多くの利用枠を消費する。

- 「使わない」は通常速度。Codex には `default` を指定する。
- 「使う」は Codex のモデル一覧に `priority` がある場合だけ選べる。作業役は実行先の Toryo でも対応を確認する。開始・再開時に優先処理の確認が取れなければ、入力を送る前に停止する。
- 「おまかせ」はモデルで「Codex · 自動選択」を選んだ場合に使える。ユーザーの今回の依頼に「至急」「ASAP」などの明示的な急ぎの表現がある場合だけ Fast を検討する。節約の指定、急ぎの否定、残り枠が 20% 未満のとき、対応モデルがないときは通常速度にする。履歴や作業報告、外部イベントは急ぎの判定に使わない。

自動選択は指定の推論強度と今回の速度を使える Codex モデルから選ぶ。切り替え前の Codex モデルを優先し、該当しなければ一覧順に選ぶ。自動選択から固定モデルへ変更すると「おまかせ」は「使わない」に戻る。Claude では Fast を利用できない。

`role_model_fast` 対応の接続で選択欄を表示する。選択値に `automatic` と `fast`（`off`、`on`、`auto`）を追加し、従来の `model` は具体的なモデル ID のまま保存する。モデルの `supports_fast` が未指定なら非対応として扱う。応対役の `last_used` は実際に確認したモデルと速度を示す。

## モデル一覧の段階的な取得

`role_model_stream` を合意した接続では `stream_role_model_settings` に対して保存済みの全体設定と会話の上書きを先に返す。両 CLI のキャッシュが有効なら `catalog` も含めて完了する。`catalog` が null なら `role_model_catalog` が取得完了順に各 CLI から 1 回ずつ続く。取得失敗や未ログインの場合は対応する一覧を空にする。後続の一覧は表示中の設定値や、その間に保存した変更を上書きしない。旧版は `get_role_model_settings` の単一応答を使う。

単体の所要時間と再取得回数は `python3 crates/fuzukue-server/tests/model_latency.py target/debug/fuzukue-server` で測定する。`--installed` を付けるとインストール済み CLI に一覧を問い合わせる。どちらも会話ターンを開始しない。

## 推測

- 既存の会話単位のモデル選択は「応対役」の上書きとして引き継ぐ。他の役割は既定値を継承する。
- グローバル設定の初期値には既存の応対役・相談役の設定を使う。作業用の 3 役には既定の作業環境のモデルと推論強度を使い、既定の作業環境がない場合は応対役の初期値を使う。役割の導入前に保存されたジョブでは、該当する設定が追加されるまで既存のジョブまたは作業環境の設定を使う。
- 委譲時に応対役が作業の性質に応じて「軽い作業」「重い作業」「大量の作業」を選ぶ。指定がない場合は「軽い作業」とする。
- 文書編集案の作成では、既存の相談用モデルの指定を「相談役」の設定として引き継ぐ。

## 画面

- [全体設定](model-selection-global-2026-12-08.png)
- [チャット設定](model-selection-chat-2026-12-08.png)
