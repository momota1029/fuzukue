# Toryo の Windows / WSL ローカル接続

## 利用者の決定（2026-12-04）

fuzukue v1 に Toryo の画面は追加しない。デスクトップクライアントは v2 を予定するが、その形は未決定である。

## 開発用の起動

既存の `scripts/setup-windows.ps1` は v1 のセットアップ用であり、Toryo をビルド・起動しない。開発時は各ホストのチェックアウトで別途 `cargo build --locked -p toryo-core --bins` を実行する。WSL の Linux サンドボックスには動作する bubblewrap と user namespace が必要である。Windows 側は Windows 向け Rust ツールチェーンを使う。

`toryo-server <管理ディレクトリ> <ActorId>` を既存ユーザーとして手動起動する。最初の標準出力行に Windows の名前付きパイプまたは Unix ソケットのパスが出る。起動ごとに接続先は変わる。管理領域はローカルファイルシステムに置き、接続先と同じユーザーで使う。クライアント接続の実装は `toryo_core::client` にある。

## ローカル接続

Windows のサーバーは起動ユーザーの SID に限定した DACL のパイプを作り、リモート接続を拒否する。クライアントはパイプ所有者の SID を照合する。WSL は `wsl.exe -d <distro> --exec <toryo-server> --bridge <socket>` で Unix ソケットとの stdio ブリッジを起動する。同じディストリビューションとユーザーで接続する。両経路は改行区切り JSON と固定 actor を使い、認証応答を受けてから要求を送り、応答まで要求側を開く。TCP リスナーや別マシンの認証は実装されていない。

## 過去の実機確認（2026-12-04、4015802）

結合テストでワークスペースの登録、ポリシー取得、ジョブ受理、終了コード 0、保存された標準出力の取得を確認した。Windows ネイティブ MSVC では名前付きパイプと承認前の起動拒否を確認した。既定の `Y:\\TEMP` の管理領域では起動に失敗し、ローカル `%LOCALAPPDATA%\\Temp` では成功した。Ubuntu 26.04 の WSL2 では Windows の `wsl.exe` とブリッジを通る同じテストが通った。これらは当時の記録であり、現在の変更後の実機確認を意味しない。

Windows では管理ディレクトリの `endpoint` ファイルで起動中のパイプを発見できる。サービス管理、自動再接続、リモート認証は提供していない。プロセスの寿命と認証の提案は [呼び出し契約](toryo-call-interface.md) を参照。
