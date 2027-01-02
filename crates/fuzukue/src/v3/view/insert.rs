//! Slide insertion points come from the compositor, including the boundaries
//! between pauses. Never guess where a generated slide ends.
use super::*;
use drawing::{Body, Edit};

pub(super) const DRAWING: &str = "use std::mark::drawing::*";
const PRINT: &str = "use std::mark::print::*";

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Item {
    Slide,
    Text,
    Formula,
    Table,
    Image,
    Rect,
    Circle,
    Line,
    Drawing,
    Ask,
}

// Include the import and intervening bytes in the same undo transaction.
pub(super) fn import_prefix(source: &str, at: usize, nl: &str, library: &str) -> (usize, String) {
    let text = source.trim_start_matches('\u{feff}');
    if text.lines().take_while(|s| s.trim() != "...").any(|line| {
        let line = line.split("//").next().unwrap_or("").trim();
        line == library
            || line
                .strip_prefix(library.trim_end_matches('*'))
                .and_then(|s| s.strip_prefix('{'))
                .and_then(|s| s.strip_suffix('}'))
                .is_some_and(|list| list.split(',').any(|name| name.trim() == "*"))
    }) {
        (at, String::new())
    } else {
        let start = source.len() - text.len();
        (start, format!("{library}{nl}{}", &source[start..at]))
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

fn shape(item: Item) -> String {
    let shape = match item {
        Item::Rect => "rect(pt(100, 100), pt(7500, 4100))",
        Item::Circle => "circle(pt(3800, 2100), 2000)",
        Item::Line => "line(pt(100, 2100), pt(7500, 2100))",
        _ => unreachable!(),
    };
    format!(r"\drawing(7600, 4200, {{ draw({shape}) }})")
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
        Item::Formula => "$ x = a + b $".to_owned(),
        Item::Table => {
            (start, out) = import_prefix(source, at, nl, PRINT);
            r"\size(16)[\inline_box(width=75.0)[項目]\inline_box(width=75.0)[値]]".to_owned()
        }
        Item::Rect | Item::Circle | Item::Line => {
            (start, out) = import_prefix(source, at, nl, DRAWING);
            shape(item)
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

// The source-only editor doesn't typeset. Use its cursor, but never
// turn an uncomposed presentation into a flowing document.
fn source_origin(source: &str, cursor: usize) -> Option<(usize, f32)> {
    // Adding an import to a bare journal child changes how it opens in Studio.
    if super::article::is_article(source)
        || fuzukue_v3::layout::uses_frames(source)
        || source.contains(r"\slide[")
        || source
            .lines()
            .take_while(|s| s.trim() != "...")
            .any(|line| {
                line.contains("std::mark::slides::") || line.contains("std::mark::beamer::")
            })
    {
        return None;
    }
    Some((cursor, 10.))
}

enum ImageTarget {
    Body(Body),
    Panel { at: usize, point: (f32, f32) },
}

impl ImageTarget {
    fn upload(
        self,
        remote: &mut fuzukue_v3::wire::Remote,
        file: &str,
        path: PathBuf,
        sheet: (f32, f32),
        source: &str,
    ) -> Result<Edit> {
        match self {
            Self::Body(body) => {
                let (name, _) = picture::import(remote, file, path)?;
                Ok(body.edit(source, &format!(r#"\graphic(width=80, "{name}")"#), PRINT))
            }
            Self::Panel { at, point } => {
                let code = picture::upload(remote, file, path, sheet, point, source, at)?;
                Ok(Edit::panel(at, code))
            }
        }
    }
}

impl Desk {
    pub(super) fn can_insert(&self, cx: &Cx) -> bool {
        self.foreground
            && !self.dialogue()
            && !self.special()
            && self.article.is_none()
            && self.conflicts.is_empty()
            && !self.known.source.is_empty()
            && self.source.read(cx).is_editable()
    }

    pub(super) fn figure_origin(&self, source: &str, cx: &Cx) -> Option<(usize, f32)> {
        let paper = self.paper.read(cx);
        if paper.slides() || !self.panes.code() || paper.on_paper() {
            return paper.drawing_origin(self.page, cx);
        }
        source_origin(source, self.source.read(cx).cursor())
    }

    pub(super) fn apply_figure(&mut self, edit: Edit, w: &mut Window, cx: &mut Cx) {
        // Restore a body position while the current map is still valid. In
        // source view leave the caret at the end of the inserted command.
        if !self.panes.code() || self.paper.read(cx).on_paper() {
            self.paper.update(cx, |p, cx| p.focus_paper(w, cx));
        }
        let at = if self.paper.read(cx).on_paper() {
            edit.cursor(self.source.read(cx).cursor())
        } else {
            edit.drawing.end
        };
        self.source.update(cx, |editor, cx| {
            editor.focus(w, cx);
            editor.replace_range_atomically(edit.range, &edit.value, w, cx);
            editor.set_selected_range(at..at, cx);
        });
        self.invalidate();
    }

    pub(super) fn insert_button(&self, cx: &Cx) -> AnyElement {
        btn(
            "insert",
            tr!("v3-insert"),
            self.insert_open,
            cx,
            |s, w, cx| {
                if !w.has_marked_text(cx) && s.can_insert(cx) {
                    s.insert_open = !s.insert_open;
                    s.composition_open = false;
                }
            },
        )
    }

    pub(super) fn insert_bar(&self, cx: &Cx) -> impl IntoElement {
        let slides = self.paper.read(cx).slides();
        let mut row = bar()
            .id(if slides {
                "slide-items"
            } else {
                "document-items"
            })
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
            if !slides && matches!(kind, Item::Slide | Item::Text) {
                continue;
            }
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
    pub(super) fn insert(&mut self, item: Item, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || !self.can_insert(cx) {
            return;
        }
        if item == Item::Drawing {
            return self.open_drawing(None, w, cx);
        }
        if !self.paper.read(cx).slides() {
            let source = text(&self.source, cx);
            let Some((at, _)) = self.figure_origin(&source, cx) else {
                self.status = tr!("v3-draw-no-insertion").into();
                return;
            };
            let Some(body) = Body::new(&source, at) else {
                self.status = tr!("v3-draw-no-insertion").into();
                return;
            };
            self.insert_open = false;
            match item {
                Item::Image => self.choose_image(ImageTarget::Body(body), source, w, cx),
                Item::Text => self.apply_figure(
                    body.edit(
                        &source,
                        r#"\drawing(18000, 4200, { text_at(pt(9000, 2100), "テキスト枠") })"#,
                        DRAWING,
                    ),
                    w,
                    cx,
                ),
                Item::Table => self.apply_figure(
                    body.edit(
                        &source,
                        r"\inline_box(width=90.0)[項目]\inline_box(width=90.0)[値]",
                        PRINT,
                    ),
                    w,
                    cx,
                ),
                Item::Rect | Item::Circle | Item::Line => {
                    self.apply_figure(body.edit(&source, &shape(item), DRAWING), w, cx)
                }
                Item::Ask => {
                    let n = source[..at].matches('\n').count() + 1;
                    self.compose_request(&tr!("v3-draw-document-request", n = n), w, cx)
                }
                _ => {}
            }
            return;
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
            let point = (self.sheet.0 / 2., self.sheet.1 / 2.);
            return self.choose_image(ImageTarget::Panel { at, point }, source, w, cx);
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

    fn choose_image(&mut self, target: ImageTarget, source: String, w: &mut Window, cx: &mut Cx) {
        let prompt = file_dialog::image(w, cx);
        let file = self.file.clone();
        let page = self.page;
        cx.spawn_in(w, async move |desk, cx| {
            if let Ok(file_dialog::Choice::Local(choice)) = prompt.await {
                let _ = desk.update_in(cx, |s, w, cx| {
                    if s.file == file
                        && s.page == page
                        && s.source.read(cx).text() == source.as_str()
                    {
                        s.upload_image(choice.path, target, source, w, cx);
                    } else {
                        s.status = if matches!(target, ImageTarget::Body(_)) {
                            tr!("v3-draw-no-insertion")
                        } else {
                            tr!("v3-no-insertion")
                        }
                        .into();
                        cx.notify()
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn drop_image(
        &mut self,
        path: PathBuf,
        point: (f32, f32),
        at: usize,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        let source = text(&self.source, cx);
        if source.is_char_boundary(at) {
            self.upload_image(path, ImageTarget::Panel { at, point }, source, w, cx);
        }
    }

    fn upload_image(
        &mut self,
        path: PathBuf,
        target: ImageTarget,
        source: String,
        w: &mut Window,
        cx: &mut Cx,
    ) {
        if w.has_marked_text(cx) || !self.can_insert(cx) {
            return;
        }
        let file = self.file.clone();
        let sheet = self.sheet;
        let mut remote = self.config.endpoint.connection();
        cx.spawn_in(w, async move |view, cx| {
            let (file, source, result) = smol::unblock(move || {
                let result = target.upload(&mut remote, &file, path, sheet, &source);
                (file, source, result)
            })
            .await;
            let _ = view.update_in(cx, |this, w, cx| {
                match result {
                    Ok(edit)
                        if this.file == file
                            && this.source.read(cx).text() == source.as_str()
                            && !w.has_marked_text(cx)
                            && this.can_insert(cx) =>
                    {
                        this.apply_figure(edit, w, cx);
                    }
                    Ok(_) => this.status = tr!("v3-image-only").into(),
                    Err(e) => this.status = e.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_flowing_documents_use_the_source_cursor() {
        let document = include_str!("../document.yu");
        let at = document.find('始').unwrap();
        assert_eq!(source_origin(document, at), Some((at, 10.)));
        assert_eq!(source_origin("...\n記事の断片", 4), None);
        for slides in [
            include_str!("../slides.yu"),
            "use std::mark::beamer::*\n...\n",
            "...\n\\frame[題]:\n    本文",
            "...\n\\slide[題]{本文}",
        ] {
            assert_eq!(source_origin(slides, slides.len()), None);
        }
    }

    #[test]
    fn document_shapes_are_blocks_in_the_same_paragraph_context() {
        let source =
            "\u{feff}use std::mark::format::*\r\n...\r\n\\proof:\r\n   上段\r\n   続き\r\n結び";
        let at = source.find('上').unwrap();
        let body = Body::new(source, at).unwrap();
        for item in [Item::Rect, Item::Circle, Item::Line] {
            let code = shape(item);
            let edit = body.edit(source, &code, DRAWING);
            let mut result = source.to_owned();
            result.replace_range(edit.range.clone(), &edit.value);
            assert_eq!(edit.cursor(at), result.find('上').unwrap());
            assert_eq!(&result[edit.drawing], code);
            assert!(result.starts_with(&format!("\u{feff}{DRAWING}\r\n")));
            assert!(result.ends_with(&format!("続き\r\n\r\n   {code}\r\n\r\n結び")));
            let second = Body::new(&result, result.find('結').unwrap()).unwrap();
            assert_eq!(
                second.edit(&result, &code, DRAWING).range,
                result.len()..result.len()
            );
        }
    }

    #[test]
    fn document_image_uses_the_confirmed_name_and_flows_with_text() -> Result<()> {
        use fuzukue_v3::wire;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("図.png");
        image::RgbImage::new(24, 15).save(&path)?;
        let server = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut remote = Endpoint::new(server.local_addr()?, None)?.connection();
        let thread = std::thread::spawn(move || -> Result<()> {
            let mut io: wire::Pipe = Box::new(server.accept()?.0);
            let Request::Import { file, name, .. } = wire::read(&mut io)? else {
                bail!("expected image import")
            };
            assert_eq!(file, "book.yu");
            assert_eq!(name, "図.png");
            wire::write(
                &mut io,
                &Reply::Imported {
                    name: "図-2.png".into(),
                },
            )
        });
        let source = "...\n\n第1章\n\n第2章\n";
        let target = ImageTarget::Body(Body::new(source, source.find('1').unwrap()).unwrap());
        let edit = target.upload(&mut remote, "book.yu", path, (0., 0.), source)?;
        thread.join().unwrap()?;
        let mut result = source.to_owned();
        result.replace_range(edit.range, &edit.value);
        assert_eq!(
            result,
            format!("{PRINT}\n...\n\n第1章\n\n\\graphic(width=80, \"図-2.png\")\n\n第2章\n")
        );
        for import in [PRINT, "use std::mark::print::{*, graphic} // helpers"] {
            let doc = format!("{import}\n{source}");
            assert_eq!(
                import_prefix(&doc, doc.len(), "\n", PRINT),
                (doc.len(), String::new())
            );
        }
        Ok(())
    }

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
