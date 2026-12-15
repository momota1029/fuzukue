# fuzukue v2 リモートクライアント設計仕様（2026-12-08）

## 目的と状態

Windows PC「ZnO」から、同じ tailnet 上の Windows ホストで動く fuzukue-server に、fuzukue-client だけで接続する。サーバー側には WSL がある。以下の「決定」は本仕様の実装要件、「未決」は実装前に選ぶ提案・確認事項であり、現行実装の完成を意味しない。

### 調査した現状

- 追加 listener は Tailscale IPv4 を検証して bind するが、accept した stream の接続元を捨て、通常 listener と同じ処理に渡す。tailnet 接続の認証はない。リモート利用前に塞ぐ。[/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs:124](/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs#L124)、[/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs:203](/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs#L203)
- 対象環境のアドレスは `100.94.101.24:49964`、ローカルは `127.0.0.1:49964`。これは環境固有の値であり、製品の固定値にはしない。既存の配布資料は別 PC 用アーカイブにも言及している。[/home/momota1029/fuzukue/tools/self-release/README.md:13](/home/momota1029/fuzukue/tools/self-release/README.md#L13)
- split の候補設計には pairing code を Register で device bearer に交換する流れがある。これは現行 checkout に存在する機能と断定できず、履歴上の候補 `3e165c3aa149d1b8e441102b53aaf62c685f4a6b` にある設計・実装は参考にとどめる。[/home/momota1029/fuzukue/docs/split/design.md:50](/home/momota1029/fuzukue/docs/split/design.md#L50)、同リビジョンの `/home/momota1029/fuzukue/crates/fuzukue/src/conn/split.rs:66-150`。v1 の whois による login 許可は参考であり v2 に実装済みとは限らない。[/home/momota1029/fuzukue/docs/remote.md:24](/home/momota1029/fuzukue/docs/remote.md#L24)
- 現行クライアントには Remote の URL・任意トークン欄と保存後の再接続、Bearer の送出がある。新しい接続先機能はこれらを拡張する。[/home/momota1029/fuzukue/crates/fuzukue/src/appearance.rs:1481](/home/momota1029/fuzukue/crates/fuzukue/src/appearance.rs#L1481)、[/home/momota1029/fuzukue/crates/fuzukue/src/conn.rs:51](/home/momota1029/fuzukue/crates/fuzukue/src/conn.rs#L51)
- サーバーには feed の監視と更新メタデータ・成果物の分割送信がある。クライアントの更新処理は署名付き成果物の対象・サイズを検査し、再起動時には前版を保持する仕組みがある。これらを認証済みリモート経路で再利用する。[/home/momota1029/fuzukue/crates/fuzukue-server/src/service/client_updates.rs:109](/home/momota1029/fuzukue/crates/fuzukue-server/src/service/client_updates.rs#L109)、[/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push.rs:325](/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push.rs#L325)、[/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push/install.rs:119](/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push/install.rs#L119)

## 1. tailnet 認証

### 決定

- tailnet listener の全リクエストは接続元ソケットの実 IP を保持し、サーバー側の `tailscale whois` で得た login が明示的な許可リストに一致することを必須にする。クライアント申告の IP、ヘッダー、端末名は本人確認に使わない。whois の失敗、タイムアウト、未知・曖昧な identity、空の許可リストは拒否する。
- enrollment は HNO3 の信頼されたローカル管理経路で ZnO 専用の Ed25519 鍵対を生成し、公開鍵を ZnO の Tailscale device identity・許可 login・接続先に結び付けて登録する。秘密鍵は ZnO に安全に配送し、接続時に所持を署名で証明する。具体的な配送・認証契約は §4 に定める。これは実装要件であり、現行機能ではない。
- enrollment 完了後の HTTP、WebSocket、更新 metadata/artifact を含む全経路で、許可 login と端末に結び付いた有効な認証を要求する。bearer を使う設計では発行時の login と端末に結び付け、接続ごとに照合する。保護前に upgrade、stream、機密情報の送信をしない。匿名で利用できる例外は採用方式に必要な enrollment challenge/交換経路だけとし、拒否済み接続は機密情報を返さない。
- サーバーは端末 ID・表示名・login・登録日時・失効状態を管理し、管理操作はローカルの信頼された管理経路だけに置く。端末の一覧と個別失効を提供し、失効後の新規要求・再接続を拒否し、既存 WebSocket や転送も速やかに終了する。bearer を採用する場合は token 自体でなく安全な検証用値を保存し、再登録時に新しい資格情報を発行する。
- ZnO では秘密鍵をユーザー単位の Windows DPAPI で保護した専用ファイルに保存し、通常の設定ファイルには平文保存しない。接続先と鍵 ID に対応付け、ファイル ACL を対象ユーザーと必要なシステム主体に限定する。設定画面・診断・ログに秘密を表示しない。既存の平文トークンからの移行は新方式の保存と接続を確認してから元を除去する。
- listener の由来を明示的に処理へ渡し、loopback の既存接続・起動方法・認証挙動は変更しない。IP 範囲の判定だけで loopback 扱いにしない。認証実装と設定が揃わない場合、tailnet listener は閉じたままとする。既存の無認証 listener に段階的にフォールバックしない。
- 秘密鍵は承認済み配送経路で ZnO に一度だけ渡し、接続時には送らない。session token は server pin を検証した TLS と Tailscale の両方で保護し、想定外の URL や tailnet 外に自動送信しない。プロキシ由来の接続元ヘッダーは信頼しない。

### tailnet の最小許可規則と受け入れ証跡

- アプリ接続用の tailnet ACL/grants は ZnO のデバイス identity から HNO3 のデバイス identity の TCP `49964` だけを許可する。配送に必要な逆方向の通信は §4 の別規則で限定する。ZnO は個別の識別可能な tag/identity で表し、送信元を tailnet 全体、ユーザー全体、または `100.64.0.0/10` に広げない。宛先も HNO3 の identity に限定し、全ポートや他のサーバーを許可しない。実際の tag 名とポリシー構文は管理者が tailnet の現行構成に合わせて確定する。
- main の `tools/self-release/README.md` が記録する `100.94.101.24:49964` は、別 PC クライアント向けに現在資料化された HNO3 の接続先。固定値として配布せず、接続試験直前に HNO3 の Tailscale status と `tailscale ip -4`、ポート待受の所有プロセスを採取し、この endpoint が HNO3 上の fuzukue-server に対応することを確認する。現在の ACL 実効値・ライブ endpoint はこの文書レビューだけでは検証済みとしない。
- 合格する ZnO 証跡は、ZnO の tailnet device identity と送信元 IP、HNO3 が観測した実 peer IP、`tailscale whois` の login/device identity、許可リスト照合、認証結果を同じ時刻帯で相互参照できること。秘密値をログに残さない。enrollment が成立した ZnO の認証済み要求が成功し、更新 metadata/artifact も認証下で取得できることを記録する。
- 未登録 tailnet peer の負試験は、ZnO とは別の既知 peer から同じ HNO3 endpoint に接続し、端末登録のない状態を確認した上で、許可外 login と未登録 peer の双方について拒否結果を採取する。記録には peer identity/IP、whois 結果、認証段階、HTTP/WebSocket の拒否結果、機密本文・更新 artifact が返らないことを含める。ACL が先に遮断した試行は ACL の拒否証跡として記録し、アプリの whois/enrollment 拒否を実証した試行とは区別する。テスト中も既存 listener、ACL、配布物を変更しない。

### 未決

- whois の実行位置と Windows ホスト／WSL 間で実際の接続元が失われない構成、許可 login の設定 UI・保存場所、キャッシュ時間。IP 再割当と失効を考慮し、キャッシュの上限と無効化を実装前に決める。whois が真の peer を確認できない構成では listener を有効化しない。
- 管理コマンド名、端末一覧の表示場所、challenge の期限・レート制限・認証済み session の最長寿命は実装時に決める。§4 の鍵登録と fail-closed の条件を緩めない。
- Windows／WSL の実経路で whois が返す安定した device identity を検証し、その取得方法を確定する。サーバー認証用 TLS 公開鍵の pin の発行・ローテーションの具体的な運用を決める。

## 2. 接続先と UI

### 決定

- 既存の設定ペインのサーバー設定に「ローカル／リモート」の選択を置く。既存の WSL・ローカルなどの選択との対応を保ち、上部に新しい目立つボタンは追加しない。リモート時はサーバーアドレス、登録状態、接続状態を同じペインに表示する。秘密鍵や session token は表示しない。
- 通常の初回は既存のローカル既定を維持する。ZnO 向けの信頼済み bootstrap は remote と HNO3 の正規化された接続先を自動設定し、秘密は別の資格情報ファイルに置く。接続先変更時に旧サーバーの session や署名を新しいサーバーへ送らない。認証情報は接続先ごとに関連付ける。
- 保存後は現在の通信を閉じて選択先へ接続し、再起動後もその選択を使う。リモート選択時にローカル server や toryo を起動しない。切断時は同じ接続先へ待機時間を増やして再試行し、復帰後は既存の再同期を行う。勝手に別サーバーへ切り替えない。
- 設定ペインに接続中・再接続待ち・認証失敗／失効・互換性不足を区別して示す。認証失敗は無限に再試行せず再登録を案内する。ネットワーク障害時も設定と資格情報を消さない。

### 未決

- 既存の Remote と WSL／Local／External のラベル整理、複数接続先の保存可否、再試行間隔と上限、認証失敗時の正確な文言。初版は単一の選択先を前提とする。

## 3. ZnO の更新とバージョン差

### 決定

- 接続先サーバーの dogfood feed の署名付き channel head、release metadata、ZnO 向け client artifact を、認証済み通信で取得する。サーバーはアクセス制御の後に配信し、クライアントはサーバーの検証結果を信用するだけでなく、独立して信頼済み公開鍵で Ed25519 署名、channel と release の結合、対象 OS／アーキテクチャ、サイズとハッシュ、sequence を検証する。署名用秘密鍵は ZnO に置かない。
- 正常に検証・準備できた更新だけを既存の「再起動して更新」で適用する。クライアントだけを更新し、ZnO に server や toryo は導入しない。旧版を一世代保持し、置換・起動・接続確認に失敗した場合は既存の復旧処理で前版を起動する。状態は更新インストールの `state.json` に記録し、途中中断・破損でも現行または前版を起動可能にする。失敗を UI に表示する。
- 古い署名済み head の再提示による巻き戻しや同一 sequence の別内容を拒否する。無効な署名、対象不一致、部分転送、サイズ超過、ハッシュ不一致、feed の切替中の不整合では適用しない。信頼鍵は初回導入時に信頼できる別経路で固定し、更新通信で無条件に置換しない。
- 接続時に protocol の対応範囲と更新機能を確認する。互換なら通常動作、互換外なら通常操作を止め、理由と必要な更新を表示する。更新用の最小プロトコルが互換で認証済みの場合はクライアント更新を可能にし、そうでなければ検証済み初期アーカイブによる手動復旧を案内する。サーバーだけが古い場合はホスト側更新を案内し、ZnO から server を更新しない。
- 通常接続の互換判定は現行 handshake の `protocol_min`/`protocol_max` 範囲と capability を使い、両端の範囲に共通 version がなければ操作を fail closed する。client-update 用 protocol の互換性は通常操作の互換性と別に判定し、その更新経路が使えない場合に通常接続へ誤ってフォールバックしない。受け入れでは重なる範囲、境界値、非重複範囲、未知 capability を記録する。
- 役割と配置を固定する。HNO3 の Windows 側が fuzukue-server と tailnet listener を持ち、HNO3 の WSL が Toryo のビルド／署名 worker と dogfood feed の鍵を持つ。ZnO は Windows の client-only 配置とし、server、Toryo worker、署名秘密鍵を置かない。self-release README にある Windows/WSL 両 worker の一般運用と WSL dogfood key の記載を、この分離の根拠とする。
- ZnO の初回 client EXE と更新署名の公開鍵／channel pin、server TLS pin、端末専用秘密鍵は §4 の HNO3→ZnO tailnet 認証済み配送で一体として受け取る。HNO3 の tailnet identity を信頼の起点とし、fingerprint の目視比較は行わない。受信物の完全性と対象を確認し、不一致なら起動・登録せず停止する。
- enrollment は §4 の端末専用鍵ファイル方式とする。接続ごとに秘密鍵の所持を証明し、peer identity／login との結び付けと失効を必須とする。
- 更新検証の受け入れでは、同一の署名済み更新 fixture と固定済み公開鍵を Windows client と WSL 上の検証手順の双方に与え、有効な Ed25519 署名・release/channel 結合・protocol 範囲・OS/architecture・サイズ/hash が両方で受理されること、署名改ざん・鍵違い・対象違い・protocol 非互換が両方で拒否されることを記録する。検証結果には fixture と公開鍵 fingerprint、artifact hash、OS/tool version、終了状態を含め、秘密鍵は ZnO に置かない。

### 未決

- protocol 範囲の具体的な表現、最小更新プロトコルの長期互換性、署名鍵のローテーション／失効手順、前版起動後の sequence 管理、接続確認のタイムアウト。既存 format と recovery 動作を実装時に照合する。署名済みの古い初回パッケージの freshness をどの信頼済み情報で確認するかも決める。

## 4. ZnO の初回導入

### 現行機構と不足

- HNO3 は Windows 上の server と同一ホストの WSL を使う。文書上の接続先は `100.94.101.24:49964`、loopback は `127.0.0.1:49964` だが、現時点の実機状態ではない。ZnO は Windows client-only とし、server、Toryo、WSL を要求しない。実 IP と listen の所有者、tailnet identity、ACL の実効値は実機で確認する。
- [自己更新 installer](../scripts/install-self-update-windows.ps1) は `remote-client/windows-x64.zip` が存在しない場合、client EXE と署名付き更新の初期状態をまとめる（236–260 行）。これは更新用の初期化であり peer 認証の enrollment ではない。既存ファイルを再生成せず、ZnO 固有の鍵、接続先、自動転送、配置、起動を提供しない。[運用説明](../tools/self-release/README.md) も別 PC での展開と起動を要求する。既存 archive が standalone 単一 EXE、初回の真正性検証、自動配置を満たすと仮定しない。
- [client 接続処理](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/conn.rs) は Remote URL と任意 bearer を使えるが、鍵による所持証明ではない。[server listener](../crates/fuzukue-server/src/service.rs) は Tailscale アドレスへ bind を再試行する一方、accept 時の peer を破棄し通常処理へ渡す。現行 v2 の remote 認証は未実装である。Windows の [autostart script](../scripts/remote-operation/install-autostart.ps1) は HNO3 側の server 用で ZnO の client 受信・起動ではない。既存の signed update push は接続後の更新に再利用でき、未導入機への初回配送ではない。
- 既存の [tailnet 配布](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/tailnet.rs) は peer の online 状態を見て送信を試み、まず既存配布 API に notify し、404 の場合は client バイナリと Remote URL を入れた settings.toml を `tailscale file cp` で送る。[配布 UI](https://github.com/momota1029/fuzukue/blob/545fd01b6a657cebe7bf530f7b0bc350be0887c8/crates/fuzukue/src/distribution.rs) は online peer の保留 job を試し成功時に除去する。この経路に秘密鍵・所持証明・受信後の安全な配置や初回起動は実装されていない。Taildrop の送信成功はインストールや接続成功を意味しない。
- 2026-12-08 の追跡確認では、HNO3 WSL から Windows OpenSSH の `ssh.exe -o BatchMode=yes ZnO` で `zno\momot` に非対話ログインできた。Windows 側 SSH 設定の `ZnO` は `100.101.30.84:22`、ユーザー `momot` を指す。先の WSL 側既定ユーザー `momota1029` の認証拒否は、この接続経路の拒否を意味しない。Tailscale の node ID は `n56k4zHcun11CNTRL`、観測済み SSH Ed25519 host key fingerprint は `SHA256:i8MqVlirpksURf0lI76tMnSUsojovW8JLjVlVFx36hk`。初回配送ではユーザーの決定により Tailscale node identity を信頼し、fingerprint の目視照合は行わない。Windows OpenSSH と Tailscale SSH は別機構であり、Taildrop は配達のみで実行や送信元認証を保証しない。
- ZnO は Windows 11 Home 64-bit、version `10.0.26300`、build `26300`。Tailscale `1.104.7` は動作し、HNO3 と HNO3 WSL が active と表示された。`whoami /groups` では `BUILTIN\Administrators` が有効で High Mandatory Level。`sshd -T -C user=momot,host=zno,addr=127.0.0.1` の結果、公開鍵認証とパスワード認証が有効で、適用される鍵リストは `C:\ProgramData\ssh\administrators_authorized_keys`。鍵や資格情報の内容は読んでいない。
- `%LOCALAPPDATA%\fuzukue` に `client` と `manuscript-previews-v1`、`%LOCALAPPDATA%\fuzukue-client` に `replay-v2` がある。ユーザープロファイル直下、LocalAppData 直下、LocalAppData の Programs 直下の名前と、上記ディレクトリの深さ 2 までのディレクトリ・EXE・DLL を調べた範囲では、クライアント実行ファイルは見つからなかった。fuzukue に一致する登録済みタスクや Startup 項目も見つからなかった。これはシステム全体に存在しないことの証明ではない。
- `query user` は利用できなかったが、`Win32_ComputerSystem.UserName` は `ZnO\momot`、同ユーザーの `explorer.exe` は session 1 に存在し、対話セッションを示す。Task Scheduler は自動起動で稼働中。`New-ScheduledTaskPrincipal` で `Interactive`／`Limited` の principal をメモリ上に作成できた。ログオン中のみ実行するタスクを登録・起動すれば同ユーザーの GUI セッションを使える見込みだが、実際の登録、起動、画面表示は未検証。ログオフ後や再起動後に自動ログオンする保証はない。
- 既存 SSH は無人配送の有力な経路で、`%LOCALAPPDATA%` の所有者は `ZnO\momot`、ACL は同ユーザー、Administrators、SYSTEM に FullControl を与えている。ただし配置、ZnO 固有鍵の配送、CurrentUser DPAPI 保護、限定 ACL の作成、対話タスクの登録・起動はいずれも行っておらず、SSH の公開鍵ログオンからユーザー DPAPI が利用できるかも未検証。DPAPI の保護と復号、転送物の検証、ACL、GUI 起動を実装して実機で検証する必要がある。よって現時点で完全無人の成功は断定できない。

2026-12-08 に両端の `tailscale status --json` を読み取り、production bootstrap の配送元として **HNO3 Windows** の `nVZHs2uJEK11CNTRL`（`hno3.tail20afdd.ts.net`、`100.94.101.24`）を固定した。HNO3 Windows は自身をこの ID、ZnO を `n56k4zHcun11CNTRL`（`100.101.30.84`）と報告し、ZnO は自身を `n56k4zHcun11CNTRL`、HNO3 Windows を `nVZHs2uJEK11CNTRL` と報告した。HNO3 WSL は別ノード `na1DwxZCkD11CNTRL`（`hno3-wsl.tail20afdd.ts.net`、`100.105.29.122`）であり、双方の状態に現れる。WSL はビルド・署名を担えるが、配送の発信と配送元としての認可には Windows 側の ID を使う。これは状態一覧の相互照合であり、bootstrap 実接続の peer identity 検証の実証ではない。\n\nWindows OpenSSH の `ssh.exe -G ZnO` は `momot@100.101.30.84:22` を選択した。厳格な host key 検証を指定した実接続では ED25519 `SHA256:i8MqVlirpksURf0lI76tMnSUsojovW8JLjVlVFx36hk` が Windows 側 `C:\\Users\\momot\\.ssh\\known_hosts` の 24 行目と一致し、公開鍵認証後の `whoami` は `zno\\momot` だった。WSL の `ssh` にはこの alias がない。追加の公開鍵登録はこの既存接続に不要で、identity file の内容は読んでいない。SSH の host key と Tailscale node identity は別の検証である。\n\nこの認可済み SSH ログインを初期 provisioning の管理経路として使い、検証済みの bootstrap と初期 trust configuration を ZnO の `momot` プロファイルへ配置し、秘密鍵は同ユーザーの CurrentUser DPAPI と限定 ACL で保護する。登録時には Task Scheduler の principal を `ZnO\\momot`、`Interactive`、`Limited` とし、ログオン時 trigger と検証済み client の起動 action を登録する。SSH セッション自身を GUI セッションとして扱わない。対話デスクトップがない場合、interactive task は画面を表示して起動できず、`momot` の次の対話ログオンまで待つ設計とする。自動ログオンや再起動後の即時起動は保証しない。配置、SSH からの DPAPI 利用、タスク登録・起動、ログオン後の画面表示は未実施・未検証であり、本番運用前に実機で確認する。配送 receiver による実接続の Windows node ID の検証も未実証で、検証できなければ配送・受理しない。

### 決定: provisioning と初回起動

1. HNO3 管理者は ZnO の安定した Tailscale device identity、許可 login、送信先、HNO3 endpoint を信頼済み管理経路で確認し、ACL/grants を設定する。実 peer を whois で得られない構成や認証未実装の server は remote listener を開かない。
2. HNO3 のローカル管理操作で OS の暗号学的乱数から ZnO 専用 Ed25519 鍵対を新規生成する。公開鍵、鍵 ID、ZnO device identity、login、状態、作成日時を原子的に登録し、公開鍵だけを server の認可 DB に保存する。状態は配送待ちから、有効な所持証明の確認後に登録済みとする。配送待ちも当該 peer と鍵の認証に限り許可する。秘密鍵は制限付き一時保管に限り、ログ・引数・環境変数・通常の feed・共有 archive に入れない。
3. HNO3 は standalone Windows client EXE、ZnO 専用秘密鍵、endpoint、鍵 ID、server TLS 公開鍵 pin、更新署名公開鍵／channel pin と必要な初期状態を一体の対象端末向け bootstrap として用意する。リリース署名鍵と端末認証鍵は別物とする。信頼の起点は Tailscale の node identity であり、HNO3 は tailnet 接続の ZnO identity を配送先として認証し、ZnO は同じ接続の HNO3 identity を送信元として認証する（例えば WhoIs／node key を使用）。この認証により HNO3 から届いた pin を信頼し、fingerprint の目視比較は行わない。identity を確認できない場合は配送・受理を停止する。
4. 配送経路は両端が tailnet 接続上の相手 node identity を認証できるものとし、HNO3→ZnO の通信に必要な別途最小 ACL と対象 Windows ユーザーの受信権限を実機で確定する。別 peer や共有領域に秘密鍵を送らない。受信・初回起動を担う信頼済みの既存経路は未確認であり、その provisioning が無人導入の前提である。利用者による初回実行を必須要件としない。Taildrop によるファイル配達だけでは自動実行や送信元認証済みの受理は成立しない。
5. ZnO のユーザー単位 receiver／installer は tailnet 接続で HNO3 の node identity を認証して配送物を受理し、受信完了を原子的に検出して対象と完全性を確認する。配送された更新署名鍵／channel と server TLS 公開鍵を pin する。秘密鍵を直ちに同じユーザーの DPAPI で暗号化し、例えば `%LOCALAPPDATA%\\Fuzukue\\credentials\\<server-id>\\<key-id>.bin` に制限 ACL で一時ファイルから原子的に保存する。平文 staging の ACL を制限し、成功・失敗時に消去し、平文を長期保管しない。DPAPI 保存に失敗したら接続も完了通知もせず安全に停止する。EXE と remote 設定も専用場所へ原子的に配置し、server／Toryo を起動しない。
6. 初回の受信・起動も、あらかじめ信頼を provision した receiver または remote-exec 経路により無人で行う。前提がない場合は導入を保留し、対話操作を自動導入の代替として扱わない。receiver／installer はインストール済み EXE を対象 Windows ユーザーとして起動し、client は保存済み remote 設定と資格情報で自動接続する。ログオン後の継続起動が必要なら同ユーザーの Startup shortcut または scheduled task を installer が登録する。既存 server 用 autostart を流用した実装はない。ZnO がオフラインなら受信側の可用性回復後に配送を再試行する。
7. ZnO は鍵ファイルの永続化後に配送 ID と公開鍵 fingerprint だけを返し、HNO3 はそれを照合する。HNO3 は保存確認と最初の認証成功後に staging の秘密鍵を消去する。途中で結果が不明なら同じ配送 ID で状態を照会し、重複配送は上書きや再登録を起こさない。秘密鍵の残存や漏えいが疑われれば当該鍵を失効し、新規鍵で再開する。安全な消去はストレージの性質に依存するため、可能なら暗号化一時保管を用いる。

### 接続時の認証、再試行、失効

- ZnO は pin 済み server TLS 公開鍵を検証してから認証する。HNO3 は実 socket の peer を whois で解決し、許可 login と登録済み device identity を照合する。server は暗号学的乱数の短命・一回限り nonce を発行し、client は protocol 用の固定識別子、version、server identity、鍵 ID、nonce を曖昧さのない形式で署名する。server は登録公開鍵で検証し、nonce の期限・peer・用途を照合して原子的に消費する。秘密鍵は接続時に送らない。challenge は試行制限し、再送・期限切れ・並行使用・他 endpoint への転用を拒否する。
- 成功後は短命のランダム session を発行し、その検証値を server 側に保存する。HTTP、WebSocket upgrade、更新を含む全経路で session・現在の peer identity/login・鍵の有効状態を検証し、session は TLS と peer に結び付ける。接続が切れた後の再接続は新しい challenge に署名する。無認証の challenge 経路は最小限にし、未登録 peer に保護データを返さない。
- ネットワーク障害や HNO3 未起動では credential を保持し、同一 endpoint に上限付き指数 backoff と jitter で再試行する。TLS pin 不一致、鍵不正、peer 不一致、失効、DPAPI 復号失敗は自動再登録・平文 fallback をせず状態を表示して管理者の再 provisioning を待つ。配送再試行は同じ ID と鍵を使い、競合や部分ファイルを検出する。
- HNO3 のローカル管理操作で鍵を失効すると新 challenge、session、全 HTTP、WebSocket と進行中転送を拒否・終了し、キャッシュを無効化する。ZnO のファイル削除だけに依存しない。再登録は新しい鍵 ID と鍵対を使い、古い配送物・session・署名を拒否する。tailnet の device 削除や ACL 変更も別途適用する。

### アプリ層の受け入れ試験と未解決事項

- 登録済み ZnO: 実 peer と whois の device/login が一致し、所持証明後に HTTP、WebSocket、更新 metadata と artifact が成功する。再起動と通信断から自動復帰する。接続認証時に秘密鍵自体が送信されず、ログに出ないこと、保存先の ACL と DPAPI を確認する。
- 未登録 peer: ACL で落ちる場合はネットワーク層の証跡に限る。隔離した試験環境でアプリまで到達させ、許可 login でも未登録 device・未知鍵・他 peer の鍵は HTTP／WebSocket／更新を拒否し、機密データを返さないことを別途確認する。偽 IP ヘッダー、whois 障害、署名不正、nonce 再利用・同時使用、server pin 不一致も試す。
- 失効済み ZnO: 新規要求・再接続・保存済み session を拒否し、既存 WebSocket と転送を終了する。再登録後は新鍵だけ成功し旧鍵と旧配送物は拒否する。
- 実装前に ZnO の既存 remote-exec／receiver の存在・起動・対象ユーザー、配送時の両端の tailnet node identity 認証と転送 ACL、server TLS と pin 配布、Windows／WSL の実 peer 保持を実機で確定する。receiver、DPAPI 書込み、鍵管理、challenge/session、全経路の認可と失効、初回設定・client 自動起動は現行実装の不足であり、実機での受け入れ試験は未実施である。テスト用 trust anchor と Linux 上の受信・認証 fixture を使った結果は [隔離環境での初回導入試験](experiments/remote-client-bootstrap-rehearsal-2026-12-08.md) に記録した。

## 5. 実装順序と受け入れ基準

1. **認証**: アプリ接続用の tailnet ACL/grants は ZnO identity→HNO3 identity の TCP `49964` のみを許可する。配送用に別方向の通信が必要なら §4 に従い対象とポートを限定した別規則を設ける。tailnet は許可 login と承認済み enrollment 資格情報を必須とし、enrollment 自体も許可 login とする。未設定・whois 障害時は閉じ、loopback の既存挙動は変わらない。端末一覧と失効が使え、失効済み端末は既存接続を含め遮断される。テスト: 未許可 login、偽 IP ヘッダー、whois 失敗、期限切れ・再利用・同時使用 challenge、不正資格情報、login 不一致、失効中の WebSocket／転送、全 HTTP 経路と loopback 回帰。Windows／WSL を含む実接続で peer の実 IP を検証する。証跡には登録済み ZnO の成功と未登録 peer の拒否を含め、ACL 遮断とアプリ認証拒否を分けて記録する。
2. **接続先**: 設定の保存・再起動・再接続で意図した local／remote が保たれ、ZnO は server／toryo を起動しない。切替時に旧 token が漏れず、状態と失敗理由が分かる。テスト: 設定移行、資格情報保存の失敗、接続先切替、切断・復帰・再同期、失効・再登録、local の回帰、設定画面の表示。
3. **リモート更新**: 認証済み ZnO に対応 artifact が届き、署名検証後に明示操作で client のみ更新、失敗時は前版へ復旧する。互換外では安全に停止し、可能な更新経路か手動復旧を示す。テスト: 有効署名と鍵違い、改ざん・切断・サイズ／ハッシュ／platform 不一致、古い sequence と同一 sequence の差替え、feed 切替、再起動失敗・復旧、認証失効中の取得、互換／非互換の各組合せ。Windows で client-only の実機導入・更新・復旧を確認し、同一 fixture の Ed25519 受理・拒否結果を Windows と WSL の両方で記録する.

各段階は前段階の受け入れ後に進む。自動テストに加え UI を変更した段階では既存のヘッドレス画面検証を行う。

## 6. リスクと対象外

- 無認証の現行 tailnet listener は tailnet の他 peer に開いている。認証が完成するまで ZnO から使用しない。Tailscale 自体のアクセス制御も別途必要で、アプリ認証の代替にはならない。
- whois の到達性、NAT／WSL 越しの接続元保持、tailnet identity の変更、資格情報窃取、信頼鍵の変更、署名済み feed の古い状態への固定、server／client 間の互換切れが運用上のリスク。
- 公開インターネットへの listener 公開、リバースプロキシ経由の一般提供、リモートデスクトップ、ZnO 上の server／toryo、複数ユーザー向け管理基盤は対象外。サーバーの更新は既存のホスト側運用の範囲とする。
