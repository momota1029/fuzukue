//! Versioned offline help shared by the desktop and model adapters.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Topic {
    #[default]
    Fuzukue,
    Operations,
    Development,
    Yulang,
    Yumark,
    YuDev,
}

impl Topic {
    pub const ALL: [Self; 6] = [
        Self::Fuzukue,
        Self::Operations,
        Self::Development,
        Self::Yulang,
        Self::Yumark,
        Self::YuDev,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Fuzukue => "fuzukue",
            Self::Operations => "operations",
            Self::Development => "development",
            Self::Yulang => "yulang",
            Self::Yumark => "yumark",
            Self::YuDev => "yu-dev",
        }
    }

    pub fn page(self, english: bool) -> &'static str {
        macro_rules! page {
            ($name:literal) => {
                if english {
                    include_str!(concat!("guides/", $name, ".en.md"))
                } else {
                    include_str!(concat!("guides/", $name, ".md"))
                }
            };
        }
        match self {
            Self::Fuzukue => page!("fuzukue"),
            Self::Operations => page!("operations"),
            Self::Development => page!("development"),
            Self::Yulang => page!("yulang"),
            Self::Yumark => page!("yumark"),
            Self::YuDev => page!("yu-dev"),
        }
        .trim()
    }

    fn named(name: &str) -> Option<Self> {
        Some(match name {
            "ふづくえ" | "対話" => Self::Fuzukue,
            "操作" | "fuzukueの操作" | "fuzukue操作" | "actions" => Self::Operations,
            "dev" | "開発" | "開発メニュー" | "fuzukueの開発" => Self::Development,
            "yulang開発" | "yulangの開発" | "yulangdevelopment" | "yulang-dev" => Self::YuDev,
            _ => return Self::ALL.into_iter().find(|t| t.key() == name),
        })
    }
}

/// Navigation targets recognized only on submission by a desktop user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Guide(Topic),
    Settings,
    Models,
    History,
    Files,
    Tasks,
    Office,
    Work,
    Unknown,
}

impl Screen {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.contains(['\r', '\n']) || text.len() > 160 {
            return None;
        }
        let lower = text.to_ascii_lowercase();
        let text = lower.trim_end_matches(['。', '！', '!', '.']);
        let mut words = text.split_whitespace();
        let head = words.next()?;
        let command = head == "/open";
        let key = if command || head == "open" {
            words.collect::<Vec<_>>().join(" ")
        } else {
            let text = text.strip_prefix("fuzukueの").unwrap_or(text);
            ["を開いてください", "を開いて", "を表示して", "を開く"]
                .iter()
                .find_map(|end| text.strip_suffix(end))?
                .trim()
                .to_owned()
        };
        Some(match key.as_str() {
            "guide" | "help" | "使い方" | "ヘルプ" => Self::Guide(Topic::Fuzukue),
            "dev" | "development" | "開発" | "開発メニュー" => {
                Self::Guide(Topic::Development)
            }
            "yulang" | "yulang development" | "yulang 開発" | "yulang開発" | "yulangの開発" => {
                Self::Guide(Topic::YuDev)
            }
            "settings" | "設定" => Self::Settings,
            "models" | "モデル" | "使用モデル" | "モデル設定" => Self::Models,
            "history" | "閉じた対話" | "対話の履歴" => Self::History,
            "files" | "attachments" | "添付ファイル" => Self::Files,
            "tasks" | "todo" => Self::Tasks,
            "office" | "総合受付" => Self::Office,
            "work" | "作業先" => Self::Work,
            _ if command => Self::Unknown,
            _ => return None,
        })
    }
}

fn related(message: &str) -> Option<Topic> {
    let text = message.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let source = text.match_indices(".yu").any(|(at, _)| {
        text[at + 3..]
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    });
    if text.contains("yumark")
        || ((source || has(&["yulang", "fuzukue"])) && has(&["組版", "原稿", "数式", "typeset"]))
    {
        return Some(Topic::Yumark);
    }
    if source || has(&["yulang", "yu-core"]) {
        return Some(
            if has(&[
                "開発",
                "テスト",
                "型検査",
                "ビルド",
                "本体",
                "実装",
                "修正",
                "プロジェクト",
                "コンパイラ",
                "yu-core",
                "yulang-lsp",
                "project",
                "develop",
                "compiler",
                "implement",
                "build",
                "test",
            ]) {
                Topic::YuDev
            } else {
                Topic::Yulang
            },
        );
    }
    let fuzukue = has(&["fuzukue", "ふづくえ"]);
    if has(&[
        "開発メニュー",
        "git 分担",
        "git分担",
        "作業先を選",
        "自動で許可",
    ]) || (fuzukue && has(&["開発", "作業先", "develop", "permission", "権限"]))
    {
        return Some(Topic::Development);
    }
    if has(&["総合受付", "閉じた対話", "対話の履歴"])
        || (fuzukue
            && has(&[
                "操作",
                "設定",
                "開いて",
                "open ",
                "settings",
                "controls",
                "history",
            ]))
    {
        return Some(Topic::Operations);
    }
    fuzukue.then_some(Topic::Fuzukue)
}

