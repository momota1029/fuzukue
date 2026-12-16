use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{ensure, Result};
use serde::Serialize;

use super::assessment::{differing_rows, experiment, fit, Assessment, Gap};
use super::model::*;
use super::selection::Primary;

const STUDY_LIMIT: usize = 64 * 1024;
const STAGES: [&str; 8] = [
    "今回の実験",
    "製品情報",
    "Background",
    "Citations",
    "関連する基礎研究",
    "実験条件の比較",
    "作用機序と予想",
    "報告書の論点整理",
];

#[derive(Serialize)]
struct Study<'a> {
    version: u8,
    id: &'a str,
    title: &'a str,
    #[serde(skip_serializing_if = "<[Term]>::is_empty")]
    terms: &'a [Term],
    sections: Vec<Section>,
}

#[derive(Serialize)]
struct Section {
    id: String,
    chapter: String,
    title: String,
    source: StudySource,
    lecture: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    translation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<String>,
}

#[derive(Serialize)]
struct StudySource {
    title: String,
    location: String,
    rights: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    original: Option<String>,
}

pub(super) fn files(
    name: &str,
    case: &Case,
    index: &EvidenceIndex<'_>,
    assessment: &Assessment<'_>,
) -> Result<BTreeMap<String, String>> {
    let bodies = [
        current(case),
        product(case, index),
        overview(case, Role::Background, assessment),
        overview(case, Role::Citation, assessment),
        overview(case, Role::Basic, assessment),
        comparison(case, assessment),
        mechanism(case, index, assessment),
        report(case, index, assessment),
    ];
    let mut files = BTreeMap::new();
    let mut sections = Vec::new();
    for (i, (title, body)) in STAGES.iter().zip(bodies).enumerate() {
        let role = match i {
            1 => Some(Role::Product),
            2 => Some(Role::Background),
            3 => Some(Role::Citation),
            4 => Some(Role::Basic),
            _ => None,
        };
        let stem = format!("{i:02}_{title}");
        let mut md = format!("# {i} {title}\n\n{}\n\n", markdown(&body));
        if let Some(role) = role {
            for source in case.sources.iter().filter(|source| source.role == role) {
                writeln!(
                    md,
                    "## {}\n\n{}\n",
                    markdown(&source.title),
                    markdown(&source_details(source))
                )?;
                for evidence in &source.evidence {
                    let section = evidence_section(source, evidence, assessment);
                    writeln!(
                        md,
                        "### {}\n\n{}\n",
                        markdown(&section.title),
                        markdown(&section.lecture)
                    )?;
                    if let (Some(original), Some(translation)) =
                        (&section.source.original, &section.translation)
                    {
                        writeln!(
                            md,
                            "#### 原文\n\n{}\n\n#### 日本語訳\n\n{}\n",
                            markdown(original),
                            markdown(translation)
                        )?;
                    }
                    if let Some(notes) = &section.notes {
                        writeln!(md, "#### 訳注\n\n{}\n", markdown(notes))?;
                    }
                }
            }
        }
        files.insert(format!("{stem}/README.md"), md);
        sections.push(Section {
            id: format!("stage-{i:02}"),
            chapter: format!("第{i}講"),
            title: format!("{i} {title}"),
            source: StudySource {
                title: case.title.clone(),
                location: format!("{stem}/README.md"),
                rights: "入力者による実験記録・要約・論点整理。個別資料は根拠資料の節を参照。"
                    .into(),
                url: None,
                original: None,
            },
            lecture: body,
            translation: None,
            notes: None,
        });
    }
    sections.extend(case.sources.iter().flat_map(|source| {
        source
            .evidence
            .iter()
            .map(|e| evidence_section(source, e, assessment))
    }));
    let study = Study {
        version: 1,
        id: name,
        title: &case.title,
        terms: &case.glossary,
        sections,
    };
    let study = format!(
        "```fuzukue-study\n{}\n```\n",
        serde_json::to_string(&study)?
    );
    ensure!(study.len() <= STUDY_LIMIT, "generated study exceeds the native 64 KiB limit; narrow the case or shorten approved passages");
    files.insert(format!("{name}.study.md"), study);
    Ok(files)
}

fn markdown(text: &str) -> String {
    // Preserve literal plain text and paragraph boundaries. Single line breaks
    // use Markdown hard breaks so the conditions read as separate rows.
    text.lines()
        .map(|line| {
            let mut escaped = String::new();
            // Leading spaces in user text cannot turn surrounding metadata into a code block.
            for c in line.trim_start().chars() {
                if c.is_ascii_punctuation() {
                    escaped.push('\\');
                }
                escaped.push(c);
            }
            escaped
        })
        .collect::<Vec<_>>()
        .join("  \n")
        .replace("  \n  \n", "\n\n")
}

