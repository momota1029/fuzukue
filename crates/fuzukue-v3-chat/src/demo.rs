//! Offline walkthrough. Build a single proposed edit from the supplied
//! snapshot. Never resolve paths or execute material/skill contents.
use super::{Edit, Input, Plan, Report, Synthesis};
use std::fmt::Write as _;

const APP: &str = "app.yu";
const PAPER: &str = "manuscript.yu";

enum Task<'a> {
    Replace(&'a str, &'a str),
    MakeApp(&'a str),
    Generate(&'static str),
    Chat,
}

fn task(input: &Input) -> Task<'_> {
    let text = input.message.trim().trim_end_matches(['。', '.']);
    if input.documents.is_empty() {
        return Task::Chat;
    }
    if let Some((old, rest)) = text.strip_prefix('「').and_then(|s| s.split_once("」を「")) {
        if let Some((new, verb)) = rest.split_once("」に") {
            if !old.is_empty()
                && !old.contains('」')
                && !new.contains('」')
                && matches!(verb, "置換" | "置換して" | "置き換えて")
            {
                return Task::Replace(old, new);
            }
        }
    }
    if input.documents.contains_key(APP) {
        if let Some(name) = text.strip_suffix("アプリを作って") {
            return Task::MakeApp(name);
        }
    }
    if input.documents.contains_key(PAPER) {
        let text = text.strip_suffix("して").unwrap_or(text);
        for (suffix, kind) in [
            ("解説を生成", "reading"),
            ("図を読む順番と成立条件も説明してください", "reading"),
            ("when the claims hold", "reading"),
            ("本を生成", "book"),
            ("研究ノートを生成", "research"),
        ] {
            if text.ends_with(suffix) {
                return Task::Generate(kind);
            }
        }
    }
    Task::Chat
}

pub(super) fn slides(source: &str) -> bool {
    fuzukue_v3::layout::uses_frames(source)
        || source
            .lines()
            .take_while(|line| line.trim() != "...")
            .any(|line| {
                let line = line.trim_start();
                !line.starts_with("--")
                    && !line.starts_with("//")
                    && line
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .any(|token| {
                            matches!(
                                token,
                                "write_presentation"
                                    | "write_slides"
                                    | "write_pptx"
                                    | "write_beamer"
                                    | "write_screen"
                                    | "write_configured"
                            )
                        })
            })
        || source
            .lines()
            .any(|line| line.trim_start().starts_with(r"\slide["))
}

fn minute_of_day(line: &str) -> Option<u16> {
    let time = line.split_whitespace().next()?;
    let (hour, minute) = time.split_once(':')?;
    let h = hour.parse::<u8>().ok()?;
    let m = minute.parse::<u8>().ok()?;
    (h < 24 && minute.len() == 2 && m < 60).then_some(u16::from(h) * 60 + u16::from(m))
}

// Small, deterministic examples for a disconnected demo. Preserve the
// original wording and never imply access to a mailbox or calendar.
fn direct_reply(input: &Input) -> String {
    let mut lines = input.message.trim().lines();
    let heading = lines.next().unwrap_or_default().trim();
    if input.references.is_none() {
        match heading {
            "予定を整理" => {
                let mut items: Vec<_> = lines.map(str::trim).filter(|l| !l.is_empty()).collect();
                if items.is_empty() {
                    return "次のように一日分の予定を送ると、時刻順に並べます。\n\n予定を整理\n14:30 面談\n9:00 会議".into();
                }
                items.sort_by_key(|line| minute_of_day(line).unwrap_or(u16::MAX));
                return format!(
                    "**一日の予定案**\n\n- {}\n\nカレンダーには登録していません。",
                    items.join("\n- ")
                );
            }
            "メールの下書き" => {
                let recipient = lines.next().unwrap_or_default().trim();
                let subject = lines.next().unwrap_or_default().trim();
                let body = lines.collect::<Vec<_>>().join("\n");
                if recipient.is_empty() || subject.is_empty() || body.trim().is_empty() {
                    return "「メールの下書き」に続けて、宛名、件名、本文を改行で区切って入力してください。".into();
                }
                return format!("**下書き（未送信）**\n\n件名　{subject}\n\n{recipient}\n\n{body}\n\nどうぞよろしくお願いいたします。");
            }
            _ => {}
        }
    } else if heading == "執筆方針を確認" {
        if let Some(refs) = input.references.as_ref().filter(|r| r.kind == "studio") {
            let mut reply = "**この原稿の執筆方針**".to_owned();
            for (i, label) in ["想定読者と目的", "論調と文体", "用語と表記"]
                .iter()
                .enumerate()
            {
                let value = refs
                    .notes
                    .get(2 + i)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("未指定");
                write!(
                    reply,
                    "\n\n{label}　{}",
                    value.chars().take(512).collect::<String>()
                )
                .unwrap();
            }
            return reply;
        }
    }
    "こんにちは。オフラインのデモです。「解説を生成」や「読書アプリを作って」を試せます。".into()
}