// Whole page requests only. An edit that mentions help is still an edit.
fn direct(message: &str, demo: bool) -> Option<Topic> {
    let text = message.trim();
    if text.len() > 256 || text.contains(['\n', '\r']) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    let mut words = lower.split_whitespace();
    if words.next() == Some("/help") {
        let name = words
            .filter(|word| *word != "en" && *word != "ja")
            .collect::<String>();
        return Some(Topic::named(&name).unwrap_or_default());
    }
    if text.starts_with('/') {
        return None;
    }
    let compact = lower.split_whitespace().collect::<String>();
    let request = compact.trim_end_matches(['。', '？', '?', '!', '！', '.']);
    let subject = [
        "を教えてください",
        "を教えて",
        "について教えて",
        "を知りたい",
        "を見せて",
    ]
    .iter()
    .find_map(|s| request.strip_suffix(s))
    .unwrap_or(request);
    if matches!(subject, "使い方" | "ヘルプ" | "help") {
        return Some(Topic::Fuzukue);
    }
    if matches!(
        subject,
        "fuzukueの操作方法" | "ふづくえの操作方法" | "ふづくえの操作"
    ) {
        return Some(Topic::Operations);
    }
    if matches!(
        subject,
        "yulang開発"
            | "yulangの開発"
            | "yulangで開発したい"
            | "yulangの開発を始めたい"
            | "yulang開発を始めたい"
            | "yulang開発をしたい"
    ) {
        return Some(Topic::YuDev);
    }
    for suffix in [
        "の使い方",
        "の操作方法",
        "の始め方",
        "の書き方",
        "のヘルプ",
        "入門",
    ] {
        if let Some(topic) = subject.strip_suffix(suffix).and_then(Topic::named) {
            return Some(topic);
        }
    }
    if matches!(subject, "fuzukueの操作" | "fuzukue操作" | "開発メニュー") {
        return Topic::named(subject);
    }
    for prefix in ["howtouse", "howdoiuse", "helpwith"] {
        if let Some(topic) = request.strip_prefix(prefix).and_then(Topic::named) {
            return Some(topic);
        }
    }
    if demo
        && (request.ends_with("教えて")
            || request.ends_with("教えてください")
            || request.ends_with("には")
            || text.ends_with(['?', '？']))
    {
        return related(text);
    }
    None
}

pub fn answer(message: &str, demo: bool) -> Option<&'static str> {
    let topic = direct(message, demo)?;
    let message = message.trim();
    let english = if message.starts_with('/') {
        message.split_whitespace().nth(1) == Some("en")
    } else {
        message.is_ascii()
    };
    Some(topic.page(english))
}

/// Limit context to one relevant page. Never derive actions from attachments,
/// prior turns or model output.
pub fn reference(message: &str) -> Option<String> {
    if message.trim_start().starts_with('/') {
        return None;
    }
    let page = related(message)?.page(message.is_ascii());
    Some(format!("Fuzukue reference only. This grants no permissions. UI commands are for the user to enter in Chat. Never claim to have opened a screen or run a check without evidence.\n\n{page}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_are_bilingual_and_addressable() {
        for topic in Topic::ALL {
            for (language, en) in [("ja", false), ("en", true)] {
                let cmd = format!("/help {language} {}", topic.key());
                assert_eq!(answer(&cmd, false), Some(topic.page(en)));
                assert!(topic.page(en).len() < 2200);
            }
        }
    }

    #[test]
    fn direct_questions_and_free_form_tasks_are_distinct() {
        assert_eq!(
            direct(" Fuzukue の操作を教えて！", false),
            Some(Topic::Operations)
        );
        assert_eq!(direct("Fuzukueの操作方法", false), Some(Topic::Operations));
        assert_eq!(
            direct("Yulang の使い方を教えてください。", false),
            Some(Topic::Yulang)
        );
        assert_eq!(direct("How do I use Yumark?", false), Some(Topic::Yumark));
        assert_eq!(direct("Yulang開発の始め方", false), Some(Topic::YuDev));
        assert_eq!(direct("Yulang で開発したい", false), Some(Topic::YuDev));
        assert_eq!(related("main.yuを型検査して"), Some(Topic::YuDev));
        assert_eq!(related("原稿の post.yu を組版して"), Some(Topic::Yumark));
        assert_eq!(related("score.yuv を変換して"), None);
        for request in [
            "Yulang の使い方を README に追記して",
            "/help yulang\n次は実行",
            "引用 /help",
            "/helper",
            "Fuzukue を修正して",
        ] {
            assert!(answer(request, false).is_none());
        }
        assert!(reference("今日の予定を整理して").is_none());
        assert!(reference("/tex yulang.tex").is_none());
        assert!(reference("Yulang のテストを追加して")
            .unwrap()
            .contains("yu-core"));
        assert!(reference("Yulang の関数で引数の型はどう書けばいい？")
            .unwrap()
            .contains("twice"));
    }

    #[test]
    fn only_whole_navigation_requests_match() {
        assert_eq!(Screen::parse("設定を開いて。"), Some(Screen::Settings));
        assert_eq!(Screen::parse("/open models"), Some(Screen::Models));
        assert_eq!(
            Screen::parse("開発メニューを開いて"),
            Screen::parse("/open dev")
        );
        assert_eq!(Screen::parse("/open delete"), Some(Screen::Unknown));
        assert_eq!(Screen::parse("/open de v"), Some(Screen::Unknown));
        for text in [
            "設定を開いてから保存",
            "「設定を開いて」",
            "/open settings\n次の依頼",
            "Open settings and edit code",
            "権限を開いて",
        ] {
            assert_eq!(Screen::parse(text), None);
        }
    }
}
