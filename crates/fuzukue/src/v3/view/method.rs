//! Match steps in the current manuscript and a user-selected code snapshot.
//! No paths from manuscript text are opened. The snapshot never enters the
//! manuscript, workspace inputs, saved settings or a chat request.
use super::*;
use std::{io::Read, ops::Range};

struct Step {
    id: String,
    span: Range<usize>,
}

fn steps(body: &str) -> Vec<Step> {
    let mut steps = Vec::<Step>::new();
    let mut offset = 0;
    let mut fence = fuzukue_v3::layout::CodeFence::default();
    for line in body.split_inclusive('\n') {
        let trimmed = line.trim_start_matches('\u{feff}').trim();
        if fence.skip(trimmed) {
            offset += line.len();
            continue;
        }
        let marker = ["// step:", "# step:", "-- step:", "// Step ", "# Step "]
            .iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix))
            .and_then(|s| s.split_whitespace().next());
        if let Some(id) = marker {
            if let Some(last) = steps.last_mut() {
                last.span.end = offset;
            }
            steps.push(Step {
                id: id.into(),
                span: offset..body.len(),
            });
        }
        offset += line.len();
    }
    steps
}

// A caret immediately after the last character belongs to the last step.
// At interior boundaries the following marker owns the caret.
fn step_at(items: &[Step], at: usize) -> Option<&Step> {
    let step = items.get(
        items
            .partition_point(|s| s.span.start <= at)
            .checked_sub(1)?,
    )?;
    (at <= step.span.end).then_some(step)
}

fn unique<'a>(items: &'a [Step], id: &str) -> Result<&'a Step, &'static str> {
    let mut matches = items.iter().filter(|step| step.id == id);
    let first = matches.next().ok_or(tr!("method-missing"))?;
    if matches.next().is_some() {
        return Err(tr!("method-ambiguous"));
    }
    Ok(first)
}

fn snapshot(path: &std::path::Path) -> Option<(String, String)> {
    const MAX: u64 = 2 * 1024 * 1024;
    let name = path.file_name()?.to_string_lossy().into_owned();
    if !path.is_file() {
        return None;
    }
    let file = std::fs::File::open(path).ok()?;
    let mut body = String::new();
    file.take(MAX + 1).read_to_string(&mut body).ok()?;
    (body.len() <= MAX as usize && !body.contains('\0')).then_some((name, body))
}

struct Code {
    name: String,
    input: Input,
    steps: Vec<Step>,
}

#[derive(Default)]
pub(crate) struct Method {
    pub(super) manuscript: String,
    code: Option<Code>,
    notice: Option<&'static str>,
    loading: bool,
}

impl Desk {
    pub(super) fn method_available(&self) -> bool {
        let Settings { local, .. } = &self.config;
        *local && self.file.ends_with(".yu") && !is_draft(&self.file)
    }

    pub(super) fn show_method(&mut self, w: &mut Window, cx: &mut Cx) {
        if !self.method_available()
            || self.exporting
            || w.has_marked_text(cx)
            || self.paper.read(cx).composing()
        {
            return;
        }
        if self.method.manuscript != self.file {
            self.method = Method {
                manuscript: self.file.clone(),
                ..Default::default()
            };
        }
        self.align_code(cx);
        self.method_open = true;
        self.apps_open = false;
        self.office.close();
        w.blur(cx);
        cx.notify();
    }

