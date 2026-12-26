//! Exercise the actual editor's preedit, commit and undo notifications.
use super::*;
use gpui_kit::{component::input::Editor, Keystroke, OperatingSystem, WindowOptions};

const SOURCE: &str = "🌸前後";
const AT: usize = "🌸前".len();

fn page() -> Page {
    let site = |range, left| Site {
        range,
        kind: Kind::Literal,
        paragraph: 0,
        row: 0,
        top: 0.1,
        bottom: 0.2,
        left,
        right: left + 0.1,
    };
    Page {
        commands: vec![],
        source: SOURCE.into(),
        index: 0,
        count: 1,
        width_pt: 100.,
        height_pt: 100.,
        area: Some(
            serde_json::from_value(serde_json::json!({
                "left":[0,0], "width":100, "bottom":100, "em":10, "leading":14,
                "gutter":0, "wide":[]
            }))
            .unwrap(),
        ),
        sites: vec![
            site(0..4, 0.),
            site(4..AT, 0.1),
            site(AT..SOURCE.len(), 0.2),
        ],
        features: Default::default(),
        slides: Default::default(),
        raster: Raster::new(
            image::RgbaImage::from_pixel(100, 100, image::Rgba([255; 4])),
            Tone::Original,
        ),
    }
}

struct Fixture {
    source: Entity<EditorState>,
    paper: Entity<Paper>,
    changes: usize,
}

impl Render for Fixture {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(400.))
            .child(Editor::new(&self.source).h(px(90.)))
            .child(self.paper.clone())
    }
}

#[test]
fn marked_candidates_stay_on_paper_until_cancellation_or_one_commit() {
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            let (window, fixture) = gpui_kit::open_window(WindowOptions::default(), cx, |w, cx| {
                let source = cx.new(|cx| EditorState::new(w, cx).default_value(SOURCE));
                let paper = cx.new(|cx| Paper::new(source.clone(), w, cx));
                cx.new(|cx: &mut Context<Fixture>| {
                    cx.subscribe(&source, |f, _, ev: &InputEvent, _| {
                        if matches!(ev, InputEvent::Change) {
                            f.changes += 1;
                        }
                    })
                    .detach();
                    Fixture {
                        source,
                        paper,
                        changes: 0,
                    }
                })
            })
            .unwrap();
            let source = fixture.read(cx).source.clone();
            let paper = fixture.read(cx).paper.clone();
            window
                .update(cx, |_, w, cx| {
                    paper.update(cx, |p, cx| p.show(page(), w, cx));
                    source.update(cx, |s, cx| {
                        s.focus(w, cx);
                        s.set_selected_range(AT..AT, cx);
                    });
                    w.draw(cx).clear(cx);
                })
                .unwrap();

            let mark = |cx: &mut App, text: &str| {
                window
                    .update(cx, |_, w, cx| {
                        source.update(cx, |s, cx| {
                            s.replace_and_mark_text_in_range(None, text, Some(1..1), w, cx);
                        })
                    })
                    .unwrap();
            };
            let check = |cx: &mut App, text: &str, composing: bool, changes| {
                assert_eq!(fixture.read(cx).changes, changes);
                let p = paper.read(cx);
                assert_eq!(p.marked, composing.then_some(AT..AT + text.len()));
                let expected = format!("🌸前{text}後");
                assert_eq!(source.read(cx).text().to_string(), expected);
                assert!(p.sites(cx).is_some());
                if text.is_empty() {
                    assert!(p.local.is_none());
                } else {
                    let projection = p.local.as_ref().unwrap();
                    assert_eq!(projection.source, expected);
                    let painted = projection
                        .ops
                        .iter()
                        .filter_map(|op| match op {
                            ink::Op::Text { text, .. } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<String>();
                    assert_eq!(painted, text);
                }
                window
                    .update(cx, |_, w, cx| {
                        w.draw(cx).clear(cx);
                        assert!(w.shot_element_bounds("yumark-caret").is_some());
                    })
                    .unwrap();
            };
            // The intermediate Latin keystroke in 前n後 takes a quarter
            // em on each side. Neither gap is part of the marked text.
            mark(cx, "n");
            check(cx, "n", true, 0);
            {
                let local = paper.read(cx).local.as_ref().unwrap();
                let ink = local
                    .ops
                    .iter()
                    .find_map(|op| match op {
                        ink::Op::Text { rect, .. } => Some(*rect),
                        _ => None,
                    })
                    .unwrap();
                assert!((ink.left - 0.225).abs() < 0.0001);
                assert!((local.sites[3].left - ink.right - 0.025).abs() < 0.0001);
            }
            mark(cx, "にほん");
            check(cx, "にほん", true, 0);
            // Recolor the accepted page without committing the marked text,
            // replacing the projection or losing the caret.
            for (tone, expected) in [(Tone::Inverted, [0, 0, 0, 255]), (Tone::Original, [255; 4])] {
                cx.set_global(tone);
                cx.refresh_windows();
                check(cx, "にほん", true, 0);
                let raster = &paper.read(cx).page.as_ref().unwrap().raster;
                assert_eq!(&raster.image.as_bytes(0).unwrap()[..4], &expected);
            }
            assert!((paper.read(cx).local.as_ref().unwrap().sites[2].left - 0.2).abs() < 0.0001);
            mark(cx, "日本");
            check(cx, "日本", true, 0);
            // A page composed before the first mark must not hide the candidate.
            window
                .update(cx, |_, w, cx| {
                    paper.update(cx, |p, cx| p.show(page(), w, cx))
                })
                .unwrap();
            check(cx, "日本", true, 0);
            mark(cx, "");
            check(cx, "", false, 0);
            // An editor can temporarily displace a selection. Cancellation
            // must restore its original text without committing an edit.
            window
                .update(cx, |_, _, cx| {
                    source.update(cx, |s, cx| s.set_selected_range(AT..SOURCE.len(), cx));
                })
                .unwrap();
            mark(cx, "か");
            assert!(paper.read(cx).composing());
            mark(cx, "");
            check(cx, "", false, 0);
            window
                .update(cx, |_, _, cx| {
                    source.update(cx, |s, cx| s.set_selected_range(AT..AT, cx));
                })
                .unwrap();
            mark(cx, "に");
            window
                .update(cx, |_, w, cx| {
                    source.update(cx, |s, cx| {
                        s.replace_text_in_range(None, "日", w, cx);
                        s.unmark_text(w, cx);
                    })
                })
                .unwrap();
            check(cx, "日", false, 1);
            window
                .update(cx, |_, w, cx| {
                    w.dispatch_keystroke(
                        Keystroke::parse_with_os("ctrl-z", OperatingSystem::Linux).unwrap(),
                        cx,
                    );
                })
                .unwrap();
            // GPUI can emit multiple notifications when replaying one
            // transaction. A single Undo must restore all of the old text.
            let after_undo = fixture.read(cx).changes;
            assert!(after_undo > 1);
            check(cx, "", false, after_undo);
            mark(cx, "語");
            check(cx, "語", true, after_undo);
            window
                .update(cx, |_, w, cx| {
                    source.update(cx, |s, cx| s.unmark_text(w, cx))
                })
                .unwrap();
            check(cx, "語", false, after_undo + 1);
            cx.spawn(async move |cx| cx.update(|cx| cx.quit())).detach();
        });
}
