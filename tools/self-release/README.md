# 開発用の自己ビルド

## Windows と WSL のローカル導入

`scripts/install-self-update-windows.ps1` を通常権限の PowerShell から実行すると、ローカルの dogfood チャンネルと Windows / WSL の導入先を作成し、スタートメニューに **Fuzukue Self Update** を登録する。起動時に Windows ビルドワーカーも同じユーザーで起動する。事前に両 OS の Rust ツールチェーン、Windows の MSVC / SDK、Cargo の依存物キャッシュ、WSL の `python3`・`jq`・Bubblewrap が必要。

初回導入後は、登録したリポジトリの WSL ホスト側で、作業をコミットして次を実行する。

```bash
scripts/self-update.sh
```

発行が終わると、接続中のクライアント上部に **再起動して更新** が出る。作業エージェントが Toryo の隔離コピー内にいる場合は、その成果を登録済みのチェックアウトに取り込んでから、WSL ホスト側でこのコマンドを実行する。

## 手動構成

Linux/WSL のリポジトリから 1 回のコマンドで、現在の commit を Linux と Windows 向けにビルドし、成果物のビルド ID を確認してローカル feed を更新する。

```bash
cargo run --locked -p toryo-core --features developer-release --bin fuzukue-release -- build /absolute/path/release.toml
```

`release.toml` に絶対パスとチャンネルを指定する。

```toml
repository = "/home/developer/fuzukue"
feed = "/home/developer/state/update-feed"
signing_key = "/home/developer/state/signing-key.pk8"
build_management = "/home/developer/state/release-build"
windows_spool = "/mnt/c/Users/developer/fuzukue-build/spool"
channel = "dogfood"
```

Windows の通常権限セッションで、同じ spool に接続する開発ワーカーを起動しておく。MSVC、Windows SDK、ロック済みの Cargo 依存物を事前に用意する。

```powershell
cargo run --locked -p toryo-core --features developer-release --bin fuzukue-release -- worker C:\Users\developer\fuzukue-build\spool C:\Users\developer\fuzukue-build\work
```

コンパイルは Toryo のビルドコピーを使い、各 OS で 1 件ずつ実行する。途中で呼び出しが中断された場合は、同じ commit で同じコマンドを再実行すると完成済みのパッケージを再利用する。署名鍵は Linux/WSL 側の発行プロセスが使う。

通常の配布は GitHub の stable リリースを参照する。開発検証でローカル feed を使うときは、公開鍵で隔離した install を初期化し、その feed を更新元に指定する。
