# 新スタックのファイルベース自動更新設計

本書は実装前の設計である。対象は fuzukue-server、fuzukue-client、toryo、fuzukue-git-watch と、Windows、WSL、Linux、将来の macOS の利用者単位の導入環境。T307 の更新サーバ構想は、完成済み成果物の配布と各環境からの pull として扱う。ビルドホストから利用者環境へ実行命令を送らない。Git 統合と release 公開は別操作である。

各プロセスは独立して更新し、server の更新で toryo の作業を失わない。旧 [self_update](../crates/secretaire/src/self_update.rs) の drain と投入記録は参考にするが、新スタックに実装済みとはみなさない。中心となる保証は、人が簡単に直前版へ戻せることである。

## ビルドと配布の推奨案

固定 commit から OS ごとにネイティブ環境でビルド・試験する。Windows x64 は手元の Windows、Linux/WSL x64 は手元の Linux または WSL で作る。WSL は Linux 成果物を使う別の導入先である。将来の macOS arm64 は手元の Apple Silicon Mac 上で作り、試験する。クロスビルドは補助には使えるが、GUI、ネイティブ依存や実行時の動作を対象 OS で確かめる必要があるため、唯一の公開経路にはしない。該当機がない、停止中、またはビルドに失敗した場合はその対象を完成扱いにしない。

推奨する正本は、ビルド成果物を集約するマシン上のユーザー所有ディレクトリであり、そこから fuzukue-server が既存の認証済み接続を通じて読み取り配信する。各 OS のビルド結果を固定 commit と対象情報付きで集約し、公開担当が検証してから server の配布領域に置く。ビルドホストのローカルディレクトリだけでは他機から到達できず、共有同期フォルダだけでは未同期・部分同期を公開完了と誤認しやすい。同期フォルダは集約の運搬手段に限り、server に完成物が揃ってから公開する。server が停止中や接続不能なら各機は現行版で動き、復帰時に再取得する。配布機そのものの更新・復旧にも、ローカルに保持した launcher と旧版を使い、配信の可用性に依存しない。

チャネルの公開点は一つの manifest とし、完成済みの不変 release を指す。

```text
channels/{dogfood,stable}/manifest.json
releases/<release-id>/manifest.json
releases/<release-id>/artifacts/<component>/<os>-<arch>/<archive>
```

release manifest は schema version、release ID/version、ビルド元 commit、各 component・OS・architecture の archive の相対パス・サイズ・SHA-256、通信路ごとの protocol version を持つ。channel manifest は release ID、release manifest の hash、単調増加する channel sequence と署名を持つ。対象ごとの entry を同じ形式にするため、後から macOS arm64 を追加しても形式は変えない。公開対象の component と platform の組は release ごとに明示し、現在の必須対象である Windows x64 と Linux x64 の必要な成果物が揃うまでは channel を進めない。未対応の組は適用せず理由を示す。

各ビルドは一時領域で完成させ、集約後に対象・commit・サイズ・hash を検証する。配布側は不変 release を先に置き、最後に channel manifest を原子的に置換する。取得側は署名、release manifest の hash、正確な component・OS・architecture、archive のサイズと hash を検証し、パスや展開先の逸脱、同一 ID の内容差し替え、channel sequence の巻き戻しを拒否する。hash だけでは配布元を認証できない。各機は自分に必要な archive のみ接続経由で取得してローカルに展開する。

署名用秘密鍵はビルドマシンのユーザー保護領域で生成・保管し、リポジトリには置かない。初回手動導入時に信頼する公開鍵を updater に組み込む。鍵の更新は旧鍵と新鍵の両方で署名した release により新公開鍵を導入する。秘密鍵喪失時など通常の二重署名ができない場合は、自動的に別鍵を信頼せず、本人が信頼経路を使って手動で再導入する。

Windows と WSL は互いの実行ファイルや権限を共有せず、それぞれのユーザー領域に取得・展開する。Windows は Windows 側のユーザー所有ローカル領域、WSL は Linux 側のユーザー所有 filesystem を使い、OS 境界を越えたパス変換、実行権限、ロックや原子的 rename に依存しない。配布接続で bytes を渡し、各側で検証する。ビルドや導入に必要なツールは各環境に事前に用意するが、インストール済み Dogfood の実行・更新・復帰は管理者権限や昇格を要しない。

## 切替と人による復帰

各 OS ユーザーの supervisor が起動時と定期的に manifest を確認する。通知は早期検出の補助とし、poll で取りこぼしを回復する。supervisor 自身も versioned artifact とし、ユーザー領域の小さな安定 launcher が切り替える。GUI が閉じても server と toryo は独立して動き、OS 停止中の更新は次回起動時に再開する。

