//! Insertion points come from the compositor, including the boundaries
//! between pauses. Never guess where a generated slide ends.
use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Slide,
    Text,
    Image,
    Rect,
    Circle,
    Line,
    Drawing,
    Ask,
}

// Include the import and intervening bytes in the same undo transaction.
pub(super) fn drawing_prefix(source: &str, at: usize, nl: &str) -> (usize, String) {
    const USE: &str = "use std::mark::drawing::*";
    let text = source.trim_start_matches('\u{feff}');
    if text
        .lines()
        .take_while(|s| s.trim() != "...")
        .any(|s| s.trim() == USE)
    {
        (at, String::new())
    } else {
        let start = source.len() - text.len();
        (start, format!("{USE}{nl}{}", &source[start..at]))
    }
}
// Scale the default panel and the cascade together on smaller sheets.
// The drawing itself is in em and follows the manuscript's type size.
fn panel((w, h): (f32, f32), previous: usize) -> (u32, u32, u32, u32) {
    let scale = (w / 720.).min(h / 405.).min(1.);
    let shift = (previous % 5) as f32 * 12. * scale;
    let axis = |page: f32, span: f32| {
        let size = (span * scale).round().max(1.) as u32;
        let pos = ((page - size as f32) / 2. + shift) as u32;
        (pos.min((page as u32).saturating_sub(size)), size)
    };
    let (x, width) = axis(w, 180.);
    let (y, height) = axis(h, 104.);
    (x, y, width, height)
}

fn code(item: Item, source: &str, at: usize, sheet: (f32, f32)) -> (usize, String) {
    let nl = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut start = at;
    let mut out = String::new();
    let frames = fuzukue_v3::layout::uses_frames(source);
    let body = match item {
        Item::Slide => {
            let command = if frames { "frame" } else { "slide" };
            let title = tr!("v3-slide-name");
            let text = tr!("v3-slide-text");
            let next = if let Some((head, base)) = crate::indent::slide(source, at) {
                format!("{nl}{nl}{head}\\{command}[{title}]:{nl}{base}{text}")
            } else {
                format!("{nl}{nl}\\{command}[{title}]{{{nl}{text}{nl}}}{nl}")
            };
            return (at, next);
        }
        Item::Text => tr!("v3-text-box").into(),
        Item::Rect | Item::Circle | Item::Line => {
            (start, out) = drawing_prefix(source, at, nl);
            let shape = match item {
                Item::Rect => "rect(pt(100, 100), pt(7500, 4100))",
                Item::Circle => "circle(pt(3800, 2100), 2000)",
                _ => "line(pt(100, 2100), pt(7500, 2100))",
            };
            format!(r"\drawing(7600, 4200, {{ draw({shape}) }})")
        }
        _ => unreachable!(),
    };
    let command = if frames { r"\overlay" } else { r"\place" };
    let (x, y, width, height) = panel(sheet, source[..at].matches(command).count());
    let spacing = crate::indent::panel(source, at, nl);
    out.push_str(&spacing.before);
    out.push_str(&format!(
        "{command}(x={x}, y={y}, width={width}, height={height}, wrap=false){{{body}}}"
    ));
    out.push_str(&spacing.after);
    (start, out)
}

