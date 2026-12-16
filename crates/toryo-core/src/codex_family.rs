//! Shared by the desk and local harness workers. Compare versions numerically,
//! without using the previous selection or provider marketing labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Family {
    Astra,
    Sol,
    Terra,
    Luna,
}

impl Family {
    pub fn parse(slug: &str) -> Option<(Self, (u32, u32))> {
        let (version, name) = slug.strip_prefix("gpt-")?.split_once('-')?;
        let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
        if ![major, minor]
            .iter()
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()))
        {
            return None;
        }
        let version = (major.parse().ok()?, minor.parse().ok()?);
        // Partial catalogs can omit a legacy marker.
        let family = match name {
            "astra" if version >= (6, 3) => Self::Astra,
            "sol" if version >= (6, 2) => Self::Sol,
            "terra" if version >= (6, 1) => Self::Terra,
            "luna" if version >= (6, 0) => Self::Luna,
            _ => return None,
        };
        Some((family, version))
    }

    pub fn for_task(text: &str, routine: bool, image: bool) -> Self {
        let text = text
            .split("```")
            .step_by(2)
            .flat_map(str::lines)
            .filter(|line| !line.trim_start().starts_with('>'))
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase();
        let has = |terms: &[&str]| {
            terms.iter().any(|term| {
                // A prefix such as "fix " must not match "prefix ".
                text.match_indices(term).any(|(i, _)| {
                    !term.starts_with(|c: char| c.is_ascii_alphabetic())
                        || i == 0
                        || !text.as_bytes()[i - 1].is_ascii_alphanumeric()
                })
            })
        };
        let read_only = has(&[
            "変更なし",
            "変更せずに",
            "変更は不要",
            "直さず",
            "修正せず",
            "修正不要",
            "修正は不要",
            "実装しない",
            "実装不要",
            "変更しない",
            "変更せず",
            "変更不要",
            "変更禁止",
            "編集禁止",
            "編集せず",
            "実装は不要",
            "実装せず",
            "調査だけ",
            "調査のみ",
            "読むだけ",
            "分析のみ",
            "read-only",
            "read only",
            "no edits",
            "no changes",
            "do not change",
            "do not edit",
            "without modifying",
            "without editing",
            "review only",
            "do not modify",
            "do not implement",
            "don't change",
            "don't edit",
            "without changes",
            "without implementing",
        ]);
        let planning = has(&[
            "実装の",
            "実装を調",
            "実装を確認",
            "実装を分析",
            "実装をレビュー",
            "実装方針",
            "実装方法",
            "実装案",
            "変更点",
            "修正案",
            "修正箇所",
            "改善案",
            "how to implement",
            "plan to implement",
            "how to fix",
            "review the fix",
            "propose a fix",
            "plan only",
            "investigate the fix",
        ]);
        let construction = has(&[
            "実装して",
            "実装する",
            "実装しろ",
            "実装せよ",
            "実装と検証",
            "解決して",
            "変更しな",
            "追加せよ",
            "導入して",
            "コードを更新",
            "最適化して",
            "改修",
            "書き換え",
            "修正して",
            "修正する",
            "修正しろ",
            "修正せよ",
            "修正と",
            "修正を加",
            "直して",
            "直せ",
            "直す",
            "改善して",
            "改善しな",
            "改良",
            "設定変更",
            "変更して",
            "変更を加",
            "変更しつつ",
            "変更も加",
            "作り直",
            "追加して",
            "追加し",
            "移行して",
            "構築",
            "統合して",
            "作って",
            "作成して",
            "リファクタ",
            "implement ",
            "fix ",
            "refactor",
            "redesign",
            "modify ",
            "patch ",
            "migrate ",
            "rewrite ",
            "build a ",
            "create a ",
            "add support",
            "add a ",
            "add tests",
            "change the ",
            "update the ",
            "edit the ",
            "resolve conflict",
            "merge upstream",
            "optimize ",
        ]);
        let harness_edit = has(&["skill", "harness", "スキル", "ハーネス"])
            && has(&[
                "更新", "変更", "改善", "追加", "作成", "修正", "改良", "update", "edit ", "add ",
                "create ", "improve", "extend ", "change ", "revise", "modify", "upgrade",
            ]);
        let mechanical = has(&[
            "誤字",
            "脱字",
            "表記ゆれ",
            "typo",
            "whitespace only",
            "format only",
        ]);
        let reasoning = has(&[
            "原因",
            "調査",
            "調べ",
            "解析",
            "読解",
            "説明",
            "考察",
            "整理して考",
            "再現性",
            "推定",
            "精査",
            "妥当性",
            "inspect ",
            "research ",
            "think ",
            "分析",
            "検討",
            "設計",
            "診断",
            "比較",
            "判断",
            "根拠",
            "監査",
            "レビュー",
            "考え",
            "検証",
            "推論",
            "問題点",
            "矛盾",
            "提案",
            "改善案",
            "言語化",
            "investigat",
            "analy",
            "audit",
            "debug",
            "diagnos",
            "review",
            "compare",
            "evaluate",
            "root cause",
            "reasoning",
            "design",
            "explain",
            "verify",
            "assess",
            "tradeoff",
        ]);
        if !read_only
            && !mechanical
            && ((construction
                && (!planning || has(&["実装して", "修正して", "直して", "変更して", "改善して"])))
                || (!planning && (has(&["実装", "修正"]) || (harness_edit && !has(&["変更内容"])))))
        {
            return Self::Astra;
        }
        if planning || reasoning {
            return Self::Sol;
        }
        if image
            || mechanical
            || has(&[
                "画面",
                "画像",
                "スクリーンショット",
                "スクショ",
                "動作確認",
                "screenshot",
                "visual check",
                "inspect the ui",
                "run tests",
                "run the tests",
                "ビルドして",
            ])
        {
            return Self::Terra;
        }
        if read_only && !routine && !has(&["要約", "翻訳", "summari", "translate"]) {
            return Self::Sol;
        }
        if routine
            || text.trim().is_empty()
            || has(&[
                "要約",
                "整形",
                "翻訳",
                "短く",
                "書式",
                "挨拶",
                "進捗",
                "translate",
                "summari",
                "rephrase",
                "shorten",
                "formatting",
                "list files",
            ])
        {
            return Self::Luna;
        }
        Self::Sol
    }
}