pub(super) fn plan(input: &Input, journal: bool) -> Plan {
    let labels = match task(input) {
        Task::Chat => {
            if journal {
                let message = input.message.trim();
                if let Some((label, body)) =
                    message.split_once(|c: char| c.is_whitespace() || matches!(c, ':' | '：'))
                {
                    let body = body.trim();
                    let heading = label.to_lowercase();
                    let supported = matches!(
                        heading.as_str(),
                        "問い"
                            | "仮説"
                            | "反例"
                            | "観察"
                            | "実験"
                            | "次の検証"
                            | "question"
                            | "hypothesis"
                            | "observation"
                            | "experiment"
                    );
                    if supported
                        && !body.is_empty()
                        && ![
                            "残さない",
                            "記録しない",
                            "追記しない",
                            "雑談",
                            "don't record",
                        ]
                        .iter()
                        .any(|key| body.contains(key))
                    {
                        let reply = match heading.as_str() {
                            "観察" | "実験" => "デモでは発言をそのまま記録に使います。測定した条件と誤差の範囲も残しておくと、次の観察と比べられます。",
                            "hypothesis" | "observation" | "question" | "experiment" => "The demo uses your wording. Which observation would change your conclusion?",
                            _ => "デモでは発言をそのまま記録に使います。どんな観察ならこの考えを見直せそうですか？",
                        };
                        return Plan {
                            note: format!("{label}\n{body}"),
                            reply: reply.into(),
                            tasks: vec![],
                        };
                    }
                }
            }
            return Plan {
                note: String::new(),
                reply: direct_reply(input),
                tasks: vec![],
            };
        }
        Task::Generate(_) if slides(&input.documents[PAPER]) => {
            return Plan {
                note: String::new(),
                reply: "デモの生成には文書用の原稿を開いてください。スライドは変更していません。"
                    .into(),
                tasks: vec![],
            }
        }
        Task::Replace(..) => ["変更先を確認", "置換する箇所を確認"],
        Task::Generate(_) => ["選択した材料を確認", "作業メモから構成を整理"],
        Task::MakeApp(_) => ["アプリのひな形を確認", "記録欄と操作を構成"],
    };
    Plan {
        note: String::new(),
        reply: String::new(),
        tasks: labels.into_iter().map(String::from).collect(),
    }
}

fn target<'a>(input: &'a Input, old: &str) -> Option<(&'a str, &'a str)> {
    [PAPER, APP]
        .into_iter()
        .chain(input.documents.keys().map(String::as_str))
        .find_map(|path| {
            let text = input.documents.get(path)?;
            text.contains(old).then_some((path, text.as_str()))
        })
}

// The starter apps prefix one free-text field with private work data.
// Keep the saved state intact and excerpt only the original note. Never
// guess where to start an excerpt in a truncated or unknown block.
fn manuscript_note<'a>(kind: &str, index: usize, text: &'a str) -> &'a str {
    if !matches!(
        (kind, index),
        ("studio", 0) | ("reading", 3) | ("research", 4) | ("book", 8)
    ) {
        return text;
    }
    let Some(work) = text.strip_prefix("〔続き・labo-1〕\n") else {
        return text;
    };
    match work.split_once("\n〔ここまで・labo-1〕\n") {
        Some((fields, note))
            if matches!(
                fields.split("\n〔次の欄・labo-1〕\n").count(),
                10 | 16 | 34 | 47
            ) =>
        {
            note
        }
        _ => "",
    }
}

