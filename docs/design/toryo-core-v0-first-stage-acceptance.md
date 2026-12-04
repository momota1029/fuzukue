# toryo-core v0 第1段階の受け入れチェック

[API v0 契約](toryo-core-api-v0.md)のうち、ワークスペースのライフサイクル、命令の状態と結果、隔離、再起動後の照合を検証する。これは実装済みのテスト結果ではなく、実装時に自動化する受け入れシナリオである。差分、イベント、サーバー、MCP、エージェント実行は後段に回す。保存成果とログの認可済み読み取りは、内容を含めて確認する。現段階の core は渡された主体 ID と所有者を照合するが、呼び出し元の認証や権限取消は実装していない。認証済み ID を渡す境界と取消後の拒否は別途実装・検証する。`read_saved_file` はファイル全体のみを返し、範囲とメタデータを含む設計上の `read_file` とその各ビューは後段に回す。

## 対応 OS と隔離の受け入れ

- [ ] Windows、macOS、Linux の各環境でワークスペースを登録・取得・開閉でき、仕事の投入、状態取得、結果取得、中止という v0 の操作を行える。
- [ ] Linux では仕事を OS が強制する実隔離境界内で実行し、広い読み取りと区別して、書き込みが許可領域に限られ、対象外のワークスペースへの書き込みが境界で拒否される。作業ディレクトリを分けただけでは合格としない。
- [ ] Windows の標準ユーザーによる対話デスクトップは未検証として記録する。先行検証の WSL 相互運用は昇格済み、Explorer は同じ管理者所属アカウントの中整合性トークン（Administrators は deny-only）だった。secondary-logon の標準ユーザー結果はログと実行元 revision を確認できない報告のみである。標準ユーザー対話デスクトップの測定は第1段階のブロッカーに含めない。
- [ ] Windows と macOS では未対応の隔離範囲と影響が実行前に開示され、対象ワークスペースへの初回承認なしでは仕事を開始しない。承認後は同じワークスペースと実行モードの複数仕事で承認を再要求せず、再起動後も承認状態を保持する。別のワークスペースや実行モードでは独立して承認を求める。
- [ ] 各 OS で仕事の書き込み成果は登録先へ直接反映されず、確定した成果として保存された後にだけ読み出せる。プロセス再起動後も成果の参照と内容が保持される。
- [ ] 同一ワークスペースへの複数の書き込み仕事を並行実行し、別々の成果として保存・参照できる。片方の保存や中止がもう片方の成果を上書き・消失させない。
- [ ] [API 契約の除外規則](toryo-core-api-v0.md#参照と観測)に従って既知の秘密を固定入力から除外し、保存成果とログは認可された主体へ元の内容で返す。命令のホスト読み取りは OS が許す範囲で広く、ワークスペース外の秘密を保護する保証はない。Linux のマウントや環境の制御、Windows の合成 Credential Manager 項目の拒否を個別に検証する。Windows では読み取れる同一ユーザーの DPAPI 暗号文を復号できた。macOS ではホストの一般ファイルと認証情報を広く読み取れること、専用作業ツリーと scratch に書き込みを制限することを開示する。

各チェックは独立した一時管理領域と Git 作業ディレクトリで行う。認可済み主体 A と別主体 B、制御可能な runner、処理を止められる同期点、時計と保持期限を制御できる環境を用意する。入力版はテスト用の固定観測を用意し、runner が受け取った版の識別子を記録する。終了・保存・プロセス停止・障害の注入は決定的な同期点で行い、時間待ちだけで順序を判定しない。各更新には明示的な `RequestId` を使う。

## ワークスペース

- [ ] 通常の Git 作業ディレクトリを登録すると `Closed` の `Workspace` と受理記録を返す。ID で取得でき、認可済み一覧に含まれる。認可外の主体には取得・更新を許さず、一覧にも含めない。
- [ ] 登録先自体がシンボリックリンク、同一または親子の実体パス、Git 管理領域を共有する別作業ディレクトリをそれぞれ登録し、拒否されることを確かめる。通常の Git 作業ディレクトリでないルートも拒否する。既存登録は変化しない。
- [ ] 開始と終了を各同期点で止め、`Closed → Opening → Open → Closing → Closed` を観測する。同方向の再要求は現在の状態を返し、遷移中の逆方向の要求は `WorkspaceBusy` を返す。
- [ ] 開く前に登録先の実体を変更した場合、実体と隔離を再検査して安全に開けないことを確かめる。隔離準備に失敗して安全に片付いた場合は `Closed`、残留処理や成果を照合できない場合は `RecoveryRequired` とし、安全な照合が済むまで命令を開始しない。
- [ ] `Closing` に入った後は新規命令を受理せず、待機中の命令も開始しない。適用された強制境界内の子孫を停止・確認して確保できた成果と記録を保全し、資源を返す。確認できない枠は隔離する。待機分は `Queued` のまま保持する。再度開くと認可・隔離・実行条件を再評価し、条件を満たすものを開始し、満たさないものを `Failed` / `ConditionsChanged` とする。
- [ ] 開閉後も登録ディレクトリ、保存済み作業データ、未コミット変更、未 push コミットが残る。実行中または未退避の成果がある間、未解決変更がある場合、成果の保持を確認できない場合の登録解除は拒否される。
- [ ] `Closed` かつ成果の保持を確認できる状態で、明示確認なしの登録解除を拒否し、確認ありなら `DeletedWorkspace` を返す。以後 ID で取得できず一覧にも出ないが、利用者のディレクトリは残る。

## 命令、状態、結果

- [ ] `Open` で命令を投入すると、指定入力を固定した `Queued` の仕事と受理記録を返す。`Closed` と `RecoveryRequired` では受理しない。期限切れの入力は `VersionExpired`、基準コミットまたは観測内容が変化した入力は `StaleVersion` とする。
- [ ] 受理後、開始前に参照元を変更しても runner は受理時の入力版を使う。入力は実行・回復に必要な間保持される。タイムアウトは受付時ではなく実行開始時から測る。
- [ ] 複数の `Auto` 命令を枠数を超えて投入し、適合する枠が空くと受付順に開始することを確かめる。対象ワークスペースの現世代の指定枠が使用中なら `SlotBusy`、世代違いなら `StaleSlot`。共有ビルド環境では同時に一つだけ実行し、専用の待機列を受付順に開始する。
- [ ] 正常終了コード 0 と結果保存の両方を確認して `Succeeded` とする。非ゼロ終了、タイムアウト、開始準備失敗、結果保存失敗はそれぞれ `Failed` とし、対応する `JobEnd`（`Exit`、`TimedOut`、`StartFailed`、`SaveFailed`）を返す。終了前の結果取得は `Pending`、保持期限後は `ResultExpired`。
- [ ] 待機中の中止は開始せず `Cancelled`。実行中の中止は `Cancelling` を経て適用された強制境界の停止手順が成功した後に `Cancelled`。停止手順が失敗した場合は `Unknown` とし枠を隔離する。macOS で停止手順が成功を返す条件と限界は[プロセス群の掃除](#macos-の起動前検査とプロセス群の掃除)を参照。完了と中止の競合を両順序で発生させ、先に確定した終状態を返す。
- [ ] 閉鎖または停止による終了を確認できた仕事は `Interrupted`、照合できない仕事は `Unknown` とし、どちらも終状態として結果を取得できる。保全済みの成果は参照でき、途中の固定版は `complete: false`。
- [ ] 読み取り専用命令と未実行の仕事の `output` は `None`。実行済みの書き込み命令の成果を保全できない場合は `Unavailable`。保存に成功した書き込み成果の固定版参照は枠の再利用後も期限内に有効で、保存が確定する前には公開されない。

- [ ] 読み取り専用と書き込みの各命令で、runner に標準出力と標準エラーを出させる。終了後の `JobResult.artifacts` にそれぞれ `Stdout`、`Stderr` の参照があり、`output: None` でもログの参照を失わない。保存確定前の参照は公開しない。認可済みの `get_artifact` で伏字のない元の内容、範囲、サイズとハッシュを確認し、認可外と期限切れを拒否する。保存成果の `read_saved_file` では元の全バイト、認可外、通常ファイル以外、範囲外パスと期限切れを検査する。設計上の `read_file` の各ビュー、部分範囲、認可取り消しは後段で検査する。

## 観測の一貫性と秘密情報

- [ ] テスト用の観測取得を複数ファイルの読み取り途中で止め、外部から一組の保存済みファイルを更新して再開する。更新を検知して観測を取り直し、安定後に固定された入力版を runner に渡す。テスト用の版検査で、更新前後の内容が混在せず、安定した一つの状態に一致することを確かめる。各試行中に更新を注入し続けて安定した観測を得られない場合は `Unavailable` とし、混在した版を受理・実行しない。これは観測と入力固定の検査である。保存成果の読み取りは上記の結果参照の項目で検査し、一般のファイル参照 API は後段で検査する。
- [ ] 既知の認証情報パスと明示除外パスを固定入力から除外し、未知の名前の秘密を自動識別しないことを検査する。広い読み取りと固定入力からの除外を区別して検査する。認可済みの保存成果・ログは内容により伏字にしない。

## 隔離と枠

- [ ] 命令は隔離が確認された `Open` ワークスペースのサンドボックス内でのみ開始する。隔離を用意できなければ開始せず、適切な失敗または回復待ち状態を返す。
- [ ] 書き込み命令から登録先、他の枠・作業領域、元の Git 管理領域に書き込めない。登録先の内容、index、ブランチが実行前後で変わらない。書き込み成果は Toryo 管理領域の固定版と成果物の参照として保全する。
- [ ] ファイル参照 API の範囲外リンクと、実行時の広い読み取りを区別する。リンクや別名を介しても書き込みが専用作業領域の外へ出ないことを確かめる。
- [ ] Linux では、新規ワークスペースと設定項目のない保存済みワークスペースの両方から、試験用のホスト TCP listener への接続が既定で失敗する。対象ワークスペースの `allow_network`（`Full`）方針を明示承認すると接続できる。同じ所有者の別ワークスペース、未承認の実行モード、許可を取り消した後は拒否される。許可を選び直したときは再承認を要し、過去の承認要求の再送では許可が復活しない。
- [ ] 不足・未検証の制約と影響を事前に開示し、対象ワークスペースと実行モードごとの明示承認を検査する。別のワークスペースや通常の命令承認を流用せず、条件が弱まれば再承認する。準備失敗から暗黙に制限なしへ移行せず、実際の制約と不足を結果に残す。
- [ ] Linux の既定と明示承認した `Full` の両方で、仕事からの `AF_VSOCK` の socket、io_uring、`request_key` が拒否され、仕事内で開いた loopback の listener には仕事内から接続できることを確かめる。システムコールの filter を導入できなければ命令を開始しない。対象と残る制限は[実測](#linux-のシステムコール境界の実測)を参照。
- [ ] 中止、タイムアウト、通常終了、閉鎖、監督側消失と再起動で子孫停止・成果保全・掃除を検証する。Linux の `setsid`、Windows Job 外起動、macOS の `setsid` を各バックエンドの能力に応じて試し、未検証や不足を開示する。停止手順で残留を解消できない場合や検査に失敗した場合は `Unknown`、`Quarantined` と必要に応じ `RecoveryRequired` を維持し、安全な照合まで再利用しない。
- [ ] 枠は `Idle → Leased → Cleaning → Idle` と遷移する。成果保全と runner の掃除手順が成功するまで再利用せず、再利用前に世代を進める。掃除や成果を照合できなければ `Quarantined` とし、貸し出さない。

## 要求の再送と再起動後の照合

- [ ] 同じ主体・要求 ID・操作・引数を再送すると、現在も認可される間、期限内は元の受理応答と同じ識別子を返し、二重に受理・実行しない。同じ主体と ID で操作または引数を変えると `RequestConflict`。別主体の同じ ID は別の要求として扱い、他主体の要求を照会できない。
- [ ] 未受理の ID の `get_request` は `NotFound`。開閉の受理後の処理状態は `get_request`、命令の結果は仕事 ID で照会できる。期限切れの使用済み ID は受理記録の整理後も `RequestExpired` とし、新規要求にしない。再送時に認可が失われていれば元の応答を返さない。
- [ ] 同一管理領域に二つ目の core を起動できない。受理記録、入力版、実行主体、runner 識別子、枠世代、ログ位置、成果が再起動後の照合に利用できる。
- [ ] 受理前、受理後・応答前、開始前、開始後、成果保存前後の各同期点で停止・再起動する。未受理は記録なし、受理済みは同じ ID の照会・再送で元の受理を回復し、二重実行しない。確定済み結果と保全済み成果を回復する。
- [ ] 再起動時に runner と成果を照合し、確認できた実行状態を回復する。開始前と確認できた待機分だけを、開閉状態・認可・隔離を再確認して開始できる。結果不明の仕事は `Unknown` とし、自動再実行しない。枠や残留処理を照合できなければ隔離を維持する。
- [ ] 単独起動ではクライアント切断後も仕事が継続する。内蔵起動では親の終了に伴い実行を停止し、次回起動時に同じ runner・成果照合を行う。


## 受け入れシナリオとテストの対応

`crates/toryo-core` のテストは、公開 API で状態と参照を検証する。固定入力や退避したファイルの検証にはテストの runner と一時管理領域を使う。

| シナリオ | テスト |
| --- | --- |
| 登録・取得・一覧・解除、主体別の認可と要求 ID、重複ルート・リンク・Git 管理領域の拒否、管理領域の排他 | `registration_replay_authorization_and_deletion_survive_restart` |
| 開閉の中間状態、同方向と逆方向の要求、登録先の再検査、隔離準備失敗、期限切れ要求 ID | `open_exposes_intermediate_state_and_records_backend_failure`、`opening_rechecks_registration_identity_and_expired_ids_stay_reserved` |
| 閉鎖中の受付停止、`Interrupted`、待機中の中止、再起動後の待機列と固定入力、`ConditionsChanged`、枠の競合と世代違い | `closes_running_work_and_resumes_only_queued_fixed_input` |
| 読み取り専用と書き込みの結果、標準出力と標準エラーの参照を公開する時点、枠の掃除と世代更新 | `publishes_both_log_references_only_after_storage_and_cleanup` |
| 再起動後の保存ファイルと両ログの元のバイト、所有者照合、保存パスの制約、ログ全体のサイズと SHA-256、部分・空範囲、逆順・終端超過の拒否 | `option_a_excludes_inputs_and_authorizes_durable_output_and_log_reads` |
| 並行書き込み、中止先行と完了先行、非ゼロ終了、共有ビルドの排他と待機順、タイムアウト | `parallel_outputs_and_running_cancellation_are_independent`、`shared_build_is_exclusive_across_workspaces` |
| 開始失敗、保存失敗、結果と入力の期限切れ、未受理の要求 | `start_and_output_storage_failures_report_distinct_results`、`expired_inputs_and_results_have_distinct_errors` |
| 受理記録の再送、確定済み結果、待機分、照合不能な実行と枠の隔離 | `restart_preserves_receipts_and_results_and_quarantines_uncertain_work`、`closes_running_work_and_resumes_only_queued_fixed_input` |
| 再起動後に待機中の実行方針を照合。制約の追加、理由文のみの変更、制御名のみの変更は枠を使わず `ConditionsChanged`。同一方針なら元の固定入力から一度だけ開始 | `restart_rejects_queued_jobs_when_execution_policy_changes` |
| 新規・未指定の既定値と旧真偽値 / `Denied` / `Full` の読み替え | `network_permissions_default_off_for_new_and_legacy_workspaces` |
| 成果とログの保存・掃除後に状態の保存が失敗した場合の復元と再送、バックエンド識別子の照合 | `restart_recovers_sealed_output_when_the_job_state_commit_failed`、`restart_uses_only_the_backend_that_opened_a_workspace` |
| 複数ファイルの観測中の外部保存、安定版の再取得、継続更新時の `Unavailable`、入力の既知の認証情報パスと無視ファイルの除外 | `observation_tests::concurrent_save_retries_and_pins_only_a_stable_filtered_input`、`observation_tests::persistently_changing_input_is_unavailable_without_acceptance` |
| Linux の実隔離、コマンドの引数と作業ディレクトリ、登録先への書き込み拒否、認証情報と環境変数、プロセス群の中止 | `linux_does_not_allow_a_process_runner_fallback`、`bubblewrap_isolates_jobs_and_keeps_only_committed_outputs` |
| Linux のワークスペース単位のネットワーク許可、設定項目のない保存済みデータ、承認の再起動後の維持、モード別承認、取消と再送、試験用 TCP listener への到達 | `linux_full_network_requires_workspace_policy_approval` |
| Linux の既定と明示承認した `Full` における `AF_VSOCK`、io_uring、`request_key` の拒否、x32 番号の拒否と 32-bit x86 の呼び出し口の遮断、仕事内のローカル通信、filter を導入できない場合の不起動 | `linux_jobs_reject_restricted_syscalls_and_keep_local_networking`、`linux_runner_fails_closed_when_the_system_call_filter_cannot_be_installed` |
| Windows と macOS の弱い隔離に対するワークスペース・モードごとの承認と再起動後の再利用 | `execution_approval_is_persistent_and_scoped_to_workspace_and_mode`。各 OS での実行が必要。制限の利用者への開示自体は未検証 |
| OverlayFS 向けのバックエンド境界 | `publishes_both_log_references_only_after_storage_and_cleanup`。固定入力、仕事ごとの作業パスと私有領域、掃除後も残る退避先をテスト用バックエンドで検証する |

`Runner` は `RunContext` で固定入力の `Version`、`Command`、作業ディレクトリ、ログ保存先と中止トークンを受け取る。`WorkspaceBackend` は固定入力を読み取り専用の lower として使用し、仕事ごとの作業パスの隣に upper と workdir を置ける。保存時にマウントから独立した成果を作り、掃除時にマウントと一時資源を解放する構成を取れる。

終了結果を照合する記録は、データを保存し runner の掃除手順が成功したことを確認した後に確定する。その記録の確定前に停止して実行結果を確認できない仕事は `Unknown` として保持する。差分、イベント、サーバーと MCP の切断・再接続、エージェント実行の検証は後段に回す。保存成果とログの認可済み読み取りの検査は上記の受け入れ条件に含む。

## Ubuntu の起動前拒否と CI の実行条件

Ubuntu のカーネルや AppArmor の制限で Bubblewrap の起動前検査が失敗した場合、Toryo は命令の開始を拒否する。公開 API の `SandboxUnavailableWithReason` には検査時の Bubblewrap の標準エラー出力の抜粋が含まれる。管理者が選べるホスト全体の sysctl と、Bubblewrap に適用範囲を絞った AppArmor プロファイルは [API v0 契約](toryo-core-api-v0.md#ubuntu-で-bubblewrap-が起動できない場合)を参照。Toryo 自体は設定を変更しない。

実 Bubblewrap を検証する CI では、GitHub ホスト型 Linux runner の実行中に限り、存在する対象 sysctl を必要に応じて変更する。両キーの変更前後の値は `linux-user-namespaces.log` に残す。この構成での合格が示す範囲は、記録された runner 設定の下での動作まで。制限の有無にかかわらず、既定設定のままの Ubuntu での動作は個別に検証する。開始前拒否ゲートは runner の隔離能力を制御して実行し、子の開始、受付記録、仕事ディレクトリがいずれも発生しないことを確認する。

## Linux のネットワーク許可の検証

`TORYO_REQUIRE_BUBBLEWRAP=1 cargo test -p toryo-core --test linux_syscalls -- --nocapture` で、Bubblewrap を実際に起動して検証する。この設定では Bubblewrap の起動前検査に失敗した場合もテストが失敗する。標準ではホストの IPv4 loopback 上で試験所有の TCP listener に接続する。ホストのインターフェースに割り当てられた IPv4 アドレスを `TORYO_TEST_NETWORK_ADDRESS` に指定すれば、そのアドレスでも同じ検証を行える。接続できた仕事からは試験用のバイト列を受信し、拒否された仕事からの接続は listener に現れないことを確かめる。

## Linux のシステムコール境界の実測

2026-12-04 に WSL2（x86_64、Linux 6.18.58.1、`CONFIG_IA32_EMULATION=y`、`CONFIG_X86_X32_ABI=y`）と Bubblewrap 0.11.1 で測定した。`crates/toryo-core/tests/linux_syscalls.rs` が公開 API を介して probe の戻り値を記録する。表はネットワークを許可しない条件での先行記録である。基準 `d2a26fd292da45eb03964a7875ebdeda8b9e8a4a` の filter なしの生ログは失われており、その欄は報告のみ。filter ありの既定と `Full` には後続の `519f39c9f2deb8348dcdd44a62c7d4e65221e109` の保存ログがあり、ホスト loopback とホスト NIC 宛の検査を含む。

| 仕事内の操作 | filter なし | filter あり |
| --- | --- | --- |
| `socket(AF_VSOCK)`、stream と seqpacket。stream は type の flag 付き、family の上位 bit 付きも確認 | 作成できた | `EPERM` |
| 同、datagram | `ENODEV` | `EPERM` |
| `socketpair(AF_VSOCK)` | `EOPNOTSUPP` | `EPERM` |
| 仕事内で exec した Python の `socket(AF_VSOCK)` と `io_uring_setup` | どちらも作成できた | どちらも `EPERM` |
| `io_uring_setup` | ring を作成できた | `EPERM` |
| 無効な descriptor を渡す `io_uring_enter` / `io_uring_register` | `EBADF` / `EINVAL` | どちらも `EPERM` |
| x32 番号の `socket(AF_VSOCK)` / `io_uring_setup` | どちらも作成できた | どちらも `EPERM` |
| 存在しないキーの `request_key`（x86_64 と x32、callout は null） | 未測定 | どちらも `EPERM` |
| 32-bit x86 の呼び出し口（`int 0x80`）の `socket(AF_VSOCK)` | 作成できた | 呼び出した process が `SIGSYS` で終了 |
| `/proc/self/status` の `Seccomp` / `NoNewPrivs` | 0 / 1 | 2 / 1 |
| 仕事内の IPv4 TCP（同一 process 内、仕事内の別 program から）、IPv4 UDP、`::1` の TCP | 成功 | 成功 |
| Unix の socketpair と path socket の通信、netlink route socket の作成 | 成功 | 成功 |
| 試験 process が `seccomp(2)` を拒否する状態での起動 | filter がなく、命令が実行された | 開いた後の仕事は `StartFailed` で実行なし。新しい core は開く操作が `SandboxUnavailable` |

残る制限と未検証:

- `AF_VSOCK` の観測は socket の作成までである。この host では local CID への bind が `EADDRNOTAVAIL` となり、試験用の listener を用意できないため、接続は試していない。host の CID には接続していない。VM socket を介した host の service への到達と、WSL2 で Windows の命令を起動できるかは未検証。試験は local listener を用意できる host でも、その listener だけを接続先とする。
- aarch64 はビルド・実行ともに未検証。GitHub の `ubuntu-24.04` での候補 SHA の実測は native CI で取得する。
- filter は拒否する呼び出しを列挙する方式で、ほかのアドレスファミリーとシステムコールは通る。Codex が通信を禁止する構成で追加して拒否する `ptrace`、`process_vm_readv`、`process_vm_writev` は含まない。`request_key` の試験は、callout に null を渡して存在しないキーを検索し、戻り値だけを確認する。host の helper の起動や service への接続は試験の対象外とする。
- 32-bit の実行ファイルと、io_uring や `request_key` を代替なしで必要とする program は仕事内で動かない。
- 呼び出し側が組み込む独自の `Runner` と `ProcessRunner` には、この filter がない。

## macOS の起動前検査とプロセス群の掃除

[CI run 47241475874](https://github.com/momota1029/fuzukue/actions/runs/47241475874) では、シェルの準備完了後に子の終了状態を取得できなかった。現時点で最も証拠に合う仮説は、終了済みでまだ回収していないリーダーしかいないプロセス群にシグナルを送り、Darwin が `EPERM` を返したこと。失敗時の掃除の errno はその実行に残っておらず、この原因と修正の効果は macOS 実機で未確認。次の native CI で起動前検査が失敗した場合は、`macos-startup-diagnostics.log` に掃除の段階、errno、プロセス群へのシグナルの errno、および観測できた子の終了状態を残す。[XNU のプロセス群へのシグナル処理](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_sig.c#L1690-L1713)

初期プロセスグループの掃除はベストエフォートとする。リーダー回収後の読み取り専用検査 `getpriority(PRIO_PGRP, …)` が `ESRCH` を返すと掃除を終える。XNU のソース上、初期グループへの加入が処理中の場合、グループのメンバーが一時的に見つからず、`ESRCH` が返った後に加入が成立し得る。この競合では、まれに完了報告後も子孫が初期グループに残り、書き込みモードの成果が保存されて枠が再利用された後も、ワークスペース内の書き込み可能なファイルを変更し続けることがある。初期グループから離脱したままの子孫が残るという既知の制限とは別の事象である。Seatbelt の継承規則から、残った子孫にも元のサンドボックス制約が適用されると見込む。この競合自体と、その際の制約継承は macOS 実機で未検証。[XNU の優先度検査](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_resource.c#L211-L229)・[プロセスグループへの加入処理](https://github.com/apple-oss-distributions/xnu/blob/xnu-11417.140.69/bsd/kern/kern_proc.c#L2472-L2548)・[Apple のサンドボックス継承の説明](https://developer.apple.com/forums/thread/747499)

`macos-15` の `cleanup_regression_` 10 件では、リーダーだけの終了、リーダー回収後の検査で残留が見つかり解消できない場合、および検査自体が失敗する場合を確認する。掃除が未解決の場合は `Unknown` とし、ワークスペースの枠は隔離して再利用せず、書き込み成果を公開しない。加入が検査後に完了する競合はこのゲートの再現対象に含まれない。

## 先行証拠と候補のゲート

| 項目 | 先行証拠 | 候補で実行するゲート |
| --- | --- | --- |
| ワークスペース、命令と状態、保存成果・ログ、認可、要求の再送と回復 | テスト対応表の制御 runner と公開 API の各検証。初回と再起動後の実行方針は制約レポートを含めて照合する。 | 3 OS の shared core suite。 |
| Linux の隔離、停止、掃除・枠再利用 | 実 Bubblewrap で検証する。古い filter なしの baseline は報告のみ。 | 実 Bubblewrap ゲートと開始前拒否ゲート。 |
| Linux のネットワーク許可と syscall 制約 | `519f39c9f2deb8348dcdd44a62c7d4e65221e109` の保存ログで host loopback と host NIC の両条件を確認。SHA-256 目録で照合できる。 | `linux_syscalls` 全 5 件。ホストの非ループバック IPv4 を指定して試験 listener への到達を検査する。 |
| macOS の Seatbelt とネットワーク許可 | `a648045c793fb8ae158ef1d8db12b8593ff00205` の Linux 22 件成功と macOS / Windows の cross-check は作業報告のみ。macOS の実行結果は未取得。 | Seatbelt launcher 1 件、ネットワーク 3 件の [native CI](toryo-core-ci-acceptance-map.md)。 |
| Windows の AppContainer、Job Object、認証情報、結果保存、ネットワーク | [先行検証](../experiments/toryo-windows-public-api-verification.md) で実行元 SHA を特定できる。ホスト loopback は拒否、仕事内の TCP loopback は先行実験で到達。標準ユーザーの対話デスクトップは未検証。 | 全 core test と public API の exact ゲートで既定の拒否と承認後の外向き通信を確認する。 |

設定と許可の比較対象には、公式 Codex CLI prerelease `rust-v0.175.0-alpha.27` と移植元 `b5f14a17b37bfe554022d900ba130227377fc5f1` を記録する。[ソースと測定の範囲](../experiments/toryo-codex-sandbox-comparison.md)
