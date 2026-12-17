use super::*;
use fuzukue_server_protocol::citations::{
    EvidenceClass, EvidenceRole, LiteratureMatch, ReleaseComparison, ReviewRow, SavedRun,
};
use std::fs;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/citation-kyogo.rs"
));

const TEXT: &str = r"We follow \citet{cepeda2006} for the spacing schedule.";

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/citation-review.rs"
));

fn review_fixture() -> tempfile::TempDir {
    let dir = paper();
    let root = dir.path();
    pool_fixture(root);
    fs::remove_file(root.join("pool/claims/c.md")).unwrap();
    fs::write(root.join("pool/claims/recall.md"),
        "---\r\nid: recall\r\nkind: claim\r\nsupports: [a]\r\nagainst: [ignore]\r\nsearches: [spacing]\r\n---\r\n## 文\r\n間隔の違い。\r\n## 注\r\nPrivate note").unwrap();
    fs::write(root.join("pool/reviews.yaml"), "recall: {result: pass}").unwrap();
    install_review_cards(root, 1).unwrap();
    dir
}

fn evidence_revision(row: &ReviewRow) -> &str {
    let ReviewRow::Evidence { revision, .. } = row else {
        panic!("expected evidence")
    };
    revision
}

#[test]
fn edition_and_state_pin_the_record_even_when_its_yaml_is_unchanged() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(root.join("refs.bib"), "@article{cepeda2006, version={1}}").unwrap();
    let source = root.join("src/first.md");
    let write = |fields: &str| {
        fs::write(
            &source,
            format!("---\nid: first\nkind: source\nbibkey: cepeda2006\n{fields}\n---\n"),
        )
        .unwrap();
        lookup(root)
    };
    let matched = write("release: 1");
    assert_eq!(
        matched.review_needed[1].release_comparison(),
        ReleaseComparison::Match
    );
    let changed = write("release: 2");
    assert_eq!(
        changed.review_needed[1].release_comparison(),
        ReleaseComparison::Changed
    );
    let missing = write("state: current");
    assert_eq!(
        missing.review_needed[1].release_comparison(),
        ReleaseComparison::Unknown
    );
    let corrected = write("release: 1\nstate: corrected");
    let next = write("release: 1\nstate: corrected\nedition: new");
    for (a, b) in [
        (&matched, &changed),
        (&matched, &missing),
        (&matched, &corrected),
        (&corrected, &next),
    ] {
        assert_ne!(a.revision, b.revision);
        assert_ne!(
            evidence_revision(&a.review_needed[1]),
            evidence_revision(&b.review_needed[1])
        );
        assert_eq!(a.review_needed[2], b.review_needed[2]);
    }
    let notes = write("release: 1\nnotes: private");
    assert_eq!(
        evidence_revision(&matched.review_needed[1]),
        evidence_revision(&notes.review_needed[1])
    );
    fs::write(root.join("refs.bib"), "@article{cepeda2006, version={2}}").unwrap();
    let recited = write("release: 1");
    assert_ne!(
        evidence_revision(&matched.review_needed[1]),
        evidence_revision(&recited.review_needed[1])
    );
}

#[test]
fn unversioned_preprints_and_old_passes_cannot_fill_missing_labels() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(
        root.join("refs.bib"),
        "@article{cepeda2006, archivePrefix={arXiv}, eprint={2401.00234}}",
    )
    .unwrap();
    fs::write(
        root.join("src/first.md"),
        "---\nid: first\nkind: source\narxiv: '2401.00234'\n---\n",
    )
    .unwrap();
    let page = lookup(root);
    assert!(matches!(
        &page.review_needed[1],
        ReviewRow::Evidence {
            matched_by: Some(LiteratureMatch::Arxiv),
            source_release: None,
            cited_release: None,
            ..
        }
    ));
    for row in &page.review_needed[1..=2] {
        assert_eq!(row.release_comparison(), ReleaseComparison::Unknown);
    }
}