同一ローカル filesystem の `versions/<release-id>/` に並べて展開し、共有ロックと耐障害 journal で二重更新や中断を扱う。実行中ファイルは上書きせず、対象 component が idle になってから launcher が current 参照を原子的に交換する。新規仕事を止めるか永続キューに保留し、実行中の turn、worker、同期、外部操作と結果の記録を終えてから切り替える。未保存編集や送信中操作も保護する。安全な idle が分からない場合は理由を表示して保留し、待機上限で作業を kill しない。

各 component は現在版と直前版を並存させ、次の版への切替が完了して直前版が入れ替わるまで旧版を削除しない。全体復帰用に、更新前の各 component の版の組を journal に記録し、その組を構成する版も保持する。手動復帰後は復帰先を current とし、再更新によって新しい直前版が確定するまで復帰前の版も保持する。通常は component ごとに二版と全体復帰用の組で済むが、参照が重ならなければ二版を超える。未参照の古い版と検証済み archive のキャッシュは切替完了後に削除できる。空き容量不足なら保持対象を削らず更新を保留する。配布側は公開中 release に加え、サポート対象の環境が protocol の段階移行に必要とする中間 release を保持し、不要と確認できたものだけ削除する。

利用者には client 上に現在版・直前版・保留理由と「この component を戻す」「全体を戻す」を表示する。対応する一コマンドの操作として、例えば `fuzukue-update revert <component>` と `fuzukue-update revert --all` を用意し、使い方を導入手順に記す。全体復帰は記録した更新前の組へ互換性を確認しながら安全な順に戻す。どちらも同じ drain と journal を使い、途中で中断しても再開できる。client や server が起動しなくてもローカル launcher のコマンドで復帰できる。実行先の各マシンで操作し、別機の状態も含む全体復帰は対象機ごとに指示・進捗を表示し、オフライン機は復帰後に適用する。復帰を自動更新が直ちに上書きしないよう、その release の再適用は利用者が再開するまで保留する。

便宜上の最小限の安全網として、新版が起動して期待する version hello を完了できなければ旧参照に戻す。これは機能の健全性や利用者の受入を判定する基準ではない。起動後に問題が見つかっても人が上記操作で戻せる。起動失敗 release は自動再試行から外し、旧版も起動できなければ停止状態と理由を表示する。PID やポートだけで所有者を推定せず、競合先を強制終了しない。

永続状態は旧版が読めるよう保ち、破壊的な移行を行わない。復帰時にバックアップで新しい利用者変更を上書きしない。既存 Dogfood は現在の状態を保持したまま、updater 部分を一度だけ手動で導入し、現行版を初期 current として登録する。以後の更新と復帰を supervisor 管理に移す。

## protocol 互換性と更新順

隣接する toryo↔server、server↔client は各側が相手の直前 protocol version（少なくとも N-1）を受け入れる。隣接 component の許容差は protocol 世代で最大 1 とし、release 番号ではなく manifest の protocol version で判定する。

通常の適用順は toryo、server、client とし、component ごとに切り替える。隣接相手との差が 1 を超える場合は始めず、必要な中間 release を順に適用する。中間版がない、または互換を証明できない場合は現行版を維持する。単一 component の復帰も隣接相手との互換を確認し、差が窓を超える場合は安全に接続を止め、全体復帰または互換する中間版を案内する。全体復帰は記録した組を目標に依存関係を確認し、途中の組も互換となる順に実行する。順序を安全に決められなければ停止し理由を示す。配布 manifest の sequence は復帰で巻き戻さず、ローカルの保持済み版を明示的に選ぶ。

## 障害例と公開

- 一週間オフラインの laptop は現行版のまま動き、復帰後に署名済み manifest を取得する。protocol 差が大きければ保持された中間版を順に適用し、足りなければ現行版で保留する。
- Windows は完成したが Linux 成果物がない場合、必須対象が揃うまで channel を進めず、両環境とも現行版を維持する。
- Windows 用 archive を WSL が受け取った場合、対象の不一致で展開・実行前に拒否する。署名や hash が正しくても同様である。
- 取得切断、署名・hash 不一致、容量不足は更新を保留し現行版を維持する。切替中の停電は journal を照合して安全に復旧する。起動または version hello の失敗は旧版へ戻す。

Git の dogfood 統合成功を契機に固定 commit の候補を作り、必要対象を揃えて dogfood channel に公開する。人が確認した同一 release を再ビルドせず stable に昇格する。問題のある候補は stable に出さず、修正版を新しい sequence で公開する。protocol の接続時 negotiation と隣接 old↔new の通信テストは今後実装する。

