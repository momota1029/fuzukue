//! Timing of one keystroke in a full window. It needs no server:
//! `cargo test --release --features headless-shot ... -- --ignored --nocapture keystroke`.
use super::*;
use fuzukue_v3::{Phase, Turn, Worker};
use gpui_kit::{point, EntityInputHandler as _};

#[test]
#[ignore = "timing"]
fn keystroke_time_by_length() {
    fn turns(count: usize) -> Vec<Turn> {
        (0..count)
            .map(|i| Turn {
                id: format!("t{i}"),
                message: format!("第{i}章の議論を見直して、記号の表記をそろえて。"),
                reply: "## 見直した点\n\n空間 $\\Omega$ 上の測度について、**表記**を統一した。\n\n- 仮定を先に述べる\n- $x^2 + y^2$ を評価する\n\n".repeat(4),
                phase: Phase::Done,
                tasks: vec![Worker {
                    task: format!("Command · {i}"),
                    report: Some("- `main.yu`\n- ok\n".repeat(6)),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .collect()
    }

    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx| {
            gpui_kit::init(cx);
            math_render::init(cx);
            for (chat, turn_count, paragraphs, sentences) in [
                (true, 1, 0, 1),
                (true, 100, 0, 1),
                (false, 0, 50, 1),
                (false, 0, 500, 1),
                (false, 0, 50, 10),
                (false, 0, 50, 40),
                (false, 0, 2500, 1),
                (false, 100, 500, 1),
            ] {
                let profile = tempfile::tempdir().unwrap();
                let endpoint = Endpoint::new("127.0.0.1:9".parse().unwrap(), None).unwrap();
                let config = Settings {
                    launch: connections::Launch { choice: None, wsl: None },
                    servers: file_dialog::Servers {
                        current: 0,
                        items: vec![("local".into(), endpoint.clone())],
                    },
                    addr: endpoint.address(),
                    endpoint,
                    profile: profile.path().to_owned(),
                    app: None,
                    file: if chat { DIALOGUE.into() } else { "main.yu".into() },
                    local: false,
                };
                let (window, desk) = gpui_kit::open_window(
                    WindowOptions {
                        show: false,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(1360.), px(866.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |w, cx| {
                        let style = appearance::Style::load(profile.path(), w, cx);
                        let host = gpui_kit::WeakEntity::new_invalid();
                        cx.new(|cx| Desk::new(config, host, true, style, w, cx))
                    },
                )
                .unwrap();
                let sentence = "確率空間 $\\Omega$ 上の測度について、記号の表記を統一する。The proof of the lemma uses the assumption stated above.";
                let source = format!("{}\n\n", sentence.repeat(sentences)).repeat(paragraphs);
                let middle = source.len() / 2;
                let input = window
                    .update(cx, |_, w, cx| {
                        desk.update(cx, |s, cx| {
                            s.chat = turns(turn_count);
                            s.panes = view::Panes::Both;
                            s.online = true;
                            if !chat {
                                s.known.source = "revision".into();
                                s.set_base(source.clone());
                                replace(&s.source, &source, w, cx);
                                s.source.update(cx, |e, cx| {
                                    e.set_selected_range(middle..middle, cx)
                                });
                            }
                            cx.notify();
                            (s.source.clone(), s.prompt.clone())
                        })
                    })
                    .unwrap();
                let mut edit = vec![];
                let mut draw = vec![];
                let mut tick = vec![];
                for i in 0..35 {
                    let start = Instant::now();
                    window
                        .update(cx, |_, w, cx| {
                            if chat {
                                input.1.update(cx, |e, cx| {
                                    e.replace_text_in_range(None, "あ", w, cx)
                                });
                            } else {
                                input.0.update(cx, |e, cx| {
                                    e.replace_text_in_range(None, "あ", w, cx)
                                });
                            }
                        })
                        .unwrap();
                    let typed = Instant::now();
                    window.update(cx, |_, w, cx| w.draw(cx).clear(cx)).unwrap();
                    let drawn = Instant::now();
                    window
                        .update(cx, |_, _, cx| {
                            desk.update(cx, |s, cx| {
                                for _ in 0..3 {
                                    std::hint::black_box(s.dirty(cx));
                                }
                            })
                        })
                        .unwrap();
                    if i >= 10 {
                        edit.push((typed - start).as_secs_f64() * 1000.);
                        draw.push((drawn - typed).as_secs_f64() * 1000.);
                        tick.push(drawn.elapsed().as_secs_f64() * 1000.);
                    }
                }
                for list in [&mut edit, &mut draw, &mut tick] {
                    list.sort_by(f64::total_cmp);
                }
                eprintln!(
                    "KEY chat={chat} turns={turn_count} source={}KB line={}: edit {:.2} draw {:.2} dirty*3 {:.2} ms",
                    source.len() / 1000,
                    sentence.chars().count() * sentences,
                    edit[12],
                    draw[12],
                    tick[12],
                );
                let _ = window.update(cx, |_, w, _| w.remove_window());
            }
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