#[test]
fn explicit_claim_chains_preserve_counterevidence_and_only_unique_citing_sites() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(root.join("pool/claims/compare.md"),
        "---\nid: compare\nkind: claim\nrequires: [recall, next]\nagainst: [other-edition]\n---\n## Statement\nCompare.\n## Notes\nHidden.").unwrap();
    fs::write(
        root.join("pool/claims/next.md"),
        "---\nid: next\nkind: claim\nreferences: [lit:compare]\n---\n## Statement\nNext.",
    )
    .unwrap();
    fs::write(
        root.join("writing/cards/expl/compare.md"),
        "---\nid: compare\nkind: explanation\nevidence: [lit:next]\n---\nSee next.",
    )
    .unwrap();
    fs::write(
        root.join("src/second.md"),
        "---\nid: second\nkind: source\nbibkey: other\nrelease: 2\n---\n",
    )
    .unwrap();
    fs::write(
        root.join("pool/records/b.yaml"),
        "- {id: other-edition, src: second, src_release: 1}",
    )
    .unwrap();
    fs::write(
        root.join("book.tex"),
        r"\input{chapter}\bibliography{refs}\nocite{other}\cite{other}",
    )
    .unwrap();
    let page = lookup(root);
    assert!(page.issues.is_empty(), "{page:?}");
    assert_eq!(page.items.len(), 1);
    let links: Vec<_> = page
        .review_needed
        .iter()
        .filter_map(|r| match r {
            ReviewRow::Dependent { id, via, .. } => Some((id.as_str(), via.as_str())),
            _ => None,
        })
        .collect();
    for edge in [
        ("lit:compare", "lit:recall"),
        ("lit:next", "lit:compare"),
        ("method:compare", "lit:recall"),
        ("writing:compare", "lit:next"),
        ("cite:other", "lit:second"),
    ] {
        assert_eq!(links.iter().filter(|&&v| v == edge).count(), 1, "{links:?}");
    }
    assert!(!serde_json::to_string(&page).unwrap().contains("Hidden."));
    let row = page.review_needed.iter().find(|row| matches!(row,
        ReviewRow::Evidence { role: EvidenceRole::Against, record, matched_by: None, .. } if record == "other-edition"
    )).unwrap();
    assert_eq!(row.release_comparison(), ReleaseComparison::Changed);
    let ReviewRow::Dependent { target, .. } = page
        .review_needed
        .iter()
        .find(|row| matches!(row, ReviewRow::Dependent { id, .. } if id == "cite:other"))
        .unwrap()
    else {
        unreachable!()
    };
    let text = fs::read_to_string(root.join(&target.file)).unwrap();
    assert_eq!(&text[target.range.start..target.range.end], "other");
    assert_eq!(target.range.start, text.rfind("other").unwrap());
    fs::write(
        root.join("src/second.md"),
        "---\nid: second\nkind: source\nbibkey: other\nrelease: 3\n---\n",
    )
    .unwrap();
    assert_ne!(page.revision, lookup(root).revision);
    fs::write(root.join("more.bib"), "@article{other}").unwrap();
    fs::write(root.join("book.tex"), text.replace("{refs}", "{refs,more}")).unwrap();
    assert!(!lookup(root)
        .review_needed
        .iter()
        .any(|row| matches!(row, ReviewRow::Dependent { id, .. } if id == "cite:other")));
}

#[test]
fn duplicate_pool_ids_do_not_choose_a_library_or_hide_other_evidence() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(
        root.join("pool/records/other.yaml"),
        "- {id: ignore, src: first, src_release: 1}",
    )
    .unwrap();
    fs::write(
        root.join("writing/cards/expl/unsafe.md"),
        "---\nid: unsafe\nkind: explanation\nevidence: [lit:ignore]\n---\nDo not link.",
    )
    .unwrap();
    let page = lookup(root);
    assert_eq!(page.items.len(), 1);
    assert!(matches!(
        page.review_needed[0],
        ReviewRow::Claim {
            classification: EvidenceClass::Conflict,
            ..
        }
    ));
    assert!(matches!(&page.review_needed[1], ReviewRow::Evidence { record, .. } if record == "a"));
    assert!(
        matches!(&page.review_needed[2], ReviewRow::Unavailable { path } if path == "pool/claims/recall.md")
    );
    assert!(!page.review_needed.iter().any(|r| matches!(r,
        ReviewRow::Dependent { id, .. } if id == "writing:unsafe"
    )));
}

