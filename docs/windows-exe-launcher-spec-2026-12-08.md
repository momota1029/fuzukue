# Windows EXE 起動・更新への移行仕様（2026-12-08）

## 目的と決定

オーナー決定: Windows dogfood の通常起動、「再起動して更新」、復旧、初回導入をリリース済み EXE で行い、実行時 PowerShell とコンソールのちらつきをなくす。WSL の Linux 成果物と OS 機能は必要であり、「EXE」は Windows の配布・操作を指す。将来の ZnO は client-only とし、server、Toryo、WSL を置かない。remote の認証と接続先は [remote-client 仕様](remote-client-spec-2026-12-08.md) に従う。

2026-12-08 の追加決定: 独立した Rust supervisor は作らない。Windows と WSL の Toryo、routes、listener、ready、drain、更新の通常管理は `fuzukue-server` が所有する。Start Menu の shortcut の target は `fuzukue-client.exe` とし、client は local 設定で正しい server がなければ起動し、ZnO では remote に接続する。server 停止中の切替、起動確認と復旧のみを小さい updater が担う。本書は移行先の仕様であり実装済みの宣言ではない。

既存の署名済み feed、公開鍵、state、旧 slot、設定、会話・添付、workspace と承認を保持する。秘密鍵・資格情報を再生成、配布、移動、ログ出力しない。既存の未認証 tailnet listener を ZnO に使わない。バージョン間互換と復旧を検証する前に旧経路を廃止しない。

## 現行 main と実機の根拠

対象 main は `b05b6bd81869c791e4026f34215921c2fa6f1e19`。既存 [GUI launcher](../crates/toryo-core/src/bin/fuzukue-launcher.rs) は Windows GUI subsystem で `CREATE_NO_WINDOW` を付けて managed `toryo.exe update start-windows` をログ付き起動するが、引数には `managed-dogfood-windows.ps1` があり、self-update shortcut の入口でもない。転用できる起動とログの実例であって完成した script-free launcher ではない。

[update start-windows](../crates/toryo-core/src/update_channel/install.rs) は `windows-launcher.lock` の非ブロッキング排他、current server version 内の script の選択と旧 script fallback、隠し PowerShell 起動、exit 75 での再選択をネイティブに行う。worker 管理そのものは PowerShell に委譲し、単独で新設計を満たさない。既存 update 実装は署名 channel、artifact、protocol、installation lock、journal、current／previous、held を扱う。流用時も停止と lease の契約を守る。

読み取り専用で確認した `C:\\Users\\momot\\AppData\\Local\\Fuzukue-SelfUpdate\\update-install\\state.json` は schema 1、dogfood sequence 6、current revision `e260c3b4a20de5ef7080d0aec1a93fae59006520`、previous `091c9d1d5c3227951d7034c5fcb9ef10d0a2e8d5`、各 role の protocol current 3／min 1／max 3、transaction・held・failure は null。両 version directory と installation lock が存在する。これは確認時点の観測で、切替時には必ず再読込する。実機 feed、プロセスや設定の現状を推測して変更しない。

## 目標構成と起動

1. shortcut は選択済み version 内の `fuzukue-client.exe` を直接指す。client は local／remote を明示設定し、local では root と所有者を検証した endpoint に接続、存在しなければユーザー単位の起動 lock を取り、正規の current server を `CREATE_NO_WINDOW` で起動する。lock 後に再確認し、別 root や不明な port owner を再利用しない。server ready と revision を照合し、失敗は GUI とログに出す。remote 選択時は local server を起動しない。
2. `fuzukue-server.exe` は設定と既存 lock を検証し、native Toryo と `wsl.exe --exec` による Linux Toryo を隠し起動する。endpoint、owner、run ID と workspace を確認し、構造化 routes を生成する。loopback と、明示有効かつ認証条件を満たす tailnet listener を設定し ready を公開する。process tree を追跡し、通常終了は drain、明示 force-stop は残存子まで停止し未完了を記録する。Tailscale 不在、WSL 不在、port 競合、workspace／isolation 承認不足は明示的に失敗する。
3. 更新指示時、server は署名済み channel と manifest、platform、サイズ、hash、sequence、protocol を検証して immutable staging に配置し、両 host の idle／drain と compatibility を確認する。選択 sequence・digest、各側の前後 version、restart nonce を durable journal に固定してから、小さな updater を起動し server と必要な子を停止する。更新後の server は該当 nonce、revision、両 worker と接続の ready を返す。
4. updater は正しい installation と journal の lock／lease を取り、対象 process の終了を待って再検証し、`state.json` の current／previous を journal に従って切り替える。新 server を隠し起動し期限内に一致する ready を確認して確定する。起動・ready 失敗や中断では journal を再開または前版に戻し、旧 server の ready を試し、結果を client に通知する。両版失敗はループせず明示的復旧エラーとログを残す。既存データは削除しない。

