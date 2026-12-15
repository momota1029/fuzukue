# 配布の検証

[GitHub Releases の手順](v2-github-release.md) に従って Windows、WSL と Mac の配布物を準備します。Desktop release の `inputs` でビルドし、外部署名済みのドラフトを `preflight` で検査します。

```sh
python3 -B scripts/release/test-v2-github-release.py
cargo build --locked -p fuzukue-server
bash scripts/release/check-research-harness.sh "$PWD/target/debug/fuzukue-server" "$(mktemp -d)"
```

ローカルの試験は合成データを使い、既存のサービスやアカウントを操作しません。