#[test]
fn a_shared_counter_source_reaches_other_claims_without_following_their_prerequisites() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(
        root.join("pool/claims/result.md"),
        "---\nid: result\nkind: claim\nsupports: [sample, b]\n---\n## Statement\nShared data.",
    )
    .unwrap();
    fs::write(
        root.join("pool/records/sample.yaml"),
        "- {id: sample, src: unrelated, src_release: 2}",
    )
    .unwrap();
    fs::write(
        root.join("src/unrelated.md"),
        "---\nid: unrelated\nkind: source\nrelease: 3\nstate: retracted\n---\n",
    )
    .unwrap();
    fs::write(
        root.join("src/second.md"),
        "---\nid: second\nkind: source\nbibkey: another\n---\n",
    )
    .unwrap();
    fs::write(
        root.join("pool/claims/independent.md"),
        "---\nid: independent\nkind: claim\nsupports: [b]\n---\n## Statement\nSeparate.",
    )
    .unwrap();
    let page = lookup(root);
    assert_eq!(page.items.len(), 1);
    assert!(page.review_needed.iter().any(|r| matches!(r,
        ReviewRow::Dependent { id, via, .. } if id == "lit:result" && via == "lit:unrelated"
    )));
    assert!(!page.review_needed.iter().any(|r| matches!(r,
        ReviewRow::Dependent { id, .. } if id == "lit:independent"
    )));
    assert!(page.review_needed.iter().any(|r| matches!(r,
        ReviewRow::Evidence { record, .. } if record == "sample" && r.release_comparison() == ReleaseComparison::Changed
    )));
}

#[test]
fn ambiguous_literature_links_are_not_resolved_by_kind_or_visit_order() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(
        root.join("pool/claims/a.md"),
        "---\nid: a\nkind: claim\n---\n## Statement\nAlso named a.",
    )
    .unwrap();
    fs::write(
        root.join("writing/cards/expl/read.md"),
        "---\nid: read\nkind: explanation\nevidence: [lit:a]\n---\nAmbiguous.",
    )
    .unwrap();
    let page = lookup(root);
    assert!(page.review_needed.iter().any(|row| matches!(row,
        ReviewRow::Unavailable { path } if path == "writing/cards/expl/read.md")));
    assert!(!page.review_needed.iter().any(|row| matches!(row,
        ReviewRow::Dependent { id, .. } if id == "writing:read")));
}