fn current(case: &Case) -> String {
    let mut body = case.title.clone();
    if let Some(sample) = present(&case.sample_id) {
        write!(body, "\n試料 ID：{sample}").unwrap();
    }
    if let Some(run) = present(&case.run_id) {
        write!(body, "\n実験ラン ID：{run}").unwrap();
    }
    body.push_str("\n\n分化誘導開始を 0 分とする。曝露時間は時刻と区別する。\n\n");
    body.push_str(
        &case
            .current
            .rows()
            .into_iter()
            .map(|row| format!("{}：{}", row.label, row.display))
            .collect::<Vec<_>>()
            .join("\n"),
    );
    write!(
        body,
        "\n刺激との前後関係：{}",
        case.current.relative_to_stimulus()
    )
    .unwrap();
    body
}

fn product(case: &Case, index: &EvidenceIndex<'_>) -> String {
    let show = |value: &str| {
        if value.is_empty() {
            "未確認".to_owned()
        } else {
            value.into()
        }
    };
    let mut body = format!("製品ラベル：{}\n製造元：{}\n表示・検討対象の標的：{}\n\n製造元の記載と研究の根拠を個別にたどる。実験のストック濃度・最終濃度は条件欄に記録した値を用いる。",
        show(&case.product.label), show(&case.product.manufacturer), show(&case.product.target));
    if let Some(compound) = &case.product.compound {
        write!(body, "\n照合に使う薬剤名：{compound}").unwrap();
    }
    if case.product.claims.is_empty() {
        body.push_str("\n\n製造元の記載に紐づく根拠は未登録。");
    }
    for claim in &case.product.claims {
        let (source, evidence) = index[claim.label_evidence.as_str()];
        let statement = if evidence.verified {
            &claim.statement
        } else {
            "製造元の記載は未確認。"
        };
        write!(
            body,
            "\n\n{statement}\n製造元の根拠：{}",
            trace(source, evidence)
        )
        .unwrap();
        for role in [Role::Background, Role::Citation, Role::Basic] {
            let traces = claim
                .related_evidence
                .iter()
                .map(|id| index[id.as_str()])
                .filter(|(source, _)| source.role == role)
                .map(|(source, evidence)| trace(source, evidence))
                .collect::<Vec<_>>();
            let text = if traces.is_empty() {
                "未登録".into()
            } else {
                traces.join("；")
            };
            write!(body, "\n{}：{text}", role.label()).unwrap();
        }
    }
    body
}

fn source_details(source: &Source) -> String {
    let mut details = vec![
        format!("資料 ID：{}／{}", source.id, source.kind.label()),
        format!(
            "著者：{}／年：{}",
            if source.authors.is_empty() {
                "未確認".into()
            } else {
                source.authors.join("、")
            },
            source
                .year
                .map_or_else(|| "未確認".into(), |year| year.to_string())
        ),
        format!("由来：{}", source.provenance),
        format!("権利：{}", rights(source)),
    ];
    for (label, value) in [
        ("PMID", &source.pmid),
        ("DOI", &source.doi),
        ("URL", &source.url),
    ] {
        if let Some(value) = present(value) {
            details.push(format!("{label}：{value}"));
        }
    }
    details.join("\n")
}

fn overview(case: &Case, role: Role, assessment: &Assessment<'_>) -> String {
    let sources = case
        .sources
        .iter()
        .filter(|source| source.role == role)
        .map(|source| {
            let mut entry = format!("{} ［{}］", source.title, source.id);
            if source.evidence.is_empty() {
                write!(entry, "\n{}／{}", source.kind.label(), attribution(source)).unwrap();
                if let Some(url) = present(&source.url) {
                    write!(entry, "／{url}").unwrap();
                }
                write!(entry, "\n由来：{}", source.provenance).unwrap();
            }
            if let Some(listing) = listing_details(case, source) {
                write!(entry, "\n{listing}").unwrap();
            }
            if source.evidence.is_empty() {
                entry.push_str(
                    "\n書誌候補。薬剤使用を確認できる Methods・結果・図の根拠箇所は未登録。",
                );
            } else {
                let ids = source
                    .evidence
                    .iter()
                    .map(|e| e.id.as_str())
                    .collect::<Vec<_>>();
                write!(entry, "\n根拠箇所：{}", ids.join("、")).unwrap();
                if let Some(primary) = assessment
                    .selection
                    .primary
                    .as_ref()
                    .filter(|p| p.source.id == source.id)
                {
                    write!(
                        entry,
                        "\n主比較での薬剤使用を確認［{}］。",
                        primary.anchor.id
                    )
                    .unwrap();
                } else if !source.evidence.iter().any(|e| e.verified) {
                    entry.push_str("（本文未確認のため書誌候補）");
                }
            }
            entry
        })
        .collect::<Vec<_>>();
    if sources.is_empty() {
        "資料は未登録。".into()
    } else {
        sources.join("\n\n")
    }
}

