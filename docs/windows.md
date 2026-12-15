# Windows で使う

[開発版の初回セットアップ](bootstrap-dev.md) で Windows と WSL2 の組み合わせを選びます。開発版の起動と更新は [Dev の自己ビルド](dev-self-build.md)、別の端末からの利用は [Windows リレー](dev-windows-relay.md) を参照してください。

[署名付き配布版](v2-github-release.md) の導入先は通常 Windows の `%LOCALAPPDATA%\fuzukue` と WSL の `~/.local/state/fuzukue` です。旧クライアントの `install/client` や旧サーバーのデータが残っている側では、同じ親ディレクトリの `fuzukue-v2` を使います。両方の場所を手動で統合しないでください。既存の更新用データが不完全な場合は上書きせず終了します。