// Skip app counters and indices that aren't notes. The book's current
// chapter and the last reviewed version matter when that context exists.
fn notes(refs: &super::References) -> impl Iterator<Item = (&str, &str)> {
    let fields: &[&str] = match refs.kind.as_str() {
        "reading" => &[
            "出典と位置",
            "要点",
            "疑問",
            "読解記録",
            "関係の起点",
            "関係の終点",
            "関係の根拠",
            "関係図",
        ],
        "book" => &[
            "読者と到達点",
            "目次",
            "作業中の章番号",
            "追加予定の章",
            "カード下書き",
            "カード集",
            "",
            "参照先の候補",
            "章ごとの参照",
        ],
        "research" => &[
            "問い",
            "仮説",
            "未記録の観察",
            "次の検証",
            "根拠の記録",
            "査読指摘",
            "返答と修正先",
            "査読記録",
            "根拠の版",
            "最終査読版",
        ],
        "studio" => &[
            "メモ",
            "校正待ちの件数",
            "想定読者と目的",
            "論調と文体",
            "用語と表記",
        ],
        _ => &[],
    };
    let filled = move |i: usize| refs.notes.get(i).is_some_and(|s| !s.trim().is_empty());
    fields
        .iter()
        .copied()
        .zip(
            refs.notes
                .iter()
                .enumerate()
                .map(|(index, text)| manuscript_note(&refs.kind, index, text)),
        )
        .filter(move |(label, text)| {
            !text.trim().is_empty()
                && match *label {
                    "" => false,
                    "作業中の章番号" => filled(1),
                    "根拠の版" | "最終査読版" => filled(7),
                    _ => true,
                }
        })
}

pub(super) fn worker(input: &Input, index: usize) -> Report {
    let report = match task(input) {
        Task::Generate(_) => {
            let refs = input.references.as_ref();
            if index == 0 {
                let n = refs.map_or(0, |r| r.materials.len());
                format!("選択した材料は {n} 件。先頭の最大 4 件から抜粋します。")
            } else {
                let n = refs.map_or(0, |r| notes(r).count());
                format!("保存した作業欄のうち {n} 欄に記入があります。")
            }
        }
        Task::MakeApp(_) if index == 0 => "現在のノートのひな形を使います。".into(),
        Task::MakeApp(_) => "メモと未完了件数を記録できるアプリです。".into(),
        Task::Replace(old, _) => match target(input, old) {
            Some((path, _)) if index == 0 => format!("変更先は {path} です。"),
            Some((_, text)) => format!("置換対象は {} 箇所です。", text.matches(old).count()),
            None => "対象の文字列は見つかりません。".into(),
        },
        Task::Chat => unreachable!(),
    };
    Report { report }
}

// Quote data within a string-valued inline, including '%' (interpolation),
// quotes, backslashes and line separators. Ordinary prose stays legible.
fn excerpt(out: &mut String, text: &str, limit: usize) {
    out.push_str("\\std::text::str::repeat(\"");
    let mut chars = text.trim().chars();
    for ch in chars.by_ref().take(limit) {
        if ch.is_whitespace() {
            out.push(' ');
        } else if ch.is_alphanumeric() || "、。「」『』（）・，．：？！－—…".contains(ch)
        {
            out.push(ch);
        } else if ch.is_control() {
            out.push('�');
        } else {
            write!(out, "\\u{{{:x}}}", ch as u32).unwrap();
        }
    }
    if chars.next().is_some() {
        out.push('…')
    }
    out.push_str("\", 1);");
}

