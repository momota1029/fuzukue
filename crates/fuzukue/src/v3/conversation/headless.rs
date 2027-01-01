//! Native selection over a user message and reply in a narrow Inbox.
use super::{conversation, Phase, Turn};
use gpui_kit::{
    component::v_flex, point, prelude::*, px, size, App, Bounds, Context, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem, PlatformInput, ScrollDelta,
    ScrollEvent, Window, WindowBounds, WindowOptions,
};

struct Chat;

impl Render for Chat {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let turn = |id: &str, message: &str, reply: &str| Turn {
            id: id.to_owned(),
            message: message.into(),
            reply: reply.into(),
            phase: Phase::Done,
            ..Default::default()
        };
        let turns = [
            turn("code", "```yu\n  say \"$a$\"\n```", "$$\nx^2\n$$"),
            turn("text", "What's **new**?", "See `note` and $x$."),
        ];
        v_flex().size_full().child(conversation(
            ":dialogue",
            &turns,
            false,
            true,
            "studio",
            None,
            None,
            Some(|_, _, _, _, _| {}),
            w,
            cx,
        ))
    }
}

#[test]
fn drag_copies_markdown_across_the_two_messages_and_code_copies_literally() {
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            cx.set_global(gpui_shot::ShotClipboard::default());
            crate::math_render::init(cx);
            let (window, _) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(310.), px(680.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| Chat),
            )
            .unwrap();
            window
                .update(cx, |_, window, cx| {
                    window.draw(cx).clear(cx);
                    let question = window.shot_element_bounds("v3-question-text").unwrap();
                    assert!(
                        window
                            .shot_element_bounds("v3-answer-code")
                            .unwrap()
                            .bottom()
                            <= question.top()
                    );
                    let answer = window.shot_element_bounds("v3-answer-text").unwrap();
                    let a = point(question.left() + px(17.), question.center().y);
                    let b = point(answer.right() - px(2.), answer.center().y);
                    for event in [
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: a,
                            click_count: 1,
                            ..Default::default()
                        }),
                        PlatformInput::MouseMove(MouseMoveEvent {
                            pressed_button: Some(MouseButton::Left),
                            position: b,
                            ..Default::default()
                        }),
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: b,
                            click_count: 1,
                            ..Default::default()
                        }),
                    ] {
                        window.dispatch_event(event, cx);
                        window.draw(cx).clear(cx);
                    }
                    window.dispatch_keystroke(
                        Keystroke::parse_with_os("ctrl-c", OperatingSystem::Linux).unwrap(),
                        cx,
                    );
                    assert_eq!(
                        cx.read_from_clipboard()
                            .and_then(|item| item.text())
                            .unwrap(),
                        "What's **new**?\n\nSee `note` and $x$."
                    );
                    for (button, expected) in [
                        ("copy-code-v3-user-code-0", "  say \"$a$\""),
                        ("copy-v3-reply-code", "$$\nx^2\n$$"),
                    ] {
                        let position = window.shot_element_bounds(button).unwrap().center();
                        for event in [
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: 1,
                                ..Default::default()
                            }),
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position,
                                click_count: 1,
                                ..Default::default()
                            }),
                        ] {
                            window.dispatch_event(event, cx);
                            window.draw(cx).clear(cx);
                        }
                        assert_eq!(
                            cx.read_from_clipboard()
                                .and_then(|item| item.text())
                                .as_deref(),
                            Some(expected)
                        );
                    }
                })
                .unwrap();
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
}

struct Long(Vec<Turn>);
impl Render for Long {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().size_full().child(conversation(
            ":dialogue",
            &self.0,
            false,
            true,
            "studio",
            None,
            None,
            Some(|_, _, _, _, _| {}),
            w,
            cx,
        ))
    }
}

fn history(count: usize) -> Vec<Turn> {
    (0..count)
        .map(|i| Turn {
            id: format!("t{i}"),
            message: format!("question {i}"),
            // Uneven replies, so that estimates and real heights differ.
            reply: format!("answer {i}\n\n{}", "- *item*\n".repeat(i * 7 % 23)),
            phase: Phase::Done,
            ..Default::default()
        })
        .collect()
}