shortcut の直接 target と実行中 EXE の置換を両立するため、client と server は version directory に不変配置する。updater は client 終了・lock 解放後、新 client の実在と署名済み hash を確認して一時 .lnk を Windows shell API で作り、同じ directory 内で置換する。state、shortcut、起動確認の進捗を journal に記し、中断時に再実行する。新 client と server の確認が終わるまで旧 client と旧 shortcut の復元情報を保持する。旧 client が起動中で更新を妨げる場合は停止待ち・明示的再試行とし、実行中 EXE を上書きしない。shortcut 作成失敗では旧 target のまま戻す。第三者が変更した shortcut は上書きせず報告する。

## 小さい updater と信頼の境界

updater は `toryo-core` の既存 update 機能を共通ライブラリとして利用し、別 supervisor や通常時常駐 process にしない。含めるものは引数と root／journal の検証、署名・hash の最終検証、lock／lease と process 終了待ち、schema 1 の journal／current／previous／held 操作、atomic durable write、必要な WSL 側の切替コマンド呼出、shortcut の安全な切替、server の隠し起動と nonce 付き ready timeout、rollback と診断のみ。worker routes、listener、workspace 登録、UI、feed 選択や通常の download／stage は server に置く。最小の安定した versioned updater protocol を定義し、広い後方互換を維持する。頻繁な機能追加を避け、署名検証・state 形式の修正や脆弱性対応時にのみ更新する。

安定パスの実行中 shim を上書きしない。updater 自体も署名済み version directory に不変配置し、server は検証済み current updater を起動する。新 updater の選択と起動不能時の復旧は後述の handoff に従う。以前の updater と client shortcut は定めた復旧可能期間保持する。初期段階の旧 PowerShell shortcut は所有者が明示的に復旧に選べるよう保全するが、最終製品の通常・復旧経路には使わない。OS sharing violation や antivirus による置換失敗は切替未完了として再試行可能にする。

既存 install では既設 `trusted-public-key` が信頼 anchor。署名済み manifest に束縛された updater と各 artifact の hash を使用し、同じ feed から得た鍵を信頼の根拠にしない。鍵 rotation は旧鍵で新鍵と有効化 sequence を署名した移行 record と二重鍵期間を要し、失効時の独立した再登録経路を用意する。侵害済み旧鍵だけによる rotation は認めない。移行 record、二重鍵期間、失効と独立再登録は後述の決定に従う。旧実装はこの record を理解しないため、対応版の配備前に鍵を切り替えない。

## 初回の信頼と freshness

通常の fresh install では installer に Ed25519 公開鍵 fingerprint と channel を表示する。利用者は、HNO3 の settings／CLI など既に信頼している machine に表示された fingerprint と channel を目視で比較する。一致した場合に限りその鍵を trust として pin し、不一致なら停止する。期限や bootstrap record は設けず、fresh install 用の新しい署名 metadata schema も追加しない。EXE 自身の表示だけでは EXE の真正性を証明できない。HNO3→ZnO の tailnet 配送による初回導入は例外とし、相互に認証した Tailscale node identity を信頼の起点として EXE、更新署名公開鍵／channel pin、server TLS pin、ZnO 専用秘密鍵を一体で配送し、fingerprint の目視比較は行わない。手順と初回起動の前提は [remote-client 仕様](remote-client-spec-2026-12-08.md) §4 に従う。現行 remote-client archive がこの手順を満たすとは仮定しない。

