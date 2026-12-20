use super::*;
use crate::uploads::Preview;
use gpui_kit::{
    component::button::{Button, ButtonVariants as _},
    img, ObjectFit,
};

impl Desk {
    pub(super) fn attachment_chips(&self, cx: &Cx) -> AnyElement {
        let mut row = h_flex()
            .id("pending-files")
            .w_full()
            .h(px(56.))
            .overflow_x_scroll()
            .gap_2();
        for (index, p) in self.uploads.pending(&self.room_key()).iter().enumerate() {
            row = row.child(
                h_flex()
                    .flex_none()
                    .rounded_md()
                    .bg(rgb(SOFT))
                    .px_2()
                    .py_1()
                    .gap_2()
                    .when_some(p.image.clone(), |d, i| {
                        d.child(img(i).size(px(42.)).object_fit(ObjectFit::Contain))
                    })
                    .child(
                        v_flex()
                            .max_w(px(180.))
                            .child(div().truncate().child(p.upload.name.clone()))
                            .child(label(size_label(p.bytes))),
                    )
                    .child(
                        Button::new(format!("remove-attachment-{index}"))
                            .ghost()
                            .label("×")
                            .accessibility_label(tr!("v3-remove-file"))
                            .tooltip(tr!("v3-remove-file"))
                            .on_click(cx.listener(move |s, _, _, cx| {
                                s.uploads.remove(&s.room_key(), index);
                                cx.notify();
                            })),
                    ),
            );
        }
        row.into_any_element()
    }

    pub(super) fn preview_panel(&self, cx: &Cx) -> AnyElement {
        let mut body = v_flex()
            .id("preview-file")
            .p_3()
            .flex_1()
            .min_h_0()
            .gap_3()
            .overflow_y_scroll();
        let (name, preview) = self.uploads.preview.as_ref().unwrap();
        body = body.child(
            h_flex()
                .w_full()
                .gap_1()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_semibold()
                        .child(name.clone()),
                )
                .child(btn("close-attachment", "×", false, cx, |s, _, _| {
                    s.uploads.close_preview()
                })),
        );
        return body
            .child(match preview {
                Preview::Loading => label(tr!("v3-loading-attachments")).into_any_element(),
                Preview::Image(image) => img(image.clone())
                    .w_full()
                    .h(px(260.))
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                Preview::Text(text) => {
                    gpui_kit::base::text::TextView::plain("file-excerpt", text.clone())
                        .w_full()
                        .min_w_0()
                        .into_any_element()
                }
            })
            .into_any_element();
    }
    pub(super) fn chat_files(&self, cx: &Cx) -> AnyElement {
        let mut body = v_flex()
            .id("chat-files")
            .p_3()
            .flex_1()
            .min_h_0()
            .gap_3()
            .overflow_y_scroll();
        if self.uploads.preview.is_some() {
            return self.preview_panel(cx);
        }
        let items = if let Some((_, items)) = &self.archive {
            body = body.child(label(tr!("v3-previous-chat")));
            items
        } else {
            &self.uploads.items
        };
        if self.archive.is_none() && !self.file.is_empty() && !is_dialogue(&self.file) {
            body = body.child(btn(
                "save-folder-copy",
                tr!("v3-folder-copy"),
                false,
                cx,
                |s, w, cx| s.copy_folder(w, cx),
            ));
        }
        if items.is_empty() {
            body = body.child(div().whitespace_normal().child(tr!("v3-files-empty")));
        }
        if self.archive.is_none() {
            body = body.child(label(tr!("v3-keep-files")).whitespace_normal());
        }
        for (index, item) in items.iter().enumerate().rev() {
            let selected = item.clone();
            body = body.child(
                v_flex()
                    .id(format!("inbox-file-{index}"))
                    .gap_1()
                    .p_2()
                    .flex_none()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(LINE))
                    .hover(|d| d.bg(rgb(SOFT)))
                    .cursor_pointer()
                    .child(div().font_semibold().truncate().child(item.name.clone()))
                    .child(label(format!(
                        "{}   ·   {}   ·   {}",
                        size_label(item.bytes),
                        item.mime,
                        tr!("v3-open-attachment")
                    )))
                    .when(item.mime == "application/octet-stream", |d| {
                        d.child(label(tr!("v3-binary")).whitespace_normal())
                    })
                    .on_click(
                        cx.listener(move |s, _, _, cx| s.preview_attachment(selected.clone(), cx)),
                    ),
            );
        }
        body.into_any_element()
    }
}

fn size_label(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KiB", bytes as f32 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f32 / (1024. * 1024.))
    }
}
