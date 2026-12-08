# fuzukue v2 リモートクライアント設計仕様（2026-12-08）

## 目的と状態

Windows PC「ZnO」から、同じ tailnet 上の Windows ホストで動く fuzukue-server に、fuzukue-client だけで接続する。サーバー側には WSL がある。以下の「決定」は本仕様の実装要件、「未決」は実装前に選ぶ提案・確認事項であり、現行実装の完成を意味しない。

### 調査した現状

- 追加 listener は Tailscale IPv4 を検証して bind するが、accept した stream の接続元を捨て、通常 listener と同じ処理に渡す。tailnet 接続の認証はない。リモート利用前に塞ぐ。[/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs:124](/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs#L124)、[/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs:203](/home/momota1029/fuzukue/crates/fuzukue-server/src/service.rs#L203)
- 対象環境のアドレスは `100.94.101.24:49964`、ローカルは `127.0.0.1:49964`。これは環境固有の値であり、製品の固定値にはしない。既存の配布資料は別 PC 用アーカイブにも言及している。[/home/momota1029/fuzukue/tools/self-release/README.md:13](/home/momota1029/fuzukue/tools/self-release/README.md#L13)
- split の候補設計には pairing code を Register で device bearer に交換する流れがある。これは現行 checkout に存在する機能と断定できず、履歴上の候補 `3e165c3aa149d1b8e441102b53aaf62c685f4a6b` にある設計・実装を参照して移植する。[/home/momota1029/fuzukue/docs/split/design.md:50](/home/momota1029/fuzukue/docs/split/design.md#L50)、同リビジョンの `/home/momota1029/fuzukue/crates/fuzukue/src/conn/split.rs:66-150`。v1 の whois による login 許可は参考であり v2 に実装済みとは限らない。[/home/momota1029/fuzukue/docs/remote.md:24](/home/momota1029/fuzukue/docs/remote.md#L24)
- 現行クライアントには Remote の URL・任意トークン欄と保存後の再接続、Bearer の送出がある。新しい接続先機能はこれらを拡張する。[/home/momota1029/fuzukue/crates/fuzukue/src/appearance.rs:1481](/home/momota1029/fuzukue/crates/fuzukue/src/appearance.rs#L1481)、[/home/momota1029/fuzukue/crates/fuzukue/src/conn.rs:51](/home/momota1029/fuzukue/crates/fuzukue/src/conn.rs#L51)
- サーバーには feed の監視と更新メタデータ・成果物の分割送信がある。クライアントの更新処理は署名付き成果物の対象・サイズを検査し、再起動時には前版を保持する仕組みがある。これらを認証済みリモート経路で再利用する。[/home/momota1029/fuzukue/crates/fuzukue-server/src/service/client_updates.rs:109](/home/momota1029/fuzukue/crates/fuzukue-server/src/service/client_updates.rs#L109)、[/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push.rs:325](/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push.rs#L325)、[/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push/install.rs:119](/home/momota1029/fuzukue/crates/fuzukue/src/client/client_push/install.rs#L119)

## 1. tailnet 認証

### 決定

- tailnet listener の全リクエストは接続元ソケットの実 IP を保持し、サーバー側の `tailscale whois` で得た login が明示的な許可リストに一致することを必須にする。クライアント申告の IP、ヘッダー、端末名は本人確認に使わない。whois の失敗、タイムアウト、未知・曖昧な identity、空の許可リストは拒否する。
- enrollment は許可 login を必須とし、方式は未決とする。一回限りコード案では、ローカル管理者が発行した高エントロピーコードを短時間で失効・一度だけ原子的に消費し、試行回数を制限する。passkey 案では、その登録・challenge・失効の流れで同等の peer/login 結び付けと再送防止を満たす。どちらも並行処理で二重登録せず、秘密値をログ、URL、エラーに出さない。
- enrollment 完了後の HTTP、WebSocket、更新 metadata/artifact を含む全経路で、許可 login と端末に結び付いた有効な認証を要求する。bearer を使う設計では発行時の login と端末に結び付け、接続ごとに照合する。保護前に upgrade、stream、機密情報の送信をしない。匿名で利用できる例外は採用方式に必要な enrollment challenge/交換経路だけとし、拒否済み接続は機密情報を返さない。
- サーバーは端末 ID・表示名・login・登録日時・失効状態を管理し、管理操作はローカルの信頼された管理経路だけに置く。端末の一覧と個別失効を提供し、失効後の新規要求・再接続を拒否し、既存 WebSocket や転送も速やかに終了する。bearer を採用する場合は token 自体でなく安全な検証用値を保存し、再登録時に新しい資格情報を発行する。
- ZnO では Windows のユーザー単位の資格情報保管機構を使い、通常の設定ファイルには秘密を平文保存しない。接続先ごとの識別子で保存し、設定画面・診断・ログに表示しない。既存の平文トークン設定からの移行時は安全な保存が成功してから元を除去する。
- listener の由来を明示的に処理へ渡し、loopback の既存接続・起動方法・認証挙動は変更しない。IP 範囲の判定だけで loopback 扱いにしない。認証実装と設定が揃わない場合、tailnet listener は閉じたままとする。既存の無認証 listener に段階的にフォールバックしない。
- enrollment 秘密情報と bearer を使う場合の token は Tailscale の暗号化された peer 間経路内だけで送る。想定外の URL や tailnet 外の経路に自動送信しない。プロキシ由来の接続元ヘッダーは信頼しない。

### tailnet の最小許可規則と受け入れ証跡

- tailnet ACL/grants は ZnO のデバイス identity から HNO3 のデバイス identity の TCP `49964` だけを許可する。ZnO は個別の識別可能な tag/identity で表し、送信元を tailnet 全体、ユーザー全体、または `100.64.0.0/10` に広げない。宛先も HNO3 の identity に限定し、全ポートや他のサーバーを許可しない。実際の tag 名とポリシー構文は管理者が tailnet の現行構成に合わせて確定する。
- main の `tools/self-release/README.md` が記録する `100.94.101.24:49964` は、別 PC クライアント向けに現在資料化された HNO3 の接続先。固定値として配布せず、接続試験直前に HNO3 の Tailscale status と `tailscale ip -4`、ポート待受の所有プロセスを採取し、この endpoint が HNO3 上の fuzukue-server に対応することを確認する。現在の ACL 実効値・ライブ endpoint はこの文書レビューだけでは検証済みとしない。
- 合格する ZnO 証跡は、ZnO の tailnet device identity と送信元 IP、HNO3 が観測した実 peer IP、`tailscale whois` の login/device identity、許可リスト照合、認証結果を同じ時刻帯で相互参照できること。秘密値をログに残さない。enrollment が成立した ZnO の認証済み要求が成功し、更新 metadata/artifact も認証下で取得できることを記録する。
- 未登録 tailnet peer の負試験は、ZnO とは別の既知 peer から同じ HNO3 endpoint に接続し、端末登録のない状態を確認した上で、許可外 login と未登録 peer の双方について拒否結果を採取する。記録には peer identity/IP、whois 結果、認証段階、HTTP/WebSocket の拒否結果、機密本文・更新 artifact が返らないことを含める。ACL が先に遮断した試行は ACL の拒否証跡として記録し、アプリの whois/enrollment 拒否を実証した試行とは区別する。テスト中も既存 listener、ACL、配布物を変更しない。

### 未決

- whois の実行位置と Windows ホスト／WSL 間で実際の接続元が失われない構成、許可 login の設定 UI・保存場所、キャッシュ時間。IP 再割当と失効を考慮し、キャッシュの上限と無効化を実装前に決める。whois が真の peer を確認できない構成では listener を有効化しない。
- enrollment 方式（一回限りコードまたは passkey）、選定後の有効期間・レート制限、Windows の具体的な資格情報 API、管理コマンド名、端末一覧の表示場所。コード案の入力経路と端末識別の細部は split 候補を読み直して決める。
- Tailscale peer 自体の固定まで必要か、サーバー識別を別途 pin するか。login と enrollment 済み端末資格情報の組だけでは同じ login の複数 peer を区別できない。認証情報を送る前の接続先の真正性を含めて決める。

## 2. 接続先と UI

### 決定

- 既存の設定ペインのサーバー設定に「ローカル／リモート」の選択を置く。既存の WSL・ローカルなどの選択との対応を保ち、上部に新しい目立つボタンは追加しない。リモート時はサーバーアドレス、登録状態、接続状態を同じペインに表示し、必要時のみ登録コード入力を示す。トークン値は表示しない。
- 初回は既存のローカル既定を維持し、ZnO の初期設定でリモートを明示選択する。選択と正規化された接続先を端末ローカルの設定に永続化し、秘密は別の資格情報保管先に置く。接続先変更時に古いサーバーの bearer を新しいサーバーへ送らない。認証情報は接続先ごとに関連付ける。
- 保存後は現在の通信を閉じて選択先へ接続し、再起動後もその選択を使う。リモート選択時にローカル server や toryo を起動しない。切断時は同じ接続先へ待機時間を増やして再試行し、復帰後は既存の再同期を行う。勝手に別サーバーへ切り替えない。
- 設定ペインに接続中・再接続待ち・認証失敗／失効・互換性不足を区別して示す。認証失敗は無限にコードを試さず再登録を案内する。ネットワーク障害時も設定と資格情報を消さない。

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
- ZnO の初回 client EXE は、期待 SHA-256 fingerprint を HNO3 から信頼できる別経路で受け取り、ZnO で展開した EXE の SHA-256 と目視比較してから初回起動する。不一致なら起動・登録・秘密情報入力をせず停止する。配布アーカイブ自身の署名検証と EXE fingerprint の比較は別々に記録し、片方で他方を代替しない。
- enrollment 方式は未決とする。一回限りコード案と passkey 案を並列に提示し、peer identity/login との結び付け、再送・失効、秘密情報の保管、失敗時の拒否を満たす設計を比較する。採用方式が決まるまで pairing code や bearer 発行を確定要件にしない。
- 更新検証の受け入れでは、同一の署名済み更新 fixture と固定済み公開鍵を Windows client と WSL 上の検証手順の双方に与え、有効な Ed25519 署名・release/channel 結合・protocol 範囲・OS/architecture・サイズ/hash が両方で受理されること、署名改ざん・鍵違い・対象違い・protocol 非互換が両方で拒否されることを記録する。検証結果には fixture と公開鍵 fingerprint、artifact hash、OS/tool version、終了状態を含め、秘密鍵は ZnO に置かない。

### 未決

- protocol 範囲の具体的な表現、最小更新プロトコルの長期互換性、署名鍵のローテーション／失効手順、前版起動後の sequence 管理、接続確認のタイムアウト。既存 format と recovery 動作を実装時に照合する。署名済みの古い初回パッケージの freshness をどの信頼済み情報で確認するかも決める。

## 4. ZnO の初回導入

### 決定

1. ホスト側に段階 1 の認証済み server を導入し、whois が真の ZnO の peer と許可 login を確認できることを管理者が確認する。無認証の現行 listener は remote 利用に使わない。
2. ZnO を同じ tailnet に参加させ、ホストの Tailscale アドレスとポートを信頼できる経路で確認する。例は `100.94.101.24:49964` だが、変更され得る。
3. ホストが用意した Windows 用の署名済み client-only 初期アーカイブと、信頼できる公開鍵の識別情報を、信頼できる別経路で ZnO に渡す。ZnO 側で署名・対象・整合性を検証して専用ディレクトリに展開する。初回起動前に HNO3 から受け取った client EXE の SHA-256 fingerprint と目視比較し、一致記録を残す。不一致なら実行しない。初回の検証手段自体も別経路で信頼を確立する。
4. owner が採用方式を決めた後、その方式で enrollment を開始する。一回限りコード案ではホストのローカル管理経路でコードを発行し、ZnO の client で入力する。passkey 案では同じ信頼済み管理経路から passkey 登録を開始する。資格情報を適切なユーザー単位の保管先に保存し、認証済み接続を確認する。
5. ホスト側の端末一覧に ZnO が現れること、ZnO の再起動後に再接続することを確認する。以降の client 更新は認証済みサーバー経由で行う。

### 未決

- アーカイブ配布の具体的な安全な経路、初回署名検証ツールの同梱・信頼確立、既存 remote-client アーカイブを必要な形式に拡張できるか。これらが成立するまでは初回導入手順を完成扱いにしない。

## 5. 実装順序と受け入れ基準

1. **認証**: tailnet ACL/grants は ZnO identity→HNO3 identity の TCP `49964` のみを許可する。tailnet は許可 login と承認済み enrollment 資格情報を必須とし、enrollment 自体も許可 login とする。未設定・whois 障害時は閉じ、loopback の既存挙動は変わらない。端末一覧と失効が使え、失効済み端末は既存接続を含め遮断される。テスト: 未許可 login、偽 IP ヘッダー、whois 失敗、期限切れ・再利用・同時使用 enrollment 資格情報、不正資格情報、login 不一致、失効中の WebSocket／転送、全 HTTP 経路と loopback 回帰。Windows／WSL を含む実接続で peer の実 IP を検証する。証跡には登録済み ZnO の成功と未登録 peer の拒否を含め、ACL 遮断とアプリ認証拒否を分けて記録する。
2. **接続先**: 設定の保存・再起動・再接続で意図した local／remote が保たれ、ZnO は server／toryo を起動しない。切替時に旧 token が漏れず、状態と失敗理由が分かる。テスト: 設定移行、資格情報保存の失敗、接続先切替、切断・復帰・再同期、失効・再登録、local の回帰、設定画面の表示。
3. **リモート更新**: 認証済み ZnO に対応 artifact が届き、署名検証後に明示操作で client のみ更新、失敗時は前版へ復旧する。互換外では安全に停止し、可能な更新経路か手動復旧を示す。テスト: 有効署名と鍵違い、改ざん・切断・サイズ／ハッシュ／platform 不一致、古い sequence と同一 sequence の差替え、feed 切替、再起動失敗・復旧、認証失効中の取得、互換／非互換の各組合せ。Windows で client-only の実機導入・更新・復旧を確認し、同一 fixture の Ed25519 受理・拒否結果を Windows と WSL の両方で記録する.

各段階は前段階の受け入れ後に進む。自動テストに加え UI を変更した段階では既存のヘッドレス画面検証を行う。

## 6. リスクと対象外

- 無認証の現行 tailnet listener は tailnet の他 peer に開いている。認証が完成するまで ZnO から使用しない。Tailscale 自体のアクセス制御も別途必要で、アプリ認証の代替にはならない。
- whois の到達性、NAT／WSL 越しの接続元保持、tailnet identity の変更、資格情報窃取、信頼鍵の変更、署名済み feed の古い状態への固定、server／client 間の互換切れが運用上のリスク。
- 公開インターネットへの listener 公開、リバースプロキシ経由の一般提供、リモートデスクトップ、ZnO 上の server／toryo、複数ユーザー向け管理基盤は対象外。サーバーの更新は既存のホスト側運用の範囲とする。