fn listing_details(case: &Case, source: &Source) -> Option<String> {
    let listing = source.tocris.as_ref()?;
    let (section, valid_role) = match source.role {
        Role::Background => ("Background References", true),
        Role::Citation => ("Citations", true),
        _ => ("掲載欄未照合", false),
    };
    let product = case
        .product
        .compound
        .as_ref()
        .unwrap_or(&case.product.label);
    // Use the same product-page criteria as selection::listing, including for
    // bibliographic entries that never reach experimental selection.
    let valid_page = listing
        .page
        .strip_prefix("https://")
        .and_then(|path| path.split_once('/'))
        .is_some_and(|(host, rest)| {
            matches!(host, "www.tocris.com" | "tocris.com")
                && rest.strip_prefix("products/").is_some_and(|slug| {
                    !slug.is_empty() && !slug.starts_with(['?', '#', '/']) && !slug.contains("..")
                })
        });
    let status = if &listing.product != product {
        "別製品の記録"
    } else if listing.verified && valid_role && valid_page {
        "確認済み"
    } else {
        "未確認"
    };
    Some(format!(
        "Tocris 掲載（{status}）：{}／{}／{section}／{}",
        listing.product, listing.page, listing.locator
    ))
}

fn rights(source: &Source) -> String {
    match present(&source.rights_note) {
        Some(note) => format!("{}（{note}）", source.rights.label()),
        None => source.rights.label().into(),
    }
}

fn trace(source: &Source, evidence: &Evidence) -> String {
    let grade = if evidence.verified {
        evidence.strength.label()
    } else {
        "内容未確認"
    };
    format!(
        "［{}／{}］{}、{}（{}・{}）",
        source.id,
        evidence.id,
        source.title,
        evidence.location.display(),
        source.kind.label(),
        grade
    )
}

