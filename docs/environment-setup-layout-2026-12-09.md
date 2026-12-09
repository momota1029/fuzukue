# 環境セットアップと配置契約（2026-12-09）

## 目的と範囲

本書は、署名済み feed から fuzukue を導入する将来の downloader に先立ち、初回導入用 environment-setup の配置契約を定める設計案である。先行する setup と後続 downloader は、同じ初期ディスク状態を作る。downloader の受け入れ基準は、同一入力に対する setup の結果とのパス・ファイル・権限・内容の一致とする。

今回は仕様のみを定める。PowerShell／shell スクリプトは作らない。setup は一度だけ初期配置と必要な OS 登録を行う。通常起動、更新、復旧は署名済み release EXE が担い、PowerShell やコンソールを起動しない。Windows／WSL の EXE は利用者権限で実行し、管理者権限は標準経路に含めない。管理者権限が必要と判明した OS 登録は別途合意し、理由を明示する。

## 根拠と確度

参照した実装基準は origin/main の `43af2eea047b16acfab563742a3e458b909bf24f`（短縮 SHA `43af2eea`）。指定された Windows launcher、remote client、release sequence 9、cutover 文書、および作業ツリーにある fixed-feed host audit を調査した。指定 SHA に fixed-feed audit はなく、その監査結果は未コミット文書の読み取り専用観測として扱う。作業ツリーには他の未コミット変更があるため、本書の実装判断には採用していない。

Windows launcher 仕様は、version directory に client/server を不変配置し、`state.json` の current／previous、署名済み channel、manifest、artifact、protocol、journal、rollback を扱う将来設計を示す。これは origin/main に全て実装済みという意味ではない。現行 main の update install は schema 1 の状態を扱うが、初回 EXE 導入一式の完成した配置仕様はない。以下で「提案」とした名前・経路は、downloader と EXE の実装前に固定する必要がある。

## 推奨方式

Windows 用の一回限りの `environment-setup.ps1` を唯一の入口とし、WSL は同じ PS1 から `wsl.exe --distribution <distro> --user <user> --exec` を通じて初期化する。WSL の作業は小さな companion `.sh` としてリポジトリ／配布物に置き、PS1 が検証済みのファイルを一時場所へ置いて明示引数で実行する。実行前に distro、user、architecture、Linux filesystem 上の配置先を確認し、結果コードを検査する。Windows 用 PS1 は Linux filesystem を直接編集しない。

この方式は Windows と WSL の導入を一つの再実行可能な入口にまとめ、Linux バイナリを NTFS／DrvFS ではなく WSL の私有 filesystem に置ける。別々の手動手順による設定差も抑えられる。companion shell は初回 setup 専用であり、起動・更新・復旧の経路では呼ばない。単一 PS1 に shell 内容を埋め込む方式は、引用・改行・標準入力の境界が増えるため採用しない。

PS1 は引数を持つ非対話モードを基本とし、確認が必要な信頼鍵 fingerprint は曖昧な既定値で進めず明示比較を要求する。自動化用に fingerprint／channel を別経路で提示できる設計とし、出所を画面に表示する。setup 自身の表示は setup の真正性を証明しない。

## 初回インストールの配置契約

以下は新規ユーザー用の提案である。既存環境で同じパスが既に存在する場合、setup は中身を調べる前に削除・置換・初期化してはならない。整合する完全なインストールなら再利用し、不完全・不明・異なる版なら停止して診断する。既存の会話、添付、workspace、承認、設定、資格情報は常に保存する。バックアップ先へ勝手に移動する設計にもせず、既存データを上書きしない。

### Windows host

標準ユーザーの install root は `%LOCALAPPDATA%\Fuzukue-SelfUpdate` とする。これは 2026-12-08 の launcher 仕様と live layout audit に現れる root である。新規に確定する子名は downloader と EXE が共有する契約として扱う。

