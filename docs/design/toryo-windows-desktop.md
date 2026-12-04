# Windows デスクトップから Toryo ジョブを実行する

Windows 版 fuzukue の「探す」（Ctrl+K）で「Toryo ジョブ」を開く。既存の fuzukue と secretaire の接続でチャットや資料を使い、同じウィンドウから Toryo の単独サーバーにコマンドジョブを送れる。実行先は Windows または WSL の一方を選ぶ。各サーバーはホスト側のワークスペース、実行設定、ジョブ、ログを管理する。

## 起動と実行

既存の `scripts/setup-windows.ps1` は Windows と WSL に Toryo の実行ファイルもビルドする。WSL の常駐サーバーは既存の secretaire を使う。セットアップを使った場合は出力された実行ファイルを使って手順 1、2 の起動を行う。手動でビルドする場合のコマンドも併記する。

1. Windows 側のチェックアウトで PowerShell からビルドする。通常の Windows デスクトップの前提条件は [Windows ガイド](../windows.md)を参照する。

   ```powershell
   cargo build --locked --release -p toryo-core --bin toryo-server
   cargo build --locked --release --manifest-path crates/fuzukue/Cargo.toml
   .\target\release\toryo-server.exe "$env:LOCALAPPDATA\fuzukue\toryo" windows-desktop
   ```

2. WSL 側の Linux ファイルシステムにあるチェックアウトでもサーバーをビルドし、同じ WSL ユーザーで起動する。

   ```sh
   cargo build --locked --release -p toryo-core --bin toryo-server
   TMPDIR=/tmp ./target/release/toryo-server "$HOME/.local/state/fuzukue/toryo" windows-desktop
   realpath ./target/release/toryo-server
   ```

   Windows と WSL のサーバーをそれぞれ実行したままにする。各サーバーが最初に出力するパイプ名またはソケットパスを控える。管理ディレクトリはホストごとに置く。同じ管理ディレクトリを再利用するときは同じ actor ID で起動する。

3. Windows の `crates\fuzukue\target\release\fuzukue.exe` を開く。「Toryo ジョブ」で実行先を選び、出力されたパイプ名、または WSL のソケットパスを入力する。WSL では実行ファイルの絶対パスも入力する。ディストリビューションを空欄にすると既定の WSL ディストリビューションを使う。パイプとソケットの名前は再起動すると変わる。
4. 実行先の Git 作業ツリーの絶対パスを入力して「ワークスペースを確認」を押す。登録済みの作業ツリーではワークスペース ID を入力する。実行ポリシーが承認を要求した場合は、表示された制約を確認してから承認する。
5. コマンドを引数の JSON 配列で入力して「読み取り専用ジョブを実行」を押す。Windows の例は `["cmd.exe","/d","/c","echo","toryo-windows"]`、WSL の例は `["/bin/echo","toryo-wsl"]`。ダイアログにジョブ ID、終了理由、標準出力・標準エラーの先頭各 8 KiB が表示される。ジョブ ID と実行先を控えておけば、デスクトップを閉じた後も同じサーバーの「結果を取得」で照会できる。

環境変数 `FUZUKUE_TORYO_PIPE`、`FUZUKUE_TORYO_WSL_DISTRO`、`FUZUKUE_TORYO_WSL_BRIDGE`、`FUZUKUE_TORYO_WSL_SOCKET` で入力欄の初期値を指定できる。ジョブは作業ツリーのルートを起点とする読み取り専用で、実行時間の上限は 60 秒。待ち行列などで結果取得が時間切れになった場合は、同じジョブ ID で再度「結果を取得」を使う。

## ローカル接続