## WSL 成果物と Linux 操作

署名済み release manifest に Windows と同一 revision／sequence の Linux x64 Toryo と必要な `toryo-server` を既存 role／platform artifact として含める。Windows server は signed manifest と hash を検証して staging し、検証済み Windows 側パスを `wsl.exe --exec` で distro に渡す。WSL には既存の検証済み Linux Toryo を使い、Linux 側でも同一 manifest・鍵・hash・期待 sequence を検証して Linux filesystem の一時 directory にコピー、fsync／rename で配置する。初回は fresh install の fingerprint／channel 照合後、Linux filesystem の私有 directory にコピーし、信頼済み distro の検証手段で hash を確認してから初めて Linux executable を起動する。実行可能な mount や distro／architecture が前提を満たさなければ明示的に止める。bash、curl、cargo、checkout や未検証のネットワーク取得に依存しない。Windows 側の検証だけで信頼できない共有パスの差し替えを見逃さず、Linux 側で使用直前にも検証する。

[dogfood-wsl.sh](../scripts/dogfood-wsl.sh) の移行先は Linux Toryo の明示的サブコマンド（以下は新設予定）:
- `dogfood start`: feed 解決、state／workspace と checkout 検査、lock、owner／socket 起動、workspace 登録、project test、routes と run ID 付き ready。
- `dogfood stop`／`drain`: marker 互換、処理完了待ちと停止。必要な force は明示操作。
- `dogfood promote`: workspace と policy を維持した job 昇格。
- `dogfood update`／`revert`: 既存 update API、期待 sequence、protocol と journal による切替・復旧。
- `dogfood status`／`protocol`／`idle`／`resolve-feed`: 既存出力と終了コードの互換を定義し、server から直接実行。
[setup-self-update-wsl.sh](../scripts/setup-self-update-wsl.sh) の enrollment と原子的設定生成は Linux Toryo に移す。source build、署名鍵生成、release 作成は開発者の明示的操作として残し、製品 runtime に含めない。snapshot の SQLite backup／integrity と旧データ保全は移行機能に残す。移行中のみ旧 bash adapter を使える。

## 状態、復旧、再試行

schema 1 の `sequence` は実行中 version 番号ではなく、受理した channel の高水位。前版に戻しても下げず、`channel_revision`／`channel_digest` を保ち、失敗した revision を `held` に記録する。例えば sequence 7 が失敗した場合、current を sequence 6 の実体に戻しても高水位は 7、held は 7 の revision。同一 sequence の自動再適用はしない。明示的 restart 指定での同一 revision 再試行は、内容 digest 不変のままより高い署名済み sequence に再公開された場合に限る。通常の自動適用は held revision を飛ばし、新しい revision を検査する。現行 `check` と `apply` の差異を維持し、同一 sequence の revision／digest 変更、sequence の巻戻しを拒否する。

Windows と WSL の journal に同じ transaction ID、期待 sequence、前後 revision／digest、各段階と ready nonce を保存し、片側成功・停電時は lock 下で両側を照合して互換な前版への復旧または同じ transaction の再開を行う。二重更新・古い ready・片側だけの成功を確定しない。互換な旧両側が使えなければ自動再試行せず診断と手動復旧に移る。旧 schema で表せない追加 journal は別ファイルとし、schema 1 の state を旧 updater が読める期間は保つ。書込み順序、回復の判断、旧版との隔離は後述の契約とし、fixture と強制中断試験で実装を検証する。

## 既存処理の移行先