fn evidence_section(source: &Source, evidence: &Evidence, assessment: &Assessment<'_>) -> Section {
    let selected = assessment
        .selection
        .primary
        .as_ref()
        .is_some_and(|p| p.contains(source, evidence));
    let scope = if selected {
        "主論文の講義"
    } else if source.kind == SourceKind::Manufacturer {
        "製品表示"
    } else {
        "参考資料（主比較の外）"
    };
    let mut lecture = format!(
        "{scope}\n{}\n\n{}\n\n評価対象：{}",
        trace(source, evidence),
        source_details(source),
        evidence.measure.label()
    );
    if let Some(experiment) = experiment(source, evidence) {
        write!(
            lecture,
            "\n実験：{} ［{}］",
            experiment.title, experiment.id
        )
        .unwrap();
    }
    if evidence.verified {
        if let Some(c) = &evidence.comparison {
            write!(lecture, "\n{}", c.display()).unwrap();
        }
        write!(
            lecture,
            "\n\n要約（入力者の言葉）\n{}",
            present(&evidence.summary).unwrap()
        )
        .unwrap();
        if let Some(panel) = &evidence.panel {
            write!(
                lecture,
                "\n\n図を読む\n{}",
                panel.display(evidence.may_reproduce(source))
            )
            .unwrap();
        }
        if let Some(gene) = &evidence.gene {
            write!(lecture, "\n遺伝子　{gene}").unwrap();
        }
        if evidence.measure == Measure::Mrna {
            let rows = evidence.deg.show(|rows| {
                rows.iter()
                    .map(|row| row.display())
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            write!(lecture, "\n差次的発現（DEG）　{rows}").unwrap();
            if let Some(search) = &evidence.deg_search {
                write!(lecture, "\n調べた範囲　{search}").unwrap();
            }
        }
    } else {
        lecture.push_str("\n\n本文確認待ち。");
    }
    let (mut original, mut translation, mut notes) = (None, None, None);
    if evidence.may_reproduce(source) {
        if let Some(lecture_notes) = present(&evidence.lecture_notes) {
            write!(lecture, "\n\n講義メモ\n{lecture_notes}").unwrap();
        }
        if !evidence.blocks.is_empty() {
            original = Some(
                evidence
                    .blocks
                    .iter()
                    .map(|block| block.original.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            );
            translation = Some(
                evidence
                    .blocks
                    .iter()
                    .map(|block| block.translation.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            );
            let annotated = evidence
                .blocks
                .iter()
                .enumerate()
                .filter_map(|(i, block)| {
                    present(&block.translation_notes)
                        .map(|note| format!("論証ブロック {}\n{note}", i + 1))
                })
                .collect::<Vec<_>>();
            if !annotated.is_empty() {
                notes = Some(annotated.join("\n\n"));
            }
        }
    }
    let year = source
        .year
        .map_or_else(|| "年未確認".into(), |year| year.to_string());
    let attribution = format!(
        "{}（{}、{}）",
        source.title,
        source.authors.join("、"),
        year
    );
    Section {
        id: format!("evidence-{}", evidence.id),
        chapter: format!("{scope}／{}", source.role.label()),
        title: format!("{scope}　{} ［{}］", evidence.measure.label(), evidence.id),
        source: StudySource {
            title: attribution,
            location: evidence.location.display(),
            rights: rights(source),
            url: present(&source.url).map(str::to_owned),
            original,
        },
        lecture,
        translation,
        notes,
    }
}

fn model_comparison(a: &[Row], b: &[Row]) -> &'static str {
    let model = ["species", "tissue", "cell", "cell_model"];
    let pairs = || a.iter().zip(b).filter(|(a, _)| model.contains(&a.key));
    if pairs().any(|(a, b)| a.comparable && b.comparable && a.display != b.display) {
        "モデル条件に差あり"
    } else if pairs().all(|(a, b)| a.comparable && b.comparable) {
        "モデル条件は一致"
    } else {
        "モデル条件は一部未確認"
    }
}

fn drug_comparison(a: &Conditions, b: &Conditions) -> &'static str {
    match (a.drug.observed(), b.drug.observed()) {
        (Some(a), Some(b)) if a == b => "薬剤名は一致",
        (Some(_), Some(_)) => "薬剤名に差あり",
        (Some(_), None) if matches!(b.drug, Reading::NotApplicable) => "文献実験の薬剤は該当なし",
        _ => "薬剤の一致は未確認",
    }
}

fn comparison(case: &Case, assessment: &Assessment<'_>) -> String {
    let mut body = assessment.selection.description();
    if let Some(primary) = &assessment.selection.primary {
        write!(body, "\n\n主論文の講義は「{}」にあります。まず薬剤を加えた時刻と対照群を確かめてから、図の左右や色がどの群を表すかを読みます。", primary.source.role.label()).unwrap();
        for e in primary.evidence() {
            write!(
                body,
                "\n［{}］{}　{}",
                e.id,
                e.measure.label(),
                e.location.display()
            )
            .unwrap();
        }
    }
    body.push_str("\n\n選んだ理由と候補ごとの確認結果\n掲載確認、条件の一致度、同じ比較の DEG、直接測定の種類、確認済みの図の順に比べました。");
    for candidate in &assessment.selection.candidates {
        write!(
            body,
            "\n［{}／{}］{}",
            candidate.source_id, candidate.experiment_id, candidate.reason
        )
        .unwrap();
    }
    body.push_str("\n\n");
    body.push_str("時刻は分化誘導開始を 0 分とする。負の値は誘導前、正の値は誘導後。曝露時間は長さ。\n比較は入力値の表記に基づく。洗浄・除去や継続曝露は、それぞれの記録を参照。");
    let current = case.current.rows();
    let mut count = 0;
    for source in &case.sources {
        for exp in &source.experiments {
            count += 1;
            let selected = assessment
                .selection
                .primary
                .as_ref()
                .is_some_and(|p| p.source.id == source.id && p.exp.id == exp.id);
            body.push_str(if selected {
                "\n\n主論文の比較"
            } else {
                "\n\n参考資料の条件"
            });
            let paper = exp.conditions.rows();
            let assessed = fit(&case.current, exp);
            write!(
                body,
                "\n\n{} ［{}／{}］\n{}。{}。適用評価：{}。",
                exp.title,
                source.id,
                exp.id,
                model_comparison(&current, &paper),
                drug_comparison(&case.current, &exp.conditions),
                assessed.label()
            )
            .unwrap();
            if let Some(reason) = present(&exp.fit_reason) {
                write!(body, "\n入力時の適用評価：{}。{reason}", exp.fit.label()).unwrap();
            }
            let differing = differing_rows(&current, &paper)
                .map(|(a, _)| a.key)
                .collect::<Vec<_>>();
            for (a, b) in current.iter().zip(paper) {
                let relation = if differing.contains(&a.key) {
                    "差あり"
                } else if a.comparable && b.comparable {
                    "共通"
                } else {
                    "比較保留"
                };
                write!(
                    body,
                    "\n{}：今回 {} ／ 文献 {} ［{relation}］",
                    a.label, a.display, b.display
                )
                .unwrap();
            }
            write!(
                body,
                "\n刺激との前後関係：今回 {} ／ 文献 {}",
                case.current.relative_to_stimulus(),
                exp.conditions.relative_to_stimulus()
            )
            .unwrap();
        }
    }
    if count == 0 {
        body.push_str("\n\n比較できる文献実験は未登録。");
    }
    body
}

fn mechanism(case: &Case, index: &EvidenceIndex<'_>, assessment: &Assessment<'_>) -> String {
    let mut body = String::from("報告書 01 の根拠の連鎖\n製品表示、標的活性、下流応答、タンパク質、転写、mRNA 量、分化の表現型はそれぞれ測定・記載の対象が異なる。根拠の強さは各資料内の測定と今回への適用で個別に示す。");
    write!(body, "\n\n{}", assessment.selection.description()).unwrap();
    for step in Step::ORDER {
        let checked = &assessment.links[&step];
        write!(body, "\n\n{}", step.label()).unwrap();
        if let Some(link) = checked.link {
            let grade = if checked.trace_ready {
                link.strength.label()
            } else {
                "不明・適用保留"
            };
            write!(body, "\n今回への根拠：{grade}").unwrap();
            if !checked.trace_ready && link.strength != Strength::Unknown {
                write!(body, "（入力時の評価：{}）", link.strength.label()).unwrap();
            }
            if checked.trace_ready {
                if let Some(reasoning) = present(&link.reasoning) {
                    write!(body, "\n{reasoning}").unwrap();
                }
            }
            for id in &link.evidence {
                let (source, evidence) = index[id.as_str()];
                if !assessment
                    .selection
                    .primary
                    .as_ref()
                    .is_some_and(|p| p.contains(source, evidence))
                {
                    if let Some(exp) = experiment(source, evidence) {
                        write!(
                            body,
                            "\n採用外［{id}］今回への適用：{}",
                            fit(&case.current, exp).label()
                        )
                        .unwrap();
                    } else {
                        write!(body, "\n採用外［{id}］実験の対応が未確認").unwrap();
                    }
                    continue;
                }
                write!(
                    body,
                    "\n{}／対象：{}",
                    trace(source, evidence),
                    evidence.measure.label()
                )
                .unwrap();
                if let Some(exp) = experiment(source, evidence) {
                    write!(body, "／今回への適用：{}", fit(&case.current, exp).label()).unwrap();
                }
            }
        } else {
            body.push_str("\n今回への根拠：不明・未登録");
        }
    }
    for (label, prediction, ready) in [
        ("mRNA", &case.report.mrna, assessment.mrna_ready),
        (
            "分化の表現型",
            &case.report.phenotype,
            assessment.phenotype_ready,
        ),
    ] {
        write!(body, "\n\n{label}の予想").unwrap();
        if let Some(prediction) = prediction.as_ref().filter(|_| ready) {
            write!(
                body,
                "\n{}：{}（条件付き）\n{}",
                prediction.outcome,
                prediction.direction.label(),
                prediction.rationale
            )
            .unwrap();
        } else {
            body.push_str("\n保留。必要な根拠・条件は報告書の論点整理を参照。");
            if let Some(prediction) = prediction
                .as_ref()
                .filter(|p| matches!(p.direction, Direction::Uncertain))
            {
                // Record the uncertainty itself while keeping the unready draft
                // reasoning out of the report. Reasons remain in supported links.
                write!(body, "\n{}：方向は不確実。", prediction.outcome).unwrap();
            }
        }
    }
    body
}

fn briefing(case: &Case, assessment: &Assessment<'_>) -> String {
    let current = &case.current;
    let cell = current
        .cell
        .observed()
        .or_else(|| current.cell_model.observed())
        .map_or("対象細胞", String::as_str);
    let mut body = if let Some(drug) = current.drug.observed() {
        let mut treatment = format!("今回は{cell}に{drug}");
        if let Some(concentration) = current.final_concentration.observed() {
            write!(treatment, "（最終濃度 {concentration}）").unwrap();
        }
        treatment.push_str("を添加する実験です。");
        if let Some(timing) = current
            .addition_timing
            .observed()
            .filter(|_| current.addition_minute.observed().is_none())
        {
            write!(treatment, "添加時期の記録は「{timing}」です。").unwrap();
        } else {
            treatment.push_str(&addition(current));
        }
        treatment
    } else {
        format!(
            "今回は{cell}を対象とする実験です。薬剤の記録は{}です。",
            current.drug.show(String::clone)
        )
    };

    let Some(primary) = &assessment.selection.primary else {
        body.push_str("\n同じ薬剤を使った一次研究で群と測定を照合できる根拠が不足しているため、mRNA の予想は保留します。");
        return body;
    };
    let conditions = &primary.exp.conditions;
    let measured = |step: Step| {
        let checked = &assessment.links[&step];
        let cited = checked.link.filter(|_| checked.primary_match);
        primary
            .evidence()
            .filter(|e| e.measure == step.measure() && e.strength == Strength::Direct)
            .min_by_key(|e| !cited.is_some_and(|link| link.evidence.contains(&e.id)))
    };
    let activity = measured(Step::TargetActivity);
    let pathway = measured(Step::Pathway);
    let figure = [Some(primary.anchor), activity, pathway]
        .into_iter()
        .flatten()
        .chain(primary.evidence())
        .find(|e| present(&e.location.figure).is_some());
    let source = primary.source;
    let reference = match (present(&source.pmid), present(&source.doi)) {
        (Some(pmid), _) => format!("PMID {pmid}"),
        (None, Some(doi)) => format!("DOI {doi}"),
        _ => source.title.clone(),
    };
    write!(body, "\n先行研究（{reference}").unwrap();
    if let Some(e) = figure {
        write!(body, "／Figure {}", present(&e.location.figure).unwrap()).unwrap();
        if let Some(panel) = present(&e.location.panel) {
            write!(body, " パネル {panel}").unwrap();
        }
        write!(body, "［{}］", e.id).unwrap();
    }
    body.push_str("）では、");
    if let Some(c) = &primary.exp.comparison {
        write!(
            body,
            "誘導開始から {:+} 分の「{}」と「{}」を比較しました。",
            c.minute, c.treated, c.control
        )
        .unwrap();
    } else {
        body.push_str("同じ薬剤を使った比較が確認できました。");
    }

    let applicability = fit(current, primary.exp);
    if applicability == Fit::Matched {
        body.push_str("今回と先行実験の条件は一致します。");
    } else {
        let current_rows = current.rows();
        let paper_rows = conditions.rows();
        let priority = [
            "addition_minute",
            "cell",
            "cell_model",
            "final_concentration",
            "sampling_minutes",
        ];
        let mut differences = differing_rows(&current_rows, &paper_rows).collect::<Vec<_>>();
        differences.sort_by_key(|(row, _)| {
            priority
                .iter()
                .position(|key| *key == row.key)
                .unwrap_or(priority.len())
        });
        write!(
            body,
            "今回への適用評価は「{}」です。",
            applicability.label()
        )
        .unwrap();
        if !differences.is_empty() {
            body.push_str("条件差は");
            for (i, (now, prior)) in differences.iter().take(2).enumerate() {
                if i > 0 {
                    body.push_str("、");
                }
                write!(
                    body,
                    "{}（今回 {}／文献 {}）",
                    now.label,
                    now.display.trim_start_matches("確認済み："),
                    prior.display.trim_start_matches("確認済み：")
                )
                .unwrap();
            }
            if differences.len() > 2 {
                body.push_str("など");
            }
            body.push_str("です。");
        }
    }

    if let Some(e) = activity {
        write!(body, "\n先行実験の測定では、{}", brief_observation(e)).unwrap();
    }
    if let Some(e) = pathway {
        if activity.is_some() {
            write!(body, "同じ比較で{}", brief_observation(e)).unwrap();
            body.push_str("この比較だけでは、標的活性の変化が下流応答の原因かは確かめられません。");
        } else {
            write!(body, "\n先行実験の測定では、{}", brief_observation(e)).unwrap();
        }
    }

    if let Some(prediction) = case.report.mrna.as_ref().filter(|_| assessment.mrna_ready) {
        let outcome = prediction.gene.as_ref().map_or_else(
            || prediction.outcome.clone(),
            |gene| format!("{gene} の mRNA"),
        );
        let forecast = match prediction.direction {
            Direction::Increase => format!("{outcome} は増加すると予想します"),
            Direction::Decrease => format!("{outcome} は減少すると予想します"),
            Direction::NoClearChange => format!("{outcome}に明確な変化はないと予想します"),
            Direction::Uncertain => format!("{outcome}が増えるか減るかは不確実です"),
        };
        let transcription = measured(Step::Transcription).unwrap();
        let mrna = measured(Step::Mrna).unwrap();
        write!(
            body,
            "\n同じ条件なら、{forecast}［{}、{}］。",
            transcription.id, mrna.id
        )
        .unwrap();
    } else {
        let missing = mrna_gap(case, assessment, primary, applicability);
        write!(body, "\nmRNA の予想は保留します。{missing}").unwrap();
    }
    body
}

fn brief_observation(e: &Evidence) -> String {
    let summary = present(&e.summary)
        .unwrap()
        .trim()
        .trim_end_matches(['。', '.', '！', '？', '!', '?']);
    if summary.is_empty() || summary.contains('\n') || summary.len() > 180 {
        format!("{}を測定しました［{}］。", e.measure.label(), e.id)
    } else {
        format!("{summary}［{}］。", e.id)
    }
}

fn mrna_gap(
    case: &Case,
    assessment: &Assessment<'_>,
    primary: &Primary<'_>,
    applicability: Fit,
) -> String {
    if applicability != Fit::Matched {
        "今回と条件が一致する比較での根拠が必要です。".into()
    } else if let Some(step) = Step::ORDER
        .into_iter()
        .take_while(|step| *step != Step::Differentiation)
        .find(|step| !assessment.links[step].trace_ready)
    {
        format!(
            "「{}」を今回に結びつける根拠が不足しています。",
            step.label()
        )
    } else if let Some(prediction) = &case.report.mrna {
        if !primary.prediction_supported(prediction) {
            "予想の遺伝子または方向を実測と照合できません。".into()
        } else {
            "製品表示と今回の条件の確認が必要です。".into()
        }
    } else {
        "対象と方向の予想が未登録です。".into()
    }
}

fn report(case: &Case, index: &EvidenceIndex<'_>, assessment: &Assessment<'_>) -> String {
    let mut body = format!("報告書 01　{}", case.title);
    for (label, id) in [("試料 ID", &case.sample_id), ("実験ラン ID", &case.run_id)] {
        if let Some(id) = present(id) {
            write!(body, "\n{label}：{id}").unwrap();
        }
    }
    write!(body, "\n\n要点\n{}", briefing(case, assessment)).unwrap();
    write!(body, "\n\n今回の処置\n{}", treatment(&case.current)).unwrap();
    let current_rows = case.current.rows();
    write!(
        body,
        "\n{}\n\n{}",
        addition(&case.current),
        assessment.selection.description()
    )
    .unwrap();
    if let Some(primary) = &assessment.selection.primary {
        let (source, exp, evidence) = (primary.source, primary.exp, primary.anchor);
        if let Some(listing) = &primary.listing {
            write!(body, "\n掲載箇所　{listing}").unwrap();
        }
        write!(
            body,
            "\n\n先行実験　{}（{}）\n{}\n{}",
            exp.title,
            attribution(source),
            evidence.location.display(),
            treatment(&exp.conditions)
        )
        .unwrap();
        write!(body, "\n先行実験では、{}", addition(&exp.conditions)).unwrap();
        if present(&source.pmid).is_none() {
            body.push_str("\nPMID は未確認です。");
        }
        if let (Some(now), Some(prior)) = (
            case.current.addition_minute.observed(),
            exp.conditions.addition_minute.observed(),
        ) {
            let difference = i64::from(*now) - i64::from(*prior);
            if difference != 0 {
                write!(
                    body,
                    "\n今回は先行実験より {} 分{}加えています。",
                    difference.abs(),
                    if difference < 0 { "早く" } else { "遅く" }
                )
                .unwrap();
            }
        }
        let b = exp.conditions.rows();
        write!(
            body,
            "\n比較。{}。{}。今回への適用は{}。",
            model_comparison(&current_rows, &b),
            drug_comparison(&case.current, &exp.conditions),
            fit(&case.current, exp).label()
        )
        .unwrap();
        let differences = differing_rows(&current_rows, &b).collect::<Vec<_>>();
        for (a, b) in &differences {
            write!(
                body,
                "\n{}：今回 {} ／ 文献 {}。",
                a.label, a.display, b.display
            )
            .unwrap();
        }
        if !differences.is_empty() {
            body.push_str("\n全項目は 05 の比較を参照。");
        }
        body.push_str("\n\n同じ比較で確認したこと");
        for e in primary.evidence() {
            write!(
                body,
                "\n{}（{}）［{}／{}］　{}",
                e.measure.label(),
                e.strength.label(),
                e.id,
                e.location.display(),
                present(&e.summary).unwrap()
            )
            .unwrap();
            for row in e.deg.observed().into_iter().flatten() {
                write!(body, "\nDEG の実測　{}", row.display()).unwrap();
            }
        }
        if !primary.evidence().any(|e| e.deg.observed().is_some()) {
            body.push_str("\nこの比較で示せる DEG はありません。発現差がないとは言えません。");
        }
    } else {
        let mut references = case
            .sources
            .iter()
            .filter(|s| s.kind == SourceKind::Primary)
            .flat_map(|source| {
                source
                    .evidence
                    .iter()
                    .filter(|e| e.verified && e.location.traceable())
                    .map(move |e| (source, e))
            })
            .peekable();
        body.push_str("\n\n書誌候補と確認状況は 02（Background）・03（Citations）・04（関連する基礎研究）を参照。");
        if references.peek().is_some() {
            body.push_str("\n\n参考資料（先行実験の候補）");
            for (source, e) in references {
                write!(
                    body,
                    "\n{} ［{}］{}、{}。",
                    attribution(source),
                    e.id,
                    e.location.display(),
                    e.measure.label()
                )
                .unwrap();
            }
        }
    }
    body.push_str("\n\n作用機序と今回への見通し");
    for step in Step::ORDER {
        let checked = &assessment.links[&step];
        if let Some(link) = checked.link.filter(|_| checked.trace_ready) {
            write!(
                body,
                "\n{}（{}）　{} ［{}］",
                step.label(),
                link.strength.label(),
                present(&link.reasoning).unwrap(),
                link.evidence.join("、")
            )
            .unwrap();
        }
    }
    body.push_str("\n\n標的の働きやタンパク質の量だけでは、mRNA が増えるか減るかはわかりません。下流の反応、転写、残った mRNA の量を順に確かめます。分化については、細胞に現れた変化を別に見ます。");
    for (label, prediction, ready) in [
        ("mRNA", &case.report.mrna, assessment.mrna_ready),
        (
            "分化の表現型",
            &case.report.phenotype,
            assessment.phenotype_ready,
        ),
    ] {
        if let Some(prediction) = prediction.as_ref().filter(|_| ready) {
            write!(
                body,
                "\n{label}／{}：{}（条件付き）。{}",
                prediction.outcome,
                prediction.direction.label(),
                prediction.rationale
            )
            .unwrap();
        } else {
            write!(body, "\n{label}：方向の判断を保留。").unwrap();
        }
    }
    let unresolved: Vec<_> = Step::ORDER
        .iter()
        .filter(|step| !assessment.links[step].trace_ready)
        .map(|step| step.label())
        .collect();
    if !unresolved.is_empty() {
        write!(
            body,
            "\n適用できる根拠が不足する接続は {}。各接続の資料・評価は 06 を参照。",
            unresolved.join("、")
        )
        .unwrap();
    } else {
        body.push_str("\n各接続の資料・評価は 06 を参照。");
    }
    if assessment.gaps.is_empty() {
        body.push_str("\n\n入力上の不足・適用上の注意は検出されなかった。");
    } else {
        body.push_str("\n\n不足情報と適用上の注意");
        let mut by_scope = BTreeMap::<&str, Vec<&Gap>>::new();
        for gap in &assessment.gaps {
            by_scope.entry(&gap.scope).or_default().push(gap);
        }
        for gaps in by_scope.values() {
            body.push('\n');
            let scope = match gaps[0].scope.as_str() {
                "current" => "今回",
                "product" => "製品",
                "report" => "報告書 01",
                other => other,
            };
            write!(
                body,
                "\n［{scope}］{}",
                gaps.iter()
                    .map(|gap| gap_text(gap, index))
                    .collect::<Vec<_>>()
                    .join("／")
            )
            .unwrap();
        }
    }
    body
}

fn addition(conditions: &Conditions) -> String {
    match conditions.addition_minute.observed().copied() {
        Some(0) => "分化誘導の開始と同時に加えています。".into(),
        Some(n) if n < 0 => format!("分化誘導を始める {} 分前に加えています。", n.unsigned_abs()),
        Some(n) => format!("分化誘導を始めた {} 分後に加えています。", n),
        None => "誘導開始から何分離れていたかは確定できません。".into(),
    }
}

fn treatment(conditions: &Conditions) -> String {
    let keys = [
        "drug",
        "medium",
        "control",
        "final_concentration",
        "duration_minutes",
        "removal_minute",
        "sampling_minutes",
        "addition_stage",
        "addition_timing",
        "addition_minute",
        "wash_removal",
        "continued_exposure",
    ];
    conditions
        .rows()
        .into_iter()
        .filter(|row| keys.contains(&row.key))
        .map(|row| {
            format!(
                "{}　{}",
                row.label,
                row.display.trim_start_matches("確認済み：")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn attribution(source: &Source) -> String {
    let authors = if source.authors.is_empty() {
        "著者未確認".into()
    } else {
        source.authors.join("、")
    };
    let year = source
        .year
        .map_or_else(|| "年未確認".into(), |year| year.to_string());
    let mut display = format!("{authors}（{year}）");
    for (label, value) in [("PMID", &source.pmid), ("DOI", &source.doi)] {
        if let Some(value) = present(value) {
            write!(display, "／{label} {value}").unwrap();
        }
    }
    display
}

fn gap_text(gap: &Gap, index: &EvidenceIndex<'_>) -> String {
    let panel_field = index
        .get(gap.scope.as_str())
        .and_then(|(_, e)| e.panel.as_ref())
        .filter(|_| gap.code.starts_with("panel_"))
        .and_then(|panel| panel.fields().find(|(key, _, _)| *key == gap.field))
        .map(|(_, label, _)| label);
    let field = panel_field.unwrap_or_else(|| match gap.field {
        "label" => "製品ラベル",
        "manufacturer" => "製造元",
        "target" => "標的",
        "label_evidence" | "claims" => "製品表示",
        "background" => "Background",
        "citations" => "Citations",
        "authors" => "著者",
        "year" => "年",
        "url" => "URL",
        "pmid_or_doi" => "PMID または DOI",
        "fit" => "適用評価",
        "comparison" => "比較群・時点",
        "panel" => "図の確認",
        "figure" => "図番号",
        "gene" => "遺伝子",
        "methods" => "Methods",
        "results" => "Results／図",
        "evidence" | "verified" => "資料の根拠",
        "experiment" => "文献実験",
        "sources" => "出典",
        "links" => "根拠の連鎖",
        "phenotype" => "表現型",
        "mrna" if gap.code == "prediction_missing" => "mRNA",
        key => {
            if let Some(step) = Step::ORDER.iter().find(|step| step.key() == key) {
                step.label()
            } else {
                Conditions::default()
                    .rows()
                    .into_iter()
                    .find(|row| row.key == key)
                    .map_or(key, |row| row.label)
            }
        }
    });
    let detail = match gap.code {
        "comparison_mismatch" => "実験の比較と対応しない",
        "legacy_comparison" => "旧形式のため群と時点の個別照合なし",
        "panel_unchecked" | "listing_unconfirmed" => "未確認",
        "panel_unreported" => "確認した範囲に記載なし",
        "panel_required" | "panel_missing" => "図の説明・群・観察の確認が必要",
        "link_outside_comparison" => "主比較以外または確認不足の根拠を含む",
        "mrna_outcome_unconfirmed" => "遺伝子または方向を実測と照合できない",
        "deg_missing" => "この比較で使える差次的発現の記録なし",
        "condition_unreported" => "記載なし",
        "label_evidence_unverified" | "evidence_unverified" | "condition_unchecked" => "未確認",
        "link_has_unverified_evidence" => "未確認の資料を含む",
        "experiment_partial" => "今回の条件と一部一致",
        "experiment_mismatched" => "今回の条件と不一致",
        "experiment_fit_unchecked" => "今回への適用を保留",
        "link_unknown" => "評価は不明",
        "link_lacks_applicable_trace" => "今回の条件に適用できる図・Methods の根拠が不足",
        "no_comparable_primary_experiment" | "link_without_comparable_primary" => {
            "比較可能な一次研究の測定が不足"
        }
        "primary_evidence_missing" => "確認済みの一次研究の根拠が不足",
        "claim_evidence_missing" => "確認済みの紐づけが不足",
        _ => "未登録",
    };
    format!("{field}：{detail}")
}