fn manuscript(input: &Input, kind: &str) -> Option<String> {
    let mut out = input.documents.get(PAPER)?.clone();
    if slides(&out) {
        return None;
    }
    if out.trim().is_empty() {
        out.push_str("use std::mark::format::*\nuse std::mark::article::*\nuse std::mark::jlreq::*\n\nwrite_japanese manuscript::get()\n\n...\n\n\\title: 作業ノート\n");
    } else if !out.lines().any(|line| line.trim() == "...") {
        return None;
    }
    let (heading, stages, tip) = match kind {
        "reading" => ("読解ノート", r#""出典" -> "要点" -> "疑問""#,
            "原文が述べていることと、自分がそこから読み取ったことを分ける。根拠が見つからない疑問は、元の版や節に戻って確かめる。"),
        "book" => ("章の設計", r#""前提" -> "具体例" -> "主張" -> "演習""#,
            "読者が知っていることから始め、具体例で使った前提を一つずつ言葉にする。最後に、条件を一つ変えた場合も結論が成り立つかを問う。"),
        _ => ("研究ノート", r#""仮説" -> "観察" -> "再検証""#,
            "仮説が成り立つ条件と観察時の条件を照合する。支持材料と反証候補を併記し、どの結果なら仮説を見直すかを決める。"),
    };
    write!(out, "\n\n# {heading}\n\n$$\n{stages}\n$$\n\n{tip}\n").unwrap();
    if let Some(refs) = &input.references {
        for (label, note) in notes(refs) {
            write!(out, "\n{label}　").unwrap();
            excerpt(&mut out, note, 180);
            out.push('\n');
        }
        if !refs.materials.is_empty() {
            out.push_str("\n## 選択した材料の抜粋\n");
            for (file, text) in refs.materials.iter().take(4) {
                out.push_str("\n資料　");
                excerpt(&mut out, file, 80);
                out.push('　');
                excerpt(&mut out, text, 120);
                out.push('\n');
            }
        }
    }
    (out.len() <= fuzukue_v3::MANUSCRIPT_BYTES).then_some(out)
}

