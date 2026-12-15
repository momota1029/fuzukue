# 環境セットアップと配置契約（2026-12-09）

> 履歴注記（2026-12-16 / TODO 204）。旧サーバー、旧クライアントとそのビルド手順に関する記述は当時の記録です。

## 目的と範囲

本書は、署名済み feed から fuzukue を導入する将来の downloader に先立ち、environment-setup の配置契約を定める。新規導入では、先行する setup と後続 downloader が、同一入力に対してパス・ファイル・権限・内容が一致する初期ディスク状態を作ることを受け入れ基準とする。Tailscale 経由で push した初回導入、server が配信した更新、将来の公開ダウンロードのいずれにも、setup と同じ配置契約を適用する。配送経路によって root、版スロット、状態・設定の配置や権限を変えない。setup の対象には、既存稼働環境を新配置へ移行する一回限りの手順も含む。

本書の範囲は仕様に限る。Windows の通常起動、更新、復旧は署名済み release EXE が担い、PowerShell やコンソールを起動しない。Windows／WSL の実行ファイルは利用者権限で実行する。管理者権限が必要な OS 登録が判明した場合は、理由を明示して別途合意する。

## 根拠と確度

参照した実装基準は origin/main の `43af2eea047b16acfab563742a3e458b909bf24f`（短縮 SHA `43af2eea`）。指定された Windows launcher、remote client、release sequence 9、cutover 文書、および作業ツリーにある fixed-feed host audit を調査した。指定 SHA に fixed-feed audit はなく、その監査結果は未コミット文書の読み取り専用観測として扱う。作業ツリーには他の未コミット変更があるため、本書の実装判断には採用していない。

Windows launcher 仕様は、version directory に client/server を不変配置し、`state.json` の current／previous、署名済み channel、manifest、artifact、protocol、journal、rollback を扱う将来設計を示す。これは origin/main に全て実装済みという意味ではない。現行 main の update install は schema 1 の状態を扱うが、初回 EXE 導入一式の完成した配置仕様はない。以下で「提案」とした名前・経路は、downloader と EXE の実装前に固定する必要がある。

## 推奨方式

Windows／WSL host 用の一回限りの入口を `environment-setup.ps1` とし、WSL は同じ PS1 から `wsl.exe --distribution <distro> --user <user> --exec` を通じて初期化する。WSL の作業は小さな companion `.sh` としてリポジトリ／配布物に置き、PS1 が検証済みのファイルを一時場所へ置いて明示引数で実行する。実行前に distro、user、architecture、Linux filesystem 上の配置先を確認し、結果コードを検査する。Windows 用 PS1 は Linux filesystem を直接編集しない。

この方式は Windows と WSL の導入を一つの再実行可能な入口にまとめ、Linux バイナリを NTFS／DrvFS ではなく WSL の私有 filesystem に置ける。別々の手動手順による設定差も抑えられる。companion shell は初回 setup 専用であり、起動・更新・復旧の経路では呼ばない。単一 PS1 に shell 内容を埋め込む方式は、引用・改行・標準入力の境界が増えるため採用しない。

通常の新規導入では、利用者が更新公開鍵の fingerprint を独立した既知の信頼経路の値と目視で照合し、一致を確認してから pin する。setup は照合用の値とその出所を表示し、確認結果を明示入力として受け取る。ZnO の初期信頼は後述の配送手順に従う。

## 初回インストールの配置契約

既存の新配置が完全で入力と一致する場合、setup は検証だけ行う。旧配置を検出した場合は「既存稼働環境の移行」に従う。不完全な配置や出所不明のファイルを検出したときは、内容を初期化・上書きせず停止する。

### Windows host

Windows host と Windows client-only は、ユーザー単位の root を `%LOCALAPPDATA%\Fuzukue` に統一する。表中の相対パスはこの root を基準とする。