| 現行の責務・根拠 | 移行先 |
|---|---|
| [start-self-update-windows.ps1](../scripts/start-self-update-windows.ps1): root／session lock、bootstrap、子環境、起動と cleanup | client の local 起動と server の lock・環境・cleanup。移行専用 bootstrap は導入機能。 |
| [dogfood-windows.ps1](../scripts/dogfood-windows.ps1): mode／設定検証、worker 起動、workspace 登録・promote、WSL 引数、routes、listener、ready、drain／force、Update／Revert | `fuzukue-server` の orchestration。署名検証・protocol・journal は既存 `toryo-core` update をライブラリとして再利用し、停止中の切替だけ updater。isolation と承認を拡大しない。 |
| [install-self-update-windows.ps1](../scripts/install-self-update-windows.ps1): 既存データ snapshot、署名 install、設定と shortcut | first-run／移行機能。旧 DB、WAL、添付を保全し lock、SQLite backup と検査、staging、原子的配置。shortcut は検証後に client へ。 |
| [install-managed-windows.ps1](../scripts/install-managed-windows.ps1)、[start-dogfood-windows.ps1](../scripts/start-dogfood-windows.ps1) | client の起動と移行機能。既存の別 root を識別し、Startup の既存 opt-in を勝手に変更しない。 |
| [remote-operation/install-autostart.ps1](../scripts/remote-operation/install-autostart.ps1)、Start／Stop cmd | host の明示的 autostart 設定と server 操作。ZnO と区別する。 |
| [build-update-windows.ps1](../scripts/build-update-windows.ps1)、[build-dogfood-windows.ps1](../scripts/build-dogfood-windows.ps1) | 開発者用 release build／package。旧 updater が必要とする script と既存 role を移行期間保持し、新 updater と Linux artifact を署名対象に追加する。 |
| client の更新操作と remote | client は指示・進捗・復旧表示、server は検証／stage／drain／再起動要求。ZnO は client 自身の helper mode で client-only 更新し、別 server／Toryo を要求しない。 |

## sequence 6 からの具体的な移行

1. 現状を変更せず、署名済み feed と現在の sequence、Windows／WSL state、稼働／lease、既存 shortcut の target と root、同じ署名鍵の継続性、両側の protocol を移行実行直前に再検証する。既存 transaction があれば現行手順で終了・復旧してから始める。データ・鍵・設定・旧 slot はそのまま保持する。
2. 次の署名済み release は sequence 6 より大きい未使用 sequence（通常 7、公開直前に再確認）と新 revision を使う。旧 updater が理解する既存 manifest schema、toryo／server／client の全 role・platform、現行 PowerShell fallback と必要 scripts を保持する。互換 fixture で旧 updater が選択・検証・適用・revert できることを確認する。新 updater や Linux artifact を追加する方法は旧 parser と installer の実際の許容範囲をテストして選ぶ。現行 `signed_update.rs` は `artifacts` に追加ファイルを許さず、`windows_enrollment` は server／windows-x64 の `fuzukue-launcher.exe` と `fuzukue.ico` のみ許可する。feed server も同じ名前を制限し、既存 version への追加もこの許可名だけである。したがって stage 1 は既存 role と scripts に加え、この既存 enrollment 名の GUI EXE と icon を署名済み manifest に載せる具体案を採る（未完成 updater として起動経路には使わない）。別名 updater はそのまま旧 feed を通らない。stage 1 branch の具体案は、既存 launcher の PE overlay に別 build の updater PE と長さ・magic を格納する方式で、署名済み manifest は carrier 全体の hash を束縛する。stage 1 は抽出せず probe のみ。stage 2 は carrier 全体を署名・hash 検証した後に payload を抽出し、不変の version directory に配置する。これは新しい feed path や旧 parser の変更を必要としない。別の配信方法を採る場合は parser／feed の移行を先に実証する。配置・hash 検証の実証前には配信しない。stage 1 の release は新経路を既定にしない。
3. 旧 shortcut／旧 updater でこの release を適用し、Windows と WSL の state と ready を確認する。sequence 6 の slot と旧 shortcut を保持する。stage 2 の署名済み release で server 内 orchestration と小さい updater を追加し、旧 script の制御経路を残したまま isolated install で opt-in 検証する。versioned server と updater の契約が成立するまで旧 shortcut を移さない。
4. 次段階で client が local server 起動と shortcut 移行を担当する。検証済み client への移行後も旧版復旧に必要な updater、client、shortcut 情報と script を保持する。旧版へ戻すときは上記高水位／held を維持する。後日の script 廃止は対象 install の移行と retention を確認してから行う。

