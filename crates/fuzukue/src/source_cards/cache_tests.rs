use std::{sync::mpsc, time::{Duration, Instant}};

use fuzukue_proto::{ServerEvent, TexDocument};

use super::*;
use crate::{
    ConnectionStatus,
    focus_tests::{click, draw, event, with_workbench},
    materials::Material,
};

const ROOT: &str = "draft/main.tex";
const PDF: &str = "draft/main.pdf";
const WORKSPACE: &str = "focus-fixture";
const SOURCE: &str = r"\documentclass{article}
\begin{document}
An observation.
\end{document}";
const EDITED: &str = "An unsaved observation.";
const COMMENT: &str = "Check the observation.";

fn resolve(request: u64, path: &str) -> ServerEvent {
    ServerEvent::TexResolved {
        request,
        roots: vec![TexDocument {
            root: path.into(), deck: None, pdf: PDF.into(), existing_pdf: (path == ROOT).then(|| PDF.into()),
        }],
        message: None,
        cards: Vec::new(),
    }
}

fn rows(count: usize) -> Vec<Arc<SourceCardIndex>> {
    (0..count).map(|index| Arc::new(SourceCardIndex {
        key: format!("fixture-{index}"), id: Some(format!("fixture-{index}")), kind: SourceCardKind::Paragraph,
        section_path: Vec::new(), statuses: vec![SourceCardStatus::Added], entry_key: None,
        content_hash: format!("content-{index}"), revision: format!("revision-{index}"), bytes: 25, first_span: None,
    })).collect()
}

fn summary(count: usize) -> SourceCardsSummary {
    SourceCardsSummary {
        generation: 42, units: count, pending_count: count, initial_additions: true,
        missing: 0, blocked: 0, diagnostics: 0, delta_from: None, delta_count: 0,
        details_changed: Default::default(), math_macros: None, resources: None,
    }
}

fn populate(view: &Entity<Workbench>, window: &mut Window, cx: &mut App, count: usize) {
    let request = view.read(cx).source_cards.book.as_ref().unwrap().open.unwrap();
    event(view, window, cx, ServerEvent::SourceCards {
        request: Some(request), root: Some(ROOT.into()), candidates: Vec::new(),
        summary: Some(summary(count)), issue: None, page: Some(Arc::new(SourceCardsPage {
            offset: 0, next: None, rows: SourceCardsRows::Index(rows(count)),
        })),
    });
    view.update(cx, |view, cx| {
        let book = view.source_cards.book.as_mut().unwrap();
        for index in count / 2 - 8..count / 2 + 12 {
            let key = book.rows[index].key.clone();
            book.set_body(index, Arc::new(SourceCardBody {
                key, text: format!("Observation {index} with $x^2 + y^2$."),
                spans: Vec::new(),
            }), cx);
        }
        book.list.scroll_to(ListOffset { item_ix: count / 2, offset_in_item: px(7.) });
        cx.notify();
    });
    draw(window, cx);
}

fn open_root(view: &Entity<Workbench>, window: &mut Window, cx: &mut App, path: &str, messages: &mpsc::Receiver<ClientMsg>) {
    view.update(cx, |view, cx| {
        view.open_sidebar_material(Material::tex(path), window, cx);
        view.complete_source_load_for_shot(view.source.active_id().unwrap(), SOURCE, window, cx);
    });
    let request = messages.try_iter().map(unscoped).find_map(|message| match message {
        ClientMsg::ResolveTex { request, path: source, .. } if source == path => Some(request),
        _ => None,
    }).unwrap_or_else(|| panic!("no root resolution for {path}"));
    event(view, window, cx, resolve(request, path));
}

fn unscoped(message: ClientMsg) -> ClientMsg {
    if let ClientMsg::InWorkspace { request, .. } = message { *request } else { message }
}

fn bookmark(view: &Entity<Workbench>, cx: &App) -> Bookmark {
    view.read(cx).source_cards_position().unwrap().1
}

