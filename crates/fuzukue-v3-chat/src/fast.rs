//! An optional budget policy. The model/role Fast checkbox is an upper bound.
//! No classifier call, history parsing or worker-generated speed instructions.
use crate::{Config, Input};
use fuzukue_v3::FastMode as Mode;
use std::sync::{Arc, Mutex};
use unicode_normalization::UnicodeNormalization;

pub(crate) const READY: &str = "speed-ready";

#[derive(Clone)]
pub(crate) struct Policy {
    // One shared override per request, including later workers and synthesis.
    pub mode: Arc<Mutex<Mode>>,
    // Per role. In particular a dispatcher's decision never flows into a worker.
    pub short: bool,
}

impl Config {
    pub fn with_fast_mode(mut self, mode: Mode) -> Self {
        self.speed = Some(Policy {
            mode: Arc::new(Mutex::new(mode)),
            short: false,
        });
        self
    }

    pub(crate) fn short_call(mut self, short: bool) -> Self {
        if let Some(speed) = &mut self.speed {
            speed.short = short && !self.plan.blocked && !self.plan.batch;
        }
        self
    }

    pub(crate) fn fast(&self, allowed: bool) -> bool {
        allowed
            && self
                .speed
                .as_ref()
                .is_none_or(|s| s.mode.lock().unwrap().choose(s.short))
    }

    pub(crate) fn light_input(&self, input: &Input) -> bool {
        self.attached.is_empty()
            && input
                .references
                .as_ref()
                .is_none_or(|r| r.materials.is_empty())
            && self.development.is_empty()
            && short(&input.message)
            && input
                .history
                .iter()
                .map(|(a, b)| a.len() + b.len())
                .sum::<usize>()
                <= 48 * 1024
    }
}

// A small output ("briefly") says nothing about the input. Check the
// workload before accepting any brevity cue, including Japanese counters.
pub(crate) fn large_workload(message: &str) -> bool {
    let s: String = message
        .nfkc()
        .filter(|c| !c.is_whitespace() && !matches!(c, ',' | '_'))
        .collect();
    let s = s.to_ascii_lowercase();
    if [
        "大量", "膨大", "数十", "数百", "数千", "数万", "thousand", "million", "billion",
    ]
    .iter()
    .any(|w| s.contains(w))
    {
        return true;
    }
    for (i, c) in s.char_indices() {
        if !c.is_ascii_digit() && !"〇零一二三四五六七八九十百千万億兆".contains(c)
        {
            continue;
        }
        let tail = &s[i + c.len_utf8()..];
        if [
            "百", "千", "万", "億", "兆", "mb", "gb", "tb", "klines", "mlines", "ktokens",
            "mtokens",
        ]
        .iter()
        .any(|unit| tail.starts_with(unit))
        {
            return true;
        }
        if [
            "行",
            "件",
            "本",
            "枚",
            "冊",
            "頁",
            "ページ",
            "文字",
            "字",
            "語",
            "トークン",
            "lines",
            "pages",
            "words",
            "tokens",
            "records",
            "rows",
            "files",
            "items",
        ]
        .iter()
        .any(|unit| tail.starts_with(unit))
        {
            let number = &s[..i + c.len_utf8()];
            let digits = number
                .rsplit(|x: char| !x.is_ascii_digit())
                .next()
                .unwrap_or("");
            if digits.len() >= 3 || "百千万億兆".contains(c) {
                return true;
            }
        }
    }
    false
}