## 段階と stage 1 の作業分解

1. **互換基盤と配信**: 現行の起動経路を変更せず契約を固定し、次の署名済み release を旧経路で配信可能にする。
   - `crates/toryo-core/src/update_channel/{install,release}.rs` と `update_channel.rs`: schema 1、署名・artifact 選択、lock、transaction、held、高水位、version retention を調査し fixture 化。必要なら互換を保つ共通 API に切り出す。移行時の新 journal は旧 state と分離する。
   - `crates/toryo-core/src/bin/fuzukue-launcher.rs` と Cargo target: 現行挙動を regression で固定し、小 updater の protocol／役割を設計。新 GUI supervisor は作らない。stage 1 で updater を同梱する場合も旧経路が無視できる配置とする。
   - `scripts/build-update-windows.ps1`、Linux release packaging、`fuzukue-release` と release manifest 実装: 既存 role／platform／scripts を保ち、新成果物の hash と署名の到達範囲を確認。旧 client／updater で package を読む試験を先に追加する。
   - `crates/fuzukue` の client 更新操作と server 起動入口: 既存 request／ready／listener 設定の fixture と server-updater 境界を定義する。stage 1 は本番切替しない。
   - テスト: sequence 6 実形状の匿名 fixture と前版、旧 parser／installer での署名済み次版 apply・revert、新追加物の改ざん・欠落・異 platform、同一 sequence の差替、held、lock 競合、journal 各書込みでの中断と旧版読戻し。Windows／WSL の組合せと protocol mismatch を含める。実機 install を fixture 作成で変更しない。
2. **supervisor 責務を fuzukue-server へ移す**: 上表の worker、route、listener、ready、drain、更新準備を server に実装し、小 updater と連携する。旧経路を残して opt-in。native／WSL 起動、workspace、Update／Revert／Promote、busy、通信失敗、server／updater crash、ready timeout、両側途中失敗、残存子と復旧を検証する。
3. **client 起動と shortcut 移行**: client が server を起動／再利用し、shortcut を client target に移す。二重起動、別 root／port owner、Unicode／空白、sharing violation、旧 shortcut 復元を Windows 実機で検証する。通常起動・更新・復旧で PowerShell と console flash がないことを全子 process について確認する。
4. **first-run と WSL 直接操作**: 独立した verifier／fingerprint／freshness を完成させ、署名済み Linux Toryo の直接導入と上記コマンドを実装する。新規ユーザーで導入・更新・復旧、既存 DB／添付の保全、途中中断、署名不正、WSL 不在を検証する。
5. **ZnO client-only**: remote 仕様の認証と初回信頼を満たしてから接続・更新・復旧を実機検証する。server／Toryo／WSL は導入しない。
6. **旧実行経路廃止**: 全対象が新経路へ移り、署名済み rollback と retention が成立した後に script fallback を除く。clean install と既存移行の双方で script 不要を確認する。

UI を変更する実装では [headless 検証](headless.md) と Windows 実機の表示・console flash を確認する。本仕様の編集だけでは実装や検証が完了したことにはならない。

## 未決事項

- 手動復旧 UI の文言と配置。以下のプロトコル、timeout、安全条件を満たすこと。
- 旧 release parser が許す追加 artifact の正確な形式と、stage 1 の実パッケージでの旧 updater 互換性。試験に合格するまで次 release の具体的な配置は確定しない。
- remote server identity pinning、資格情報保管と更新 protocol は remote 仕様の未決事項に従う。


## 実装判断: stage 1 handoff と停止中の復旧

stage 1 branch `exe-stage1` の `7cd7b7dc1` にある `docs/windows-updater-handoff-stage1.md` の v1 wire contract と schema 1 PE overlay 配送を前提とする。stage 1 は probe と fixture であり、実際の切替・復旧は **移行先の契約**であって現行 main に実装済みという意味ではない。既存 operator の `remote-update.request`、`update-startup.json`、結果ファイルや client の既存 helper を新 journal と同一視しない。現行 supervisor は選択 sequence を startup に残し、失敗時に revert するが、以下の両 host の commit や nonce を保証しない。既存の手順から v1 への受渡しは旧 transaction が完了し、旧 process と lease が解放された後だけにする。

