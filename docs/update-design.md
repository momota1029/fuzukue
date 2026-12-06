# 新スタックのファイルベース自動更新設計

本書は実装前の設計である。対象は fuzukue-server、fuzukue-client、toryo、fuzukue-git-watch と、Windows、WSL、macOS、Linux の利用者単位の導入環境。T307 の更新サーバ構想は、完成したビルド成果物を置く配布元と各環境からの pull として扱う。配布元は共有ディレクトリでもファイル取得サービスでもよい。ビルドホストから実行中の利用者環境へコマンドを送らない。

各プロセスは独立して更新する。server の更新で toryo の作業を失わない。旧 [self_update](../crates/secretaire/src/self_update.rs) の drain、投入記録、候補の健康確認という考え方は参考にするが、新スタックに実装済みとはみなさない。Git 統合とリリース公開は別の操作とする。

## 公開物と信頼

チャネルごとの公開点は一つの manifest とし、完成済みの不変 release を指す。

```text
channels/{dogfood,stable}/manifest.json
releases/<release-id>/manifest.json
releases/<release-id>/artifacts/<component>/<os>-<arch>/<archive>
```

release manifest は schema version、単調増加する channel sequence、release ID/version、ビルド元 commit、各 component・OS・architecture の archive の相対パス・サイズ・SHA-256、通信路ごとの protocol version を持つ。channel manifest は release ID、hash、sequence と署名を持つ。WSL は Linux 成果物を使う独立した導入先とする。必要な成果物がない release は公開しない。

ビルドホストは commit を固定してビルド・試験し、一時領域で成果物と manifest を完成させる。検証後に不変 release を置き、最後に channel manifest を原子的に置換する。取得側は信頼済み公開鍵で署名を確認し、sequence の巻き戻し、ID の内容差し替え、hash 不一致を拒否する。パス逸脱や archive 展開先の逸脱も拒否する。hash だけでは配布元を認証できない。

## 検出、切替、復旧

各 OS ユーザーの常駐 supervisor が起動時と定期的に manifest を確認し、必要な成果物をユーザー所有領域に取得・検証する。通知は早期検出の補助とし、poll で取りこぼしを回復する。supervisor 自身も versioned artifact とし、小さな安定 launcher が安全な起動時に切り替える。Windows、WSL、macOS、Linux ともユーザー領域で動かし、管理者権限やシステムサービスを要しない。GUI が閉じても server と toryo は独立して動き、OS 停止中の更新は次の起動時に再開する。

同一ボリュームの `versions/<release-id>/` に展開し、共有ロックと耐障害 journal で二重更新や中断を扱う。実行中ファイルは上書きせず、対象 component が idle になってから launcher が current 参照を原子的に交換する。旧版は健康確認が終わるまで保持する。新規仕事の受付を止めるか永続キューに保留し、実行中の turn、worker、同期、外部操作と結果の記録を終えてから切り替える。未保存編集や送信中操作も保護する。安全な idle が分からない場合は更新を保留し、理由を表示する。待機上限で作業を kill しない。

起動後は期待する release ID、準備完了、必要なローカル接続と protocol を確認する。client は UI 起動完了も確認する。失敗または時間切れなら新規仕事を受ける前に候補を止め、旧参照へ戻し、旧版の健康を確認する。失敗 release は自動再試行から外す。旧版も起動できなければ停止状態と理由を表示する。PID やポートだけでプロセス所有者を推定せず、競合先を強制終了しない。

## protocol 互換性と更新順

隣接する接続ごとに互換性を保証する: toryo↔server、server↔client。各側は相手の直前 protocol version（少なくとも N-1）を受け入れる。したがって隣接 component の protocol 世代差は最大 1 とし、N と N-1 の組は通信できる。これを許容 skew window とする。release 番号の差ではなく、manifest に記録した protocol version で判定する。

通常の適用順は toryo、server、client。切替は component ごとに完了・健康確認してから次へ進め、複数 component の同時切替はしない。更新の合間は新旧が一世代差なので接続を維持できる。client を先に更新した場合も、旧 server が直前 protocol を受け入れる範囲なら通信を継続できる。ただし通常順に戻す。隣接相手との protocol 差が 1 を超える場合は切替を始めない。必要な中間 release を順に適用して一世代ずつ進める。中間版を入手できない、または互換を証明できない場合は現行版を維持し、更新を保留する。

rollback は直前の健康な release に戻す。隣接相手が一世代進んでいても旧版が N-1 を受け入れるため、互換窓内で復帰できる。互換窓を超える組み合わせが判明したら接続・更新を止め、互換する中間版を取得する。破壊的な永続データ移行は自動更新に含めない。旧版復帰で利用者の新しい変更をバックアップから上書きしない。

## オフライン復帰と障害例

オフラインの環境は現行版で動き続け、復帰時に最新 manifest を取得する。protocol 差が一世代以内なら最新候補へ更新できる。複数世代飛ばして差が二以上なら中間 release を順に適用し、各回 idle 切替と健康確認を行う。必要な中間版が配布元にない場合は現行版を保ち、取得可能になるまで保留する。配布側はサポート対象が必要とする中間版を保持する。

- 取得切断、署名・hash 不一致: 候補を破棄し現行版を維持する。
- worker 長時間実行、未保存編集: drain を続け、理由を表示する。
- 切替直後の停電: journal と current を照合し、候補の健康を確認できなければ旧参照へ戻す。
- 起動直後の crash、誤った release ID、port 競合: 候補を隔離して旧版を起動し、競合先を終了せず通知する。
- client 先行更新: 隣接 protocol が一世代差なら許容して後続更新を待つ。差が二以上なら更新を止め、中間版で窓内へ戻す。
- 旧版へ rollback しても隣接相手との差は一世代以内であることを確認する。確認できなければ接続を止め、互換版を待つ。

## 最小の初回スライスと今後の実装

最小の初回スライスは、新版を配置できること、component が idle 時に自分自身を切り替えること、健康確認に失敗したら旧版へ戻すこと。このスライスでまず一 component の取得・切替・復帰を通す。

protocol code には、接続時の version negotiation field と、隣接する old↔new の組み合わせで引き続き通信できるテストを追加する。server/client と toryo/server の両方を対象にする。これらは今後の実装項目であり、本書の変更では実装しない。

## Dogfood と公開

Git の dogfood 統合成功を契機に、ビルドホストが固定 commit の候補を作り検証後に dogfood channel へ公開する。各マシンは通常の取得・検証・drain・復旧を通して購読する。dogfood で健康確認と受入試験を通過した同一 release を再ビルドせず stable に昇格する。失敗候補は stable に出さず、修正版は新しい sequence で公開する。

## 未決事項

- 署名鍵の保管・ローテーションと初回公開鍵の配布方法。
- ビルドホスト、channel manifest の配置・配信手段と、対応 OS・architecture の一覧。
- 健康確認の時間、長期待機の通知間隔、dogfood の受入期間と合格基準。
- 既存 install から supervisor 管理へ移す手順と、既存 kyogo の配布・更新範囲。
