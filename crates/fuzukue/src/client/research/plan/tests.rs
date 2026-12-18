use super::*;

fn step(title: &str, after: &[&Step]) -> Step {
    Step::new(
        title.into(),
        "table".into(),
        "All rows dated".into(),
        after.iter().map(|s| s.id.clone()).collect(),
    )
}

fn sample() -> Plan {
    let a = step("Measure", &[]);
    let b = step("Calculate", &[&a]);
    let c = step("Explain", &[&b]);
    Plan {
        artifact: "Tide report".into(),
        steps: vec![a, b, c, step("Cover", &[])],
        ..Plan::default()
    }
}

#[test]
fn ordered_graph_rejects_cycles_duplicates_and_dangling_edges() {
    let p = sample();
    assert!(p.validate().is_ok());
    assert!(!p.can_swap(0, 1));
    assert!(p.can_swap(2, 3));
    for dependency in [&p.steps[0].id, &p.steps[2].id, "missing"] {
        let mut bad = p.clone();
        bad.steps[0].after.push(dependency.into());
        assert!(bad.approve().is_err());
    }
    let mut bad = p.clone();
    bad.steps[1].after.push(p.steps[0].id.clone());
    assert!(bad.validate().is_err());
    let mut bad = p.clone();
    bad.steps.push(p.steps[0].clone());
    assert!(bad.validate().is_err());
}

#[test]
fn submission_is_not_acceptance_and_revisions_propagate_only_to_dependents() -> Result<()> {
    let mut plan = sample();
    assert!(plan.submit(0, "before approval".into()).is_err());
    plan.approve()?;
    assert!(plan.review(0, "no output".into(), true).is_err());
    plan.submit(0, "measurements".into())?;
    assert!(plan.submit(1, "too soon".into()).is_err());
    plan.review(0, "missing dates".into(), false)?;
    assert!(!plan.ready(&plan.steps[1]));
    for i in 0..4 {
        plan.submit(i, "revised".into())?;
        plan.review(i, "dated".into(), true)?;
    }
    assert_eq!(plan.next(), None);
    let mut revised = plan.steps[0].clone();
    revised.criteria = "Dates and units".into();
    plan.edit(0, revised)?;
    assert!(!plan.approved);
    assert!(plan.steps[..3]
        .iter()
        .all(|s| s.review == Review::Outdated && s.evidence == "revised"));
    assert!(plan.steps[3].accepted());
    assert_eq!(plan.next(), Some(0));
    plan.remove(1)?;
    assert!(plan.steps[1].after.is_empty());
    plan.approve()?;
    plan.set_goal("A different report".into(), vec![]);
    assert!(!plan.approved && plan.steps.iter().all(|s| !s.accepted()));
    Ok(())
}

#[test]
fn resume_prefers_pending_review_and_then_the_returned_draft() -> Result<()> {
    let mut plan = sample();
    plan.approve()?;
    plan.submit(3, "cover v1".into())?;
    assert_eq!(plan.next(), Some(3));
    plan.review(3, "revise units".into(), false)?;
    assert_eq!(plan.next(), Some(3));
    plan.submit(0, "tide gauge".into())?;
    assert_eq!(plan.next(), Some(0));
    plan.review(0, "checked".into(), true)?;
    assert_eq!(plan.next(), Some(3));
    plan.submit(3, "cover v2".into())?;
    plan.review(3, "units fixed".into(), true)?;
    assert_eq!(plan.next(), Some(1));
    Ok(())
}

#[test]
fn editions_revoke_review_and_cannot_be_approved_until_rebased() -> Result<()> {
    let mut p = sample();
    let mut source = Material {
        resource: Resource::Memo { id: "M".into() },
        version: "4".into(),
    };
    p.set_goal(p.artifact.clone(), vec![source.clone()]);
    p.approve()?;
    p.submit(0, "table".into())?;
    p.review(0, "all dated".into(), true)?;
    p.mark_stale();
    assert!(p.approve().is_err());
    assert!(p.steps[0].review == Review::Outdated);
    source.version = "5".into();
    p.set_goal(p.artifact.clone(), vec![source]);
    p.approve()?;
    assert_eq!(p.next(), Some(0));
    assert!(p.review(0, "reuse".into(), true).is_err());
    Ok(())
}

