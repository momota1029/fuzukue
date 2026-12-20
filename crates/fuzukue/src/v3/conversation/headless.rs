//! Native selection over a user message and reply in a narrow Inbox.
use super::{conversation, Phase, Turn};
use gpui_kit::{
    component::v_flex, point, prelude::*, px, size, App, Bounds, Context, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, OperatingSystem, PlatformInput, Window,
    WindowBounds, WindowOptions,
};

struct Chat;

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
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
            Some(|_, _, _, _, _| {}),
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
