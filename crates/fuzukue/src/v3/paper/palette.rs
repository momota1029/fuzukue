//! A selection-local palette. The paper and the hidden source editor keep
//! focus, so a button press can be followed directly by typing or Undo.
use super::{
    format::{Format, Style, Target, STYLES},
    *,
};
use gpui_kit::{
    component::{h_flex, tooltip::Tooltip, WindowExt as _},
    FontWeight,
};

pub(super) fn shortcut(key: &str, shift: bool) -> Option<Format> {
    Some(match (key, shift) {
        ("b", false) => Format::Toggle(Style::Strong),
        ("u", false) => Format::Toggle(Style::Underline),
        ("x", true) => Format::Toggle(Style::Strike),
        ("\\", false) => Format::Clear,
        ("m", true) => Format::Math,
        ("0" | "1" | "2" | "3", false) => Format::Heading(key.parse().ok()?),
        _ => return None,
    })
}

impl Format {
    fn label(self) -> &'static str {
        match self {
            Self::Toggle(Style::Strong) => "B",
            Self::Toggle(Style::Underline) => "U",
            Self::Toggle(Style::Strike) => "S",
            Self::Clear => "Tx",
            Self::Math => "x²",
            Self::Heading(0) => "¶",
            Self::Heading(1) => "H1",
            Self::Heading(2) => "H2",
            Self::Heading(_) => "H3",
        }
    }

    fn hint(self, active: bool) -> &'static str {
        match self {
            Self::Toggle(Style::Strong) => tr!("v3-format-bold"),
            Self::Toggle(Style::Underline) => tr!("v3-format-underline"),
            Self::Toggle(Style::Strike) => tr!("v3-format-strike"),
            Self::Clear => tr!("v3-format-clear"),
            Self::Math if active => tr!("v3-format-unmath"),
            Self::Math => tr!("v3-format-math"),
            Self::Heading(0) => tr!("v3-format-paragraph"),
            Self::Heading(1) => tr!("v3-format-heading-1"),
            Self::Heading(2) => tr!("v3-format-heading-2"),
            Self::Heading(_) => tr!("v3-format-heading-3"),
        }
    }
}

// Prefer free space at the end of a short line. Check the neighbouring
// rows too, since the controls are taller than one line of body text.
fn position(
    sites: &[Site],
    selected: ink::Rect,
    bounds: Bounds<Pixels>,
    viewport: Bounds<Pixels>,
    bar: f32,
) -> Option<(f32, f32)> {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let left = selected.left * width;
    let right = selected.right * width;
    let top = selected.top * height;
    let bottom = selected.bottom * height;
    let start = f32::from(viewport.top() - bounds.top()).max(0.);
    let end = f32::from(viewport.bottom() - bounds.top()).min(height);
    if bottom <= start || top >= end || width < bar + 8. {
        return None;
    }
    let y = (top + bottom) * 0.5 - 18.;
    let band = |at: f32| {
        sites.iter().filter(move |s| {
            s.top * height < at + 40. && s.bottom * height > at - 4. && s.left < s.right
        })
    };
    if bottom - top < 35. && start <= y && y + 36. <= end {
        let (l, r) = band(y).fold((left, right), |(l, r), s| {
            (l.min(s.left * width), r.max(s.right * width))
        });
        if r + bar + 16. <= width && r - right < 160. {
            return Some((r + 12., y));
        }
        if l >= bar + 16. && left - l < 160. {
            return Some((l - bar - 12., y));
        }
    }
    let x = ((left + right - bar) * 0.5).clamp(4., width - bar - 4.);
    let free = |at: f32| !band(at).any(|s| s.left * width < x + bar && s.right * width > x);
    let above = top - 42.;
    let below = bottom + 6.;
    if above >= start && (below + 36. > end || free(above) || !free(below)) {
        Some((x, above))
    } else if below + 36. <= end {
        Some((x, below))
    } else {
        None
    }
}

