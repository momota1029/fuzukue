# Windows EXE 起動・更新への移行仕様（2026-12-08）

## 目的、範囲、決定

オーナー決定は、Windows の dogfood をリリース済み EXE だけで通常起動、いわゆる「再起動して更新」、復旧できる製品形態にすることである。通常操作で PowerShell スクリプトを必要とせず、コンソール窓を一瞬も表示しない。将来の端末 ZnO は `fuzukue-client.exe` のみを使い、サーバー、Toryo、WSL、PowerShell スクリプトを導入しない。ビルド・開発者向け公開工程と Windows に既にある OS 機能は実行製品の範囲と区別する。

本書は移行先の設計であり、実装済みの宣言ではない。リモート接続・認証・更新の決定は [/home/momota1029/fuzukue/docs/remote-client-spec-2026-12-08.md](/home/momota1029/fuzukue/docs/remote-client-spec-2026-12-08.md) を正とする。特に現行の無認証 tailnet listener は ZnO に使わない。以下の行番号は本仕様作成時点の参照である。

- ホストのスタートメニューは安定したパスの GUI subsystem `fuzukue-launcher.exe` を直接起動する。旧 GUI launcher は [/home/momota1029/fuzukue/crates/toryo-core/src/bin/fuzukue-launcher.rs:1](/home/momota1029/fuzukue/crates/toryo-core/src/bin/fuzukue-launcher.rs#L1) に存在するが、現在の self-update ショートカットには接続されておらず、旧レイアウトと PowerShell を前提とする。
- 移行先の名称は設計上のもの: `toryo-core` の `fuzukue-launcher.exe` が初回導入、ショートカット、安定起動点と復旧 UI を担い、同 crate の署名済みバージョン管理された `toryo.exe update supervise-windows` が監督を担う。署名検証・状態遷移は既存 `toryo-core` update 機能を再利用する。`fuzukue` の `fuzukue-client.exe` が UI と client-only 更新を担う。サブコマンド名は新設予定である。
- Windows 側のスクリプト呼び出しは最終的に通常起動、更新、初期導入、復旧から除く。WSL 内の `dogfood-wsl.sh` は移行中の互換アダプターとして残せるが、最終的な実行時は署名済み Linux Toryo のサブコマンドに移す。WSL OS と Linux 用リリース成果物は必要であり、「EXE だけ」は Windows 側の製品配布・操作に関する要件である。WSL 未導入時は前提条件を示し、黙って別方式にしない。
- 既存の `state.json`、署名鍵、feed、会話・添付、設定、作業、旧スロットを引き継ぐ。新形式が必要なら旧版で読める期間を設け、原子的な移行と復元手順を用意する。現行の署名付き feed から旧経路で更新可能なまま、各段階を届ける。

## 現状の責務と移行先

表の行範囲は責務の根拠であり、複数の条件分岐をまとめている。すべてのパスは絶対パスである。

### 現行 self-update ランチャー

| 現行の処理と根拠 | Rust の移行先 |
|---|---|
| root 正規化、`self-update-session.lock` の排他、二重起動時の通常 return と bootstrap エラー、未初期化検出、設定 JSON／bootstrap profile の読込、未設定 Windows repository の既定、管理者拒否。[/home/momota1029/fuzukue/scripts/start-self-update-windows.ps1:1](/home/momota1029/fuzukue/scripts/start-self-update-windows.ps1#L1) | `fuzukue-launcher.exe` の起動・導入。互換ロックを保持し、異常はログと GUI に表示する。 |
| bootstrap で古い endpoint・owner-key・drain を片付け、native Toryo をログ付き起動、endpoint と key を待ち、workspace を登録し WSL の bootstrap-build を呼ぶ。[/home/momota1029/fuzukue/scripts/start-self-update-windows.ps1:35](/home/momota1029/fuzukue/scripts/start-self-update-windows.ps1#L35) | 既存環境の移行用 bootstrap は launcher の導入処理と Toryo の workspace 登録へ移す。新規製品導入は署名済み成果物を使い、ローカルソースのビルドを必須にしない。 |
| 引き継いだ更新・listener 環境変数を消去し client state と repository を設定、distro、user、state、workspace、WSL script、isolation、port、Tailscale と loopback を指定して `update start-windows` に渡す。エラーを記録し、bootstrap Toryo を drain 後 30 秒で kill、lock を解放する。[/home/momota1029/fuzukue/scripts/start-self-update-windows.ps1:65](/home/momota1029/fuzukue/scripts/start-self-update-windows.ps1#L65) | launcher の明示的な子環境構築と `supervise-windows`、共通 process 管理。設定上の isolation 承認を無断で拡大しない。 |

### self-update 初期導入

| 現行の処理と根拠 | Rust の移行先 |
|---|---|
| パラメータ検証、管理者拒否、production／旧 dogfood と root・WSL state の分離、Windows checkout の local main、cargo・codex・Git Bash の確認、WSL setup 呼出、設定ファイルの原子的保存。[/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1:1](/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1#L1) | launcher の first-run／移行。非管理者・専用 root・衝突防止を維持。cargo、Git Bash、checkout はビルド運用に限り、新規実行環境の必須条件から外す。codex 等の外部 worker は利用する機能の前提として個別検査する。 |
| self-update 用の server skill を 2 箇所へ生成、既存の個人 skill は保護し、build・status と更新ボタンの案内を設定する。[/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1:65](/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1#L65) | `toryo-core` の開発用 enrollment 機能。生成物はユーザーの既存ファイルを上書きしない。ビルド手順の PowerShell は開発時専用として当面維持可能で、実行時依存にしない。 |
| setup と session lock、既存設定との不一致拒否、未登録 state の衝突拒否。旧 DB と journal/WAL を私的コピーし、添付を保全、WSL snapshot の検証済み backup を新 DB に導入する。[/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1:121](/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1#L121) | launcher の移行トランザクション。旧側稼働を lock で拒否、SQLite backup と application ID・integrity 検査、再実行可能な staging／原子的配置、旧データ非破壊を維持する。 |
| WSL prepare、必要時に commit 固定の Windows bootstrap ソースを展開し cargo offline で release tool／Toryo を構築、revision を記録。[/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1:186](/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1#L186) | launcher の署名済み bootstrap 配置と `toryo-core` update 初期化。既存 dogfood 固有のローカル build・署名 feed 生成は developer-release の別機能に残す。既存 feed を新規の無検証バイナリで置換しない。 |
| launcher と supervisor のコピー、bootstrap、profile 保存、WSL と Windows の署名付き install 初期化。Windows client と鍵・初期 state を zip にし WSL 側アーカイブも作成。[/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1:221](/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1#L221) | launcher／`toryo-core` の enrollment と client-only 配布生成。公開鍵だけをクライアントに入れ、署名済み初期パッケージと独立した信頼確立を必須にする。現行 zip がそれを満たすとは仮定しない。 |
| アイコンを配置し、Start Menu の `Fuzukue Self Update.lnk` を PowerShell へ向けて作成、必要なら起動。[/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1:265](/home/momota1029/fuzukue/scripts/install-self-update-windows.ps1#L265) | launcher の first-run が Windows shell API で自ユーザーの shortcut を原子的に作成し、target を安定 launcher EXE にする。既存 shortcut の移行は現在の target と root を検証した場合だけ行う。 |

### Windows supervisor

| 現行の処理と根拠 | Rust の移行先 |
|---|---|
| Start／Stop／Promote／Update／Revert／EnrollNativeWorkspace と各実行モード・入力の検証、モデル／Claude の解決、root、channel、feed の優先順位、環境変数による version ディレクトリ、WSL 引数、ロックと状態ファイルの決定。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:1](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L1) | `toryo.exe update supervise-windows` と管理サブコマンド。現行 feed 優先順位と明示的環境の除去を互換維持し、変更は移行済み設定として明示する。 |
| ファイル排他、JSON、stdout／stderr の既存ログ、プロセス tree 強制停止、Toryo owner／agent request。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:127](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L127) | supervisor 共通 process／lock 実装と `toryo-core` の既存 API。全子孫を把握し終了コードを保持する。 |
| Windows repository の main を確認し workspace の再利用・登録、root の同一性検査、ReadOnly／Writable の isolation policy と承認、open、ID 保存。job の promote を lock・test 設定・完了待ちで実施。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:189](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L189) | `toryo-core` workspace enrollment／promotion。承認条件を保ち、ポリシー不足を失敗として扱う。 |
| update の busy 判定、native／WSL protocol window、idle、KeepToryo の apps-only 適用、WSL 更新後の Windows server 適用、期待 sequence、結果の原子的保存、失敗時の Windows／WSL 協調 revert。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:267](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L267) | `toryo-core` update transaction と supervisor。署名検証・互換性判定を既存実装で行い、部分成功後も再開・復元可能にする。 |
| Tailscale address 待機、version 内 supervisor の選択と update lease、独立 Toryo owner の起動・ready 待ち。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:386](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L386) | supervisor のネットワーク待機、署名済み version の supervisor 選択と lease、独立 worker owner。version 固有の EXE がない古い release は旧 PowerShell 経路を移行期間に限り使う。 |
| mode 間の不正な組合せと remote operator address／port を拒否、session／child／owner lock、再起動ループ、更新要求・startup marker と中断時復旧、結果の通知。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:437](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L437) | supervisor の状態機械。現行 marker と lock を読める互換実装から始め、二重所有を防ぐ。 |
| 明示 Update／Revert、WSL と Windows の protocol 検査、継続可能な revert、Promote、Stop marker と lock 解放待ち。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:542](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L542) | supervisor の管理操作。Stop と drain を区別し、必要時の強制停止・復旧を GUI から起動可能にする。 |
| WSL 実行引数・run ID・route cache、実行ファイルの存在とポート競合、tmp と秘密を含む継承環境の整理、native project test、WSL と native Toryo 起動・endpoint／owner-key 待機。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:618](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L618) | supervisor の子プロセス管理と workspace 設定。project test の `powershell.exe` 一行検査も Rust の検査または製品 EXE の test サブコマンドに置き換え、通常作業時の PowerShell 起動をなくす。 |
| WSL ready の run 照合と cache／workspace fallback、WSL／Windows routes、test・bridge・write policy・model・default 選択、独立 owner ready、Git watch と旧 server 互換 config。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:690](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L690) | supervisor の構造化 route 設定生成。旧形式と文字列 escaping をテストし、fallback の条件を維持する。 |
| loopback／Tailscale listener 環境、server 起動・TCP ready、任意 git watcher、WSL client 要求、GUI client 起動、更新後は両 Toryo と client revision の ready を待ち成功確定。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:850](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L850) | supervisor と `fuzukue-server` の listener 設定。loopback と追加 Tailscale の双方を渡し、認証未整備なら tailnet を閉じる。ready は revision と接続を照合する。 |
| client 終了後 server drain、native／WSL drain と完了待ち、停止要求時の tree 停止、WSL stop、鍵・endpoint・marker の片付け、lock 解放。[/home/momota1029/fuzukue/scripts/dogfood-windows.ps1:904](/home/momota1029/fuzukue/scripts/dogfood-windows.ps1#L904) | supervisor の shutdown 状態機械。作業完了待ちを優先し、明示的 force-stop では子孫を止め、未完了を記録して復旧に渡す。 |

### WSL と周辺スクリプト

| 現行の処理と根拠 | 移行先・扱い |
|---|---|
| `setup-self-update-wsl.sh`: strict mode・umask・パスと checkout 検証、flock、既存設定と矛盾しない enrollment／supervise TOML の原子的生成。[/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh:1](/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh#L1) | Linux `toryo` enrollment に移す。実行時 WSL bash は最終要件では不要。 |
| prepare: main commit 固定、隔離 build dir、Linux release tool／Toryo の offline build、鍵未存在時の生成と公開鍵コピー、WSL worker script 配置、Windows bootstrap source の同一 revision 準備。[/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh:64](/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh#L64) | リリース済み Linux 成果物を導入する機能と、`fuzukue-release` の明示的 developer enrollment／鍵生成に分離。既存の秘密鍵を移動・再生成しない。 |
| bootstrap-build: 一時 WSL worker を起動し run ID 付き ready を待って `self-update.sh --wait`、finally で停止。snapshot: SQLite application ID、backup、quick_check、fsync と rename、incoming の削除。[/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh:120](/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh#L120) | 前者は開発者向け release orchestration、後者は launcher の migration 機能へ。既存の安全性と後始末を維持。 |
| install: WSL signed install を適切な feed で init。remote-client: 現行 client revision・sequence・公開鍵で Linux portable archive を作る。[/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh:163](/home/momota1029/fuzukue/scripts/setup-self-update-wsl.sh#L163) | Linux Toryo の install と release packaging。再実行と既存成果物の保持を維持し、初期配布の署名は別途満たす。 |
| `dogfood-wsl.sh` は WSL worker の start／stop／drain／update／status／protocol／idle／revert を提供。[/home/momota1029/fuzukue/scripts/dogfood-wsl.sh:217](/home/momota1029/fuzukue/scripts/dogfood-wsl.sh#L217) | 移行期間だけ WSL bash 互換アダプターとして維持。最終的に Linux `toryo` サブコマンドに同じ操作・ready・ロック・終了コードを実装し、`wsl.exe --exec` から直接実行する。 |
| `install-managed-windows.ps1` は別の managed install の署名初期化、launcher／icon／fallback supervisor コピー、Programs と opt-in Startup shortcut の作成・既存 opt-in の維持。[/home/momota1029/fuzukue/scripts/install-managed-windows.ps1:1](/home/momota1029/fuzukue/scripts/install-managed-windows.ps1#L1) | launcher first-run／移行に統合。自動起動の既存 opt-in を勝手に有効化しない。 |
| `start-dogfood-windows.ps1` は別の dogfood shortcut、起動 lock、監督プロセス起動／既存 server 再利用、port owner の EXE 検査と両 workspace の応答・ready、client 起動を行う。[/home/momota1029/fuzukue/scripts/start-dogfood-windows.ps1:92](/home/momota1029/fuzukue/scripts/start-dogfood-windows.ps1#L92)、[/home/momota1029/fuzukue/scripts/start-dogfood-windows.ps1:143](/home/momota1029/fuzukue/scripts/start-dogfood-windows.ps1#L143) | launcher の managed 起動・再利用へ移す。既存別系統を識別し、誤った port owner を再利用しない。 |
| `remote-operation/install-autostart.ps1` は自ユーザー Startup shortcut の追加／削除、NoClient、remote operator address・port、KeepToryo・GitWatch を設定。[/home/momota1029/fuzukue/scripts/remote-operation/install-autostart.ps1:1](/home/momota1029/fuzukue/scripts/remote-operation/install-autostart.ps1#L1) | launcher の明示的 autostart 設定と supervisor の headless host mode。ZnO の client-only とは別機能。 |
| `Start-Dogfood.cmd`／`Stop-Dogfood.cmd` は PowerShell supervisor の Start／Stop ラッパー。[/home/momota1029/fuzukue/scripts/Start-Dogfood.cmd:2](/home/momota1029/fuzukue/scripts/Start-Dogfood.cmd#L2)、[/home/momota1029/fuzukue/scripts/Stop-Dogfood.cmd:2](/home/momota1029/fuzukue/scripts/Stop-Dogfood.cmd#L2) | launcher の Start／Stop 操作に置換。 |
| `build-update-windows.ps1` は build script を呼び、現状 server artifact に installer と supervisor を含める。[/home/momota1029/fuzukue/scripts/build-update-windows.ps1:41](/home/momota1029/fuzukue/scripts/build-update-windows.ps1#L41)、[/home/momota1029/fuzukue/scripts/build-update-windows.ps1:93](/home/momota1029/fuzukue/scripts/build-update-windows.ps1#L93) | 開発・配信側スクリプトとして当面残してよい。新 supervisor と launcher を署名・manifest 対象に追加し、旧版が必要な script は移行期間に同梱する。エンドユーザーが呼ぶことはない。 `self-update.sh` も開発者の build/publication 操作として残せるが、実行時更新には使わない。[/home/momota1029/fuzukue/scripts/self-update.sh:1](/home/momota1029/fuzukue/scripts/self-update.sh#L1) |

## 目標の起動と更新

1. shortcut → 安定 launcher → 検証済みの現行 supervisor → WSL Toryo、native Toryo、server、client。launcher は自ユーザー・非管理者で設定と root を検証し、既存 session の lock を獲得する。すでに動作中なら正しい instance と readiness を確認し、client を開く。起動できない場合は既存ログの場所と復旧操作を GUI に示す。
2. Windows の子プロセスは引数配列で起動し、console subsystem の子に `CREATE_NO_WINDOW` を適用する。GUI client の画面は通常表示する。間接的な子も含む生成経路を監査し、`wsl.exe`、Toryo、watcher、補助コマンドや復旧プロセスで窓を出さない。stdout／stderr と終了コードを保持し、`self-update-launcher.err`、`remote-update.log`、`server.log/.err`、`toryo.log/.err`、`toryo-windows.log/.err`、`client.log/.err` 等の既存パスへ出す。GUI subsystem 自体だけでは子の窓抑止にならない。
3. 既存 `update-install/state.json` の current／previous と version ごとのディレクトリを用い、監督と子が保持する lease の間は使用中ファイルを置換しない。署名付き head・metadata・対象 artifact の検証後、同一 sequence のすり替えと巻き戻しを拒否し、互換 protocol と idle を確認する。少なくとも直前の動作版を保持し、同時更新を lock で拒否する。
4. 「再起動して更新」は新規仕事の受付停止、server と worker の drain、必要な場合に明示された force-stop、WSL／Windows の整合した切替、ready と revision／接続確認、成功確定の順に進める。途中失敗・クラッシュ・電源断では transaction marker と sequence を使って再開または前版へ戻す。停止中や lease が残る場合は busy を返し、状態を壊さない。
5. supervisor は `wsl.exe` に distro、user、workspace、state、channel、feed と明示された client address を構造化引数で渡す。WSL ready の run ID、native endpoint／key、server TCP、client ready を検査する。loopback に加える Tailscale listener と port を明示的に伝達し、remote 認証が未完成・未設定なら tailnet を閉じる。既存のアドレスは設定値として扱い、特定 IP を製品に固定しない。
6. launcher 自体の更新は実行中 EXE の上書きを前提にしない。署名済み release に含む次の launcher を別パスに準備し、停止後に信頼できる別プロセスまたは versioned launcher／安定 shim で原子的に切り替える。安定 shim と更新可能部分の信頼・互換性は実装前の未決事項とし、切替失敗時は旧 launcher と旧 shortcut で起動できるようにする。

## ZnO: client-only

ZnO で常時必要な実行ファイルは `fuzukue-client.exe` のみとする。client 自身に、必要に応じて同じ署名済み EXE を別プロセスの更新・復旧モードで起動する機能を持たせる。実行中 EXE の置換は行わず、versioned directory、状態ファイル、前版、同一 EXE の helper mode と明確な lease／ready handshake で行う。別の launcher、server、Toryo、WSL は不要。展開された更新 state と公開鍵、設定・資格情報は EXE 以外の必要データである。

設定画面で remote を明示選択し、確認済みの接続先に一回限りのコードで登録する。bearer はユーザー単位の資格情報保管先に接続先別に保存し、接続先変更時に転送しない。tailnet の実 peer IP に基づく許可 login と端末 bearer の両方が揃わなければ server は拒否する。切断時は同じ接続先に再試行し、local server を自動起動しない。

認証済み通信から取得した dogfood head、release metadata、Windows client artifact を client が独立に Ed25519、channel／release の結合、platform、サイズ、hash、sequence で検証する。明示された「再起動して更新」後のみ切替え、前版を一世代保持する。起動・接続確認失敗や中断時は前版に戻し、UI に失敗を示す。互換外では通常操作を止め、認証済みの最小更新経路が互換なら更新し、それ以外は検証済み初期アーカイブによる手動復旧を案内する。既存実装の出発点は [/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push.rs:325](/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push.rs#L325) と [/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push/install.rs:119](/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push/install.rs#L119) であり、remote 認証や全復旧条件が完成済みという意味ではない。

初回は署名済み client-only 初期アーカイブと公開鍵の識別情報を別の信頼できる経路で渡し、署名・対象・整合性を検証して専用 directory に配置する。検証手段自体と初期 package の freshness の信頼確立が解決するまで導入完了とはしない。秘密署名鍵を ZnO に置かない。

## PowerShell を使わない初回導入

ホストでは、信頼済み配布経路で入手した署名済み `fuzukue-launcher.exe` の first-run を使う。launcher は署名済み release と信頼 anchor を検証し、非管理者ユーザーの専用 root に staging して初期 state と必要な Windows／WSL 成果物を配置する。信頼 anchor の初回確認は更新 feed 自体に依存しない。WSL、distro、user、workspace、必要な外部ツール、port、loopback／tailnet、既存 dogfood の移行を画面で明示する。権限昇格や WSL の導入は勝手に行わず、前提不足と再開方法を示す。

設定・DB 移行・署名付き install の初期化が成功した後に Start Menu shortcut を作り、対象 root と icon を設定する。途中失敗は staging を区別し、既存 install、旧 shortcut、署名鍵と旧データを壊さず再実行できる。初回利用時にも cargo、Git checkout、PowerShell script は要求しない。ローカル dogfood feed をビルド・署名・公開する機能は別の開発環境操作である。

## 段階、受け入れ条件、検証

各段階の release は既存署名 feed で配信し、直前段階からの更新と前版への復旧を確認する。旧 script と旧 artifact を必要な間残し、切替を検証する前に既存 shortcut を書き換えない。以下の段階間で利用者の managed install は起動・更新可能である。

1. **互換基盤と配信**: 現行 state、lock、環境、各引数、ログ、更新要求と ready／復旧の契約を fixture として固定し、新 EXE を旧 updater が無視できる形で署名済み package に追加する。受け入れ: 旧経路の起動・署名 feed 更新・revert が変わらず、新旧の state／protocol を検証できる。テスト: 旧 fixture、feed 署名と artifact 選択、同時起動、部分書込み、旧版読み戻し。
2. **Rust supervisor を並行導入**: 旧 script と同等の起動、worker、route、drain、更新、rollback を実装し、署名済み version 内 EXE を opt-in で使用する。旧 release は script fallback。受け入れ: テスト用 managed install で WSL／native／server／client の ready、既存ログ、Update／Revert／Stop／Promote と KeepToryo が成立し、障害後に旧版が起動する。テスト: 引数・環境・lock、sequence と protocol mismatch、busy、ready timeout、各途中失敗、二重起動、drain／強制停止と残存子。
3. **GUI launcher と shortcut 移行**: 署名検証済み launcher を安定パスに配置し、新 supervisor が使用可能なことを確認後、既存 self-update shortcut を移す。旧 launcher／script を前版として残す。受け入れ: 普通の起動・二重起動・再起動して更新・失敗からの復旧で PowerShell 不使用、ウィンドウのちらつきなし。Windows 実機で子孫を含め確認し、空白・Unicode パス、port 競合、WSL 不在、ログと GUI エラーも検証する。署名 feed を用いてこの段階自体と次段階へ更新できる。
4. **first-run と WSL 移行**: 署名済み導入、shortcut、既存 DB／設定移行と Linux Toryo の直接操作を実装し、WSL bash アダプターを実行時から外す。受け入れ: 新規 Windows テストユーザーに EXE と必要なリリース成果物だけで導入し、再起動・更新・復旧できる。既存 install は旧 DB と添付を保持して移行でき、中断後に再試行できる。テスト: 未署名・鍵違い、壊れた SQLite／WAL、root 衝突、権限不足、WSL ready／stop failure、インストールの各段階で強制中断。開発用ビルドスクリプトの存続は製品実行の条件にしない。
5. **ZnO client-only**: 先に remote 仕様の認証、接続先選択、署名付き配布の各受け入れ条件を満たしてから client 自己更新と復旧を提供する。受け入れ: Windows 実機の ZnO に client EXE と必要データのみを配置し、認証・接続・明示更新・再起動・旧版復旧が成立し、server／Toryo／WSL／PowerShell は起動しない。テスト: 偽署名、改ざん、サイズ／hash／platform 不一致、古い／同一 sequence、途中切断、失効、feed 切替、互換外、更新 helper・ready・接続失敗、停電相当の中断。UI 変更時は [/home/momota1029/fuzukue/docs/headless.md](/home/momota1029/fuzukue/docs/headless.md) に従って画面検証し、Windows 実機でも窓のちらつきと復旧を確認する。
6. **旧実行経路の廃止**: 稼働環境が新経路へ移り、既存署名 feed による更新・ロールバックが旧版保持期間を含め成立した後、実行時 script fallback を配布から除く。受け入れ: clean install と既存からの移行の両方で script がなくても起動・更新・復旧し、旧版を必要とする install を置き去りにしない。署名済み rollback 対象と launcher の互換性も確認する。

## リスク

- Windows で実行中の EXE を変更できないこと、ウイルス対策やファイル共有違反、プロセス子孫の残存により、launcher 切替や rollback が停止する可能性がある。
- WSL と Windows の片側だけ更新された場合や停電時に protocol、sequence、ready marker が食い違う。現行互換の transaction と復旧を欠くと起動不能になる。
- launcher の更新より先に shortcut を変えると、古い feed や壊れた状態から復旧できない。新旧両経路の共存と署名済み bootstrap が必要。
- 現行 Tailscale listener は無認証であり、remote 仕様の認証が整うまで利用できない。WSL 越しの接続元 IP 保持も実機で確かめる。
- 既存の local feed／秘密鍵や DB を新規 bootstrap が上書きすると、署名継続性や会話履歴を失う。移行はコピーと検証を先に行う。

## 未決事項

- 安定 launcher／shim 自体をどの署名済み経路で更新し、実行中ファイル問題と旧 launcher の復元をどう解くか。更新時の信頼 anchor と署名鍵 rotation／失効も決める。
- 初回 host および ZnO の verifier の信頼確立、公開鍵 fingerprint と初期 package freshness の確認経路。現行 remote-client archive の形式をそのまま利用できるか。
- WSL に Linux release を安全に配置する具体的な配布形式、distro 前提、Linux Toryo のサブコマンドと既存 bash 互換期間。
- 前版復旧後の sequence と held の扱い、host／WSL 間の transaction journal 互換、ready／接続確認 timeout、手動復旧の UI。
- remote server identity の pinning、資格情報保管先、最小更新 protocol の長期互換性は remote 仕様の未決事項に従う。
- 既存 launcher と supervisor の成果物の配置先・manifest component・最小 bootstrap protocol、および旧 script fallback を安全に除去できる対象版と retention 期間。