| パス | 役割／初回の所有者 |
|---|---|
| `%LOCALAPPDATA%\Fuzukue-SelfUpdate\update-install\` | updater の管理 root。setup が作成する。 |
| `update-install\state.json` | updater が読む schema 1 の installation state。初回は setup が署名検証後に初期状態を作る。current／previous は revision と digest、protocol を記録する。次版適用時に updater が current を切り替え、直前の一版を previous として一つだけ保持する。 |
| `update-install\versions\<revision>\` | 提案する immutable version slot。初回は feed から検証した Windows client/server 等を配置する。更新は新 slot を作り、検証完了まで既存 slot を変更しない。実際の layout 名は既存 install 実装との照合が必要。 |
| `update-install\update-feed-source` | 選択 channel/feed の参照。setup が作成する。live audit では Windows と WSL の両 pointer が同じ feed を選ぶ。 |
| `update-install\trusted-keys\<key-id>.pub` | 提案する Ed25519 trusted public key の保存先。setup が公開鍵と channel を pin する。fingerprint を独立した既知の信頼経路と比較して一致した場合だけ作成する。秘密鍵は受領・生成・保存しない。 |
| `update-install\installation.lock`、`journal\`、`staging\` | updater の lock、durable transaction journal、検証済み一時配置。必要になった時に EXE が作成し、setup は空の placeholder を作らない。 |
| `%LOCALAPPDATA%\Fuzukue-SelfUpdate\logs\` | 提案する setup/updater/client の診断ログ。setup が directory を用意し、EXE が初回起動時に log file を作る。token、秘密鍵、enrollment response は記録しない。 |
| `%LOCALAPPDATA%\Fuzukue\` | 提案する user-scoped client 設定・状態領域。初回 EXE が必要な設定や cache を作成する。正確な設定 schema と log の最終配置は client 実装前に固定する。 |
| `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Fuzukue.lnk` | 提案する per-user 起動 shortcut。setup が検証済み version の `fuzukue-client.exe` を直接指す shortcut を作る。更新時は updater が安全な一時 shortcut を作って置換する。 |
| Task Scheduler / Startup | 標準構成では作らない。仕様は client shortcut から直接起動する。自動常駐が必要になった場合のみ、ユーザー単位の登録を別途決める。 |

Windows の現在の live audit は `Fuzukue Self Update.lnk` から PowerShell script を呼ぶ旧登録であり、提案する EXE shortcut とは別物である。新しい setup は旧 shortcut を黙って上書き・削除しない。移行処理は別の明示的な作業とする。

Feed の実データ配置は環境依存である。live audit 時点では feed directory が `%LOCALAPPDATA%\Fuzukue-SelfUpdate\update-feed`、channel manifest が `channels\dogfood\manifest.json`、過去 release が `releases\<revision>\`、channel history が `history\dogfood\` にあった。これは既存 publisher 用 feed の観測であり、一般 downloader の固定 URL や各利用者の install root と同一視しない。setup は feed source と channel を明示して保存する。signed channel manifest と release manifest／artifact は updater が読み取る feed 上のデータであり、インストール済み EXE が feed manifest を書き換えない。

### WSL host

Linux 用 install root と state root は Linux filesystem 上に置く。提案する初期値は `$HOME/.local/lib/fuzukue` と `$HOME/.local/state/fuzukue`。既存 cutover／live audit では updater state は `$HOME/.local/state/fuzukue-self-update/update-install`、現在の WSL feed pointer は `update-install/update-feed-source` にあった。この実在名を互換対象にするか、新しい root に統一するかは未決であり、downloader 実装前に一つへ決定する。特に二つの state root を同時に作らない。

| パス | 役割／初回の所有者 |
|---|---|
| `$HOME/.local/lib/fuzukue/update-install/` | 提案する updater 管理 root。setup が作成する。既存の `fuzukue-self-update` を採用する場合は同 root 名へ統一する。 |
| `state.json` | Windows と同じ schema 1 の current／previous と role version、digest、protocol。setup が署名検証後の初期 state を作り、後の遷移は updater が書く。 |
| `versions/<revision>/` | Linux x64 の immutable Toryo/server artifact。初回に setup が signed manifest と hash を確認して配置する。前版は一つだけ保持する。 |
| `update-feed-source`、`trusted-keys/<key-id>.pub` | feed/channel pointer と public-key pin。setup が作成する。live layout は Windows feed を `/mnt/c/Users/momot/AppData/Local/Fuzukue-SelfUpdate/update-feed` として参照していた。これは当該 host の観測値で、他端末に固定しない。 |
| `installation.lock`、`journal/`、`staging/` | Linux updater が必要時に作成する排他・復旧・検証用領域。 |
| `$HOME/.local/state/fuzukue/` | 提案する run state、cache、ログ。setup が private directory（mode 0700）を作り、EXE が初回 run file を作成する。log は資格情報を含めない。 |
| `$HOME/.config/fuzukue/` | 提案する user config。初回 EXE が必要な場合に作る。remote client の秘密情報はここに平文保存しない。 |
| WSL autostart | systemd user unit や shell profile の自動起動登録は標準では作らない。Windows server EXE が必要時に `wsl.exe --exec` で WSL worker を隠し起動・管理する。 |

WSL feed は、対象端末で読める immutable signed feed URL か、Windows host の共有 feed のいずれかにする。共有 feed を使う場合も feed は読み取り専用として扱い、Linux 用 artifact をコピーした後は Linux filesystem から実行する。Windows 側だけの hash 検証を WSL での実行許可根拠にせず、Linux 側でも同一 manifest、key、hash、sequence を検証する。実行可能 mount、distro、architecture の要件を満たさない場合は停止する。

## Remote client（ZnO 等）

ZnO は client-only であり、server、Toryo、WSL、local updater state は配置しない。install root と version slot は Windows 表の client artifact に限定する。local client の初回起動では local server を開始しない。remote を選んだ時だけ認証済み接続を使う。

remote enrollment 後の device 専用秘密鍵、server TLS pin、更新公開鍵／channel pin は user-scoped client の資格情報である。setup はそれらを独自生成・再発行・ログ出力しない。既存 remote client 仕様の初回配送／enrollment 手順から保護された credential store へ渡す。資格情報保存先は Windows credential protection の採用を前提とするが、credential store と WSL 側 client の必要性は実装前に決める。ZnO の初回 setup は enrollment bundle がない状態で credential を空生成せず、remote enrollment 手順へ進む前に停止する。

## 再実行と非破壊性

1. 入力（platform、channel/feed、trusted fingerprint、WSL distro/user）と現在の状態を読み取り専用で検査する。
2. root や shortcut が既存なら所有者、署名状態、version、state schema と user data の有無を確認する。所有者が不明、内容が不一致、未対応 schema、既存 credential がある場合は変更せず停止する。
3. 新規導入では別 staging に署名済み manifest、公開鍵、artifact を取得し、channel signature、fingerprint、platform、role、size、hash、sequence、protocol を検証する。全て成功するまで install root、state、shortcut を公開しない。
4. ファイルを atomic rename で配置し、初期 state は一度だけ作る。再実行は一致する配置を検証して成功扱いにする。欠落や破損の修復で既存データを上書きする場合は自動修復せず、別の復旧操作とする。
5. Windows／WSL の一方だけが成功した場合は成功と報告しない。完了 marker と各側の revision／digest を照合し、不一致時は未完了のまま停止する。片側を初期化し直したり削除したりしない。

## setup が作るものと EXE 初回 run が作るもの

| 項目 | setup | EXE 初回 run |
|---|---|---|
| install root、trusted key pin、feed pointer、検証済み初期 version slots、initial `state.json` | 作成 | 読み取り・検証 |
| user data / config、credential、既存会話・添付・workspace | 作成しない。既存物は触れない | 必要な新規 config/cache のみ作成。既存値は移行契約なしに更新しない |
| log directory | 親を作成 | log file を作成。secret を記録しない |
| Windows client shortcut | 検証済み client を直接指すものを作成 | 使用。自己書換えしない |
| WSL user service / profile hook / scheduled task | 作成しない | 作成しない |
| locks、staging、journal、update result | placeholder を作成しない | 更新・復旧操作時に作成 |
| server runtime state、workspace routes、ready record | 作成しない | server 初回起動時に必要なものを作成 |
| ZnO remote credential | 作成・配布・再生成しない | 明示 enrollment 済み credential を保護保存先から読む |

## 確認済みの事実と仮定

### 確認済み

- origin/main の対象 commit は `43af2eea` である。
- launcher 設計は user-scoped Windows root `%LOCALAPPDATA%\Fuzukue-SelfUpdate`、`update-install\state.json`、current／previous、一つの前版、不変 version directory、直接 client shortcut、署名 feed、journal に言及する。これらは目標契約の一部で、全てが実装済みとは限らない。
- cutover 文書と fixed-feed audit は、Windows root と WSL state root、WSL の `update-feed-source`、Windows feed を参照する実機配置を記録する。値や登録は観測時点のもの。
- remote client 仕様は ZnO を client-only とし、専用秘密鍵と server TLS pin／update key pin を安全に配送する設計を記す。既存 archive がその要件を満たすとは仮定しない。
- fixed-feed audit は signing directory の中身を読まず、今回も鍵・credential ファイルの内容を読んでいない。ライブ配置の事実は paths のみを用いる。

### 仮定・提案

- Windows の新規ユーザー install root は既存 dogfood root と同じ `%LOCALAPPDATA%\Fuzukue-SelfUpdate`。
- WSL は `$HOME/.local/lib/fuzukue` と `$HOME/.local/state/fuzukue` に整理する案。ただし既存 `fuzukue-self-update` root との互換を決めるまでは contract として確定しない。
- companion `.sh` を PS1 から `wsl.exe` で一回だけ動かす方式を推奨する。
- Windows Start Menu shortcut は per-user、Task Scheduler と Startup autostart はなし。server は Windows client/server EXE が必要時に起動する。
- credential store、client config/log の最終パス、および feed URL は既存仕様だけでは確定できない。

## ユーザー確認事項

1. WSL の state root は既存 live 名 `~/.local/state/fuzukue-self-update` を維持するか、提案の `~/.local/state/fuzukue` へ統一するか。
2. Windows install root を `%LOCALAPPDATA%\Fuzukue-SelfUpdate` に固定するか、それとも client-only 端末と host 端末で別 root にするか。
3. feed source は固定 HTTPS endpoint とするか、HNO3 の Windows feed directory を WSL 共有で使うか。dogfood／stable の初期 channel も指定が必要。
4. 新規 install で fingerprint をどの既知端末／配布経路と照合するか。表示を見比べる方式を標準とするか、認証済み enrollment bundle を初期信頼にする端末種別を定めるか。
5. WSL の初回配置対象は Linux x64 Toryo/server のみか、WSL 内で動く client も必要か。
6. Windows 起動 shortcut の表示名・場所と、ログおよび client config の標準パスを確定するか。
7. remote client credential を Windows credential store だけに置くか。ZnO の初回導入で必要な enrollment bundle と、その配送／失効担当をどうするか。
8. setup が既存 root を見つけた時の扱いは「完全一致なら no-op、それ以外は停止」でよいか。旧 PowerShell shortcut の移行をこの一回限り setup の範囲に含めるか。