#[test]
fn review_is_versioned_includes_other_sources_and_only_explicit_consumers() {
    let dir = review_fixture();
    let root = dir.path();
    let old = lookup(root);
    assert!(old.issues.is_empty());
    assert!(matches!(old.items.as_slice(),
        [LiteratureItem::Claim { review: Some(legacy), .. }] if legacy.result.as_deref() == Some("pass") && legacy.reviewer.is_none()));
    let [ReviewRow::Claim {
        classification,
        target,
        ..
    }, first, ReviewRow::Evidence {
        role: EvidenceRole::Against,
        source,
        matched_by: None,
        cited_release: None,
        ..
    }, ReviewRow::Search { counts, .. }, ReviewRow::Dependent {
        id,
        via,
        target: method,
        ..
    }, ReviewRow::Dependent {
        id: prose, anchor, ..
    }, ReviewRow::Dependent {
        id: lesson,
        excerpt: Some(excerpt),
        ..
    }, ReviewRow::Dependent {
        run:
            Some(SavedRun::Recorded {
                exit: 0,
                definition_changed: false,
                ..
            }),
        ..
    }] = old.review_needed.as_slice()
    else {
        panic!("{old:?}")
    };
    assert_eq!(*classification, EvidenceClass::Conflict);
    assert!(first.release_discrepancy());
    assert_eq!(source, "unrelated");
    assert_eq!((counts.screened, counts.hits), (2, 2));
    assert_eq!(
        (id.as_str(), via.as_str()),
        ("method:compare", "lit:recall")
    );
    assert_eq!(prose, "writing:summary");
    assert_eq!(anchor.as_deref(), Some("abcdef01"));
    assert_eq!(lesson, "book:lesson");
    assert_eq!(excerpt.target.as_ref().unwrap().preview, TEXT);
    for (site, value) in [
        (target, "間隔の違い。"),
        (method, "Compare the two intervals."),
    ] {
        let text = fs::read_to_string(root.join(&site.file)).unwrap();
        assert_eq!(site.revision, format!("{:x}", Sha256::digest(&text)));
        assert_eq!(&text[site.range.start..site.range.end], value);
    }
    let json = serde_json::to_string(&old).unwrap();
    assert_eq!(
        serde_json::from_str::<CitationLiterature>(&json).unwrap(),
        old
    );
    for private in [
        "never-execute",
        "private output",
        "private log",
        "Private note",
    ] {
        assert!(!json.contains(private));
    }
    assert_eq!(old, lookup(root));
    assert!(!root.join(".kyogo").exists());
    fs::write(
        root.join("src/unrelated.md"),
        "---\nid: unrelated\nkind: source\nstate: retracted\nrelease: '3'\n---\n",
    )
    .unwrap();
    let new = lookup(root);
    assert_ne!(new.revision, old.revision);
    assert_eq!(new.items, old.items);
    assert!(
        matches!(&new.review_needed[2], ReviewRow::Evidence { state: Some(s), .. } if s == "retracted")
    );
    fs::write(root.join("chapter.tex"), format!("Edited. {TEXT}")).unwrap();
    let changed = lookup(root);
    assert_ne!(new.revision, changed.revision);
    assert!(matches!(&changed.review_needed[6], ReviewRow::Dependent {
        excerpt: Some(e), .. } if e.target.is_none() && e.changed));
}

#[test]
fn equal_labels_and_duplicate_data_cannot_supply_an_independent_review() {
    let dir = review_fixture();
    let root = dir.path();
    fs::write(root.join("pool/claims/recall.md"),
        "---\nid: recall\nkind: claim\nsupports: [a, b]\ncontext: [ignore]\n---\n## Statement\nExample\n").unwrap();
    fs::write(root.join("pool/records/a.yaml"),
        "- {id: a, src: first, src_release: 2}\n- {id: b, src: second, same_data_as: a}\n- {id: ignore, src: unrelated}").unwrap();
    fs::write(root.join("refs.bib"), "@article{cepeda2006, edition={2}}").unwrap();
    let page = lookup(root);
    assert!(matches!(
        page.review_needed[0],
        ReviewRow::Claim {
            classification: EvidenceClass::Single,
            ..
        }
    ));
    assert!(!page.review_needed[1].release_discrepancy());
    let ReviewRow::Evidence { target, .. } = &page.review_needed[1] else {
        unreachable!()
    };
    assert_eq!(target.file, "src/first.md");
    let text = fs::read_to_string(root.join(&target.file)).unwrap();
    assert_eq!(&text[target.range.start..target.range.end], "edition: '2'");
    fs::write(
        root.join("pool/reviews.yaml"),
        "recall: {result: pass, reviewer: peer}\n",
    )
    .unwrap();
    assert_eq!(lookup(root).review_needed, page.review_needed);
}

