# v2 の GitHub Releases 配布と更新候補の保管

公開準備中です。署名済みの安定版と実機検証がそろうまで一般配布しません。対象は Windows x64 ＋ x86_64 WSL2、macOS 15 以降の Apple Silicon と Intel です。既存の開発用 dogfood や従来版を移行する手順ではありません。

## 利用者の準備

1. 配布担当者から GitHub Releases とは別の信頼できる経路で、対象タグ、インストーラーの SHA-256、配布目録と Windows feed の Ed25519 公開鍵（それぞれ異なる生の32バイトを小文字の16進64桁で表記）を入手します。入手できない場合は中止します。
2. [Releases](https://github.com/momota1029/fuzukue/releases) で指定された公開済みの安定版を開き、該当のスクリプトを保存します。ダウンロードしたスクリプトを実行する前に、下記のハッシュを別経路の値と照合します。スクリプトには両公開鍵とタグが固定されています。同じページのファイルだけでは信頼を確立できません。
3. Windows は [必要なツールと WSL2 の準備](windows-launcher.md) を済ませ、一般ユーザーの Windows PowerShell 5.1 x64 で実行します。初回導入専用です。既存の状態があれば退避や削除をせずに中止します。WSL の Python 3.9 以上には python3-cryptography が必要です。

```powershell
Get-FileHash .\Install.ps1 -Algorithm SHA256
# 照合が済んだら実行。必要に応じて -Distro Ubuntu を追加
.\Install.ps1
```

4. Mac は [Mac の前提条件](install-mac.md) に加えて、信頼できる Python 3.9 以上と cryptography が必要です。専用の仮想環境を用意する例を示します。ログイン時にも同じ Python を使うため、導入後もこの環境を残します。

```sh
shasum -a 256 install.sh
# 照合後
python3 -m venv "$HOME/.fuzukue-v2-python"
export FUZUKUE_V2_PYTHON="$HOME/.fuzukue-v2-python/bin/python3"
"$FUZUKUE_V2_PYTHON" -m pip install cryptography
sh install.sh --v2
```

ソースツリーの dist/Install.ps1 と従来の隣接 feed、明示的な -Feed、Mac のオフライン検証用 --fixture は別の経路です。配布用の鍵が入っていないソース版 install.sh はオンラインの --v2 導入を拒否します。引数なしの従来版、開発用の更新手順には変更がありません。

## 配布担当者の手順

1. 保護された安定版タグ vX.Y.Z のコミットを確定します。Desktop release をそのタグ、v2 の inputs、dry-run 有効で実行します。Windows と Linux の v2-…-x64-<commit> 成果物と macos-dogfood-assets を同じ実行から取得します。ビルド時にはクライアント、サーバー、Toryo の両実行ファイルの --build-id を実機で照合し、git-watch も同じソースから同梱します。Mac のアドホック署名は Apple の公証や配布者の証明にはなりません。
2. 同じコミットのクリーンな Linux 作業ツリーで Python 3.9 以上と cryptography を使います。以下では linux と windows の直下に各 manifest.json と artifacts、mac に両 CPU の tar.gz があるものとします。TAG、COMMIT（40桁）、SEQ（既発行の最大値より大きい整数）、INDEX_KEY、FEED_KEY は管理台帳で確認します。公開鍵は成果物から取得しません。配布専用の鍵を使い、開発用の鍵と共用しません。

```bash
tool=scripts/release/package_v2.py
identity=(--tag "$TAG" --commit "$COMMIT" --index-key "$INDEX_KEY" --feed-key "$FEED_KEY")
python3 "$tool" pair feed --linux linux --windows windows --commit "$COMMIT" --sequence "$SEQ"
```

3. 外部の署名担当者が feed/channel.payload の全バイトを確認し、feed 用の Ed25519 署名を返します。末尾改行を含め、署名対象のバイト列を変えません。署名済みの互換 feed が既にある場合は pair と attach を省略できます。内部の channels/dogfood は既存のペア更新機構が要求する名前です。公開チャネルの選択は安定版に限定されます。

```bash
python3 "$tool" attach feed --signature channel.sig --feed-key "$FEED_KEY"
python3 "$tool" prepare assets --mac mac --signed-feed feed "${identity[@]}"
```

4. 外部署名担当者が assets/v2-release.json の全バイトを目録用の鍵で署名し、assets/v2-release.json.sig を返します。両署名は生の64バイトです。秘密鍵はワークフローや配布ツールに渡しません。入力を固定すると同じインストーラー、feed アーカイブ、目録を再生成できます。ネイティブコンパイラや署名済みバイナリの再ビルド結果まで同一になる保証はありません。

```bash
python3 "$tool" preflight assets "${identity[@]}"
sha256sum assets/Install.ps1 assets/install.sh
```

5. preflight 成功後、担当者が assets の7ファイルだけを同一タグの非公開ドラフトに追加します。Install.ps1、install.sh、v2-release.json とその .sig、fuzukue-v2-<タグ>-<対象>.tar.gz の3本（windows-x64-wsl2、macos-aarch64、macos-x86_64）です。従来版も載せる場合、Mac の同名アーカイブと従来版目録は同じ実行のものを使います。classic のドラフト生成だけでは v2 の配布は完成しません。
6. リポジトリ変数 V2_INDEX_PUBLIC_HEX と V2_FEED_PUBLIC_HEX に管理台帳の公開鍵を設定し、Desktop release の v2 を preflight、dry-run を有効にしてタグを指定します。ドラフトを読み取り専用で再検証します。タグ移動、再ビルド、差し替えがあれば最初からやり直します。実機検証、ハッシュの別経路での通知、公開と Latest の設定は担当者が行います。自動公開しません。

## 通常起動と「再起動して更新」

配布版の WSL ワーカー起動時、Mac のサーバー起動時にバックグラウンドで1回、GitHub の releases/latest を確認します。常駐中の定期実行はありません。下書き、プレリリース、タグとコミットの不一致、不足ファイル、署名・サイズ・SHA-256・対象 CPU・ビルドの不一致を拒否します。タグは数値で比較し、既存候補も含めてタグと署名済み sequence が両方進んだ場合だけ保存します。同じタグなら本体を取得しません。通信失敗や API 制限時は次の起動で再試行します。

状態の場所は Windows では WSL の ~/.local/state/fuzukue、Mac では ~/Library/Application Support/fuzukue/v2 です。github-v2.json に導入時の情報、github-check.log に直近の確認ログを残します。github-staging/pending.json の directory が同じ親の候補ディレクトリを指します。目録、署名、対象アーカイブがそろって検証できてから参照を原子的に切り替えます。以前の候補は自動削除しません。

ダウンロード完了時に再起動することはありません。検証済みの更新は、次にアプリを通常起動したときに適用します。先に適用するには「再起動して更新」を選びます。通知を閉じても次回起動時の候補は残ります。常駐サーバーだけの起動では適用しません。

ボタンを押した時点で、編集中の文書、メモ、送信前の下書き、添付、保存中の処理、ほかのウィンドウやダイアログがあれば保留します。サーバーや Toryo が作業中の場合、安全を確認できない場合も保留します。作業が終わってからもう一度起動するか、ボタンを押してください。処理の開始と重なった場合は、サーバーと各 Toryo の終了待ちが長くなることがあります。

起動処理は github-ready.json を候補の通知としてだけ扱います。導入済みの公開鍵で目録の署名、対象 OS と CPU、タグ、sequence、SHA-256、ビルドの一致を再確認します。Windows は WSL と Windows の両方の更新ロックを確認し、署名済み feed の選択を記録して既存のペア更新を実行します。Mac は launchd 配下のサーバーと Toryo の安全な終了を待ち、アドホック署名とビルド ID を確認したアプリ全体を交換します。

新しいクライアントによるローカル接続と各サービスの起動を確認してから確定します。失敗時は前の組み合わせに戻します。中断時は github-trial.json を使い次回起動で復旧を試みます。安全な終了を確認できないときは復旧も保留します。失敗した候補は github-failed.json に記録し、同じ配布物を自動で繰り返し適用しません。これらのファイルや退避したアプリを復旧前に消さないでください。

## 公開前の実機確認

- 独立した検証環境と承認済みの検証用配布物を使います。非公開ドラフトは通常のインストーラーから取得できません。公開 API 経由の試験には公開済みの検証用安定版が必要です。
- Windows x64 ＋ WSL2 の新しい一般ユーザーで、空白を含むパス、既定と指定ディストリビューション、スタートメニューからの起動、Windows と WSL 両方の Toryo、クライアントとサーバーの接続、同一コミットを確認します。既存の dogfood と移行記録を保護することも確認します。
- macOS 15 以降の Apple Silicon と Intel で新規導入し、Rosetta 端末からの CPU 判定、Gatekeeper、codesign、ログイン後の launchd、Toryo、7878 番への接続、従来版との共存を確認します。
- 両環境で同一版、次版、古い版、署名違い、欠損、通信断、ディスク不足を試し、取得時に再起動しないことを確認します。通常起動とボタンの両方で更新し、文書や未送信の入力、実行中のジョブ、サーバー常駐時の再接続、起動失敗・更新途中の中断からの復旧を検証します。Windows と WSL の両方で、各役割の current と実行中のビルドが一致することも確認します。
- Linux のオフライン試験は python3 scripts/release/test-v2-github-release.py です。成功用の署名検証は固定したテストデータだけを許す代替処理を使います。Node.js がない場合は一時コピー上でメタデータ解析を Python 版に置き換えるため、JavaScript の確認は Node.js のある環境でも実行します。
