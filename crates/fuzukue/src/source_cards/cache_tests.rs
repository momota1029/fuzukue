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
        content_hash: format!("content-{index}"), revision: format!("revision-{index}"), bytes: 25, first_span: None, extra_spans: Vec::new(), numbers: Default::default(),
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
        let sidebar = window.shot_element_bounds("workbench-sidebar").unwrap();
        let header = window.shot_element_bounds("manuscript-edit-header").unwrap();
        assert_eq!(sidebar.top(), title_bar.bottom());
        assert_eq!(header.top(), sidebar.top());
        assert!(header.left() >= sidebar.right());
        assert_eq!(header.size.height, gpui_pdf::PANE_HEADER_HEIGHT);
        for id in ["source-cards-hide", "manuscript-edit-name"] {
            assert!(header.contains(&window.shot_element_bounds(id).unwrap().center()));
        }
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
            location: SourceCardAnchorLocation::Single(SourceCardAnchorPart {
                unit: expected.key.clone(), revision: "fixture".into(),
                range: SourceRange { start: 0, end: 3 },
            }),
            quote: "One".into(),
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
    assert!(window.shot_element_bounds("manuscript-edit-header").is_none());
    let title_bar = window.shot_element_bounds("workbench-title-bar").unwrap();
    let sidebar = window.shot_element_bounds("workbench-sidebar").unwrap();
    let header = window.shot_element_bounds("source-pane-header").unwrap();
    let search = window.shot_element_bounds("title-bar-search").unwrap();
    assert!(title_bar.contains(&search.center()));
    assert_eq!(sidebar.top(), title_bar.bottom());
    assert_eq!(header.top(), sidebar.top());
    assert!(header.left() >= sidebar.right());
    for id in ["source-cards-show", "tex-document-name", "tex-save", "tex-forward-search", "tex-document-close"] {
        let bounds = window.shot_element_bounds(id).unwrap();
        assert!(header.contains(&bounds.center()), "{id} is outside the Source header");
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
    let card = format!("source-card-body-{}", expected.item);
    let viewport = window.shot_element_bounds("source-cards-viewport").unwrap();
    let card_offset = window.shot_element_bounds(&card).unwrap().top() - viewport.top();

    view.update(cx, |view, cx| view.workspace_selected("secondary".into(), false, window, cx));
    draw(window, cx);
    assert!(!view.read(cx).source_cards_visible());
    view.update(cx, |view, cx| {
        view.open_workspace_sidebar_material(Some(WORKSPACE.into()), String::new(), Material::tex(ROOT), window, cx);
    });
    draw(window, cx);
    assert_eq!(view.read(cx).workspaces.active.as_deref(), Some("secondary"));
    let preview = window.shot_element_bounds("workspace-manuscript-preview").unwrap();
    let preview_offset = window.shot_element_bounds(&card).unwrap().top()
        - (preview.top() + gpui_pdf::PANE_HEADER_HEIGHT);
    assert_eq!(preview_offset, card_offset);
    assert!(window.shot_element_bounds("tex-composer-viewport").is_some());
    assert!(window.shot_element_bounds("chat-input").is_some());
    click(window, cx, "source-cards-hide");
    assert!(window.shot_element_bounds("workspace-manuscript-preview").is_some());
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
    assert!(!book.can_anchor(), "cached content cannot be annotated before revalidation");
    let request = book.open.unwrap();
    let mut summary = book.summary.clone().unwrap();
    summary.resources = None;
    summary.math_macros = None;
    assert!(messages.try_iter().map(unscoped).any(|message| matches!(message,
        ClientMsg::OpenSourceCards { request: id, preview: Some(preview), .. }
        if id == request && preview.generation == Some(summary.generation))));
    event(view, window, cx, ServerEvent::SourceCards {
        request: Some(request), root: Some(ROOT.into()), candidates: vec![], summary: Some(summary),
        page: None, issue: None,
    });
    assert!(view.read(cx).source_cards.book.as_ref().unwrap().can_anchor());
    assert_cards(view, window, cx, expected);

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

#[test]
fn bookmarked_manuscript_paints_before_the_full_index_and_keeps_position() {
    with_workbench(|view, window, cx| {
        let scratch = tempfile::tempdir().unwrap();
        let (out, messages) = mpsc::channel();
        view.update(cx, |view, cx| {
            view.status = ConnectionStatus::Connected;
            view.protocol = fuzukue_proto::SOURCE_CARDS_BOOKMARK_PROTOCOL;
            view.out = out.into();
            view.appearance.isolate_shot_settings(scratch.path().join("settings.toml"));
            view.clear_materials(cx);
        });
        open_root(view, window, cx, ROOT, &messages);
        let all = rows(64);
        let position = Bookmark { key: all[32].key.clone(), item: 32, offset: 0. };
        view.update(cx, |view, cx| {
            view.source_cards.book.as_mut().unwrap().bookmark = Some(position.clone());
            view.open_source_cards(cx);
        });
        let request = messages.try_iter().map(unscoped).find_map(|message| match message {
            ClientMsg::OpenSourceCards { request, preview: Some(preview), .. } if preview.bookmark.is_some() => {
                let bookmark = preview.bookmark.unwrap();
                assert_eq!((bookmark.key, bookmark.item), (position.key.clone(), position.item));
                Some(request)
            }
            _ => None,
        }).unwrap();
        let page = |request, offset, rows| ServerEvent::SourceCards {
            request: Some(request), root: Some(ROOT.into()), candidates: Vec::new(),
            summary: Some(summary(all.len())), issue: None,
            page: Some(Arc::new(SourceCardsPage { offset, next: None, rows })),
        };
        let bodies = all[32..48].iter().map(|row| Arc::new(SourceCardBody {
            key: row.key.clone(), text: "A previewed observation with $x^2$.".into(), spans: Vec::new(),
        })).collect();
        event(view, window, cx, page(request, 32, SourceCardsRows::Preview { index: all[32..48].to_vec(), bodies }));
        assert!(!view.read(cx).source_cards.book.as_ref().unwrap().ready);
        assert_cards(view, window, cx, &position);
        let request = messages.try_iter().map(unscoped).find_map(|message| match message {
            ClientMsg::ReadSourceCards { request, offset: 0, list: SourceCardsList::Index, .. } => Some(request),
            _ => None,
        }).unwrap();
        event(view, window, cx, page(request, 0, SourceCardsRows::Index(all.clone())));
        assert!(view.read(cx).source_cards.book.as_ref().unwrap().ready);
        assert_cards(view, window, cx, &position);
    });
}

#[test]
fn manuscript_single_pane_uses_the_visible_documents_header() {
    with_workbench(|view, window, cx| {
        let scratch = tempfile::tempdir().unwrap();
        let (out, messages) = mpsc::channel();
        view.update(cx, |view, cx| {
            view.status = ConnectionStatus::Connected;
            view.out = out.into();
            view.appearance.isolate_shot_settings(scratch.path().join("settings.toml"));
            view.clear_materials(cx);
        });
        open_root(view, window, cx, ROOT, &messages);
        window.resize(gpui_kit::size(px(630.), px(830.)));
        window.bounds_changed(cx);
        draw(window, cx);
        click(window, cx, "source-cards-hide");

        let long_source = format!("draft/parts/{}.tex", "measurement-".repeat(12));
        view.update(cx, |view, cx| {
            view.open_synced_tex(long_source.clone(), crate::source::SourceCenter::MappedByte(0), window, cx);
            view.complete_source_load_for_shot(view.source.active_id().unwrap(), SOURCE, window, cx);
        });
        draw(window, cx);
        assert_eq!(view.read(cx).source.active_path(), Some(long_source.as_str()));
        assert!(window.shot_element_bounds("pdf-pane-header").is_none());
        let source = window.shot_element_bounds("source-pane-header").unwrap();
        let name = window.shot_element_bounds("tex-document-name").unwrap();
        assert!(name.size.width > px(0.) && name.size.width < px(480.));
        for id in ["source-cards-show", "tex-editor-pdf", "tex-save", "tex-forward-search", "tex-document-close"] {
            let bounds = window.shot_element_bounds(id).unwrap();
            assert!(bounds.left() >= source.left() && bounds.right() <= source.right(), "{id} is clipped");
            assert!(source.contains(&bounds.center()));
        }

        click(window, cx, "tex-editor-pdf");
        assert!(window.shot_element_bounds("source-pane-header").is_none());
        assert!(window.shot_element_bounds("tex-document-name").is_none());
        let pdf = window.shot_element_bounds("pdf-pane-header").unwrap();
        assert_eq!((pdf.top(), pdf.size.height), (source.top(), source.size.height));
        for id in ["source-cards-show", "tex-editor-source", "pdf-document-name"] {
            assert!(pdf.contains(&window.shot_element_bounds(id).unwrap().center()));
        }

        click(window, cx, "source-cards-show");
        let edit = window.shot_element_bounds("manuscript-edit-header").unwrap();
        assert_eq!((edit.top(), edit.size.height), (source.top(), source.size.height));
        assert!(edit.contains(&window.shot_element_bounds("manuscript-edit-name").unwrap().center()));
        assert!(window.shot_element_bounds("pdf-pane-header").is_none());
        assert!(window.shot_element_bounds("source-pane-header").is_none());
        click(window, cx, "source-cards-hide");
        click(window, cx, "tex-editor-source");
        assert_eq!(window.shot_element_bounds("source-pane-header"), Some(source));
    });
}

#[test]
fn manuscript_views_center_the_matching_file_and_keep_exact_round_trips() {
    const CHILD: &str = "draft/parts/results.tex";
    const COUNT: usize = 44;
    let passage_line = |index| 12 + index * 4;
    with_workbench(move |view, window, cx| {
        use gpui_kit::base::input::{Rope, RopeExt as _};

        let scratch = tempfile::tempdir().unwrap();
        let (out, messages) = mpsc::channel();
        view.update(cx, |view, cx| {
            view.status = ConnectionStatus::Connected;
            view.out = out.into();
            view.appearance.isolate_shot_settings(scratch.path().join("settings.toml"));
            view.clear_materials(cx);
        });
        open_root(view, window, cx, ROOT, &messages);
        let mut source = String::new();
        for line in 0..(passage_line(COUNT) + 30) {
            if line >= passage_line(0) && (line - passage_line(0)) % 4 == 0 {
                source.push_str(&format!("Passage number {}.\n", (line - passage_line(0)) / 4));
            } else {
                source.push_str("% Supplementary line\n");
            }
        }
        let rope = Rope::from(source.as_str());
        let mut index = rows(COUNT);
        let mut bodies = Vec::new();
        for (i, row) in index.iter_mut().enumerate() {
            let start = rope.line_start_offset(passage_line(i));
            let end = rope.line_end_offset(passage_line(i));
            let span = fuzukue_proto::SourceCardSpan {
                path: "parts/results.tex".into(), range: SourceRange { start, end },
            };
            if i == 28 {
                Arc::make_mut(row).first_span = Some(fuzukue_proto::SourceCardSpan {
                    path: "main.tex".into(), range: SourceRange { start: 0, end: 0 },
                });
                Arc::make_mut(row).extra_spans.push(span.clone());
            } else {
                Arc::make_mut(row).first_span = Some(span.clone());
            }
            bodies.push(Arc::new(SourceCardBody {
                key: row.key.clone(), text: source[start..end].into(), spans: vec![span],
            }));
        }
        let request = view.read(cx).source_cards.book.as_ref().unwrap().open.unwrap();
        event(view, window, cx, ServerEvent::SourceCards {
            request: Some(request), root: Some(ROOT.into()), candidates: Vec::new(),
            summary: Some(summary(COUNT)), issue: None, page: Some(Arc::new(SourceCardsPage {
                offset: 0, next: None, rows: SourceCardsRows::Index(index),
            })),
        });
        let delayed_body = bodies[28].clone();
        view.update(cx, |view, cx| {
            let book = view.source_cards.book.as_mut().unwrap();
            for (i, body) in bodies.into_iter().enumerate().filter(|(i, _)| *i != 28) {
                book.set_body(i, body, cx);
            }
            book.list.scroll_to(ListOffset { item_ix: 12, offset_in_item: px(11.25) });
            cx.notify();
        });
        draw(window, cx);
        let (origin, first_line) = {
            let book = view.read(cx).source_cards.book.as_ref().unwrap();
            let center = book.list.viewport_bounds().center();
            let i = book.list.visible_item_range().find(|i| {
                book.list.bounds_for_item(*i).is_some_and(|bounds| bounds.contains(&center))
            }).unwrap();
            (book.list.logical_scroll_top(), passage_line(i))
        };

        click(window, cx, "source-cards-hide");
        assert_eq!(view.read(cx).source.active_path(), Some(CHILD));
        assert_eq!(view.read(cx).tex_document().unwrap().root, ROOT);
        click(window, cx, "source-cards-show");
        assert_eq!(view.read(cx).source_cards.book.as_ref().unwrap().list.logical_scroll_top(), origin);
        click(window, cx, "source-cards-hide");
        view.update(cx, |view, cx| {
            let id = view.source.active_id().unwrap();
            view.complete_source_load_for_shot(id, &source, window, cx);
        });
        draw(window, cx);
        let editor = view.read(cx).source.active_editor().unwrap().clone();
        assert_eq!(editor.read(cx).viewport_center_line(), Some(first_line));
        assert!(messages.try_iter().map(unscoped).any(|message| matches!(
            message, ClientMsg::TexForwardSync { path, line, .. } if path == CHILD && line == first_line + 1
        )));
        let source_origin = editor.read(cx).scroll_offset();
        for _ in 0..3 {
            click(window, cx, "source-cards-show");
            assert_eq!(view.read(cx).source_cards.book.as_ref().unwrap().list.logical_scroll_top(), origin);
            click(window, cx, "source-cards-hide");
            assert_eq!(editor.read(cx).scroll_offset(), source_origin);
        }
        assert!(!messages.try_iter().map(unscoped).any(|message| matches!(
            message, ClientMsg::TexForwardSync { .. }
        )));

        let viewport = window.viewport_size();
        let source_height = editor.read(cx).input_bounds().size.height;
        window.resize(gpui_kit::size(viewport.width, viewport.height + px(96.)));
        window.bounds_changed(cx);
        draw(window, cx);
        assert!(editor.read(cx).input_bounds().size.height > source_height);
        let resized_source_origin = editor.read(cx).scroll_offset();
        click(window, cx, "source-cards-show");
        assert_eq!(view.read(cx).source_cards.book.as_ref().unwrap().list.logical_scroll_top(), origin);
        click(window, cx, "source-cards-hide");
        assert_eq!(editor.read(cx).scroll_offset(), resized_source_origin);

        editor.update(cx, |editor, cx| {
            let line = passage_line(28);
            let row = editor.display_map().buffer_line_to_display_row(line);
            let center = editor.input_bounds().size.height / 2.;
            let point = gpui_kit::point(px(0.), center - editor.line_height().unwrap() * (row as f32 + 0.5));
            editor.set_scroll_offset(point, cx);
        });
        draw(window, cx);
        assert_eq!(editor.read(cx).viewport_center_line(), Some(passage_line(28)));
        let moved = editor.read(cx).scroll_offset();
        click(window, cx, "source-cards-show");
        view.update(cx, |view, cx| view.finish_edit_center(ROOT, cx));
        draw(window, cx);
        {
            let book = view.read(cx).source_cards.book.as_ref().unwrap();
            assert!(book.list.visible_item_range().contains(&28));
        }
        view.update(cx, |view, cx| {
            view.source_cards.book.as_mut().unwrap().set_body(28, delayed_body, cx);
            cx.notify();
        });
        draw(window, cx);
        for _ in 0..3 {
            view.update(cx, |view, cx| view.finish_edit_center(ROOT, cx));
            draw(window, cx);
        }
        let new_edit_position = {
            let book = view.read(cx).source_cards.book.as_ref().unwrap();
            let target = book.bodies[&book.rows[28].key].view.read(cx).bounds().center().y;
            assert!((target - book.list.viewport_bounds().center().y).abs() <= px(1.));
            assert_ne!(book.list.logical_scroll_top(), origin);
            book.list.logical_scroll_top()
        };
        click(window, cx, "source-cards-hide");
        assert_eq!(editor.read(cx).scroll_offset(), moved);
        click(window, cx, "source-cards-show");
        assert_eq!(view.read(cx).source_cards.book.as_ref().unwrap().list.logical_scroll_top(), new_edit_position);
    });
}

fn disk_preview(changed: bool) {
    with_workbench(move |view, window, cx| {
        let scratch = tempfile::tempdir().unwrap();
        let (out, messages) = mpsc::channel();
        let all = rows(64);
        let position = Bookmark { key: all[32].key.clone(), item: 32, offset: 0. };
        let body = |text: &str| Arc::new(SourceCardBody {
            key: position.key.clone(), text: text.into(), spans: Vec::new(),
        });
        view.update(cx, |view, cx| {
            view.status = ConnectionStatus::Connected;
            view.protocol = fuzukue_proto::SOURCE_CARDS_BOOKMARK_PROTOCOL;
            view.out = out.into();
            view.http = crate::conn::HttpTarget::for_distribution_test("127.0.0.1:31423".parse().unwrap());
            view.workspaces.active = Some(WORKSPACE.into());
            view.appearance.isolate_shot_settings(scratch.path().join("settings.toml"));
            view.clear_materials(cx);
            let cache = view.manuscript_disk_cache(ROOT).unwrap();
            let mut cached_summary = summary(all.len());
            cached_summary.missing = 1;
            cache.save(&disk_cache::Preview {
                summary: cached_summary, offset: 32, rows: all[32..40].to_vec(),
                bodies: vec![body("A cached observation.")], bookmark: position.clone(),
            }).unwrap();
            view.show_early_manuscript(ROOT, window, cx);
        });
        draw(window, cx);
        assert_cards(view, window, cx, &position);
        assert!(!view.read(cx).source_cards.book.as_ref().unwrap().can_anchor());
        assert!(window.shot_element_bounds("source-card-status").is_some());
        assert!(window.shot_element_bounds("source-card-details").is_none());
        open_root(view, window, cx, ROOT, &messages);
        let request = messages.try_iter().map(unscoped).find_map(|message| match message {
            ClientMsg::OpenSourceCards { request, preview: Some(preview), .. } => {
                assert_eq!(preview.generation, Some(42));
                assert!(preview.include_bodies);
                Some(request)
            }
            _ => None,
        }).unwrap();
        let saved_view = view.update(cx, |view, cx| {
            let book = view.source_cards.book.as_mut().unwrap();
            book.input.update(cx, |input, cx| input.set_value(COMMENT, window, cx));
            book.selection = Some((position.key.clone(), Selection { target: None, offset: Point::default() }));
            book.bodies[&position.key].view.clone()
        });
        view.update(cx, |view, _| view.source_card_draft_request(SourceCardDraftOp::Edit {
            id: "fixture".into(), previous: "Before".into(), text: COMMENT.into(),
        }));
        assert!(!messages.try_iter().map(unscoped).any(|message| matches!(message, ClientMsg::SourceCardDrafts { .. })));

        let mut current = summary(all.len());
        current.missing = 1;
        let mut index = all.clone();
        let page = changed.then(|| {
            current.generation += 1;
            Arc::make_mut(&mut index[33]).revision = "a new revision".into();
            Arc::new(SourceCardsPage {
                offset: 32, next: Some(40),
                rows: SourceCardsRows::Preview { index: index[32..40].to_vec(), bodies: vec![
                    body("A cached observation."),
                    Arc::new(SourceCardBody {
                        key: index[33].key.clone(), text: "A new observation.".into(), spans: Vec::new(),
                    }),
                ] },
            })
        });
        event(view, window, cx, ServerEvent::SourceCards {
            request: Some(request), root: Some(ROOT.into()), candidates: Vec::new(),
            summary: Some(current.clone()), page, issue: None,
        });
        assert_cards(view, window, cx, &position);
        let request = messages.try_iter().map(unscoped).find_map(|message| match message {
            ClientMsg::ReadSourceCards { request, generation, list: SourceCardsList::Index, .. } => {
                assert_eq!(generation, current.generation);
                Some(request)
            }
            _ => None,
        }).unwrap();
        event(view, window, cx, ServerEvent::SourceCards {
            request: Some(request), root: Some(ROOT.into()), candidates: Vec::new(),
            summary: Some(current), issue: None, page: Some(Arc::new(SourceCardsPage {
                offset: 0, next: None, rows: SourceCardsRows::Index(index),
            })),
        });
        let book = view.read(cx).source_cards.book.as_ref().unwrap();
        assert!(book.can_anchor());
        assert_eq!(book.input.read(cx).value(), COMMENT);
        assert_eq!(book.selection.as_ref().unwrap().0, position.key);
        assert_eq!(book.bodies[&position.key].view, saved_view);
        if changed {
            assert_eq!(book.bodies["fixture-33"].source.text, "A new observation.");
        }
        assert_cards(view, window, cx, &position);
        click(window, cx, "source-card-details");
        assert!(window.shot_element_bounds("source-card-details-panel").is_some());
        assert!(messages.try_iter().map(unscoped).any(|message| matches!(
            message, ClientMsg::ReadSourceCards { list: SourceCardsList::Missing, .. }
        )));
    });
}

#[test]
fn disk_preview_revalidates_unchanged_generation_in_place() {
    disk_preview(false);
}

#[test]
fn disk_preview_replaces_changed_generation_in_place() {
    disk_preview(true);
}

#[test]
fn disk_preview_cache_is_private_scoped_bounded_and_corruption_safe() {
    use std::os::unix::fs::PermissionsExt;

    let scratch = tempfile::tempdir().unwrap();
    let cache = |server, workspace: &str, root: &str| {
        disk_cache::Cache::new(scratch.path(), server, workspace, root)
    };
    let row = rows(1).remove(0);
    let preview = disk_cache::Preview {
        summary: summary(1), offset: 0, rows: vec![row.clone()],
        bodies: vec![Arc::new(SourceCardBody { key: row.key.clone(), text: COMMENT.into(), spans: Vec::new() })],
        bookmark: Bookmark { key: row.key.clone(), item: 0, offset: 0. },
    };
    let first = cache([1; 32], WORKSPACE, ROOT);
    first.save(&preview).unwrap();
    assert!(first.load().is_some());
    assert!(cache([2; 32], WORKSPACE, ROOT).load().is_none());
    assert!(cache([1; 32], "another", ROOT).load().is_none());
    assert!(cache([1; 32], WORKSPACE, "another.tex").load().is_none());
    let directory = std::fs::read_dir(scratch.path()).unwrap().next().unwrap().unwrap().path();
    let entries = || std::fs::read_dir(&directory).unwrap().map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "preview"));
    let file = entries().next().unwrap();
    for path in [&directory, &file] {
        assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
    }
    std::fs::write(file, "truncated JSON").unwrap();
    assert!(first.load().is_none());
    for index in 0..20 {
        cache([1; 32], WORKSPACE, &format!("{index}.tex")).save(&preview).unwrap();
    }
    assert_eq!(entries().count(), 12);
}