#[test]
fn malformed_attachments_and_cycles_do_not_execute_or_invent_links() {
    let dir = review_fixture();
    let root = dir.path();
    let compare = root.join("method/pool/toy/compare.md");
    let source = fs::read_to_string(&compare)
        .unwrap()
        .replace("[lit:recall]", "[lit:recall, book:lesson]");
    fs::write(&compare, source).unwrap();
    fs::write(
        root.join("search/spacing.yaml"),
        "ids_file: ../private.txt\n",
    )
    .unwrap();
    let file = root.join("method/runs/trial.json");
    let saved = fs::read_to_string(&file).unwrap();
    for invalid in [
        "{".to_string(),
        saved.replace("\"id\":\"trial\"", "\"id\":\"other\""),
    ] {
        fs::write(&file, invalid).unwrap();
        let page = lookup(root);
        assert_eq!(page.review_needed.len(), 8);
        assert!(matches!(
            page.review_needed[3],
            ReviewRow::Unavailable { .. }
        ));
        assert!(matches!(
            page.review_needed[7],
            ReviewRow::Dependent {
                run: Some(SavedRun::Invalid),
                ..
            }
        ));
    }
    fs::remove_file(&file).unwrap();
    let page = lookup(root);
    assert!(matches!(
        page.review_needed[7],
        ReviewRow::Dependent {
            run: Some(SavedRun::Missing),
            ..
        }
    ));
    fs::write(
        &file,
        saved
            .replace("never-execute", "other")
            .replace("\"exit\":0", "\"exit\":1"),
    )
    .unwrap();
    let page = lookup(root);
    assert!(matches!(
        page.review_needed[7],
        ReviewRow::Dependent {
            run: Some(SavedRun::Recorded {
                definition_changed: true,
                exit: 1,
                ..
            }),
            ..
        }
    ));
    fs::create_dir(root.join("method/pool/second")).unwrap();
    fs::copy(&compare, root.join("method/pool/second/compare.md")).unwrap();
    let page = lookup(root);
    assert!(!page
        .review_needed
        .iter()
        .any(|r| matches!(r, ReviewRow::Dependent { .. })));
    assert!(page
        .review_needed
        .iter()
        .any(|r| matches!(r, ReviewRow::Unavailable { path } if path.ends_with("compare.md"))));
}

#[test]
fn excerpt_paths_outside_loaded_inputs_cannot_select_a_file() {
    let dir = review_fixture();
    let root = dir.path();
    let lesson = root.join("book/pool/toy/lesson.md");
    let text = fs::read_to_string(&lesson).unwrap();
    // Even a matching digest on disk cannot extend the manuscript's input set.
    fs::write(root.join("another.tex"), TEXT).unwrap();
    fs::write(&lesson, text.replace("chapter.tex", "another.tex")).unwrap();
    let page = lookup(root);
    assert!(matches!(&page.review_needed[6],
        ReviewRow::Dependent { excerpt: Some(e), .. } if e.target.is_none() && !e.changed));
    for bad in [
        text.replace("chapter.tex", "../elsewhere.tex"),
        text.replace("first_line: 1", "first_line: 0"),
        text.replace("last_line: 1", "last_line: false"),
        text.replace("sha256: ", "sha256: invalid-"),
    ] {
        fs::write(&lesson, bad).unwrap();
        let page = lookup(root);
        assert!(page.review_needed.iter().any(|row| matches!(
            row, ReviewRow::Unavailable { path } if path == "book/pool/toy/lesson.md"
        )));
        assert!(!page.review_needed.iter().any(|row| matches!(
            row, ReviewRow::Dependent { id, .. } if id == "book:lesson"
        )));
    }
}

#[cfg(unix)]
#[test]
fn linked_search_ids_and_saved_run_symlinks_are_rejected() {
    use std::os::unix::fs::symlink;
    let dir = review_fixture();
    let root = dir.path();
    let other = review_fixture();
    for path in ["search/spacing-ids.txt", "method/runs/trial.json"] {
        fs::remove_file(root.join(path)).unwrap();
        symlink(other.path().join(path), root.join(path)).unwrap();
    }
    let page = lookup(root);
    assert!(matches!(
        page.review_needed[3],
        ReviewRow::Unavailable { .. }
    ));
    assert!(matches!(
        page.review_needed[7],
        ReviewRow::Dependent {
            run: Some(SavedRun::Invalid),
            ..
        }
    ));
}