// Conservatively recognize small requests. A long task ending in a question
// mark is still work, and a short ambiguous follow-up may refer to a large job.
pub(crate) fn short(message: &str) -> bool {
    let s = message
        .trim()
        .trim_end_matches(['。', '.', '！', '!'])
        .trim_end()
        .to_ascii_lowercase();
    if s.is_empty()
        || s.contains(['\n', '\r'])
        || s.chars().count() > 120
        || large_workload(&s)
        || [
            "証明",
            "定理",
            "数学",
            "計算",
            "検証",
            "点検",
            "全体",
            "全て",
            "全部",
            "大量",
            "一括",
            "まとめて",
            "変換",
            "移行",
            "調査",
            "分析",
            "執筆",
            "設計",
            "実装",
            "作成",
            "書いて",
            "書き直",
            "レビュー",
            "検査",
            "テスト",
            "ビルド",
            "修復",
            "デバッグ",
            "削除",
            "更新して",
            "構築",
            "原因",
            "導出",
            "解いて",
            "比較",
            "精査",
            "資料",
            "ファイル",
            "論文",
            "翻訳",
            "長文",
            "全文",
            "全件",
            "総括",
            "一式",
            "git ",
            "push",
            "proof",
            "prove",
            "theorem",
            "implement",
            "build",
            "test",
            "debug",
            "analy",
            "bulk",
            "review",
            "migrat",
            "convert",
            "research",
            "refactor",
            "verify",
            "all ",
            "entire",
            "deploy",
            "security",
        ]
        .iter()
        .any(|k| s.contains(k))
    {
        return false;
    }
    matches!(
        s.as_str(),
        "こんにちは"
            | "おはよう"
            | "こんばんは"
            | "ありがとう"
            | "やあ"
            | "hello"
            | "hi"
            | "thanks"
            | "status"
    ) || [
        "進捗",
        "状況は",
        "大丈夫そう",
        "つながって",
        "繋がって",
        "続いてい",
        "動いてる",
        "どうなってる",
        "どこまで",
        "どうじゃろ",
        "調子は",
        "一言で",
        "ひとことで",
        "短く",
        "誤字",
        "脱字",
        "表記ゆれ",
        "typo",
        "status?",
        "progress?",
        "briefly",
        "what is ",
    ]
    .iter()
    .any(|k| s.contains(k))
        || (s.chars().count() <= 60
            && s.ends_with(['?', '？'])
            && ![
                "して",
                "できる",
                "直す",
                "やって",
                "お願い",
                "くれ",
                "can you",
                "could you",
                "please",
            ]
            .iter()
            .any(|k| s.contains(k)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn classify_only_small_requests() {
        for s in [
            "今の状況は？",
            "今の進捗は？",
            "こんにちは！",
            "Fast って何？",
            "誤字を一つ直して",
            "Status?",
            "3行で短く",
            "GPT-6.3 って何？",
        ] {
            assert!(short(s), "{s}");
        }
        for s in [
            "続けて",
            "実装して",
            "証明できる？",
            "全ファイルを一括変換して",
            "進捗と最終検証を頼む",
            "hi\nテスト",
            "Can you debug this?",
            "長い文章を作成",
            "50万行を短く要約",
            "１００万行を一言で",
            "1,000,000 行を短く",
            "百万行の要約を短く",
            "１，０００ページを短く",
            "30 GBを短く",
            "Briefly summarize 1 million rows",
            "Briefly summarize 100k lines",
            "一言で全文を要約",
        ] {
            assert!(!short(s), "{s}");
        }
    }
    #[test]
    fn exact_user_controls_only() {
        assert_eq!(Mode::command("ここから Fast。"), Some(Mode::On));
        assert_eq!(Mode::command("通常に戻して"), Some(Mode::Off));
        assert!(Mode::once("次の一回だけ Fast"));
        assert!(Mode::status("/fast"));
        for s in [
            "「ここから Fast」",
            "Fast って何？",
            "/fast on\n調べて",
            "次の一回だけ Fast とは？",
        ] {
            assert!(!Mode::control(s));
        }
    }
    #[test]
    fn disabled_roles_never_use_fast() {
        for mode in [Mode::On, Mode::Off, Mode::Auto] {
            let config = Config::demo().with_fast_mode(mode);
            assert_eq!(config.fast(true), mode == Mode::On);
            let desk = config.clone().short_call(true);
            assert!(!desk.fast(false));
            assert_eq!(desk.fast(true), mode != Mode::Off);
            assert_eq!(config.fast(true), mode == Mode::On);
        }
    }
}