- Windows の `toryo-server.exe` は、そのプロセスのユーザー SID を所有者とし、その SID だけを許可する DACL 付きローカル名前付きパイプを作る。リモートからのパイプ接続を拒否し、デスクトップはリクエスト送信前にパイプ所有者の SID を自身の SID と照合する。パイプ名には起動ごとのランダムな識別子を使う。パイプを持つ外部サーバーを選んだのは、ウィンドウを閉じた後もジョブと結果を同じサーバーで扱うため。Windows の既定のパイプ DACL は広いので、明示の DACL が必要になる。[Microsoft の名前付きパイプのアクセス制御](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)
- WSL では、Windows のデスクトップが `wsl.exe -d <distro> --exec <toryo-server> --bridge <socket>` をリクエストごとに起動する。Linux 側の子プロセスが Unix ソケットに接続し、stdin と stdout を中継する。ソケットへのアクセスは既存のディレクトリ権限と Toryo の実効 UID 照合に従う。接続先と同じディストリビューション・ユーザーで起動する。子プロセスが終了しても、受理済みのジョブはサーバーに残る。[Microsoft の WSL 相互運用](https://learn.microsoft.com/en-us/windows/dev-environment/wsl-interop)
- 両経路とも、既存の改行区切り JSON と固定 actor の設定を使う。クライアントは認証の応答を待ってから要求を書き、返答を読むまで要求側を開いておく。ソケットとパイプのリスナーはローカル専用で、TCP の待ち受けや公開用の認証設定は不要。

## 確認結果（2026-12-04）

同じ結合テストで、ワークスペースの登録、ポリシー取得、ジョブ受理、終了コード 0、保存された標準出力の取得を確認した。Windows ネイティブの MSVC ビルドではローカル名前付きパイプを使い、承認前の起動拒否も確認した。このホストで既定の `Y:\TEMP` に作った管理領域の起動は失敗し、Windows ユーザーのローカル `%LOCALAPPDATA%\Temp` で成功した。Ubuntu 26.04 の WSL2 では、各要求について Windows の `wsl.exe` を経由し、起動済みの Linux サーバーの Unix ソケットに接続して同じテストを通した。

## tebunko へ移すとき

この入口は、既存の fuzukue デスクトップで二つの実行先を手動で選び、Toryo のコマンドジョブの往復を確認するためのもの。チャットからエージェントジョブを起動するには、[第2段階の呼び出し契約](toryo-call-interface.md)に従ってモデル、指示、許可、進捗、質問と回答を仕事 ID に結び付ける必要がある。

- tebunko が分離されたら、接続設定、ワークスペース選択、Toryo のクライアント呼び出しをデスクトップから tebunko に移す。非同期クライアントライブラリは、ローカル、WSL、リモートで共通の操作と応答を使い、接続と認証の違いを各トランスポートに置く。各ワークスペース ID、ジョブ ID、再送キー、購読カーソルには実行先の識別子を付けて保持する。承認は対象とポリシーを結び付けて記録し、許可の変更、再接続、成果物参照にも同じ認可を適用する。
- fuzukue のインストールはローカルの tebunko と toryo を組にして入れ、fuzukue、tebunko、toryo、kyogo はそれぞれ別プロセスとして動かす。残る作業は既存の secretaire からの tebunko の分離、配布用インストーラーへの組み込み、起動・バックグラウンド実行・終了時の引き継ぎと更新の連携、kyogo への接続である。WSL 常駐の案では、Windows のパイプに到達するための別経路と同じ利用者に限定する方法を検証する。チャット、既存データ、クライアントの呼び出しと権限判定の移行は [分離設計](fuzukue-tebunko-toryo.md) と [移行資料](../split/README.md) に従う。
- 別デバイスの接続では、合意した方式を維持する。tebunko が最初から鍵ペアを持ち、初回に相手の身元を確認した暗号化経路でパスワードと公開鍵を送る。toryo は登録の検証後に公開鍵を保存する。次回から tebunko は公開鍵を提示し、toryo が接続に結び付けた一度限りの新しいチャレンジを発行する。tebunko が秘密鍵で署名し、toryo が登録済み公開鍵で検証する。パスワードの保存・ログ記録は避け、試行制限、鍵変更時の停止、デバイス単位の失効、パスワードを使えない場合のローカル承認を用意する。プロトコルとアカウント検証の候補および未検証事項は [認証の方向](target-experience.md#認証の方向利用者の設計2026-12-04) に示す。
