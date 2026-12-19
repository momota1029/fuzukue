//! A syntax-only experiment on a fixed pair of top-level lemma commands.
//! These fixtures do not exercise name resolution, elaboration or rendering.
use std::sync::Arc;
use tojihimo::Resolution;
use tojihimo::reconciliation::{
    ScannedSnapshot, ScannedSource, ScannedUnit, initialize, reconcile,
};
use tojihimo::v3::{ConfirmedMap, Reconciled, diff};
use tojihimo::{ByteRange, SourceSpan, UnitKind};
use yu_syntax::{SyntaxEnvironment, SyntaxKind as K, parse_file, scan_header};

fn observe(v: &str, body: &str) -> ScannedSnapshot {
    let src: Arc<str> = Arc::from(format!("...\n\n{body}\n"));
    let tree = parse_file(
        src.clone(),
        Arc::new(scan_header(src.clone())),
        Arc::new(SyntaxEnvironment::empty()),
    );
    assert!(tree.syntax_diagnostics().unwrap().is_empty());
    let mut snap = ScannedSnapshot {
        version: v.into(),
        sources: vec![ScannedSource {
            path: "main.yu".into(),
            original_text: src.to_string(),
        }],
        traversal: vec![],
        units: vec![],
        damaged_regions: vec![],
    };
    for n in tree.source_root().syntax().descendants().filter(|n| {
        n.kind() == K::YmCommand && !n.ancestors().skip(1).any(|p| p.kind() == K::YmCommand)
    }) {
        let r = n.text_range();
        let (start, end) = (usize::from(r.start()), usize::from(r.end()));
        let cmd = &src[start..end];
        assert!(cmd.starts_with("\\lemma:"));
        snap.units.push(ScannedUnit {
            kind: UnitKind::Theorem,
            spans: vec![snap.traversal.len()],
            proof_of: None,
            damaged: false,
        });
        snap.traversal.push(SourceSpan {
            source_path: "main.yu".into(),
            range: ByteRange { start, end },
        });
    }
    assert!(!snap.units.is_empty());
    snap
}

fn main() {
    let odd = r"\lemma:odd{奇数に 2 を加えても奇数。}";
    let even = r"\lemma:even{偶数に 2 を加えても偶数。}";
    let a = initialize(observe("a", &format!("# 甲\n{odd}\n\n# 乙\n{even}"))).unwrap();
    let confirmed = ConfirmedMap::import_v2(&a).unwrap();
    let id = a.snapshot.units[0].id.as_ref().unwrap();
    let trial = |version, body: &str| {
        let next = reconcile(&a, observe(version, body)).unwrap();
        let patch = diff(&confirmed, &Reconciled::from_v2(&next).unwrap()).unwrap();
        (next, patch)
    };
    let (moved, change) = trial("moved", &format!("# 甲\n{even}\n\n# 乙\n{odd}"));
    assert_eq!(moved.snapshot.units[1].id.as_ref(), Some(id));
    assert_eq!(&change.target_order[1], id);
    assert_eq!(
        moved.snapshot.units[1].content_hash,
        a.snapshot.units[0].content_hash
    );
    let (renamed, _) = trial(
        "renamed",
        &format!("# 甲\n{}\n\n# 乙\n{even}", odd.replace("odd", "other")),
    );
    assert_eq!(renamed.snapshot.units[0].id.as_ref(), Some(id));
    assert_ne!(
        renamed.snapshot.units[0].content_hash,
        a.snapshot.units[0].content_hash
    );
    // Repeated label is intentionally invalid after name resolution. It
    // simulates two indistinguishable candidates while editing the source.
    let (duplicate, conflict) = trial(
        "duplicate",
        &format!("# 甲\n{odd}\n\n# 乙\n{even}\n\n{odd}"),
    );
    assert!(duplicate.snapshot.units[0].id.is_none());
    assert!(duplicate.snapshot.units[2].id.is_none());
    assert!(
        duplicate
            .latest_procedure()
            .unwrap()
            .changes
            .iter()
            .any(|c| matches!(c.resolution, Resolution::Unresolved { .. }))
    );
    assert!(conflict.retained_order.contains(id));
    println!("Yumark → Tojihimo: moved, renamed, ambiguous duplicate passed");
}
