use fuzukue_cards::latex_book::{macro_events, scan, MacroEvent};
use fuzukue_i18n::Locale;
use fuzukue_proto::SourceCardResources;
use fuzukue_view::{ManuscriptText, MathMacros, TexMarkdown};
use gpui_kit::{base::text::TextViewState, relative, ClickEvent, CursorStyle, ImageSource};

use super::*;

const MANUSCRIPT_WIDTH: Pixels = px(740.);
const FIGURE_DESTINATION: &str = "fuzukue-tex-figure:";

pub(super) struct Preview {
    display: TexMarkdown,
    offset: usize,
    pub(super) graphics: Vec<String>,
    view: Entity<TextViewState>,
}

impl Preview {
    fn new(source: &str, locale: Locale, cx: &mut App) -> Self {
        let body = document_body(source);
        let preamble = &source[..body.start];
        let metadata = fuzukue_view::manuscript_resources(preamble);
        let resources = SourceCardResources {
            title: metadata.title.unwrap_or_default().to_owned(),
            author: metadata.author.unwrap_or_default().to_owned(),
            bibliography: fuzukue_view::manuscript_bibitems(source),
            ..Default::default()
        };
        let labels = resources
            .bibliography
            .iter()
            .map(|entry| (entry.key.clone(), entry.label.clone()))
            .collect();
        let mut definitions = HashMap::new();
        for event in macro_events(source) {
            if let MacroEvent::Definition {
                name,
                definition,
                provide,
                ..
            } = event
            {
                if provide && definitions.contains_key(name) {
                    continue;
                }
                if let Some(definition) = definition {
                    definitions.insert(name, definition);
                } else {
                    definitions.remove(name);
                }
            }
        }
        let macros = MathMacros::new(&definitions.into_values().collect::<Vec<_>>());
        let (mut display, graphics) = fuzukue_view::read_manuscript_preview(
            &source[body.clone()],
            &macros,
            ManuscriptText {
                resources: &resources,
                labels: &labels,
                references_heading: locale.text("source-card-references"),
                references_empty: locale.text("source-card-references-empty"),
            },
        );
        let mut offset = body.start;
        if display.markdown.trim().is_empty() && !source.trim().is_empty() {
            offset = 0;
            display = TexMarkdown::raw_source(source);
        }
        let view = cx.new(|cx| TextViewState::markdown(&display.markdown, cx));
        Self {
            display,
            offset,
            graphics,
            view,
        }
    }

    fn source_at(&self, position: Point<Pixels>, cx: &App) -> Option<Range<usize>> {
        let markdown = self.view.read(cx).source_range_at(position)?;
        let range = self.display.tex_range(markdown)?;
        Some(self.offset + range.start..self.offset + range.end)
    }
}

impl Viewer {
    pub(super) fn tex_preview(&mut self, cx: &mut Context<Self>) -> Div {
        let locale = self.locale();
        let preview = self
            .tex_preview
            .get_or_insert_with(|| Preview::new(&self.document.source, locale, cx));
        let view = preview.view.clone();
        let graphics = preview
            .graphics
            .iter()
            .map(|path| match self.figures.get(path) {
                Some(figures::Figure::Ready(image)) => Some(image.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let extensions = crate::math_render::manuscript_extensions()
            .block_surface("fuzukue-center", |_, _| div().text_center())
            .block_surface("fuzukue-theorem", |_, _| column())
            .block_surface("fuzukue-caption", |_, cx| {
                column().text_sm().text_color(cx.theme().muted_foreground)
            });
        let text = TextView::new(&view)
            .w_full()
            .min_w_0()
            .selectable(true)
            .markdown_extensions(extensions)
            .image_source(move |url| {
                let image = url
                    .as_ref()
                    .strip_prefix(FIGURE_DESTINATION)
                    .and_then(|index| index.parse::<usize>().ok())
                    .and_then(|index| graphics.get(index))
                    .and_then(Clone::clone);
                image.map_or_else(
                    || ImageSource::Custom(std::sync::Arc::new(|_, _| None)),
                    ImageSource::Render,
                )
            });
        let editable = self.is_editable_text() && !self.saving() && !self.rename_pending;
        div().flex_1().min_h_0().min_w_0().child(
            div()
                .id("document-tex-preview")
                .size_full()
                .overflow_y_scroll()
                .overflow_x_hidden()
                .track_scroll(&self.body)
                .child(
                    div().flex().justify_center().px_3().py_6().child(
                        div()
                            .id("document-tex-manuscript")
                            .w_full()
                            .min_w_0()
                            .max_w(MANUSCRIPT_WIDTH)
                            .min_h(crate::sizes::TOUCH_TARGET)
                            .px_4()
                            .font(gpui_kit::font("serif"))
                            .text_size(px(18.))
                            .line_height(relative(1.8))
                            .when(editable, |paper| {
                                paper.cursor(CursorStyle::IBeam).on_click(cx.listener(
                                    move |_, event: &ClickEvent, window, cx| {
                                        if !is_source_click(event) {
                                            return;
                                        }
                                        let position = event.position();
                                        let view = view.clone();
                                        // Finish dispatching the preview click before giving
                                        // keyboard focus to the source editor.
                                        cx.defer_in(window, move |this, window, cx| {
                                            let range = this
                                                .tex_preview
                                                .as_ref()
                                                .filter(|preview| preview.view == view)
                                                .and_then(|preview| preview.source_at(position, cx));
                                            if let Some(range) = range {
                                                this.edit_tex_range(range, window, cx);
                                            }
                                        });
                                    },
                                ))
                            })
                            .child(text),
                    ),
                ),
        )
    }

    #[cfg(all(target_os = "linux", feature = "headless-shot"))]
    pub(crate) fn shot_tex_figure_ready(&self, path: &str) -> bool {
        matches!(self.figures.get(path), Some(figures::Figure::Ready(_)))
    }
}

fn is_source_click(event: &ClickEvent) -> bool {
    match event {
        ClickEvent::Mouse(event) => {
            let delta = event.up.position - event.down.position;
            event.down.click_count == 1 && delta.x.abs() <= px(3.) && delta.y.abs() <= px(3.)
        }
        ClickEvent::Touch(event) => event.tap_count == 1 && !event.long_press,
        ClickEvent::Keyboard(_) => false,
    }
}

fn document_body(source: &str) -> Range<usize> {
    let mut start = None;
    for token in scan::tokens(source) {
        let command = &source[token.clone()];
        if !matches!(command, r"\begin" | r"\end") {
            continue;
        }
        if let Some(("document", end)) = scan::argument(source, token.end, '{', '}') {
            if command == r"\begin" {
                start = Some(end);
            } else if let Some(start) = start {
                return start..token.start;
            }
        }
    }
    start.unwrap_or(0)..source.len()
}
