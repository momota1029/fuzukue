use super::*;
use crate::document_content::DocumentFile;
use fuzukue_server_protocol::{source_reference::SourceReference, DocumentLocator};

pub(super) fn unit_plan() -> Plan {
    let mut plan = Plan {
        revision: 1,
        artifact: "Field notes".into(),
        book: Some(Book {
            audience: "Beginners".into(),
            goals: "Read a gauge".into(),
            prior: "Length".into(),
            notation: "h = level".into(),
            style: "Plain language".into(),
            planner: WorkRole::Heavy,
            writer: WorkRole::Bulk,
        }),
        materials: vec![Material {
            resource: Resource::Memo {
                id: "readings".into(),
            },
            version: "8".into(),
        }],
        ..Default::default()
    };
    for (title, requires, teaches) in [
        ("1.1 Gauge", "Length", "Reading"),
        ("1.2 Measure", "Reading", "Mean"),
        ("2.1 Compare", "Mean", "Rise"),
    ] {
        let mut step = Step::book_step(false, plan.book_after());
        step.title = title.into();
        step.output = teaches.into();
        step.criteria = "Check the units".into();
        let section = step.section.as_mut().unwrap();
        section.requires = requires.into();
        section.teaches = teaches.into();
        plan.steps.push(step);
    }
    plan
}

#[test]
fn select_only_bounded_saved_lines_in_stable_order() -> Result<()> {
    let p = unit_plan();
    let mut search = Search::new(&p.steps[0], "潮位");
    let rows = format!(
        "{}{}{}",
        "noise\n".repeat(50_000),
        "潮位 Gauge Reading\r\n",
        "Gauge\n".repeat(10_000)
    );
    search.scan(1, &p.materials[0], &rows, &[]);
    let list = search.finish();
    ensure!(list.len() == MAX_PASSAGES && list[0].line == 50001 && list[1].line == 50002);
    ensure!(list[0].text == "潮位 Gauge Reading");
    ensure!(list[0].tag != list[1].tag && list[1].tag != list[2].tag);
    let mut search = Search::new(&p.steps[0], "潮位");
    search.scan(
        1,
        &p.materials[0],
        &format!(
            "{}\n{}",
            "Gauge".repeat(200),
            format!("{}\n", "Gauge".repeat(120)).repeat(8)
        ),
        &[],
    );
    let list = search.finish();
    ensure!(list.len() == 5 && list[0].line == 2);
    Ok(())
}

#[test]
fn cite_can_attach_two_distinct_markers_to_a_claim_or_quote_on_a_new_line() {
    let p = unit_plan();
    let mut search = Search::new(&p.steps[0], "Gauge");
    search.scan(1, &p.materials[0], "Gauge = 1 m\nGauge = 3 m\n", &[]);
    let hits = search.finish();
    let mut draft = String::from("Rise = 2 m");
    assert!(hits[0].cite(&mut draft));
    assert!(hits[1].cite(&mut draft));
    assert!(!hits[0].cite(&mut draft));
    assert_eq!(draft, format!("Rise = 2 m {} {}", hits[0].tag, hits[1].tag));
    draft.push('\n');
    hits[0].cite(&mut draft);
    assert!(draft.ends_with(&format!("\nGauge = 1 m {}\n", hits[0].tag)));
}

#[test]
fn comparison_checks_both_source_lines_even_when_the_last_marker_is_valid() {
    let p = unit_plan();
    let mut search = Search::new(&p.steps[0], "Gauge");
    search.scan(1, &p.materials[0], "Gauge = 1 m\nGauge = 3 m\n", &[]);
    let hits = search.finish();
    let draft = format!("Rise = 2 m {} {}", hits[0].tag, hits[1].tag);
    let findings = p.findings(0, &draft, &hits);
    let mut prompts = findings.iter().filter(|f| f.message == "book-verify");
    let prompt = prompts.next().unwrap();
    assert!(hits.iter().all(|p| prompt.detail.contains(&p.tag)));
    assert!(prompts.next().is_none());
    assert!(!findings.iter().any(|f| f.message == "book-bad-cite"));
    let changed = p.findings(0, &draft, &hits[1..]);
    assert!(changed
        .iter()
        .any(|f| f.message == "book-bad-cite" && f.detail.contains(&hits[0].tag)));
}

