use super::*;
use fuzukue_server_protocol::{CitationDiagnostics, DocumentRange};
use gpui_kit::{
    base::input::{Diagnostic, DiagnosticSeverity, RopeExt as _},
    EntityId, Global,
};

// Bind once per editable viewer, even across switches between raw and manuscript mode.
#[derive(Default)]
struct Bindings(HashMap<EntityId, Entity<Checks>>);
impl Global for Bindings {}

#[derive(Default)]
struct Checks {
    active: Option<(String, Target)>,
    saved: String,
    path: PathBuf,
    task: Option<Task<()>>,
    lines: Vec<String>,
    notice: Option<String>,
}

impl Viewer {
    pub(in crate::rich_document) fn enable_citations(&mut self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        if Target::active(self).is_none()
            || cx
                .try_global::<Bindings>()
                .is_some_and(|bindings| bindings.0.contains_key(&id))
        {
            return;
        }
        let checks = cx.new(|_| Checks::default());
        cx.default_global::<Bindings>().0.insert(id, checks.clone());
        let owner = cx.weak_entity();
        let shortcut = cx.intercept_keystrokes(move |event, window, cx| {
            let stroke = &event.keystroke;
            let m = &stroke.modifiers;
            let primary = if cfg!(target_os = "macos") {
                m.platform
            } else {
                m.control
            };
            if primary && m.shift && !m.alt && stroke.key.eq_ignore_ascii_case("k") {
                let _ = owner.update(cx, |viewer, cx| {
                    if viewer.edit_focus(cx).is_some_and(|f| f.is_focused(window))
                        && Target::active(viewer).is_some()
                    {
                        viewer.insert_citation(window, cx);
                        cx.stop_propagation();
                    }
                });
            }
        });
        cx.on_release(move |_, cx| {
            drop(shortcut);
            cx.default_global::<Bindings>().0.remove(&id);
        })
        .detach();
        self.refresh_citations(&checks, false, cx);
        cx.observe_self(move |this, cx| this.refresh_citations(&checks, false, cx))
            .detach();
    }

    pub(super) fn check_on_open(&mut self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        if let Some(checks) = cx
            .try_global::<Bindings>()
            .and_then(|b| b.0.get(&id))
            .cloned()
        {
            // A bibliography can change without changing the manuscript revision.
            self.refresh_citations(&checks, true, cx);
        } else {
            self.enable_citations(cx);
        }
    }