#[test]
fn reverse_links_paginate_on_one_revision_and_change_when_a_later_target_changes() {
    let dir = review_fixture();
    let root = dir.path();
    for n in 0..36 {
        fs::write(
            root.join(format!("writing/cards/expl/part{n}.md")),
            format!("---\nid: part{n}\nkind: explanation\nevidence: [lit:ignore]\n---\nPart {n}\n"),
        )
        .unwrap();
    }
    let first = lookup(root);
    let next = first.next_offset.unwrap();
    assert_eq!(next, first.items.len() + first.review_needed.len());
    let manuscript = Manuscript::load(&root.join("book.tex")).unwrap();
    let second = manuscript
        .literature(root, "cepeda2006", "refs.bib", next)
        .unwrap();
    assert_eq!(first.revision, second.revision);
    assert_eq!(second.next_offset, None);
    assert_eq!(next + second.review_needed.len(), 45);
    for page in [&first, &second] {
        assert!(serde_json::to_vec(page).unwrap().len() < 32 * 1024);
    }
    fs::write(root.join("method/runs/trial.json"), "{}").unwrap();
    assert_ne!(lookup(root).revision, first.revision);
}

fn paper() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(
        root.join("book.tex"),
        r"\input{chapter}\bibliography{refs}\nocite{other}",
    )
    .unwrap();
    fs::write(root.join("chapter.tex"), TEXT).unwrap();
    fs::write(root.join("refs.bib"), "@article{cepeda2006, doi={10.123/A}, archivePrefix={arXiv}, eprint={2401.00234v2}} @misc{other}").unwrap();
    dir
}

fn lookup(root: &Path) -> CitationLiterature {
    Manuscript::load(&root.join("book.tex"))
        .unwrap()
        .literature(root, "cepeda2006", "refs.bib", 0)
        .unwrap()
}

