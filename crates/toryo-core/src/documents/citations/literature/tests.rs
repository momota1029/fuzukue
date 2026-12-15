use super::*;
use fuzukue_server_protocol::citations::{EvidenceRole, LiteratureMatch};
use std::fs;

include!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../tests/fixtures/citation-kyogo.rs"
));

const TEXT: &str = r"We follow \citet{cepeda2006} for the spacing schedule.";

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