fn assert_cards(view: &Entity<Workbench>, window: &Window, cx: &App, expected: &Bookmark) {
    assert!(view.read(cx).source_cards_visible());
    assert!(window.shot_element_bounds("source-cards-viewport").is_some());
    assert_eq!(&bookmark(view, cx), expected);
    let (_, _, painted) = view.read(cx).source_card_shot_counts(window);
    assert!(painted.is_some(), "first frame should paint a cached body");
}

fn reopen(view: &Entity<Workbench>, window: &mut Window, cx: &mut App) {
    view.update(cx, |view, cx| view.open_sidebar_material(Material::tex(ROOT), window, cx));
    draw(window, cx);
}

fn fixture(count: usize, check_paths: bool) {
    with_workbench(move |view, window, cx| {
        let scratch = tempfile::tempdir().unwrap();
        let (out, messages) = mpsc::channel();
        view.update(cx, |view, _| {
            view.status = ConnectionStatus::Connected;
            view.out = out.into();
            view.appearance.isolate_shot_settings(scratch.path().join("settings.toml"));
        });
        view.update(cx, |view, cx| view.clear_materials(cx));
        open_root(view, window, cx, ROOT, &messages);
        assert!(window.shot_element_bounds("tex-editor-build-status").is_none());
        assert!(window.shot_element_bounds("editor-status").is_none());
        let editor = view.read(cx).source.active_editor().unwrap().clone();
        editor.update(cx, |editor, cx| {
            editor.set_value(EDITED, window, cx);
            editor.set_selected_range(4..4, cx);
        });

        assert!(view.read(cx).source_cards_visible());
        let title_bar = window.shot_element_bounds("workbench-title-bar").unwrap();
        let switch = window.shot_element_bounds("source-cards-hide").unwrap();
        assert!(title_bar.contains(&switch.center()));
        populate(view, window, cx, count);
        let expected = bookmark(view, cx);
        assert_eq!(expected.item, count / 2);
        assert!(expected.offset > 0.);
        assert_cards(view, window, cx, &expected);
        assert!(window.shot_element_bounds("source-card-status").is_none());
        let body_view = view.read(cx).source_cards.book.as_ref().unwrap().bodies[&expected.key].view.clone();
        messages.try_iter().for_each(drop);

        let mut samples = Vec::new();
        let mut activations = Vec::new();
        for _ in 0..11 {
            view.update(cx, |view, cx| view.select_sidebar_thread("thread-b".into(), window, cx));
            draw(window, cx);
            assert!(!view.read(cx).source_cards_visible());
            let start = Instant::now();
            view.update(cx, |view, cx| view.open_sidebar_material(Material::tex(ROOT), window, cx));
            activations.push(start.elapsed());
            draw(window, cx);
            samples.push(start.elapsed());
            assert_cards(view, window, cx, &expected);
        }
        samples.sort_unstable();
        activations.sort_unstable();
        let book = view.read(cx).source_cards.book.as_ref().unwrap();
        assert_eq!(book.bodies[&expected.key].view, body_view);
        assert!(book.bodies.len() <= 128);
        let index_bytes = book.rows.iter().map(|row| {
            std::mem::size_of::<SourceCardIndex>() + std::mem::size_of::<Arc<SourceCardIndex>>()
                + row.key.len() + row.id.as_ref().map_or(0, String::len)
                + row.content_hash.len() + row.revision.len() + std::mem::size_of::<SourceCardStatus>()
        }).sum::<usize>();
        let body_bytes = book.bodies.values().map(|body| body.source.text.len() + body.display.markdown.len()).sum::<usize>();
        eprintln!("manuscript cache units={count} activate_median_ms={:.3} first_frame_median_ms={:.3} first_frame_max_ms={:.3} index_payload_bytes={index_bytes} body_count={} body_text_bytes={body_bytes}",
            activations[activations.len() / 2].as_secs_f64() * 1000., samples[samples.len() / 2].as_secs_f64() * 1000.,
            samples.last().unwrap().as_secs_f64() * 1000., book.bodies.len());
        assert!(samples[samples.len() / 2] < Duration::from_millis(100));
        assert!(!messages.try_iter().map(unscoped).any(|message| matches!(
            message, ClientMsg::OpenSourceCards { .. } | ClientMsg::ResolveTex { .. }
        )));

        if check_paths {
            verify_navigation(view, window, cx, &messages, &editor, &expected);
        }
    });
}