- **入口**: local client は起動前に install root の recovery lock を取り、状態と journal を読む。未完了 journal があれば server を先に起動せず、保持された検証済み旧 updater を recovery mode で起動する。journal がなくても server の起動失敗／ready timeout 時は client がログと「復旧」を表示し、利用者の明示操作で lock 下に `recover` journal と新しい transaction ID・nonce を作ってから同 updater を呼ぶ。対象は検証済み current／previous に限り、previous がなければ診断のみとする。server が存在しなくても client は GUI を表示する。remote client は host の復旧操作を行わない。
- **起動元と対象**: 起動元は updater を起動直前に検証する。overlay 配送では signed manifest に束縛された carrier 全体を検証し、payload を再抽出した値と不変配置済み updater の hash を比較する。updater はさらに絶対正規 root、所有者、install ID、protocol version、journal ID を照合する。reparse point／symlink 等による root 外への逸脱を拒否する。データファイルから任意の実行コマンドやパスを受け取らない。root ごとに一つだけ実行し、他 instance は状態表示か明示再試行とする。
- **handoff v1**: server は drain 成功後、durable な `prepared` record を作り、明示した absolute root で検証済み current updater を起動する。継承した匿名 stdin pipe で正確に `version: 1`、`transaction_id`、`restart_nonce` の 3 field を持つ UTF-8 JSON 1 object と EOF を渡す。両 ID は独立した 128-bit 乱数の小文字 32 桁 hex、request と result は各 1,024 byte 以下とし、未知 field・version や不正 ID を拒否する。復旧時も検証済み local client を明示的 caller として同じ形式を使い、root と journal から操作を決定する。record は schema 1 の state と別の、install 内 ACL 保護された JSON とし、version、install ID、乱数 transaction ID、操作 `apply|revert|recover`、channel、sequence、manifest digest、Windows／WSL の before・target の全 role の revision／digest／protocol、WSL distro・user・root の識別子、旧／新 shortcut target、旧／候補 updater の digest、ready nonce、段階を含める。unknown version・field、重複 key、範囲外・不正値を拒否し、サイズ上限は 1 MiB。secret は入れない。record は認可証ではない: updater は署名、state、root、既存 slot と両 host の identity を独立に検証する。
- updater は pipe の構文と起動元を検査後、継承された別の匿名 pipe で transaction ID 付き受理を返す。この受理は起動確認であり journal の最終検証・切替の承認ではない。server は受理前には終了しない。受理後に server と対象 client に終了を要求し、PID だけでなく起動時に保持した process handle と installation lease の解放を待つ。lease 解放後に installation／transaction lock 下で両 ID と journal、署名と対象を再検証し、初めて切替できる。client が残れば 60 秒で切替を中断して旧状態を保ち、明示的再試行を表示する。別 client を勝手に kill しない。新 server の ready は起動から 120 秒以内に transaction ID、nonce、install ID、revision、Windows／WSL worker と接続の状態を照合する。古い ready や別 root は拒否する。result は stage 1 の 3 field に `outcome`（`committed`、`rolled_back`、`recovery_required`）を加えた JSON として journal と共に原子的に保存し、再起動側は ID、実 state、ready を照合する。timeout または不一致は rollback し、旧 server も 120 秒で失敗なら停止して診断する。timeout は単調時計で測る。

### updater と client の切替

実行中 EXE は移動・上書きしない。現在の updater が今回の切替と新 server の試行を完了し、`committed` を耐久化してから終了する。候補 updater の選択は次回起動時に client／server が行い、候補の署名と hash、protocol を再検証し、起動後 30 秒以内の transaction ID 付き受理がなければ候補を使用不能と記録して旧 updater を一度だけ試す。候補が受理後に crash した場合も次の client 起動時に旧 updater で journal を復旧する。旧 updater は候補と同じ v1 を理解し、自己更新を伴う transaction の終結と recovery が可能であることを配布前に検証する。どちらも使えなければ自動ループせず、保持された独立検証済み recovery EXE による手動復旧を案内する。