    fn choose_code(&mut self, w: &mut Window, cx: &mut Cx) {
        if self.method.loading || w.has_marked_text(cx) {
            return;
        }
        let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr!("method-choose").into()),
        });
        self.method.loading = true;
        let manuscript = self.file.clone();
        cx.spawn_in(w, async move |desk, cx| {
            let result = match picker.await {
                Ok(Ok(Some(paths))) => {
                    smol::unblock(move || paths.first().and_then(|p| snapshot(p)))
                        .await
                        .ok_or(())
                }
                Ok(Ok(None)) => {
                    let _ = desk.update(cx, |s, cx| {
                        s.method.loading = false;
                        cx.notify();
                    });
                    return;
                }
                _ => Err(()),
            };
            let _ = desk.update_in(cx, |s, w, cx| {
                s.method.loading = false;
                if !s.method_open || s.file != manuscript || s.method.manuscript != manuscript {
                    return;
                }
                match result {
                    Ok((name, body)) => {
                        let input = input(w, cx, &body);
                        let index = steps(&text(&input, cx));
                        s.method.code = Some(Code {
                            name,
                            input,
                            steps: index,
                        });
                        s.align_code(cx);
                    }
                    Err(()) => s.method.notice = Some(tr!("method-error")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    // On entry, move only the snapshot. Preserve the exact manuscript cursor.
    fn align_code(&mut self, cx: &mut Cx) {
        self.method.notice = None;
        let Some(code) = &self.method.code else {
            return;
        };
        let at = self.source.read(cx).selected_range().start;
        let proof = steps(&text(&self.source, cx));
        let matched = step_at(&proof, at)
            .ok_or(tr!("method-missing"))
            .and_then(|step| unique(&proof, &step.id))
            .and_then(|step| unique(&code.steps, &step.id));
        let range = match matched {
            Ok(step) => step.span.clone(),
            Err(reason) => {
                self.method.notice = Some(reason);
                0..0
            }
        };
        code.input
            .update(cx, |editor, cx| editor.set_selected_range(range, cx));
    }

    // Resolve the ID against the current revision on every jump. Never
    // reuse stored byte positions after a source edit or across files.
    fn select_step(&mut self, id: &str, from_code: bool, w: &mut Window, cx: &mut Cx) {
        if w.has_marked_text(cx) || self.file != self.method.manuscript {
            return;
        }
        let proof = steps(&text(&self.source, cx));
        let step = match unique(&proof, id) {
            Ok(step) => step,
            Err(message) => {
                self.method.notice = Some(message);
                return;
            }
        };
        self.method.notice = None;
        if let Some(code) = &self.method.code {
            match unique(&code.steps, id) {
                Ok(other) => code
                    .input
                    .update(cx, |e, cx| e.set_selected_range(other.span.clone(), cx)),
                Err(message) => {
                    self.method.notice = Some(message);
                    if from_code {
                        return;
                    }
                    code.input
                        .update(cx, |e, cx| e.set_selected_range(0..0, cx));
                }
            }
        }
        self.source_jump = None;
        self.source
            .update(cx, |e, cx| e.set_selected_range(step.span.clone(), cx));
    }

    fn follow_code(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(code) = &self.method.code else {
            return;
        };
        let at = code.input.read(cx).selected_range().start;
        let Some(step) = step_at(&code.steps, at) else {
            self.method.notice = Some(tr!("method-missing"));
            return;
        };
        let id = step.id.clone();
        self.select_step(&id, true, w, cx);
    }

    pub(super) fn method_view(&self, cx: &Cx) -> AnyElement {
        let source = text(&self.source, cx);
        let at = self.source.read(cx).selected_range().start;
        let index = steps(&source);
        let current = step_at(&index, at).map(|s| s.span.start);
        let mut list = v_flex()
            .id("method-steps")
            .w(px(164.))
            .h_full()
            .flex_none()
            .p_2()
            .gap_1()
            .overflow_y_scroll();
        if index.is_empty() {
            list = list.child(label(tr!("method-help")).whitespace_normal());
        }
        for (n, step) in index.into_iter().enumerate() {
            let id = step.id;
            list = list.child(btn(
                &format!("method-step-{n}"),
                id.clone(),
                current == Some(step.span.start),
                cx,
                move |s, w, cx| s.select_step(&id, false, w, cx),
            ));
        }
        let header = bar()
            .child(btn(
                "method-back",
                tr!("method-back"),
                false,
                cx,
                |s, w, cx| {
                    if w.has_marked_text(cx) {
                        return;
                    }
                    s.method_open = false;
                    s.set_panes(Panes::Both, w, cx);
                },
            ))
            .child(
                label(fuzukue_v3::leaf(&self.file).to_owned())
                    .flex_1()
                    .min_w_0()
                    .truncate(),
            )
            .child(btn(
                "method-choose",
                tr!("method-choose"),
                true,
                cx,
                Self::choose_code,
            ));
        let mut panels = h_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_start()
            .child(list)
            .child(
                v_flex()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .child(label(tr!("method-proof")).p_2())
                    .child(
                        div().flex_1().min_h_0().child(
                            Editor::new(&self.source)
                                .font_family(self.appearance.code_family())
                                .w_full()
                                .h(relative(1.))
                                .readonly(true),
                        ),
                    ),
            );
        if let Some(code) = &self.method.code {
            panels = panels.child(
                v_flex()
                    .h_full()
                    .min_w_0()
                    .flex_1()
                    .child(
                        label(format!("{} · {}", tr!("method-snapshot"), code.name))
                            .truncate()
                            .p_2(),
                    )
                    .child(
                        div().min_h_0().flex_1().child(
                            Editor::new(&code.input)
                                .font_family(self.appearance.code_family())
                                .w_full()
                                .h(relative(1.))
                                .readonly(true),
                        ),
                    )
                    .child(
                        h_flex()
                            .child(btn(
                                "method-follow",
                                tr!("method-follow"),
                                true,
                                cx,
                                Self::follow_code,
                            ))
                            .child(btn(
                                "method-close",
                                tr!("method-close"),
                                false,
                                cx,
                                |s, _, _| {
                                    s.method.code = None;
                                    s.method.notice = None;
                                },
                            )),
                    ),
            );
        }
        v_flex()
            .size_full()
            .child(header)
            .when_some(self.method.notice, |v, n| v.child(label(n).p_2()))
            .child(panels)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn same_id_survives_line_shifts_and_matches_code_out_of_order() {
        let code = "# Step B\n2\n# Step A\n1\n";
        let indexed = steps(code);
        assert_eq!(
            &code[unique(&indexed, "A").unwrap().span.clone()],
            "# Step A\n1\n"
        );
        for prefix in ["", "前置き\r\n"] {
            let proof = format!("{prefix}// step: A\r\n証明\r\n// step: B\n別の証明");
            assert_eq!(
                &proof[unique(&steps(&proof), "A").unwrap().span.clone()],
                "// step: A\r\n証明\r\n"
            );
        }
    }
    #[test]
    fn duplicate_and_missing_ids_do_not_fall_back_to_an_old_offset() {
        let items = steps("// step: same\n// step: same\n```\n// step: hidden\n```\n");
        assert!(unique(&items, "same").is_err());
        assert!(unique(&items, "hidden").is_err());
    }
    #[test]
    fn examples_do_not_claim_steps_and_caret_can_end_the_file() {
        let s = "\u{feff}// step: A\r\n~~~~yu\n~~~\n// step: B\n~~~~\n// step: B\n終";
        let items = steps(s);
        assert_eq!(items.len(), 2);
        let b = unique(&items, "B").unwrap();
        assert_eq!(step_at(&items, b.span.start - 1).unwrap().id, "A");
        assert_eq!(step_at(&items, b.span.start).unwrap().id, "B");
        assert_eq!(step_at(&items, s.len()).unwrap().id, "B");
        assert!(step_at(&items, s.len() + 1).is_none());
        assert!(step_at(&steps("本文\n// step: C"), 0).is_none());
    }
    #[test]
    fn snapshot_rejects_binary_and_oversized_input() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("unit.py");
        for data in [vec![0], vec![255], vec![b'x'; 2097153]] {
            std::fs::write(&p, data).unwrap();
            assert!(snapshot(&p).is_none());
        }
        std::fs::write(&p, "# Step A\n1").unwrap();
        assert!(snapshot(&p).is_some());
    }
}