fn verify_navigation(
    view: &Entity<Workbench>, window: &mut Window, cx: &mut App, messages: &mpsc::Receiver<ClientMsg>,
    editor: &Entity<gpui_kit::component::input::EditorState>, expected: &Bookmark,
) {
    verify_delta(view, window, cx, expected);
    let original_viewport = window.shot_element_bounds("source-cards-viewport").unwrap();
    let summary = view.read(cx).source_cards.book.as_ref().unwrap().summary.clone();
    event(view, window, cx, ServerEvent::SourceCards {
        request: None, root: Some(ROOT.into()), candidates: vec![], summary, page: None,
        issue: Some(SourceCardsIssue {
            kind: SourceCardsIssueKind::Scan, message: "A dependency is temporarily missing.".into(), diagnostics: vec![],
        }),
    });
    assert_eq!(window.shot_element_bounds("source-cards-viewport").unwrap(), original_viewport);
    assert_cards(view, window, cx, expected);
    click(window, cx, "source-card-details");
    assert_eq!(window.shot_element_bounds("source-cards-viewport").unwrap(), original_viewport);
    view.update(cx, |view, cx| {
        let book = view.source_cards.book.as_mut().unwrap();
        book.issue = None;
        book.failure_details = false;
        book.drafts_collapsed = true;
        book.editing = Some(DraftEdit::Add(SourceCardAnchor {
            unit: expected.key.clone(), revision: "fixture".into(),
            range: SourceRange { start: 0, end: 3 }, quote: "One".into(),
        }));
        book.input.update(cx, |input, cx| input.set_value(COMMENT, window, cx));
    });

    view.update(cx, |view, cx| view.toggle_settings(cx));
    draw(window, cx);
    assert!(!view.read(cx).source_cards_visible());
    view.update(cx, |view, cx| view.toggle_settings(cx));
    draw(window, cx);
    assert_cards(view, window, cx, expected);

    click(window, cx, "source-cards-hide");
    assert!(window.shot_element_bounds("source-editor").is_some());
    assert!(window.shot_element_bounds("source-pane-header").is_none());
    let title_bar = window.shot_element_bounds("workbench-title-bar").unwrap();
    for id in ["source-cards-show", "tex-document-name", "tex-save", "tex-document-close"] {
        let bounds = window.shot_element_bounds(id).unwrap();
        assert!(title_bar.contains(&bounds.center()), "{id} is outside the title bar");
    }
    assert_eq!(view.read(cx).source.active_editor(), Some(editor));
    assert_eq!(editor.read(cx).text().to_string(), EDITED);
    assert_eq!(editor.read(cx).cursor(), 4);
    let source_bounds = window.shot_element_bounds("source-editor").unwrap();
    view.update(cx, |view, cx| view.on_tex_build(ROOT.into(), fuzukue_proto::TexBuildStatus::Building, false, cx));
    draw(window, cx);
    assert_eq!(window.shot_element_bounds("source-editor").unwrap(), source_bounds);

    let pdf = view.update(cx, |view, cx| {
        let style = view.appearance.pdf_style.clone();
        let bytes = crate::shot::test_pdf_pages(&[("One", 1000, 900), ("Two", 1000, 900)]);
        let pdf = cx.new(|cx| gpui_pdf::PdfView::from_bytes(PDF.into(), bytes,
            std::rc::Rc::new(move || style.get()), std::rc::Rc::new(|| 1.0), cx));
        pdf.update(cx, |pdf, cx| pdf.restore_reading_position(gpui_pdf::ReadingPosition {
            page: 1, x: 0., y: 0.15, zoom: Some(1.2), fit_page: false,
        }, cx));
        view.pdf = Some((PDF.into(), pdf.clone()));
        view.pdf_path = Some(PDF.into());
        pdf
    });
    click(window, cx, "source-cards-show");
    assert_cards(view, window, cx, expected);
    open_root(view, window, cx, "other.tex", messages);
    reopen(view, window, cx);
    assert_cards(view, window, cx, expected);

    view.update(cx, |view, cx| view.close_material(Material::tex(ROOT), window, cx));
    draw(window, cx);
    assert!(!view.read(cx).source_cards_visible());
    reopen(view, window, cx);
    assert_cards(view, window, cx, expected);

    view.update(cx, |view, cx| view.workspace_selected("secondary".into(), false, window, cx));
    draw(window, cx);
    assert!(!view.read(cx).source_cards_visible());
    view.update(cx, |view, cx| {
        view.receiving_backlog = true;
        view.workspace_selected(WORKSPACE.into(), false, window, cx);
    });
    draw(window, cx);
    assert_cards(view, window, cx, expected);
    view.update(cx, |view, cx| {
        view.receiving_backlog = false;
        view.threads_loaded = true;
        cx.notify();
    });
    draw(window, cx);
    assert_cards(view, window, cx, expected);
    let book = view.read(cx).source_cards.book.as_ref().unwrap();
    assert!(book.drafts_collapsed && book.editing.is_some());
    assert_eq!(book.input.read(cx).value(), COMMENT);

    click(window, cx, "source-cards-hide");
    assert_eq!(view.read(cx).source.active_editor(), Some(editor));
    assert_eq!(editor.read(cx).text().to_string(), EDITED);
    assert_eq!(editor.read(cx).cursor(), 4);
    assert_eq!(view.read(cx).pdf.as_ref().map(|(_, entity)| entity), Some(&pdf));
    let position = pdf.read(cx).reading_position().unwrap();
    assert_eq!((position.page, position.zoom), (1, Some(1.2)));

    click(window, cx, "source-cards-show");
    view.update(cx, |view, cx| {
        view.clear_materials(cx);
        view.source_cards = SourceCards::default();
    });
    draw(window, cx);
    assert!(view.read(cx).source_cards_visible());
    assert_eq!(view.read(cx).source_cards.book.as_ref().unwrap().bookmark.as_ref(), Some(expected));
    populate(view, window, cx, 3000);
    assert_cards(view, window, cx, expected);

    for index in 0..MANUSCRIPT_CACHE_LIMIT {
        open_root(view, window, cx, &format!("extra-{index}.tex"), messages);
    }
    let cache = &view.read(cx).source_cards;
    assert_eq!(cache.len(), MANUSCRIPT_CACHE_LIMIT);
    assert!(cache.cached.iter().all(|book| book.root != ROOT));
}