fn make_app(input: &Input, subject: &str) -> Option<String> {
    let template = input.documents.get(APP)?;
    if !template.contains(r#"\inbox("notes")[ノート]"#) {
        return None;
    }
    // A markup label, never an expression. Keep interpolation and command
    // delimiters out of both the label and the generated heading.
    let title: String = subject
        .trim()
        .trim_end_matches('の')
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(10)
        .collect();
    let name = if title.is_empty() {
        "タスク"
    } else {
        &title
    };
    Some(
        template
            .replace(
                r#"\inbox("notes")[ノート]"#,
                &format!(r#"\inbox("notes")[{name}]"#),
            )
            .replace("# メモ\n", &format!("# {name}の記録\n"))
            .replace("校正待ち", "未完了")
            .replace("[1 件減らす]", "[1 件完了]"),
    )
}

pub(super) fn synthesize(input: &Input, reports: &[String], automatic: bool) -> Synthesis {
    let mut reply = reports.join("\n");
    let edit = match task(input) {
        Task::Replace(old, new) => target(input, old).and_then(|(path, text)| {
            let n = text.matches(old).count();
            let size = (text.len() - n * old.len()).saturating_add(n.saturating_mul(new.len()));
            let limit = match path {
                APP => 256 * 1024,
                PAPER => fuzukue_v3::MANUSCRIPT_BYTES,
                _ => super::MAX_INPUT,
            };
            if size > limit {
                reply.push_str("\n置換後のファイルが大きすぎるため、変更案を作成できません。");
                return None;
            }
            (old != new).then(|| Edit {
                path: path.into(),
                text: text.replace(old, new),
            })
        }),
        Task::Generate(kind) => {
            let text = manuscript(input, kind);
            if text.is_none() {
                reply.push_str(
                    "\n空の原稿か、本文の区切りがある 4 MiB 未満の Yumark 原稿を開いてください。",
                );
            }
            text.map(|text| Edit {
                path: PAPER.into(),
                text,
            })
        }
        Task::MakeApp(name) => {
            let text = make_app(input, name);
            if text.is_none() {
                reply.push_str("\nアプリ作成のデモは標準ノートのひな形を使います。")
            }
            text.map(|text| Edit {
                path: APP.into(),
                text,
            })
        }
        Task::Chat => None,
    };
    if edit.is_some() && !automatic {
        reply.push_str("\n変更案を用意しました。差分を確認してから採用してください。")
    }
    Synthesis {
        note: String::new(),
        reply,
        edits: edit.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::References;
    use std::collections::BTreeMap;

    const LITERAL: &str = "\"}\n\n\\my x = builtin::abort \"bad\";\n%{x} \\title: 文字列";
    const TEMPLATE: &str = include_str!("../../fuzukue/src/v3/studio.yu");

    fn request(message: &str, kind: &str) -> Input {
        Input {
            message: message.into(),
            history: vec![],
            documents: BTreeMap::from([
                (
                    PAPER.into(),
                    include_str!("../../fuzukue/src/v3/document.yu").into(),
                ),
                (APP.into(), TEMPLATE.into()),
            ]),
            references: Some(References {
                skill: "読み取り".into(),
                notes: vec![LITERAL.into()],
                kind: kind.into(),
                materials: BTreeMap::from([("選択した資料.txt".into(), LITERAL.into())]),
            }),
        }
    }

    fn proposal(input: &Input) -> Edit {
        let mut result = synthesize(input, &["デモ".into()], false);
        assert_eq!(result.edits.len(), 1);
        result.edits.pop().unwrap()
    }

    #[test]
    fn standalone_examples_are_drafts_and_never_proposals() {
        let mut input = request(
            "予定を整理\n時間は未定\n14:00 面談\n9:00 読書\n9:00 相談",
            "studio",
        );
        input.references = None;
        input.documents.remove(PAPER);
        let answer = plan(&input, false);
        assert!(answer.tasks.is_empty());
        assert!(answer
            .reply
            .contains("9:00 読書\n- 9:00 相談\n- 14:00 面談\n- 時間は未定"));
        input.message = "メールの下書き\n青木様\n次回の会合\n会議室は2階です。".into();
        let answer = plan(&input, false);
        assert!(answer.tasks.is_empty());
        assert!(answer.reply.contains("未送信"));
        assert!(answer
            .reply
            .contains("件名　次回の会合\n\n青木様\n\n会議室は2階です。"));
    }

    #[test]
    fn writing_preferences_skip_private_notes_and_counts() {
        let mut input = request("執筆方針を確認", "studio");
        input.references.as_mut().unwrap().notes.extend([
            "4".into(),
            "学生".into(),
            "常体".into(),
            "全角".into(),
        ]);
        let answer = plan(&input, false);
        assert!(answer.tasks.is_empty());
        assert!(answer.reply.contains("常体"));
        assert!(!answer.reply.contains(LITERAL));
        assert!(!answer.reply.contains("校正待ち"));
    }

    #[test]
    fn reading_uses_only_literal_text_and_chat_returns_directly() {
        let mut input = request("解説を生成", "reading");
        let edit = proposal(&input);
        assert_eq!(edit.path, PAPER);
        assert!(edit.text.starts_with(&input.documents[PAPER]));
        assert!(edit.text.contains("選択した資料"));
        assert!(!edit.text.contains("%{x}"));
        assert!(!edit.text.contains("\\my x"));
        assert!(!edit.text.contains("校正待ち"));
        for message in [
            "解説を生成しないで",
            "今日は何をしようか",
            "アプリを作ってほしくない",
        ] {
            input.message = message.into();
            assert!(plan(&input, false).tasks.is_empty());
        }
    }

    #[test]
    fn generation_uses_only_the_original_note_after_private_work_data() {
        for (kind, column, message) in [
            ("studio", 0, "解説を生成"),
            ("reading", 3, "解説を生成"),
            ("research", 4, "研究ノートを生成"),
            ("book", 8, "本を生成"),
        ] {
            let mut input = request(message, kind);
            for count in [10, 16, 34, 47] {
                let fields = vec!["PrivateDraft"; count].join("\n〔次の欄・labo-1〕\n");
                let prefix = format!("〔続き・labo-1〕\n{fields}\n〔ここまで・labo-1〕\n");
                let refs = input.references.as_mut().unwrap();
                refs.notes = vec![String::new(); column + 1];
                refs.notes[column] = prefix;
                assert_eq!(notes(refs).count(), 0);
                refs.notes[column].push_str("元の記録\n次の行");
                assert_eq!(notes(refs).next().unwrap().1, "元の記録\n次の行");
                let generated = proposal(&input).text;
                assert!(generated.contains("元の記録"));
                assert!(!generated.contains("PrivateDraft"));
                assert!(!generated.contains("labo"));
            }
        }
        assert_eq!(manuscript_note("book", 8, "〔続き・labo-1〕\n非公開"), "");
        assert_eq!(
            manuscript_note("book", 8, "前文\n〔続き・labo-1〕\n"),
            "前文\n〔続き・labo-1〕\n"
        );
        assert_eq!(
            manuscript_note("reading", 0, "〔続き・labo-1〕\n例"),
            "〔続き・labo-1〕\n例"
        );
    }

    #[test]
    fn internal_counters_stay_out_of_the_generated_text() {
        let mut input = request("本を生成", "book");
        let refs = input.references.as_mut().unwrap();
        refs.notes = ["", "", "1", "", "", "", "0", "", ""]
            .map(String::from)
            .to_vec();
        assert_eq!(notes(refs).count(), 0);
        refs.notes[1] = "春".into();
        refs.notes[8] = "第1章　春 → C1".into();
        assert_eq!(notes(refs).count(), 3);
        assert!(proposal(&input).text.contains("章ごとの参照"));
    }

    #[test]
    fn slides_skip_generation_but_still_allow_explicit_replacement() {
        assert!(slides("beamer(\n    manuscript::get()\n)\n...\n"));
        assert!(slides("talk(manuscript::get())\n...\n"));
        assert!(slides("...\n  \\frame(section = \"章\")[題]{本文}"));
        assert!(!slides("-- talk()\n...\n\\framesubtitle[注]\ntalk()"));
        let mut input = request("解説を生成", "reading");
        input.documents.insert(
            PAPER.into(),
            "write_presentation manuscript::get()\n\n...\n\n\\slide[旧]{本文}".into(),
        );
        let plan = plan(&input, false);
        assert!(plan.tasks.is_empty() && plan.reply.contains("文書"));
        assert!(synthesize(&input, &[], false).edits.is_empty());
        input.message = "「旧」を「新」に置換".into();
        assert!(proposal(&input).text.contains(r"\slide[新]"));
        input
            .documents
            .insert(PAPER.into(), "...\n\\frame[旧]{本文}".into());
        assert!(proposal(&input).text.contains(r"\frame[新]"));
    }

    #[test]
    fn replacement_picks_one_target_even_if_both_match() {
        let mut input = request("「旧」を「新」に置換", "studio");
        input.documents.insert(APP.into(), "旧".into());
        input.documents.insert(PAPER.into(), "旧".into());
        assert_eq!(proposal(&input).path, PAPER);
        input.documents.insert(PAPER.into(), "対象外".into());
        assert_eq!(proposal(&input).path, APP);
    }

    #[test]
    #[ignore = "requires FUZUKUE_YUMARK_APP, FUZUKUE_YUMARK_CANVAS and YUMARK_FONTS"]
    fn real_yulang_accepts_the_generated_sources() {
        use serde_json::{json, Value};
        use std::{
            env,
            io::Write as _,
            process::{Command, Stdio},
        };
        fn invoke(cmd: &mut Command, packet: Value) -> Value {
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            writeln!(child.stdin.take().unwrap(), "{packet}").unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(reply.get("error").is_none(), "{reply}");
            reply
        }
        for (message, kind) in [
            ("解説を生成", "reading"),
            ("本を生成", "book"),
            ("研究ノートを生成", "research"),
        ] {
            let input = request(message, kind);
            let edit = proposal(&input);
            let reply = invoke(
                Command::new(env::var_os("FUZUKUE_YUMARK_CANVAS").unwrap()).args([
                    PAPER,
                    &env::var("YUMARK_FONTS").unwrap(),
                    "",
                ]),
                json!({"op":"build", "revision":1,"changes":{(PAPER):edit.text},"english":false}),
            );
            assert!(reply["info"].is_string());
        }
        let mut input = request("読書]{}\\titleアプリを作って", "studio");
        input.documents.remove(PAPER);
        let edit = proposal(&input);
        assert_eq!(edit.path, APP);
        let reply = invoke(
            Command::new(env::var_os("FUZUKUE_YUMARK_APP").unwrap()).arg("desk-v3"),
            json!({"op":"resume", "source":edit.text,"state":[]}),
        );
        let notes = reply["screen"]
            .as_array()
            .unwrap()
            .iter()
            .find(|panel| panel["id"] == "notes")
            .unwrap();
        assert_eq!(notes["title"], "読書title");
    }
}