| パス | 役割／初回の所有者 |
|---|---|
| `update-install\` | updater の管理ディレクトリ。setup が作成する。 |
| `update-install\state.json` | updater が読む schema 1 の installation state。新規導入時は setup が署名検証後に初期状態を作る。current／previous は revision、digest、protocol を記録する。次版適用時に updater が current を切り替え、直前の一版を previous として保持する。 |
| `update-install\versions\<revision>\` | 署名済み feed で検証した Windows client/server 等の不変版スロット。更新は新しいスロットを作る。 |
| `update-install\update-feed-source` | HNO3 等で使うローカル feed と channel の参照。setup が保存する。remote client の更新は既存の認証済み server 接続を使う。 |
| `update-install\trusted-keys\<key-id>.pub` | Ed25519 更新公開鍵の保存先案。setup が確認済みの鍵と channel を pin する。署名用秘密鍵は導入先に配布しない。 |
| `update-install\installation.lock`、`update-install\journal\`、`update-install\staging\` | updater が必要時に作成する排他・復旧・検証用領域。 |
| `logs\` | setup／updater／client の診断ログ。setup がディレクトリを用意し、EXE がログファイルを作る。資格情報は記録しない。 |
| `client\config\`、`client\state\` | client 設定と client 固有の状態・キャッシュ。初回起動時に必要なものを作る。秘密の資格情報は利用者単位の Windows の保護機構で管理する。 |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\` | ユーザー単位の起動ショートカットの登録先。表示名は `Fuzukue`、ファイル名は `Fuzukue.lnk`。検証済み current の `fuzukue-client.exe` を直接指す。更新時は updater が既知の登録を安全に切り替える。 |
| Task Scheduler／Startup | 標準構成では登録しない。 |

HNO3 の既存 publisher が管理する Windows 共有 feed の移行先は「既存稼働環境の移行」で定める。remote client の配送経路は後述する。インストール済み EXE は署名済み channel manifest、release manifest、artifact を読み取り専用で扱う。

### WSL host

インストール、版スロット、更新状態、実行時状態を Linux filesystem 上の `~/.local/state/fuzukue` に統一する。既存の `update-install/` の相対構成を保って状態と版をまとめて移せるため、`~/.local/lib/fuzukue` に別のインストール root は作らない。WSL へ配置する Linux x64 実行ファイルは Toryo と server とする。

| パス | 役割／初回の所有者 |
|---|---|
| `~/.local/state/fuzukue/update-install/` | updater の管理ディレクトリ。以下の更新用相対パスはここを基準とする。 |
| `state.json` | Windows と同じ schema 1 の current／previous と role version、digest、protocol。新規導入時は setup が署名検証後の初期状態を作り、後の遷移は updater が書く。 |
| `versions/<revision>/` | 検証済みの不変 Toryo／server スロット。前版を一つ保持する。 |
| `update-feed-source`、`trusted-keys/<key-id>.pub` | feed／channel の参照と更新公開鍵の pin。setup が保存する。公開鍵ファイル名は案とする。 |
| `installation.lock`、`journal/`、`staging/` | updater が必要時に作成する排他・復旧・検証用領域。 |
| `~/.local/state/fuzukue/` | 実行時状態の root。新規作成時は mode 0700 とし、キャッシュとログもこの配下に置く。 |
| `~/.config/fuzukue/` | 利用者単位の設定。 |
| WSL 自動起動 | systemd user unit や shell profile の自動起動登録は標準では作らない。Windows server EXE が必要時に `wsl.exe --exec` で WSL worker を起動・管理する。 |

WSL feed は、対象端末で読める immutable signed feed URL か、Windows host の共有 feed のいずれかにする。共有 feed を使う場合も feed は読み取り専用として扱い、Linux 用 artifact をコピーした後は Linux filesystem から実行する。Windows 側だけの hash 検証を WSL での実行許可根拠にせず、Linux 側でも同一 manifest、key、hash、sequence を検証する。実行可能 mount、distro、architecture の要件を満たさない場合は停止する。

## Windows client-only（ZnO）

ZnO では Windows と同じ `%LOCALAPPDATA%\Fuzukue` 配下に client だけを配置し、client の版スロット、設定、状態、ログを使う。server、Toryo、WSL、host 側の更新状態は配置しない。ショートカットから client を起動し、認証済みの remote に接続する。

remote client の初回導入では、Tailscale 上で対象ノードの同一性を確認し、client と更新公開鍵を送り手から push する。この配送を fuzukue の正式なサポート対象とする。HNO3 の Windows 側から `ssh ZnO` で ZnO へ渡す現行経路がその例であり、ZnO では Tailscale のノード同一性を初期信頼の起点とする。remote enrollment に必要な device 専用秘密鍵と server TLS pin は既存の remote client 仕様に従って取り扱う。Windows 上の秘密の資格情報は利用者単位の保護された保存先に渡す。setup は秘密鍵を独自生成・再発行せず、必要な enrollment 情報が揃うまで remote 接続を開始しない。

導入後は、fuzukue-server が client の既存の認証済み接続を使って、署名済み manifest と artifact を配信する。client は pin した更新公開鍵で署名を検証し、channel／sequence、platform、role、artifact の hash と protocol を確認してから適用する。HNO3 側はローカル feed を維持する。

## Linux client-only（Ubuntu）

知人の Ubuntu 端末向けに、ZnO と同様に認証済みの remote に接続する client-only パッケージを用意する。対象 Ubuntu のアーキテクチャ向け Linux client ビルドターゲットと、配布用 artifact の生成が前提となる。Tailscale で到達できる Ubuntu には同じ初回配送を適用する。知人の Ubuntu のように到達できない端末の初回導入は、後続段階の公開ダウンロード経路で扱う。導入後は同じ認証済み接続で更新を受け取る。server、Toryo は同梱せず、client 起動時にも開始しない。

| パス／登録 | 役割 |
|---|---|
| `$XDG_STATE_HOME/fuzukue/`（既定 `~/.local/state/fuzukue/`） | client の実行時状態とログ。client のインストールを版管理する場合は `update-install/versions/<revision>/` を同じ root 配下に置く。 |
| `$XDG_CONFIG_HOME/fuzukue/`（既定 `~/.config/fuzukue/`） | remote 接続先等の client 設定。 |
| `$XDG_DATA_HOME/applications/`（既定 `~/.local/share/applications/`） | 利用者単位の `.desktop` エントリ案。インストール済み client を直接起動する。 |
| 自動起動 | 登録しない。 |

秘密の資格情報の保存先は未決とし、デスクトップの Secret Service 対応キーリングと、利用者専用ディレクトリに置くファイル（ディレクトリ mode 0700、ファイル mode 0600）を候補とする。保護方式は対象端末のキーリングの有無とログイン時の利用可否を踏まえて決める。

## 既存稼働環境の移行

1. **事前調査。** Windows／WSL 両方の旧・新パス、ショートカットの対象・引数・作業ディレクトリ、稼働プロセス、所有者と権限、設定と資格情報の保存先、`state.json` の schema・sequence・current／previous・保留状態、版スロット、feed の参照元と publish 経路を読み取り専用で棚卸しする。秘密の内容は表示しない。Windows／WSL の server、client、worker、updater、publisher が稼働中、または更新トランザクションが進行中なら setup を停止し、それらが停止・解消されてから再開する。作業中も旧経路からの起動・公開を止める。
2. **対応表と衝突確認。** Windows は `%LOCALAPPDATA%\Fuzukue-SelfUpdate` 配下を `%LOCALAPPDATA%\Fuzukue` 配下の対応先へ移す。既存の client 設定・状態は新配置の `client\config\`／`client\state\` へ対応付ける。WSL は `~/.local/state/fuzukue-self-update` 配下を `~/.local/state/fuzukue` 配下へ移す。移行項目ごとに移動元と移動先、事前の状態、検証条件を永続的な移行記録に残す。共有の親ディレクトリが既にある場合は子ごとに確認し、ファイルや移動単位の宛先に既存内容があれば停止する。由来不明の内容や移行先を確定できない項目も停止条件とする。
3. **データ移動。** 同一ボリュームでは上書きなしの rename で移動する。別ボリュームが判明した場合は、権限と完全性を保持できる移行方法が確認できるまで停止する。会話、添付、workspace、承認、設定、資格情報、`state.json`、current／previous の実体と参照、更新履歴を保持する。OS が管理する資格情報は元の保護を保ったまま新 client から利用できることを確認する。`state.json` を初期化せず、データベースを移す場合は関連ファイルも一組として扱う。
4. **feed と経路の切替。** HNO3 の Windows 共有 feed は `%LOCALAPPDATA%\Fuzukue\update-feed` に移す。監査時の HNO3 ユーザーでは Windows から `C:\Users\momot\AppData\Local\Fuzukue\update-feed`、WSL から `/mnt/c/Users/momot/AppData/Local/Fuzukue/update-feed` として参照する。Windows と WSL の `update-install/update-feed-source` をこの同じディレクトリへ向け、main の publisher の publish 経路と fuzukue-server の client 更新配信元も移行後の共有 feed を指すようにする。別系統の WSL ネイティブ feed は `~/.local/state/fuzukue/update-feed` に独立して移し、これを明示的に参照する経路も更新する。各 feed の `channels/`、`releases/`、`history/` と署名を保つ。publish 設定の signing-key パス、引き継ぐ launcher／worker 設定の state パス、明示的な feed override も棚卸しし、切替後に使う参照を移行前値と照合して更新する。両 platform の updater と fuzukue-server が新しい参照先の feed を読めること、署名と sequence が維持されていること、publisher の設定と権限が移行先を指していることを確認する。
5. **起動経路の切替。** 新しい版配置と設定・資格情報へのアクセスを検証してから、ユーザー単位の Start Menu に検証済み current の `fuzukue-client.exe` を直接指すショートカットを登録する。旧 `Fuzukue Self Update.lnk` は、事前に記録した PowerShell 登録と一致すると確認できたものだけを退役させる。同名で切り替える場合は確認済みの旧登録を先に退避する。既存の別登録と衝突した場合は停止する。Windows／WSL の起動と状態の引き継ぎを確認してから完了とする。
6. **再開。** Windows／WSL 両側の進捗を移行記録に残し、各項目の実行前後の状態を照合して再開する。移動済みと扱うには、旧パスがなく、新パスの内容・権限が記録と一致することを確認する。切替済みの参照も記録と照合して再変更を省く。片側だけ移行済みの場合や記録にない差異がある場合は初期化や削除で解消せず、検証できた地点から再開するか、衝突として停止する。両側の完了を検証できた再実行では変更しない。

### 旧パス参照の更新対象

origin/main の `43af2eea` を対象に、`Fuzukue-SelfUpdate` と `fuzukue-self-update` を大文字・小文字を区別して検索した結果を示す。後続実装では既定値と運用例を更新し、移行元や監査時点の観測として記録した旧パスはその用途が分かるように記す。

| ファイル | 参照と後続作業 |
|---|---|
| `crates/secretaire/src/service.rs` | `50-fuzukue-self-update.conf` は systemd drop-in のファイル名。既存登録との互換性を確認する。 |
| `scripts/install-self-update-windows.ps1` | Windows の `Root` と WSL の `WslState` の既定値。新 root への切替と、その既定値を使う場合の検査を更新する。 |
| `docs/launcher-registration-inventory-2026-12-08.md` | 旧ショートカット、root、feed、鍵のパス、publish 経路の観測。新しい運用値を追記する。 |
| `docs/update-cutover-to-main-2026-12-08.md` | cutover 手順の Windows／WSL 引数、起動例、feed・publish パス。新配置で使う手順を更新する。 |
| `docs/windows-exe-launcher-spec-2026-12-08.md` | installation state の観測パス。観測時点を明記し、新 root の仕様を参照する。 |

## 新規導入の再実行

1. platform、channel、配送経路、初期信頼の入力、対象となる WSL distro／user、既存の root と登録を読み取り専用で検査する。
2. staging で channel signature、鍵の pin、platform、role、size、hash、sequence、protocol を検証する。検証が完了してからファイルを atomic rename で配置し、初期 state を一度だけ作る。
3. 既存の新配置が完全で一致するときは検証だけ行う。不一致や既存データとの衝突時は停止する。Windows／WSL を一緒に導入する場合は、完了記録と各側の revision／digest を照合し、両方の配置を確認して完了とする。

## 新規導入時の setup と初回起動の分担

| 項目 | setup | EXE 初回 run |
|---|---|---|
| install root、trusted key pin、feed pointer、検証済み初期 version slots、initial `state.json` | 作成 | 読み取り・検証 |
| user data / config、credential、既存会話・添付・workspace | 作成しない。既存物は触れない | 必要な新規 config/cache のみ作成。既存値は移行契約なしに更新しない |
| log directory | 親を作成 | log file を作成。secret を記録しない |
| 起動登録 | Windows の直接起動ショートカットを作成。Ubuntu client-only では `.desktop` エントリを提案 | 登録から client を起動できる |
| WSL user service / profile hook / scheduled task | 作成しない | 作成しない |
| locks、staging、journal、update result | placeholder を作成しない | 更新・復旧操作時に作成 |
| server runtime state、workspace routes、ready record | 作成しない | server 初回起動時に必要なものを作成 |
| remote credential | 指定の配送・enrollment 手順を利用し、生成・再発行は行わない | enrollment 済み資格情報を保護された保存先から読む |

## 確認済みの事実

- origin/main の対象 commit は `43af2eea` である。
- 既存の Windows launcher 仕様は、`update-install\state.json` の current／previous、一つの前版、不変版スロット、直接起動する client ショートカット、署名済み feed、journal を扱う。
- cutover 文書と fixed-feed audit は、Windows／WSL の既存 root、両側の `update-feed-source`、HNO3 の共有 Windows feed と別系統の WSL ネイティブ feed を記録する。値や登録は観測時点のものであり、移行前に再確認する。
- remote client 仕様は ZnO を client-only とし、専用秘密鍵、server TLS pin、更新鍵 pin の安全な受け渡しを定める。既存 archive の適合性は導入前に検証する。
- fixed-feed audit と本書の調査では、署名用秘密鍵や credential ファイルの内容を読んでいない。

## 決定事項（2026-12-09）

### 配送と更新の順序

1. Tailscale 経由で別端末へ client と更新公開鍵を push する機能を、remote client の初回導入を担う fuzukue の正式な機能とする。現行の HNO3 Windows から `ssh ZnO` への配送がその例であり、ZnO は Tailscale のノード同一性を初期信頼の起点とする。
2. 初回導入後は、fuzukue-server が既存の認証済み接続を通じて更新を配信する。client は署名済み manifest と artifact を検証して適用する。HNO3 はローカル feed ディレクトリを維持し、server の配信元として使う。
3. Tailscale で到達できない端末への初回導入用に、公開ダウンロード先を後続段階で設ける。GitHub Releases に署名済み artifact を載せる方式が候補となる。いずれの経路にも同じ配置契約を適用する。

### 配置と移行

- WSL のインストール・状態 root は `~/.local/state/fuzukue` とし、版スロットも配下に置く。WSL 用 client の初回配置は行わない。
- Windows host と Windows client-only は `%LOCALAPPDATA%\Fuzukue` に統一する。更新状態・版スロット、ログ、client 設定・状態を子ディレクトリで分け、起動はユーザー単位の Start Menu から EXE を直接指す。
- 通常の新規導入では、更新公開鍵の fingerprint を目視で照合する。
- 知人の Ubuntu 向けに remote 接続専用の Linux client パッケージを用意する。利用者単位の起動経路を設け、自動起動は登録しない。
- Windows のユーザー単位の Start Menu ショートカットは、表示名を `Fuzukue`、`.lnk` ファイル名を `Fuzukue.lnk` とする。
- 一回限りの setup に、稼働環境の Windows／WSL の旧 root、固定 feed の参照・publish 経路、旧 PowerShell ショートカットの移行を含める。

## 未決事項

1. **Fingerprint の照合経路。** 通常導入で比較元をどの既知端末・配布経路から取得するか、表示形式と公開鍵ファイルの最終パスを決める。
2. **Linux client の資格情報保存先。** 対象 Ubuntu の環境を確認して、キーリングまたは利用者専用ファイルなどの保存方式を決める。