fn verify_delta(view: &Entity<Workbench>, window: &mut Window, cx: &mut App, expected: &Bookmark) {
    let mut inserted = (*rows(1).pop().unwrap()).clone();
    inserted.key = "externally-inserted".into();
    let key = inserted.key.clone();
    let apply = |view: &Entity<Workbench>, window: &mut Window, cx: &mut App, changes: Vec<SourceCardsChange>, units| {
        let mut summary = summary(units);
        summary.delta_from = view.read(cx).source_cards.book.as_ref().unwrap().generation();
        summary.generation = summary.delta_from.unwrap() + 1;
        summary.delta_count = changes.len();
        event(view, window, cx, ServerEvent::SourceCards {
            request: None, root: Some(ROOT.into()), candidates: vec![], summary: Some(summary),
            page: Some(Arc::new(SourceCardsPage { offset: 0, next: None, rows: SourceCardsRows::Changes(changes) })),
            issue: None,
        });
    };
    apply(view, window, cx, vec![
        SourceCardsChange::Put { unit: Arc::new(inserted) },
        SourceCardsChange::Place { key: key.clone(), after: None },
    ], 3001);
    assert_cards(view, window, cx, &Bookmark { item: expected.item + 1, ..expected.clone() });
    apply(view, window, cx, vec![SourceCardsChange::Remove { key }], 3000);
    assert_cards(view, window, cx, expected);
}

#[test]
fn manuscript_navigation_and_cache_3000() {
    fixture(3000, true);
}

#[test]
fn manuscript_switch_back_first_frame_12000() {
    fixture(12000, false);
}
