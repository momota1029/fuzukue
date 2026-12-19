//! Fixed document contents, input and expected selections for Linux headless shots.
//! The same UTF-8 data is used in both UI languages.
pub mod yumark {
    pub const PAPER: &str = r#"use std::mark::format::*
use std::mark::typeset::*
use std::mark::article::*

my hello s = "Hello " + s
my triangle() = sketch 8400 6400 80 [
    (200,6200,8200,200), (8200,200,8200,6200), (8200,6200,200,6200),
    (7400,6200,7400,5400), (7400,5400,8200,5400)
]

write_article manuscript::get()

...

\title: 紙面と原稿
\author: 成田てみ

# 余白の計算

最初の行。直角三角形の斜辺は $sqrt(3^2+4^2)$ である。紙面で式を開き、残りの本文も組み直す。

\triangle()

挨拶は \hello("Yumark"); と書く。

$$x^2+1$$
"#;

    pub const CHAPTER: &str = r#"emit manuscript::get()

...

#:rule 行の分割
一ページの容量を六行とし、段落を分けるときには二行以上を残す\bib("rules")。
"#;

    pub const REFERENCES: &str = r#"@misc{rules,
  author = {Yulang},
  title = {固定行の改ページ},
  journal = {組版の記録},
  year = 2026,
}
"#;

    pub const COMPANION_BODY: &str = r#"\embed mod chapter

#:works 参考文献
\bibliography("refs.bib")
"#;

    pub const FIRST_WORD: &str = "最初";
    pub const INSERTION: &str = "日本語。";
    pub const EDITED_START: &str = "日本語。最初";
    pub const TITLE_FRAGMENT: &str = "紙面";
    pub const SLIDE_OPENING: &str = "三つの点";
    pub const SLIDE_INSERTION: &str = "題材として身近な紙と定規を使ってみよう。";
    pub const REVISION: &str = "改訂版　";
    pub const CHAPTER_TITLE: &str = "行の分割";
    pub const EDITED_TITLE: &str = "改訂した章　行の分割と余白";
    pub const REFERENCE_TITLE: &str = "固定行の改ページ";
    pub const DRAFT_TITLE: &str = "編集中の文献　改ページと余白";
    pub const EXTERNAL_TITLE: &str = "別の端末で保存した文献";
    pub const PANEL: &str = "テキスト枠";
    pub const PANEL_PREFIX: &str = "短い";
}

pub mod mcp {
    pub const ENTRY: &str = "観測.yu";
    pub const SELECTION: &str = "星の色";
}

pub mod split_tex {
    pub const MASTER: &str = "\\documentclass{ltjsarticle}\n\\begin{document}\n\
                      \\input{章/概要} % \\input{除外}\n\\end{document}\n";
    pub const BODY: &str =
        "観測地点の水温を記録した。\n\\input{未着}\n\\input{測定}\n\\input{付録}\n\
                    平均を $x+1$ とする。\n";
    pub const UNCHANGED: &[(&str, &str)] = &[
        ("main.tex", MASTER),
        (
            "章/概要.tex",
            "\\input% 観測記録\n{測定}\n\\input 共通.tex\n",
        ),
        ("共通.tex", "比較対象は $y=3$ である。\n"),
        ("章/共通.tex", "別の章の資料。\n"),
        ("章/付録.tex", "同名の別原稿。\n"),
        ("除外.tex", "コメント内の指示。\n"),
    ];

    pub const ROOT: &str = "原稿";
    pub const FOLDER: &str = "章";
    pub const CHILD: &str = "章/測定.tex";
    pub const UNREADABLE: &str = "付録.tex";
    pub const ROOT_ROW: &str = "files-main-row-原稿";
    pub const EXPECTED: &str = "比較対象";
    pub const OTHER_CHAPTER: &str = "別の章";
    pub const OTHER_MANUSCRIPT: &str = "同名の別原稿";
    pub const COMMENT: &str = "コメント内の指示";
    pub const START: &str = "観";
    pub const PREFIX: &str = "朝の";
    pub const EDITED_START: &str = "朝の観測";
}