client の version directory は不変で、旧 client の process handle と lease の解放後に shortcut を切り替える。shortcut の置換前に旧 target と内容 hash、作成済み一時 shortcut の hash を journal に保存する。現在の shortcut が記録した旧値または自分が書いた新値と一致しなければ第三者変更として停止する。新 client を起動し、同一 install ID・新 revision の接続確認を transaction に結び付ける。確認後にのみ両 host の確定と shortcut を完了扱いにする。失敗時は所有権と内容を再確認して旧 shortcut に戻し、旧 client と旧 server を起動できるようにする。sharing violation は破壊せず失敗として復旧する。updater、client、shortcut 情報および Windows／WSL 両 host の slot は、current と previous をそれぞれちょうど一つ保持する。未完了 journal、held revision、手動復旧中は削除しない。pruning はこの保持数と削除禁止条件を守る。

### 永続化と crash matrix

Windows を coordinator とする。各 durable write は同一 filesystem の一時ファイルに完全書込み、flush、原子的置換を行い、OS が提供する永続化手段で file と directory の更新を確定する。WSL は Linux filesystem 上で file fsync、rename、親 directory fsync を行う。保証を満たせない filesystem や失敗は続行しない。各 host の lock は Windows → WSL の順に取得し、取得不能なら mutation せず待機・診断する。通信断で片側を成功と推定しない。

1. Windows の `prepared` を保存し、WSL に同じ ID と before／target を検証させ `prepared` を保存させる。両側の応答前には切替しない。次に Windows に `switching` を保存する。
2. 両側を停止し、それぞれ既存 schema 1 の transaction で Toryo → server → client の順に compatibility を各中間状態で検査して切り替える。WSL 側の完了を記録し Windows 側を進め、各副作用の前に intent、後に実際の state と完了を保存する。途中の mixed state は起動しない。OS の状態と journal が食い違えば hash・実 state を再検証する。
3. 両側 target が揃った後、新 server と client の nonce 付き ready を確認する。Windows に `commit_intent` を耐久化して WSL に同じ決定を保存させ、その応答後に両側 `committed` とする。確定済みの片側が見えても相手の決定が不明ならサービスを開始せず照合する。
4. `prepared` のみなら変更の有無を照合し未変更なら中止する。`switching` から `commit_intent` 前の中断は既定で before へ rollback する。`commit_intent` が耐久化済みなら、両 journal・target・署名・ready の証拠が一致するときだけ同じ transaction の commit を再実行し、それ以外は停止して手動復旧する。journal 欠落、破損、ID／digest 不一致、到達不能な WSL、所有権不明では推測して修復しない。操作は冪等にし、各書込み・副作用・応答の前後で強制終了して試験する。

rollback は停止・lease 解放後に両側の before と互換性・hash を確認し、各 host で client → server → Toryo の逆順を計画・検証して戻す。WSL と Windows を一方ずつ戻す間も server は起動しない。before が揃ってから旧 shortcut を戻し旧 server／client の ready を検査する。採用済み高水位と channel digest を戻さず失敗 revision を held にする。未採用の prepared 中止では高水位を先取りしない。旧実装は別 journal を読まないので、旧 shortcut／旧 updater に切り戻すのは両側 journal が終結し schema 1 transaction が空になってからのみ。異常時に旧経路を直接実行させない移行 gate が必要であり、gate を実証するまで旧経路を保持した opt-in 試験に限定する。

### WSL の bootstrap

