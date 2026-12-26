//! Only shortcut a narrow class of routine requests. Unknown or compound
//! tasks still go through the dispatcher and its capability checks.
pub(super) fn light(text: &str) -> bool {
    let text = text.to_lowercase();
    text.chars().count() <= 180
        && !text.contains('\n')
        && ![
            "セキュリティ",
            "実装",
            "修復",
            "移行",
            "設計",
            "統合",
            "並行",
            "並列",
            "テスト",
            "脆弱",
            "障害",
            "不具合",
            "認証",
            "調査",
            "リファクタ",
            "security",
            "refactor",
            "bug",
            "test",
            "migrate",
            "architect",
            "concurr",
            "auth",
            "implement",
            "debug",
            "regression",
        ]
        .iter()
        .any(|key| text.contains(key))
        && [
            "誤字",
            "脱字",
            "表記ゆれ",
            "翻訳",
            "英訳",
            "和訳",
            "校正",
            "要約",
            "typo",
            "translate",
            "proofread",
            "summarize",
            "spelling",
        ]
        .iter()
        .any(|key| text.contains(key))
}

pub(super) fn direct_edit(text: &str) -> bool {
    let text = text.to_lowercase();
    !text.contains(['?', '？'])
        && [
            "直して",
            "修正して",
            "改めて",
            "fix typo",
            "fix the typo",
            "fix spelling",
        ]
        .iter()
        .any(|word| text.contains(word))
        && ![
            "しない",
            "触らず",
            "不要",
            "だけ教",
            "don't",
            "do not",
            "without",
        ]
        .iter()
        .any(|word| text.contains(word))
}