    fn refresh_citations(&mut self, checks: &Entity<Checks>, force: bool, cx: &mut Context<Self>) {
        let active = Target::active(self)
            .filter(|_| !self.source_is_dirty(cx))
            .and_then(|target| Some((self.remote.as_ref()?.file.id.clone(), target)));
        let state = checks.read(cx);
        if !force
            && active == state.active
            && (active.is_none()
                || (self.document.source == state.saved && self.path == state.path))
        {
            return;
        }
        checks.update(cx, |state, cx| {
            state.task = None;
            if let Some((_, Target::Raw(input))) = &state.active {
                paint(input, &[], cx);
            }
            if state.notice.is_some() && self.notice == state.notice {
                self.notice = None;
            }
            state.notice = None;
            state.lines.clear();
            state.active = active.clone();
            state.saved.clone_from(&self.document.source);
            state.path.clone_from(&self.path);
        });
        let Some((document, target)) = active else {
            return;
        };
        let remote = self.remote.as_ref().unwrap();
        let address = remote.address;
        let locale = remote.locale;
        let root = self
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let handle = checks.downgrade();
        let task = cx.spawn(async move |view, cx| {
            smol::Timer::after(Duration::from_millis(150)).await;
            let response = wire::command(
                address,
                &Request::CheckCitations {
                    document: document.clone(),
                },
            )
            .await;
            let _ = view.update(cx, |this, cx| {
                if this.source_is_dirty(cx)
                    || Target::active(this).as_ref() != Some(&target)
                    || this.remote.as_ref().is_none_or(|r| r.file.id != document)
                {
                    return;
                }
                let data = match response {
                    Ok(Response::CitationDiagnostics(data)) => data,
                    Ok(Response::Error { code, .. }) if code == "unsupported_capability" => {
                        // The server can be newer than the owning Toryo.
                        if let Some(remote) = this.remote.as_mut() {
                            remote.writing.citations = false;
                            cx.notify();
                        }
                        return;
                    }
                    _ => return,
                };
                let lines = messages(&data, locale, &root, &this.document.source);
                if let Target::Raw(input) = &target {
                    let marks = data
                        .undefined
                        .iter()
                        .zip(&lines)
                        .filter(|(site, _)| {
                            site.file == root
                                && this.document.source.get(site.range.start..site.range.end)
                                    == Some(&site.key)
                        })
                        .map(|(site, line)| (&site.range, line.as_str()))
                        .collect::<Vec<_>>();
                    paint(input, &marks, cx);
                }
                let _ = handle.update(cx, |state, _| {
                    if !lines.is_empty() && this.notice.is_none() {
                        let mut text = lines.iter().take(3).cloned().collect::<Vec<_>>().join("\n");
                        if lines.len() > 3 {
                            text.push_str(&format!("  +{}", lines.len() - 3));
                        }
                        this.notice = Some(text.clone());
                        state.notice = Some(text);
                    }
                    state.lines = lines;
                });
                cx.notify();
            });
        });
        checks.update(cx, |state, _| state.task = Some(task));
    }

    pub(super) fn citation_lines<'a>(&self, id: EntityId, cx: &'a App) -> &'a [String] {
        cx.try_global::<Bindings>()
            .and_then(|bindings| bindings.0.get(&id))
            .map_or(&[], |checks| checks.read(cx).lines.as_slice())
    }
}

fn messages(data: &CitationDiagnostics, locale: Locale, root: &str, source: &str) -> Vec<String> {
    let row = |label: &str, key: &str, file: &str, range: &DocumentRange| {
        let position = if file == root && source.get(range.start..range.end) == Some(key) {
            let prefix = &source[..range.start];
            let line = 1 + prefix.bytes().filter(|&b| b == b'\n').count();
            let column = 1 + prefix.rsplit('\n').next().unwrap_or("").chars().count();
            format!("{file}:{line}:{column}")
        } else {
            format!(
                "{file}  ·  {} {}–{}",
                locale.text("citations-bytes"),
                range.start,
                range.end
            )
        };
        format!("{label}  ·  {key}    {position}")
    };
    data.undefined
        .iter()
        .map(|s| {
            row(
                locale.text("citations-undefined"),
                &s.key,
                &s.file,
                &s.range,
            )
        })
        .chain(data.unused.iter().map(|s| {
            row(
                locale.text("citations-unused"),
                &s.key,
                &s.bib_file,
                &s.range,
            )
        }))
        .collect()
}

fn paint(
    input: &Entity<gpui_kit::component::input::EditorState>,
    marks: &[(&DocumentRange, &str)],
    cx: &mut App,
) {
    input.update(cx, |state, cx| {
        let text = state.text().clone();
        if let Some(set) = state.diagnostics_mut() {
            let mut items = set
                .iter()
                .filter(|item| item.source.as_deref() != Some("citations"))
                .map(|item| item.diagnostic.clone())
                .collect::<Vec<_>>();
            items.extend(marks.iter().map(|(span, message)| {
                let range = text.offset_to_position(span.start)..text.offset_to_position(span.end);
                Diagnostic::new(range, *message)
                    .with_source("citations")
                    .with_severity(DiagnosticSeverity::Warning)
            }));
            items.sort_by_key(|item| item.range.start);
            set.reset(&text);
            set.extend(items);
            state.clear_diagnostic_popover(cx);
            cx.notify();
        }
    });
}