既存 WSL install では保持済み Linux Toryo を hash 検証して使う。fresh host では、信頼済み distro とその `wsl.exe --exec` で呼ぶ標準 `install`／`sha256sum` 等の OS 提供 tool を信頼境界とする。選択 distro・user・architecture と tool の存在を検査し、Windows が署名済み manifest から得た期待 SHA-256 を直接引数として渡す。Linux 側の user 専用、他者が書けない directory に共有パスからコピーし、コピー先を trusted tool で hash 検証して一致したものだけ実行する。コピー中の差替えも検出する。そこで署名・manifest・sequence を再検証し、Linux filesystem の staging から確定配置する。信頼済み tool が使えない、private directory を確保できない、または hash 不一致なら停止する。WSL 自体や同一 user の侵害はこの方式の保護範囲外とする。最初の移行 release の Linux artifact は旧 parser が既に受け入れる role／platform として実包で証明し、別名の新 executable を無理に追加しない。

### fresh install と鍵 rotation

fresh install では installer に表示された Ed25519 公開鍵 fingerprint と channel を、HNO3 の settings／CLI など既に信頼している machine の表示と目視で比較する。一致すれば鍵の trust を pin し、不一致なら停止する。fresh install に期限や追加の署名 metadata schema は設けない。

rotation record は別の versioned 署名 envelope とし、署名対象は domain separator `fuzukue-key-rotation-v1\n` に続く canonical JSON（RFC 8785 UTF-8）とする。payload に product、channel、旧鍵 fingerprint、新 Ed25519 公開鍵と fingerprint、単調増加する rotation epoch、activation sequence、旧鍵の受理終了 sequence、発行・期限 UTC を含め、旧鍵と新鍵それぞれの Ed25519 署名を必須とする。旧鍵で record を認可し、新鍵署名で所持を確認する。activation 前は旧鍵のみ、activation から終了 sequence までは旧新両鍵を許容し、終了後は新鍵のみ。channel／manifest は同一鍵で検証し、sequence と rotation epoch の高水位を永続化する。旧鍵の受理終了後に rollback しても旧鍵を再び信頼しない。旧 release の実体は既に検証済みの hash を保持してローカル復旧に使い、新規 download は現行鍵で再署名された高い sequence を要する。二重鍵期間は全対象が対応 verifier を導入し、オフライン host の再登録手順を準備するまで終了しない。

鍵侵害や期限内に移行できない host は feed の record に従わず更新を停止する。オーナーは別経路の新 bootstrap record と新 verifier hash／鍵 fingerprint、最低 sequence を配布し、利用者が既存データと state を保持したまま再登録する。旧鍵単独の revocation や rotation を信用しない。Windows と WSL の trust epoch・高水位は両側で検証し、片側だけ新鍵に確定しない。rotation、失効、再登録の journal も中断時は旧新鍵の再有効化を起こさず、独立媒体を再確認できなければ停止する。

### stage 2 のリリース順序

1. **Release A** は stage 1 と同じ schema 1 の PE overlay carrier で handoff v1 の apply／revert／recover に対応する updater を配布する。既存 installer で導入できることを検証する。通常起動と更新の既定は従来の PowerShell 経路とし、server orchestration は無効のままとする。[Release A の実行条件と実包検証](windows-updater-handoff-stage2.md) を参照。
2. **Release B** で server orchestration を opt-in として提供する。opt-in は previous slot の carrier と抽出した updater を検証し、その updater が隔離された v1 recover probe で transaction ID 付きの受理と対応する確定結果を返したときだけ有効にする。version probe の成功だけでは有効にしない。previous slot がない場合や Release A を経由せずに更新した場合は、recover probe に通る previous slot を準備するまで従来経路を使う。

### 受入れの境界

sequence 6 からの stage 1 は既存署名鍵と旧 schema・role・PowerShell 経路を維持し、旧 updater で apply／revert を実証する。v1 handoff、rotation、WSL bootstrap は未実装のため stage 1 の既定経路に混ぜない。stage 2 以降に isolated install で server 起動不能、updater の受理前後の crash、client 多重起動、shortcut 外部変更、両 host の全書込み境界、WSL 切断、ready の偽装・timeout、held revision と高 sequence 再公開、鍵期限・侵害・再登録を試験する。旧 parser／feed が新 metadata や任意の追加 artifact を拒否することを前提に、stage 1 overlay の旧 binary による互換性試験と、stage 2 の抽出・署名検証を実証してから段階を進める。
