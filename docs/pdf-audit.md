# PDF の検査

```sh
cargo run --locked -p fuzukue-server -- pdf-audit /path/to/project paper.pdf
```

第 1 引数は作業ディレクトリ、第 2 引数はその中の PDF です。JSON の `links`（リンク）、`bookmarks`（しおり）、`synctex`（原稿との対応）に各検査の `status` と `findings` を返します。SyncTeX の検査には同じ場所に同名の `.synctex` または `.synctex.gz` が必要です。PDF 内の URL に接続しません。

[実装](../crates/fuzukue-server/src/pdf_audit.rs) と [合成した試料](../tests/fixtures/pdf-audit/) を使って検証できます。