#[test]
fn draft_is_data_only_and_gets_fresh_local_ids() -> Result<()> {
    let raw = r#"[{"title":"Read","output":"Table","criteria":"SI units","after":[]},{"title":"Check","output":"List","criteria":"All rows","after":[1]}]"#;
    let items = parse_proposal(&format!("```json\n{raw}\n```"))?;
    assert_eq!(items[1].after, [items[0].id.clone()]);
    assert_ne!(items[0].id, parse_proposal(raw)?[0].id);
    assert!(items
        .iter()
        .all(|s| s.link.is_none() && s.todo.is_none() && s.review == Review::Open));
    for bad in [
        "[]".to_owned(),
        raw.replace("[1]", "[2]"),
        raw.replace("[1]", "[1,1]"),
        raw.replace("[1]", "[0]"),
        raw.replace("Read", " "),
        raw.replace("[]", "[2]"),
        raw.replace("\"title\"", "\"approved\":true,\"title\""),
        raw.replace("\"after\"", "\"todo\":1,\"after\""),
        format!("{raw}{}", " ".repeat(MAX_IMPORT)),
    ] {
        assert!(parse_proposal(&bad).is_err());
    }
    Ok(())
}

#[test]
fn restart_concurrent_review_and_legacy_pin_edits_are_scoped() -> Result<()> {
    use crate::research::layout::{Change, Layout};
    let root = tempfile::tempdir()?;
    let addr = "127.0.0.1:9".parse()?;
    let mut layout = Layout::default();
    for _ in 0..2 {
        layout.apply(Change::Name(None, "Book".into()))?;
    }
    let id = layout.groups[0].id.clone();
    let store = Store::new(root.path(), addr, &id);
    let source = Resource::Memo { id: "m".into() };
    layout.groups[0].cards.push(source.clone().into());
    let card = Card::Question {
        thread: "a".into(),
        id: "q".into(),
    };
    layout.groups[0].cards.push(card.clone());
    fs::create_dir_all(store.path.parent().unwrap())?;
    crate::preferences::save(&store.layout, &layout)?;
    let before = fs::read(&store.layout)?;
    let mut plan = sample();
    plan.materials.push(Material {
        resource: source,
        version: "1".into(),
    });
    plan.steps[0].link = Some(card);
    plan.steps[0].todo = Some(7);
    let old = serde_json::to_value(&plan)?;
    assert!(old["steps"][0].get("todo_thread").is_none());
    assert!(serde_json::from_value::<Plan>(old)? == plan);
    plan.steps[1].todo_thread = Some("b".into());
    assert!(plan.validate().is_err());
    plan.steps[1].todo = Some(7);
    plan.steps[0].todo_thread = Some("b".into());
    assert!(plan.validate().is_err());
    plan.steps[0].todo_thread = None;
    plan.approve()?;
    plan.submit(0, "first".into())?;
    let saved = store.save(plan)?;
    assert_eq!(before, fs::read(&store.layout)?);
    for other in [
        Store::new(root.path(), addr, &layout.groups[1].id),
        Store::new(root.path(), "127.0.0.1:10".parse()?, &id),
        Store::new(&root.path().join("other"), addr, &id),
    ] {
        assert_eq!(other.read()?.revision, 0);
    }
    let mut first = Store::new(root.path(), addr, &id).read()?;
    assert!(first == saved);
    first.review(0, "verified".into(), true)?;
    let mut stale = saved.clone();
    stale.review(0, "reject".into(), false)?;
    let held = pins::lock_layout(&store.layout)?;
    assert!(store.save(stale.clone()).is_err());
    drop(held);
    store.save(first)?;
    assert!(store.save(stale).is_err());
    layout.apply(Change::Name(Some(id.clone()), "Renamed".into()))?;
    crate::preferences::save(&store.layout, &layout)?;
    let resumed = store.read()?;
    assert_eq!(resumed.next(), Some(1));
    assert_eq!(resumed.steps[0].thread(), Some("a"));
    assert_eq!(resumed.steps[0].todo, Some(7));
    assert_eq!(resumed.steps[1].thread(), Some("b"));
    assert_eq!(resumed.steps[1].todo, Some(7));
    layout.apply(Change::Dissolve(id))?;
    crate::preferences::save(&store.layout, &layout)?;
    assert!(store.save(resumed).is_err());
    fs::write(&store.path, b"unreadable")?;
    assert!(store.read().is_err() && store.save(saved).is_err());
    assert_eq!(fs::read(store.path)?, b"unreadable");
    Ok(())
}