#[test]
fn book_card_ids_and_exact_kyogo_span_are_local_context() -> Result<()> {
    let mut p = unit_plan();
    let sections=fuzukue_cards::course::parse_book_sections("sections:\n - key: tide\n   title: Gauge\n   items: [def-level, {proof: def-level}, {proof: thm-two}]")?;
    ensure!(sections[0].cards == ["def-level", "thm-two"]);
    let text =
        "---\nid: def-level\nkind: definition\ntitle: Level\n---\nh = level\nDifferent line\n";
    let start = text.find("h =").unwrap();
    let source = SourceReference::new(
        "thread",
        "doc",
        text.as_bytes(),
        sources::span(start..start + 4).unwrap(),
    )
    .unwrap();
    let link = sources::ReviewLink {
        question: "q".into(),
        source,
        review: sources::Review {
            root: "local-only".into(),
            key: "guide".into(),
            bib_file: "private.bib".into(),
            revision: "r".into(),
            releases: vec!["R1".into(), "R2".into()],
            comparison: "citations-release-differs".into(),
        },
    };
    let m = Material {
        resource: Resource::File {
            file: DocumentFile {
                id: "doc".into(),
                locator: DocumentLocator {
                    toryo_id: "fake".into(),
                    root_id: "root".into(),
                    relative_path: "cards/def-level/card.md".into(),
                },
            },
        },
        version: digest(text),
    };
    p.materials = vec![m.clone()];
    p.steps[0].link = Some(Card::Question {
        thread: "thread".into(),
        id: "q".into(),
    });
    p.steps[0].section.as_mut().unwrap().cards = sections[0].cards.join(", ");
    let mut search = Search::new(&p.steps[0], "");
    search.scan(1, &m, text, &[link]);
    let hits = search.finish();
    ensure!(
        hits.len() == 2 && hits[0].line == 6 && hits[0].kyogo.is_some() && hits[1].kyogo.is_none()
    );
    ensure!(p
        .findings(0, "", &hits)
        .iter()
        .any(|f| f.message == "book-edition"));
    p.save_draft(0, "h = level".into(), hits)?;
    let brief = p.book_brief(0)?.to_string();
    ensure!(
        brief.contains("def-level")
            && !brief.contains("local-only")
            && !brief.contains("private.bib")
    );
    p.steps[0].section.as_mut().unwrap().passages[0]
        .text
        .push('x');
    ensure!(p.validate().is_err());
    Ok(())
}

#[test]
fn edits_and_edition_changes_invalidate_the_entire_connected_chain() -> Result<()> {
    let mut p = unit_plan();
    p.approve()?;
    let mut search = Search::new(&p.steps[0], "Gauge");
    search.scan(1, &p.materials[0], "Gauge = 1 m", &[]);
    let hits = search.finish();
    let tag = &hits[0].tag;
    for i in 0..3 {
        ensure!(p.ready(&p.steps[i]));
        let text = format!("Gauge = 1 m {tag}");
        p.save_draft(i, text, hits.clone())?;
        p.submit(i, p.steps[i].proof().unwrap())?;
        p.review(i, "Checked by fixture".into(), true)?;
    }
    let brief = p.book_brief(2)?;
    ensure!(
        brief["accepted_context"][0]["concepts"] == "Reading"
            && brief["accepted_context"][1]["start"]
                .as_str()
                .unwrap()
                .contains(tag)
    );
    ensure!(
        brief["audience"] == "Beginners"
            && brief["notation"] == "h = level"
            && brief["style"] == "Plain language"
    );
    let raw = serde_json::to_vec(&p)?;
    let restored: Plan = serde_json::from_slice(&raw)?;
    restored.validate()?;
    ensure!(restored == p && p.impact(0) == [1, 2]);
    let warnings = p.findings(
        2,
        &format!("Gauge = 1 m {tag}\nGauge = 2 m {tag}\n? tide\nh = depth [fake]\nSpeculation"),
        &hits,
    );
    for key in [
        "book-duplicate",
        "book-conflict",
        "book-hypothesis",
        "book-bad-cite",
        "book-unsupported",
        "book-notation-drift",
        "book-verify",
    ] {
        ensure!(warnings.iter().any(|f| f.message == key), "{key}");
    }
    p.save_draft(0, "Gauge = 2 m".into(), hits.clone())?;
    ensure!(p
        .steps
        .iter()
        .all(|s| s.review == Review::Outdated && !s.text().is_empty()));
    ensure!(!p.can_send(2) && p.book_brief(2).is_err());
    ensure!(p
        .findings(1, "", &[])
        .iter()
        .any(|f| f.message == "book-missing"));
    let mut new = p.materials.clone();
    new[0].version = "9".into();
    p.set_goal(p.artifact.clone(), new);
    ensure!(p.steps[1].section.as_ref().unwrap().passages.is_empty());
    ensure!(p
        .findings(1, p.steps[1].text(), &[])
        .iter()
        .any(|f| f.message == "book-bad-cite"));
    ensure!(p.save_draft(0, "invalid".into(), hits).is_err());
    Ok(())
}