impl Paper {
    pub(super) fn format_target(&self, w: &Window, cx: &App) -> Option<Target<'_>> {
        let input = self.input.read(cx);
        let page = self.page.as_ref()?;
        if !self.motion.active
            || !input.is_editable()
            || self.selecting.is_some()
            || self.drag.is_some()
            || self.composing()
            || !input.focus_handle(cx).is_focused(w)
        {
            return None;
        }
        if !self.composed_text.matches(input.text(), &page.source) {
            let (text, sites) = self.contents(cx)?;
            let commands = self.local.as_ref()?.style_commands.as_deref()?;
            return Target::new(
                text,
                sites,
                commands,
                page.features.place,
                input.selected_range(),
            );
        }
        Target::new(
            &page.source,
            &page.sites,
            &page.commands,
            page.features.place,
            input.selected_range(),
        )
    }

    pub(super) fn apply_format(
        &mut self,
        action: Format,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if w.has_marked_text(cx) || w.has_active_dialog(cx) {
            return false;
        }
        let Some(edit) = self
            .format_target(w, cx)
            .and_then(|target| target.edit_styled(action, self.italic_variables.get()))
        else {
            return false;
        };
        self.cancel_turn(cx);
        self.close_spelling(cx);
        self.first_press = None;
        self.clicked = None;
        self.motion.reset();
        self.follow_edit();
        self.input.update(cx, |state, cx| {
            let reversed = state.is_selection_reversed();
            state.replace_range_atomically(edit.range, &edit.value, w, cx);
            state.set_selected_range_with_direction(edit.selection, reversed, cx);
            state.focus(w, cx);
        });
        self.project_plain(cx);
        cx.notify();
        true
    }

    pub(super) fn format_bar(
        &self,
        tone: Tone,
        w: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement> {
        let input = self.input.read(cx);
        let selection = input.selected_range();
        if selection.is_empty() {
            return None;
        }
        let target = self.format_target(w, cx)?;
        let actions: Vec<_> = STYLES
            .into_iter()
            .map(Format::Toggle)
            .chain([Format::Clear, Format::Math])
            .chain((0..=3).map(Format::Heading))
            .filter(|a| target.available(*a))
            .collect();
        if actions.is_empty() {
            return None;
        }

        let bounds = self.last_bounds.get()?;
        let view = self.scroll.bounds();
        let sites = self.sites(cx)?;
        let mut hits = sites.iter().filter(|s| {
            s.range.start < selection.end
                && selection.start < s.range.end
                && (s.kind != Kind::Embedding || s.range == selection)
        });
        let first = hits.next()?;
        let (mut x0, mut x1, mut top, mut bottom) =
            (first.left, first.right, first.top, first.bottom);
        for hit in hits {
            x0 = x0.min(hit.left);
            x1 = x1.max(hit.right);
            top = top.min(hit.top);
            bottom = bottom.max(hit.bottom);
        }
        let width = f32::from(bounds.size.width);
        let split = actions
            .iter()
            .position(|a| matches!(a, Format::Heading(_)))
            .filter(|i| *i > 0);
        let padding = if split.is_some() { 17. } else { 8. };
        let button = ((width - padding - 8.) / actions.len() as f32).min(32.);
        if button < 20. {
            return None;
        }
        let total = button * actions.len() as f32 + padding;
        let (x, y) = position(
            sites,
            ink::Rect {
                left: x0,
                right: x1,
                top,
                bottom,
            },
            bounds,
            view,
            total,
        )?;
        let line = tone.color(0xd6e0de, 0x43534f);
        let active = tone.color(0xdaf1e9, 0x254b43);
        let hover = tone.color(0xedf5f2, 0x354540);
        let accent = tone.color(0x095f4f, 0x8ce7c8);
        let muted = tone.color(0x243f39, 0xe0ece8);
        let mut row = h_flex()
            .id("paper-format")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(total))
            .h(px(36.))
            .p(px(3.))
            .rounded_lg()
            .shadow_md()
            .border_1()
            .border_color(line)
            .bg(tone.color(0xffffff, 0x1d2928))
            .cursor_default()
            .on_mouse_down(MouseButton::Left, |_, w, cx| {
                w.prevent_default();
                cx.stop_propagation();
            });
        let generation = self.generation;
        for (i, action) in actions.into_iter().enumerate() {
            if split == Some(i) {
                row = row.child(div().flex_none().mx(px(4.)).h(px(17.)).w(px(1.)).bg(line));
            }
            let on = target.active(action);
            let span = selection.clone();
            row = row.child(
                h_flex()
                    .id(("paper-format-action", i))
                    .flex_none()
                    .justify_center()
                    .h(px(28.))
                    .w(px(button))
                    .rounded_md()
                    .text_size(px(if matches!(action, Format::Heading(1..)) {
                        12.5
                    } else {
                        15.
                    }))
                    .text_color(muted)
                    .when(on, |v| v.bg(active).text_color(accent))
                    .when(action == Format::Toggle(Style::Strong), |v| {
                        v.font_weight(FontWeight::BOLD)
                    })
                    .when(action == Format::Toggle(Style::Underline), |v| {
                        v.underline()
                    })
                    .when(action == Format::Toggle(Style::Strike), |v| {
                        v.line_through()
                    })
                    .hover(move |v| v.bg(if on { active } else { hover }).text_color(accent))
                    .cursor_pointer()
                    .tooltip(move |w, cx| Tooltip::new(action.hint(on)).build(w, cx))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        if this.generation == generation
                            && this.input.read(cx).selected_range() == span
                        {
                            this.apply_format(action, w, cx);
                        }
                    }))
                    .child(action.label()),
            );
        }
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, size};

    #[test]
    fn fit_beside_a_short_line_or_use_the_unobstructed_row() {
        let sheet = Bounds::new(point(px(0.), px(0.)), size(px(600.), px(1000.)));
        let viewport = |top| Bounds::new(point(px(0.), px(top)), size(px(600.), px(400.)));
        let selected = ink::Rect {
            left: 0.2,
            right: 0.25,
            top: 0.2,
            bottom: 0.22,
        };
        assert_eq!(
            position(&[], selected, sheet, viewport(0.), 220.),
            Some((162., 192.))
        );
        let occupied = |top| Site {
            kind: Kind::Literal,
            range: 1..2,
            paragraph: 1,
            row: 0,
            left: 0.1,
            right: 0.95,
            top,
            bottom: top + 0.02,
        };
        let line = occupied(0.2);
        let place = |sites: &[Site], y| position(sites, selected, sheet, viewport(y), 220.);
        assert_eq!(place(&[line.clone()], 0.).unwrap().1, 158.);
        assert_eq!(place(&[line.clone(), occupied(0.17)], 0.).unwrap().1, 226.);
        assert_eq!(place(&[line], 195.).unwrap().1, 226.);
        assert!(place(&[], 230.).is_none());
        assert!(position(&[], selected, sheet, viewport(0.), 610.).is_none());
    }

    #[test]
    fn keep_the_comment_shortcut_and_require_shift_for_math_and_strike() {
        assert_eq!(shortcut("m", false), None);
        assert_eq!(shortcut("x", false), None);
        assert_eq!(shortcut("m", true), Some(Format::Math));
        assert_eq!(shortcut("x", true), Some(Format::Toggle(Style::Strike)));
        assert_eq!(shortcut("b", false), Some(Format::Toggle(Style::Strong)));
        assert_eq!(shortcut("2", false), Some(Format::Heading(2)));
        assert_eq!(shortcut("4", false), None);
    }
}
