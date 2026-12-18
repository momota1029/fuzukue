//! Keep the main PDF mounted behind this disposable sheet.
use super::*;
use crate::{client_state_dir, document_content::DocumentFile, sizes::touch_button};
use fuzukue_i18n::Locale;
use gpui_kit::{
    component::{h_flex, v_flex, ActiveTheme as _, WindowExt as _},
    div, img,
    prelude::*,
    px, App, Context, Entity, Image, ImageFormat, ObjectFit, Window,
};
use gpui_pdf::{PdfStyle, PdfView};
use std::{net::SocketAddr, rc::Rc};

enum Body {
    Loading,
    Failed,
    Pdf(Entity<PdfView>),
    Image(Arc<Image>),
    Member(Member),
}
struct Viewer {
    locale: Locale,
    title: String,
    body: Body,
}

pub fn open(
    source: Source,
    target: Target,
    parent: Option<(SocketAddr, DocumentFile)>,
    locale: Locale,
    window: &mut Window,
    cx: &mut App,
) {
    if window.has_active_dialog(cx) {
        return;
    }
    let view = cx.new(|cx: &mut Context<Viewer>| {
        cx.on_release_in(window, |this, w, cx| {
            if let Body::Pdf(pdf) = &this.body {
                pdf.update(cx, |pdf, cx| pdf.release(w, cx));
            }
        })
        .detach();
        cx.spawn(async move |view, cx| {
            let result = async {
                if let Some((address, file)) = parent {
                    use fuzukue_server_protocol::{Request,Response};
                    let lookup=Request::GetDocument{document_id:file.id.clone()};
                    ensure!(matches!(crate::wire::command(address,&lookup).await?,
                        Response::Document{document} if document.id==file.id && document.locator==source.locator));
                    let (version, _, _) = file
                        .read_binary(address, locale)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("missing paper"))?;
                    ensure!(source.locator == file.locator && source.sha256 == version);
                }
                let root = client_state_dir();
                let saved = target.clone();
                smol::unblock(move || Library::load(&root, &source)?.read(&root, &saved)).await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.body = match result {
                    Err(_) => Body::Failed,
                    Ok((item, bytes)) => {
                        this.title = format!("{} · {}", item.name, &item.sha256[..12]);
                        match (item.media, target.part) {
                            (Media::Pdf(_), Part::Page(n)) => {
                                let theme = cx.theme();
                                let style = PdfStyle {
                                    bg: theme.muted,
                                    border: theme.border,
                                    placeholder_bg: theme.secondary,
                                    placeholder_fg: theme.muted_foreground,
                                    header_fg: theme.foreground,
                                    header_muted: theme.muted_foreground,
                                };
                                let pdf = cx.new(|cx| {
                                    let mut pdf = PdfView::from_bytes(
                                        item.name.into(),
                                        bytes,
                                        Rc::new(move || style),
                                        Rc::new(|| 1.),
                                        cx,
                                    );
                                    pdf.set_fixed_locale(locale, cx);
                                    pdf.set_external_links_enabled(false, cx);
                                    pdf.restore_reading_position(
                                        gpui_pdf::ReadingPosition {
                                            page: n - 1,
                                            x: 0.,
                                            y: 0.,
                                            zoom: None,
                                            fit_page: true,
                                        },
                                        cx,
                                    );
                                    pdf
                                });
                                #[cfg(all(target_os="linux",feature="headless-shot"))]
                                cx.observe(&pdf, |_, _, cx| cx.notify()).detach();
                                Body::Pdf(pdf)
                            }
                            (Media::Image { mime, .. }, Part::Image) => {
                                let format = if mime == "image/png" {
                                    ImageFormat::Png
                                } else {
                                    ImageFormat::Jpeg
                                };
                                Body::Image(Arc::new(Image::from_bytes(format, bytes)))
                            }
                            (Media::Zip(entries), Part::Member(n)) => {
                                Body::Member(entries[n - 1].clone())
                            }
                            _ => Body::Failed,
                        }
                    }
                };
                cx.notify();
            });
        })
        .detach();
        Viewer {
            locale,
            title: String::new(),
            body: Body::Loading,
        }
    });
    window.open_dialog(cx, move |d, w, _| {
        d.close_button(false)
            .w((w.viewport_size().width - px(24.)).min(px(970.)))
            .margin_top(px(20.))
            .on_ok(|_, _, _| false)
            .title(
                h_flex()
                    .justify_between()
                    .child(locale.text("paper-title"))
                    .child(
                        touch_button("paper-back")
                            .outline()
                            .label(locale.text("research-back"))
                            .on_click(|_, w, cx| w.close_dialog(cx)),
                    ),
            )
            .child(view.clone())
    });
}

impl Render for Viewer {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match &self.body {
            Body::Loading => div()
                .child(self.locale.text("paper-busy"))
                .into_any_element(),
            Body::Failed => div()
                .text_color(cx.theme().danger)
                .child(self.locale.text("paper-changed"))
                .into_any_element(),
            Body::Image(image) => img(image.clone())
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Body::Pdf(pdf) => {
                let view = pdf.read(cx);
                let ready = view
                    .reading_position()
                    .is_some_and(|pos| view.page_ready(pos.page));
                div()
                    .id(if ready {
                        "paper-loaded"
                    } else {
                        "paper-rendering"
                    })
                    .size_full()
                    .child(pdf.clone())
                    .into_any_element()
            }
            Body::Member(member) => v_flex()
                .gap_2()
                .child(self.locale.text("paper-zip"))
                .child(format!("{} · {} B", member.name, member.bytes))
                .into_any_element(),
        };
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .h((w.viewport_size().height - px(178.)).max(px(100.)))
            .child(div().text_sm().truncate().child(self.title.clone()))
            .child(
                div()
                    .id("paper-viewer")
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(body),
            )
    }
}