#[test]
fn planner_and_writer_use_independent_available_roles() -> Result<()> {
    let mut p = unit_plan();
    p.steps[0].section.as_mut().unwrap().outline = true;
    ensure!(p.book_role(0) == Some(WorkRole::Heavy) && p.book_role(1) == Some(WorkRole::Bulk));
    p.book.as_mut().unwrap().planner = WorkRole::Light;
    ensure!(p.book_role(0) == Some(WorkRole::Light) && p.book_role(1) == Some(WorkRole::Bulk));
    ensure!(p.book_brief(0)?["task"].as_str().unwrap().contains("JSON"));
    let old = serde_json::json!({"revision":1,"steps":[],"materials":[],"artifact":"Legacy","approved":false,"stale":false,"request":null});
    let plain: Plan = serde_json::from_value(old.clone())?;
    ensure!(serde_json::to_value(plain)? == old);
    Ok(())
}

#[test]
fn explicit_search_terms_beat_generic_outline_matches() {
    let mut p = unit_plan();
    p.steps[0].output = "Compare both readings".into();
    let mut search = Search::new(&p.steps[0], "Dawn Evening");
    search.scan(
        1,
        &p.materials[0],
        "Compare both readings at the gauge.\nDawn: 1 m\nEvening: 3 m",
        &[],
    );
    assert_eq!(search.finish()[0].line, 2);
}

#[test]
fn late_material_can_displace_earlier_hits_without_broadening_the_brief() -> Result<()> {
    let mut p = unit_plan();
    p.materials = (0..512)
        .map(|n| Material {
            resource: Resource::Memo {
                id: format!("shelf-{n}"),
            },
            version: "1".into(),
        })
        .collect();
    let mut search = Search::new(&p.steps[0], "tide");
    for (i, m) in p.materials.iter().enumerate() {
        let body = if i == 511 {
            "Private preface\nTide gauge = 1 m"
        } else {
            "Gauge index"
        };
        search.scan(i + 1, m, body, &[]);
    }
    let hits = search.finish();
    ensure!(hits.len() == 6 && hits[0].source == 512 && hits[0].line == 2);
    p.save_draft(0, String::new(), hits[..1].to_vec())?;
    let brief = p.book_brief(0)?.to_string();
    ensure!(
        brief.contains("Tide gauge")
            && !brief.contains("Private preface")
            && !brief.contains("Gauge index")
    );
    Ok(())
}

#[test]
fn imported_outline_accepts_teaching_metadata_but_no_approvals_or_sources() -> Result<()> {
    let raw = r#"[{"title":"Chapter 1","output":"Measure","criteria":"Units","after":[],"requires":"Length","teaches":"Mean","cards":"def-a"}]"#;
    let steps = parse_steps(raw, true)?;
    let unit = steps[0].section.as_ref().unwrap();
    ensure!(unit.cards == "def-a" && unit.teaches == "Mean" && unit.requires == "Length");
    ensure!(parse_proposal(raw).is_err());
    for key in ["passages", "draft", "role", "approved", "review", "id"] {
        let unsafe_input = raw.replace("requires", key);
        ensure!(parse_steps(&unsafe_input, true).is_err());
    }
    Ok(())
}