最初の実装スライスは一 component の取得、idle 切替、手動一コマンド復帰と、起動・version hello 失敗時の復帰を通す。その後に全体復帰と複数マシンの進捗表示を加える。いずれも本書では未実装である。

## 未決事項

- version hello の具体的な timeout、長期待機の通知間隔と client の詳細表示。
- 初回導入手順、鍵の保護方法の OS 別詳細と、鍵喪失時の本人確認手順。
- 対象ごとの component 一覧、配布領域の具体的な容量・中間 release のサポート期限、既存 kyogo の配布・更新範囲。
- 複数マシンの全体復帰を依頼・再開する UI と、protocol 互換を満たす切替順の具体的な算出方法。

## ファイルチャネルの初期実装

`toryo update` は利用者領域の bootstrap と、Windows x64・WSL/Linux x64 のネイティブ成果物を使う。bootstrap は各 OS で一度配置する。配布元はディレクトリまたは同じファイル構成を読み取り専用で返す HTTP(S) URL。Windows と WSL はそれぞれネイティブ領域へ取得し、共有フォルダを実行ファイルの置き場にしない。

1. `scripts/build-update-linux.sh REPOSITORY SHA BUILD_ROOT TORYO` と `scripts/build-update-windows.ps1 -Repository REPOSITORY -Revision SHA -BuildRoot BUILD_ROOT -Toryo TORYO` を各 OS で実行する。両方が同じローカル `main` の first-parent 上の commit を指すようにする。各成果物は Cargo の release プロファイルでビルドする。Windows client の HLSL は SDK でコンパイルして組み込む。
2. 公開機で一度だけ `toryo update keygen PRIVATE PUBLIC` を実行し、鍵をリポジトリや配布領域の外に保管する。各 OS の package を公開機に集約し、`toryo update publish REPOSITORY FEED LINUX_PACKAGE WINDOWS_PACKAGE dogfood SEQUENCE PRIVATE` を実行する。公開時に commit と必須の成果物を照合し、release を配置してから署名済み channel manifest を置換する。
3. 初回導入時に信頼経路で受け取った公開鍵を使い、各 OS で `toryo update init INSTALL FEED PUBLIC dogfood` を実行する。Dogfood では Windows の root・WSL の state ディレクトリそれぞれに `update-install` を置き、各 OS の bootstrap を `update-bootstrap/toryo.exe` または `update-bootstrap/toryo` に置く。既存の作業状態は従来のディレクトリに残す。
4. `dogfood-windows.ps1 -Action Update` または次回起動前の自動確認が、まず WSL の Toryo、次に Windows の Toryo を呼ぶ。既定の配布元は各 OS 内の `update-feed`。同じ HTTP(S) 配布元を使う場合は Windows 側で `FUZUKUE_DOGFOOD_FEED` に URL を渡す。実行中は起動側の共有ロックが更新を保留し、更新のためにプロセスを終了させない。
5. Dogfood では停止中に `dogfood-windows.ps1 -Action Revert` を実行すると、Windows、WSL の順に直前の組へ戻る。更新・復帰とも OS 間で Toryo と server の protocol window を照合してから切り替える。単独導入では `toryo update revert INSTALL` を使う。復帰前の版も保持する。同じ公開 revision は再適用せず、新しい revision で更新を再開する。取得・検証に失敗した一時ディレクトリは `INSTALL/inbox` に残る。成功時は一時ディレクトリが versioned install に移動する。

通常の適用順は Toryo、server、client。適用の途中で中断した場合は journal を使って次回の適用または復帰から再開する。protocol version 2 の hello で `update_status` を選んだ接続は、`{"op":"update_status"}` で server と同じ OS の適用状態を取得できる。OS ごとの状態は `toryo update status INSTALL` でも読める。起動確認による自動復帰や機能の健全性による自動復帰は行わない。

supervisor が停止し、管理下のプロセスが共有ロックを解放した間を idle とする。管理対象の Windows Dogfood では、supervisor が起動したクライアントのウィンドウを閉じると、サーバーが受理済みのターンと作業を終えて停止し、Windows と WSL の Toryo も実行中のジョブ、統合、push の終了を待って停止する。この停止に時間制限はない。次回の起動前にチャネルを確認して更新を適用する。クライアントを所有しない `-NoClient` 起動や、idle 停止に対応する前の版に戻した環境では、従来の `Stop` 操作を使う。

別プロファイルでデスクトップを検証する場合、クライアントに絶対パスの `FUZUKUE_CLIENT_STATE_DIR` を渡す。このパスを文書ルート設定とクライアントの永続状態、会話リプレイの保存先に使う。

起動中の component を個別に差し替える機能、配布サーバへの組み込み、鍵のローテーション、macOS 用ビルドは後続の対象とする。
