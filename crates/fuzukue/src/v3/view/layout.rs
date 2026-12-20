use super::*;
use gpui_kit::{canvas, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent};
use std::path::Path;

const DEFAULT: [f32; 2] = [222., 310.];
const MIN: [f32; 2] = [180., 220.];
const MAX: f32 = 650.;
const FILE: &str = "desk-layout.json";

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct Layout {
    preferred: [f32; 2],
    pub(super) invite: bool,
    #[serde(skip)]
    drag: Option<(bool, f32, f32)>,
}

impl Layout {
    pub(crate) fn load(profile: &Path) -> Self {
        std::fs::read(profile.join(FILE))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(Self {
                preferred: DEFAULT,
                invite: true,
                drag: None,
            })
    }
    fn fit(&self, window: f32) -> (f32, f32) {
        let available = (window - 430.).max(MIN[0] + MIN[1]);
        let left = self.preferred[0].clamp(MIN[0], MAX.min(available - MIN[1]));
        let right = self.preferred[1].clamp(MIN[1], MAX.min(available - left));
        (left, right)
    }
    pub(super) fn widths(&self, w: &Window) -> (f32, f32) {
        self.fit(w.viewport_size().width.into())
    }
    pub(super) fn dragging(&self) -> bool {
        self.drag.is_some()
    }
}

impl Desk {
    pub(super) fn save_layout(&mut self) {
        self.layout.drag = None;
        let profile = &self.config.profile;
        let save = || -> Result<()> {
            let mut tmp = tempfile::NamedTempFile::new_in(profile)?;
            serde_json::to_writer(&mut tmp, &self.layout)?;
            tmp.persist(profile.join(FILE))?;
            Ok(())
        };
        if let Err(err) = save() {
            self.status = err.to_string();
        }
    }
    pub(super) fn github_invite(&self, cx: &Cx) -> impl IntoElement {
        v_flex()
            .mx_2()
            .mb_2()
            .p_2()
            .gap_1()
            .flex_none()
            .rounded_lg()
            .bg(rgb(SOFT))
            .child(
                h_flex()
                    .child(div().font_semibold().text_color(rgb(GREEN)).child("GitHub"))
                    .child(div().flex_1())
                    .child(btn("hide-github", "×", false, cx, |s, _, _| {
                        s.layout.invite = false;
                        s.save_layout()
                    })),
            )
            .child(label(tr!("v3-gh-invite")).whitespace_normal())
            .child(btn(
                "first-github",
                tr!("v3-gh-begin"),
                false,
                cx,
                |s, w, cx| s.open_github(w, cx),
            ))
    }
    fn resize(&mut self, x: f32, finish: bool, w: &Window, cx: &mut Cx) {
        let Some((left, base, width)) = self.layout.drag else {
            return;
        };
        let (a, b) = self.layout.widths(w);
        let i = usize::from(!left);
        let remaining = f32::from(w.viewport_size().width) - 430. - if left { b } else { a };
        let target = width + if left { x - base } else { base - x };
        self.layout.preferred[i] = target.round().clamp(MIN[i], remaining.clamp(MIN[i], MAX));
        if finish {
            self.save_layout()
        }
        cx.notify();
        cx.stop_propagation();
    }
}

pub(super) fn handle(left: bool, width: f32, cx: &Cx) -> impl IntoElement {
    div()
        .id(if left {
            "left-divider"
        } else {
            "right-divider"
        })
        .absolute()
        .top_0()
        .h_full()
        .w(px(8.))
        .when(left, |d| d.left(px(width - 4.)))
        .when(!left, |d| d.right(px(width - 4.)))
        .cursor_col_resize()
        .hover(|s| s.bg(gpui_kit::rgba(0x12675940)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |s, e: &MouseDownEvent, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
                if e.click_count == 2 {
                    let i = usize::from(!left);
                    s.layout.preferred[i] = DEFAULT[i];
                    s.save_layout()
                } else {
                    s.layout.drag = Some((left, e.position.x.into(), width));
                }
                cx.notify();
            }),
        )
}

pub(super) fn capture(cx: &Cx) -> impl IntoElement {
    let owner = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, (), window, _| {
            let moving = owner.clone();
            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, w, cx| {
                if phase.capture() {
                    let _ = moving.update(cx, |s, cx| {
                        s.resize(
                            ev.position.x.into(),
                            ev.pressed_button != Some(MouseButton::Left),
                            w,
                            cx,
                        )
                    });
                }
            });
            window.on_mouse_event(move |ev: &MouseUpEvent, phase, w, cx| {
                if phase.capture() && ev.button == MouseButton::Left {
                    let _ = owner.update(cx, |s, cx| s.resize(ev.position.x.into(), true, w, cx));
                }
            });
        },
    )
    .absolute()
    .size(px(0.))
}

// Keep the current choice on the strip. The menu owns a permanent slot
// on the app side and uses one on the Inbox side only when necessary.
pub(super) fn visible(count: usize, slots: usize, active: usize) -> Vec<usize> {
    let mut indices: Vec<_> = (0..count.min(slots)).collect();
    if active < count && active >= slots {
        if let Some(last) = indices.last_mut() {
            *last = active
        }
    }
    indices
}

pub(super) fn dock(
    id: &str,
    title: &str,
    icon: impl Into<Option<Icon>>,
    active: bool,
    cx: &Cx,
    f: impl Fn(&mut Desk, &mut Window, &mut Cx) + 'static,
) -> AnyElement {
    use gpui_kit::component::button::{Button, ButtonVariants as _};
    let color = match id {
        "tool-1" => 0x4167a0,
        "tool-2" => 0x995322,
        "tool-3" => 0x754999,
        "dialogue" => 0x276780,
        "apps" => 0x516469,
        _ => GREEN,
    };
    let button = Button::new(id.to_owned()).ghost().size(px(31.));
    let button = match icon.into() {
        Some(icon) => button.icon(icon.with_size(px(19.)).text_color(rgb(color))),
        None => button.label(title.trim().chars().take(1).collect::<String>()),
    };
    v_flex()
        .flex_none()
        .items_center()
        .w(px(33.))
        .gap(px(2.))
        .pt(px(3.))
        .child(
            div()
                .id(format!("dock-{id}"))
                .rounded_lg()
                .bg(rgb(if active { SOFT } else { 0xf3f6f5 }))
                .hover(|s| s.bg(rgb(0xddebe8)))
                .child(
                    button
                        .tooltip(title.to_owned())
                        .accessibility_label(title.to_owned())
                        .on_click(cx.listener(move |s, _, w, cx| {
                            f(s, w, cx);
                            cx.notify()
                        })),
                ),
        )
        .child(
            div()
                .w(px(6.))
                .h(px(3.))
                .rounded_full()
                .when(active, |d| d.bg(rgb(color))),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overflow_keeps_the_current_entry_visible() {
        assert_eq!(visible(7, 3, 5), [0, 1, 5]);
        assert_eq!(visible(7, 3, 1), [0, 1, 2]);
        assert_eq!(visible(2, 3, 1), [0, 1]);
        assert!(visible(2, 0, 1).is_empty());
    }
    #[test]
    fn narrow_desk_does_not_lose_preferred_widths() {
        let dir = tempfile::tempdir().unwrap();
        let mut layout = Layout::load(dir.path());
        layout.preferred = [350., 470.];
        assert_eq!(layout.fit(1000.), (350., 220.));
        assert_eq!(layout.fit(1400.), (350., 470.));
        assert_eq!(layout.fit(680.), (180., 220.));
    }
}