#[test]
fn long_history_keeps_its_place_and_selects_across_screens() {
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            cx.set_global(gpui_shot::ShotClipboard::default());
            crate::math_render::init(cx);
            let (window, view) = gpui_kit::open_window(
                WindowOptions {
                    show: false,
                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                        point(px(0.), px(0.)),
                        size(px(700.), px(600.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| Long(history(60))),
            )
            .unwrap();
            // Finish each frame as the event loop does. The selection orders
            // newly laid out text after the frame.
            let step = |cx: &mut App, event: Option<PlatformInput>| {
                window
                    .update(cx, |_, window, cx| {
                        if let Some(event) = event {
                            window.dispatch_event(event, cx);
                        }
                        view.update(cx, |_, cx| cx.notify());
                        window.draw(cx).clear(cx);
                    })
                    .unwrap()
            };
            let answer = |cx: &mut App, i: usize| {
                window
                    .update(cx, |_, window, _| {
                        window.shot_element_bounds(&format!("v3-answer-t{i}"))
                    })
                    .unwrap()
            };
            let wheel = |y: f32| {
                Some(PlatformInput::Scroll(ScrollEvent {
                    position: point(px(350.), px(300.)),
                    delta: ScrollDelta::Pixels(point(px(0.), px(y))),
                    ..Default::default()
                }))
            };
            for _ in 0..3 {
                step(cx, None);
            }
            // Opens at the end, without laying out the beginning.
            let last = answer(cx, 59).unwrap();
            assert!(last.bottom() <= px(600.));
            assert!(answer(cx, 0).is_none());
            // Each wheel step moves the text by exactly that much, although
            // rows above are measured on the way.
            for _ in 0..80 {
                let old = (0..60).find_map(|i| {
                    answer(cx, i)
                        .filter(|b| b.top() > px(0.) && b.top() < px(400.))
                        .map(|b| (i, b.top()))
                });
                step(cx, wheel(60.));
                if let Some((i, old)) = old {
                    let moved = answer(cx, i).unwrap().top() - old;
                    assert!((moved - px(60.)).abs() < px(1.), "row {i} moved {moved:?}");
                }
            }
            assert!(answer(cx, 59).is_none());
            for _ in 0..10 {
                step(cx, wheel(-900.));
            }
            assert_eq!(answer(cx, 59), Some(last));

            // Hold the pointer at the end and wheel up several screens.
            let start = point(last.left() + px(30.), last.bottom() - px(11.));
            let end = point(last.left() + px(30.), px(300.));
            let drag = |x: f32| {
                Some(PlatformInput::MouseMove(MouseMoveEvent {
                    pressed_button: Some(MouseButton::Left),
                    position: end + point(px(x), px(0.)),
                    ..Default::default()
                }))
            };
            step(
                cx,
                Some(PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: start,
                    click_count: 1,
                    ..Default::default()
                })),
            );
            step(cx, drag(0.));
            for _ in 0..40 {
                step(cx, wheel(100.));
            }
            step(cx, drag(1.));
            step(
                cx,
                Some(PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: end,
                    click_count: 1,
                    ..Default::default()
                })),
            );
            let copied = window
                .update(cx, |_, window, cx| {
                    window.dispatch_keystroke(
                        Keystroke::parse_with_os("ctrl-c", OperatingSystem::Linux).unwrap(),
                        cx,
                    );
                    cx.read_from_clipboard().and_then(|item| item.text())
                })
                .unwrap()
                .unwrap();
            let mut place = 0;
            for i in 51..60 {
                for kind in ["question", "answer"] {
                    let found = copied.find(&format!("{kind} {i}"));
                    assert!(found.is_some_and(|at| at >= place), "{kind} {i}: {copied}");
                    place = found.unwrap();
                }
            }
            assert!(!copied.contains("question 40"));

            // Another press releases the rows kept for that selection.
            step(cx, wheel(-9000.));
            for event in [
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: start,
                    click_count: 1,
                    ..Default::default()
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: start,
                    click_count: 1,
                    ..Default::default()
                }),
            ] {
                step(cx, Some(event));
            }
            assert!(answer(cx, 50).is_none());
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
}

/// Timing only: `cargo test --release ... -- --ignored --nocapture draw_time`.
#[test]
#[ignore = "timing"]
fn draw_time_by_history_length() {
    crate::test_app::headless()
        .with_assets(gpui_kit::assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            crate::math_render::init(cx);
            for count in [1, 10, 50, 150] {
                let turns = (0..count)
                    .map(|i| Turn {
                        id: format!("t{i}"),
                        message: format!("第{i}章の議論を見直して、記号の表記をそろえて。"),
                        reply: "## 見直した点\n\n確率空間 $\\Omega$ 上の測度について、**記号の表記**を統一したよ。\n\n- 補題の仮定を `body.tex` で先に述べる\n- 証明の終わりで $x^2 + y^2$ を評価する\n\n続く段落では前の章の結果を引用し、読者が定義に戻らなくても読めるようにした。\n\n".repeat(3),
                        phase: Phase::Done,
                        ..Default::default()
                    })
                    .collect();
                let (window, view) = gpui_kit::open_window(
                    WindowOptions {
                        show: false,
                        window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                            point(px(0.), px(0.)),
                            size(px(900.), px(800.)),
                        ))),
                        ..Default::default()
                    },
                    cx,
                    |_, cx| cx.new(|_| Long(turns)),
                )
                .unwrap();
                let _ = window.update(cx, |_, window, cx| {
                    for _ in 0..3 {
                        window.draw(cx).clear(cx);
                    }
                    let mut times = vec![];
                    for _ in 0..25 {
                        view.update(cx, |_, cx| cx.notify());
                        let start = std::time::Instant::now();
                        window.draw(cx).clear(cx);
                        times.push(start.elapsed().as_secs_f64() * 1000.);
                    }
                    times.sort_by(f64::total_cmp);
                    eprintln!("history {count:>3}: median {:.2} ms, max {:.2} ms", times[12], times[24]);
                    window.remove_window();
                });
            }
            cx.spawn(async move |cx| {
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        });
}