fn pool_fixture(root: &Path) {
    for dir in ["pool/claims", "pool/records", "src"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    fs::write(root.join("pool/claims/c.md"), "---\nid: c\nkind: claim\nsupports: [a]\nagainst: [b]\nnull: [d]\ncontext: [e, ignore]\n---\n## 文\n間隔の違い。\n## 注\nPrivate note\n").unwrap();
    fs::write(root.join("pool/records/a.yaml"), "- {id: a, src: first, src_release: 1, loc: Thm 1}\n- {id: b, src: second}\n- {id: d, src: third}\n- {id: e, src: first}\n- {id: ignore, src: unrelated}").unwrap();
    for (name, fields) in [
        ("first", "bibkey: cepeda2006\nedition: '2'"),
        ("second", "bibkey: earlier\ndoi: https://doi.org/10.123/a"),
        ("third", "arxiv: 2401.00234v1"),
        ("unrelated", "bibkey: Cepeda2006"),
    ] {
        fs::write(
            root.join(format!("src/{name}.md")),
            format!("---\nid: {name}\nkind: source\n{fields}\n---\nSource body"),
        )
        .unwrap();
    }
    fs::write(
        root.join("pool/reviews.yaml"),
        "c: {result: pass, basis: {c: short}, date: 2026-05-01, report: deadbeef0000}",
    )
    .unwrap();
}

#[test]
fn only_unique_in_text_definitions_are_authorized() {
    let dir = paper();
    let root = dir.path();
    let paper = Manuscript::load(&root.join("book.tex")).unwrap();
    assert!(lookup(root).items.is_empty());
    assert!(!root.join(".kyogo").exists());
    assert!(!root.join("pool").exists());
    for (key, bib) in [
        ("other", "refs.bib"),
        ("cepeda2006", "../refs.bib"),
        ("unknown", "refs.bib"),
    ] {
        assert_eq!(paper.literature(root, key, bib, 0), Err(Error::NotFound));
    }
    fs::write(root.join("refs.bib"), "@misc{cepeda2006} @misc{cepeda2006}").unwrap();
    let paper = Manuscript::load(&root.join("book.tex")).unwrap();
    assert_eq!(
        paper.literature(root, "cepeda2006", "refs.bib", 0),
        Err(Error::NotFound)
    );
}

#[test]
fn roles_edition_candidates_and_provenance_stay_separate() {
    let dir = paper();
    let root = dir.path();
    pool_fixture(root);
    let page = lookup(root);
    assert!(page.issues.is_empty(), "{page:?}");
    assert_eq!(page.items.len(), 4);
    for (item, (role, matched)) in page.items.iter().zip([
        (EvidenceRole::Supports, LiteratureMatch::Bibkey),
        (EvidenceRole::Against, LiteratureMatch::Doi),
        (EvidenceRole::Null, LiteratureMatch::Arxiv),
        (EvidenceRole::Context, LiteratureMatch::Bibkey),
    ]) {
        let LiteratureItem::Claim {
            statement,
            role: actual,
            matched_by,
            review: Some(old),
            ..
        } = item
        else {
            panic!("{item:?}")
        };
        assert_eq!(statement, "間隔の違い。");
        assert_eq!(*actual, role);
        assert_eq!(*matched_by, matched);
        assert_eq!(old.reviewer, None);
        assert_eq!(old.date.as_deref(), Some("2026-05-01"));
        assert_eq!(old.result.as_deref(), Some("pass"));
    }
    let LiteratureItem::Claim {
        record_release,
        source_release,
        ..
    } = &page.items[0]
    else {
        unreachable!()
    };
    assert_eq!(record_release.as_deref(), Some("1"));
    assert_eq!(source_release.as_deref(), Some("2"));
    let LiteratureItem::Claim {
        source_release,
        cited_release,
        ..
    } = &page.items[2]
    else {
        unreachable!()
    };
    assert_eq!(source_release.as_deref(), Some("2401.00234v1"));
    assert_eq!(cited_release.as_deref(), Some("2401.00234v2"));
    assert_eq!(lookup(root), page);
    assert!(!root.join(".kyogo").exists());
}

#[test]
fn reads_real_object_layout_for_saved_fragment_only_and_never_creates_work_files() {
    let dir = paper();
    let root = dir.path();
    install_citation_store(root).unwrap();
    let page = lookup(root);
    assert!(page.issues.is_empty(), "{page:?}");
    assert_eq!(
        page.items,
        [LiteratureItem::Correspondence {
            group: "spacing".into(),
            members: vec![
                "paper/p-000000000001".into(),
                "translation/p-000000000002".into()
            ],
        }]
    );
    fs::write(
        root.join("chapter.tex"),
        format!("% {TEXT}\nSee \\cite{{cepeda2006}}"),
    )
    .unwrap();
    assert!(lookup(root).items.is_empty());
    fs::write(root.join("chapter.tex"), format!("{TEXT}\n{TEXT}")).unwrap();
    assert!(lookup(root).items.is_empty());
    assert!(!root.join(".kyogo/.work").exists());
}

#[test]
fn malformed_or_unsupported_inputs_report_the_affected_source_independently() {
    let dir = paper();
    let root = dir.path();
    pool_fixture(root);
    fs::create_dir_all(root.join(".kyogo/objects/v99")).unwrap();
    let page = lookup(root);
    assert_eq!(page.issues, [LiteratureIssue::UnsupportedStore]);
    assert_eq!(page.items.len(), 4);
    fs::remove_dir(root.join(".kyogo/objects/v99")).unwrap();
    install_citation_store(root).unwrap();
    for broken in [
        "id: c\nid: duplicate\nkind: claim",
        "id: c\nkind: claim\nsupports: &a [*a]",
        "id: c\nkind: claim\nsupports: [missing]",
        "id: c\nkind: claim\nsupports: [a]\n---\n## 文\nA",
    ] {
        fs::write(
            root.join("pool/claims/c.md"),
            format!("---\n{broken}\n---\n## Statement\nB"),
        )
        .unwrap();
        let page = lookup(root);
        assert_eq!(
            page.issues,
            [LiteratureIssue::InvalidPool {
                path: "pool/claims/c.md".into()
            }]
        );
        assert!(matches!(
            page.items.as_slice(),
            [LiteratureItem::Correspondence { .. }]
        ));
    }
    fs::write(root.join(".kyogo/objects/v3/invalid"), "junk").unwrap();
    assert!(lookup(root).issues.contains(&LiteratureIssue::InvalidStore));
}

#[test]
fn bounded_pages_change_revision_when_a_later_claim_changes() {
    let dir = paper();
    let root = dir.path();
    pool_fixture(root);
    for i in 0..26 {
        fs::write(root.join(format!("pool/claims/d{i:02}.md")), format!("---\nid: d{i:02}\nkind: claim\nsupports: [a]\n---\n## Statement\n{}\n## Notes\nSkipped", "é".repeat(800))).unwrap();
    }
    let paper = Manuscript::load(&root.join("book.tex")).unwrap();
    let page = lookup(root);
    let offset = page.next_offset.unwrap();
    assert!(serde_json::to_vec(&page).unwrap().len() < 32 * 1024);
    assert_eq!(offset, page.items.len());
    let next = paper
        .literature(root, "cepeda2006", "refs.bib", offset)
        .unwrap();
    assert_eq!(page.revision, next.revision);
    assert_eq!(offset + next.items.len(), 30);
    fs::remove_file(root.join("pool/claims/d25.md")).unwrap();
    assert_ne!(lookup(root).revision, page.revision);
}

#[cfg(unix)]
#[test]
fn pool_and_store_symlinks_are_never_followed() {
    use std::os::unix::fs::symlink;
    let dir = paper();
    let other = paper();
    pool_fixture(other.path());
    install_citation_store(other.path()).unwrap();
    for sub in ["pool", ".kyogo"] {
        symlink(other.path().join(sub), dir.path().join(sub)).unwrap();
    }
    let page = lookup(dir.path());
    assert!(page.items.is_empty());
    assert!(matches!(
        &page.issues[..],
        [
            LiteratureIssue::InvalidPool { .. },
            LiteratureIssue::InvalidStore
        ]
    ));
}

#[test]
fn nested_manuscript_prefers_local_bib_and_can_use_the_project_bib() {
    let dir = paper();
    let root = dir.path();
    fs::create_dir(root.join("papers")).unwrap();
    fs::write(
        root.join("papers/note.tex"),
        r"\bibliography{refs}\cite{cepeda2006}",
    )
    .unwrap();
    let load = || Manuscript::load_project(root, "papers/note.tex").unwrap();
    assert!(load().declared.is_empty());
    install_citation_store(root).unwrap();
    pool_fixture(root);
    let paper = load();
    assert_eq!(
        paper.locations("cepeda2006", None, 0).unwrap().definitions,
        ["../refs.bib"]
    );
    let page = paper
        .literature(root, "cepeda2006", "../refs.bib", 0)
        .unwrap();
    assert_eq!(page.items.len(), 4);
    assert!(page
        .items
        .iter()
        .all(|i| matches!(i, LiteratureItem::Claim { .. })));
    fs::write(root.join("papers/refs.bib"), "@misc{cepeda2006}").unwrap();
    let paper = load();
    assert_eq!(
        paper.locations("cepeda2006", None, 0).unwrap().definitions,
        ["refs.bib"]
    );
    assert_eq!(
        paper.literature(root, "cepeda2006", "../refs.bib", 0),
        Err(Error::NotFound)
    );
}

#[test]
fn unpublished_group_bodies_and_concurrent_revisions_are_not_links() {
    let dir = paper();
    let root = dir.path();
    install_citation_store(root).unwrap();
    let event = fs::read_dir(root.join(".kyogo/objects/v3"))
        .unwrap()
        .flat_map(|shard| fs::read_dir(shard.unwrap().path()).unwrap())
        .map(|file| file.unwrap().path())
        .find(|path| {
            fs::read_to_string(path)
                .unwrap()
                .contains("t\tgroup/spacing\n")
        })
        .unwrap();
    let original = fs::read_to_string(&event).unwrap();
    fs::remove_file(&event).unwrap();
    let page = lookup(root);
    assert!(page.items.is_empty() && page.issues.is_empty());
    fs::write(event, &original).unwrap();
    let competing = original.replace("add.spacing", "other.spacing");
    let id = format!("{:x}", Sha256::digest(&competing));
    let shard = root.join(".kyogo/objects/v3").join(&id[..2]);
    fs::create_dir_all(&shard).unwrap();
    fs::write(shard.join(format!("{}.kyo", &id[2..])), competing).unwrap();
    let page = lookup(root);
    assert!(page.items.is_empty());
    assert_eq!(page.issues, [LiteratureIssue::ConcurrentHeads]);
}