impl Desk {
    pub(super) fn insert_bar(&self, cx: &Cx) -> impl IntoElement {
        let mut row = bar()
            .id("slide-items")
            .overflow_x_scroll()
            .bg(rgb(0xf6f8f7));
        for (index, (kind, title)) in [
            (Item::Slide, tr!("v3-add-slide")),
            (Item::Text, tr!("v3-text-box")),
            (Item::Image, tr!("v3-insert-image")),
            (Item::Rect, tr!("v3-rect")),
            (Item::Circle, tr!("v3-circle")),
            (Item::Line, tr!("v3-line")),
            (Item::Drawing, tr!("v3-draw")),
            (Item::Ask, tr!("v3-ask-draw")),
        ]
        .into_iter()
        .enumerate()
        {
            row = row.child(btn(
                &format!("place-{index}"),
                title,
                kind == Item::Ask,
                cx,
                move |s, w, cx| s.insert(kind, w, cx),
            ));
        }
        row
    }
    fn insert(&mut self, item: Item, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || !self.conflicts.is_empty() {
            return;
        }
        if item == Item::Drawing {
            self.insert_open = false;
            return self.open_drawing(None, w, cx);
        }
        if item == Item::Ask {
            self.insert_open = false;
            return self.compose_request(&tr!("v3-draw-request", n = self.page + 1), w, cx);
        }
        let Some((at, next)) = self
            .paper
            .read(cx)
            .insert_at(self.page, item == Item::Slide, cx)
        else {
            self.status = tr!("v3-no-insertion").into();
            return;
        };
        self.insert_open = false;
        let source = text(&self.source, cx);
        if item == Item::Image {
            let prompt = file_dialog::image(w, cx);
            let file = self.file.clone();
            cx.spawn_in(w, async move |desk, cx| {
                if let Ok(file_dialog::Choice::Local(choice)) = prompt.await {
                    let _ = desk.update_in(cx, |s, w, cx| {
                        if s.file == file
                            && s.page == next
                            && s.source.read(cx).text() == source.as_str()
                        {
                            s.drop_image(choice.path, (s.sheet.0 / 2., s.sheet.1 / 2.), at, w, cx);
                        } else {
                            s.status = tr!("v3-no-insertion").into();
                            cx.notify()
                        }
                    });
                }
            })
            .detach();
            return;
        }
        let (start, added) = code(item, &source, at, self.sheet);
        let placeholder = match item {
            Item::Text => Some(tr!("v3-text-box")),
            Item::Slide => Some(tr!("v3-slide-name")),
            _ => None,
        };
        self.source.update(cx, |e, cx| {
            e.replace_range_atomically(start..at, &added, w, cx);
            if let Some(word) = placeholder {
                if let Some(i) = added.find(word) {
                    e.set_selected_range(start + i..start + i + word.len(), cx)
                }
            }
            e.focus(w, cx);
        });
        self.page = next;
        self.invalidate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn insertion_follows_the_rendered_sheet_through_the_whole_cascade() {
        let beamer = (453.5433, 255.1181);
        for i in 0..=5 {
            let offset = (i % 5) as u32 * 12;
            assert_eq!(
                panel((720., 405.), i),
                (270 + offset, 150 + offset, 180, 104)
            );
            let (x, y, w, h) = panel(beamer, i);
            assert!(x + w <= 453 && y + h <= 255);
            if (1..5).contains(&i) {
                let (prev_x, prev_y, _, _) = panel(beamer, i - 1);
                assert!(x > prev_x && y > prev_y);
            }
            // The 7.6 by 4.2 em drawing at 11 pt must fit inside the panel.
            assert!(w >= 84 && h >= 47);
            let source = "\\place(".repeat(i);
            for item in [Item::Text, Item::Rect, Item::Circle, Item::Line] {
                let (_, added) = code(item, &source, source.len(), beamer);
                assert!(added.contains(&format!(
                    "\\place(x={x}, y={y}, width={w}, height={h}, wrap=false)"
                )));
            }
        }
        assert_eq!(panel(beamer, 0), (170, 94, 113, 66));
        assert_eq!(panel(beamer, 5), panel(beamer, 0));
    }

    #[test]
    fn keep_the_slide_and_pause_indentation_into_the_next_slide() {
        let source =
            "...\r\n\r\n\\frame[題]:\r\n   手順\r\n   \\pause()\r\n   \\small:\r\n     最後";
        let at = source.find("\\pause").unwrap();
        let sheet = (453.5433, 255.1181);
        let (_, panel) = code(Item::Text, source, at, sheet);
        assert!(panel.starts_with("\\overlay("));
        assert!(panel.ends_with("\r\n\r\n   "));
        let (_, panel) = code(Item::Circle, source, source.len(), sheet);
        assert!(panel.contains("\r\n   \\overlay("));
        let (_, next) = code(Item::Slide, source, source.len(), sheet);
        assert!(next.starts_with("\r\n\r\n\\frame["));
        assert!(next.contains("]:\r\n   "));
        assert!(!next.contains('}'));
    }

    #[test]
    fn inserted_frame_and_floating_panel_keep_the_document_theme() {
        let source = "...\r\n\\frame[題]{\r\n\\pause()\r\n}";
        let at = source.find("\\pause").unwrap();
        let sheet = (453.5433, 255.1181);
        let (_, added) = code(Item::Text, source, at, sheet);
        assert!(added.starts_with("\r\n\r\n\\overlay(x=170, y=94,"));
        let (_, slide) = code(Item::Slide, source, source.len(), sheet);
        assert!(slide.starts_with("\r\n\r\n\\frame["));
    }

    #[test]
    fn drawing_import_and_step_are_one_edit() {
        let source = "\u{feff}use std::mark::slides::*\r\n...\r\n\\slide[a]{\r\n\\pause()\r\n}";
        let at = source.find("\\pause").unwrap();
        let (start, added) = code(Item::Rect, source, at, (720., 405.));
        let merged = format!("{}{}{}", &source[..start], added, &source[at..]);
        assert!(merged.starts_with("\u{feff}use std::mark::drawing::*\r\n"));
        assert!(merged.contains("draw(rect("));
        assert!(merged.ends_with("\r\n\\pause()\r\n}"));
        assert_eq!(
            code(Item::Line, &merged, merged.len() - 1, (720., 405.)).0,
            merged.len() - 1
        );
    }
}
