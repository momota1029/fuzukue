//! Freeze the visible set on open. A late prompt must never be approved by a
//! click intended for an earlier group. The store validates it again at commit.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    id: String,
    after: Option<u64>,
    label: String,
}

pub(super) struct Review {
    thread: String,
    integrations: bool,
    entries: Vec<Entry>,
    selected: Vec<bool>,
}

impl Review {
    fn request(&self, current: &[Entry]) -> Option<Request> {
        let mut chosen = self
            .entries
            .iter()
            .zip(&self.selected)
            .filter(|(_, checked)| **checked)
            .map(|(item, _)| item)
            .peekable();
        chosen.peek()?;
        if !chosen.clone().all(|entry| current.contains(entry)) {
            return None;
        }
        let thread_id = self.thread.clone();
        Some(if self.integrations {
            Request::RetryIntegrationBatch {
                thread_id,
                jobs: chosen
                    .map(|entry| Some((entry.id.clone(), entry.after?)))
                    .collect::<Option<Vec<_>>>()?,
            }
        } else {
            Request::ApproveBatch {
                thread_id,
                prompt_ids: chosen.map(|entry| entry.id.clone()).collect(),
                approved: true,
            }
        })
    }
}

impl Client {
    fn batch_items(&self, integrations: bool) -> Vec<Entry> {
        if integrations {
            return self.open_work["jobs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|job| job["integration"]["status"] == "stopped")
                .filter_map(|job| {
                    let id = job["id"].as_str()?;
                    let title = job["text"]
                        .as_str()
                        .and_then(|s| s.lines().next())
                        .unwrap_or(id);
                    let reason = job["integration"]["reason"].as_str().unwrap_or_default();
                    Some(Entry {
                        id: id.into(),
                        after: Some(job["integration"]["after"].as_u64()?),
                        label: format!("{title}  {reason}"),
                    })
                })
                .collect();
        }
        let Some(log) = self.transcript.as_ref() else {
            return vec![];
        };
        let mut prompts = log.worker_prompts.iter().collect::<Vec<_>>();
        prompts.sort_by_key(|(index, _)| **index);
        prompts
            .into_iter()
            .filter_map(|(index, prompt)| {
                if prompt.pending.kind != PromptKind::Approval
                    || prompt
                        .approval_choices
                        .as_ref()
                        .is_some_and(|list| !list.contains(&true))
                {
                    return None;
                }
                Some(Entry {
                    id: prompt.pending.id.clone(),
                    after: None,
                    label: log.lines.get(*index)?.text.clone(),
                })
            })
            .collect()
    }

    pub(super) fn bulk_approval(&self, thread: &str, cx: &Context<Self>) -> Option<AnyElement> {
        if self.open_work["batch_work_actions"] != true {
            return None;
        }
        let disabled = self.stream_error.is_some() || self.drafts[thread].action_pending;
        let Some(review) = self.batch_review.as_ref().filter(|r| r.thread == thread) else {
            let mut bar = h_flex().gap_2();
            let mut visible = false;
            for (integrations, key) in [
                (false, "fuzukue-client-review-approvals"),
                (true, "fuzukue-client-review-retries"),
            ] {
                let entries = self.batch_items(integrations);
                if entries.len() < 2 {
                    continue;
                }
                visible = true;
                let thread = thread.to_owned();
                bar = bar.child(
                    touch_button(key)
                        .ghost()
                        .disabled(disabled)
                        .label(format!("{} ({})", self.locale.text(key), entries.len()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.batch_review = Some(Review {
                                thread: thread.clone(),
                                integrations,
                                entries: entries.clone(),
                                selected: vec![true; entries.len()],
                            });
                            cx.notify();
                        })),
                );
            }
            return visible.then(|| bar.into_any_element());
        };

        let mut rows = v_flex()
            .id("batch-items")
            .max_h(px(158.))
            .overflow_y_scroll()
            .gap_1();
        for (index, item) in review.entries.iter().enumerate() {
            let marker = if review.selected[index] { "✓" } else { "–" };
            rows = rows.child(
                h_flex()
                    .gap_2()
                    .items_start()
                    .child(
                        touch_button(format!("batch-check-{index}"))
                            .ghost()
                            .label(marker)
                            .disabled(disabled)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(flag) = this
                                    .batch_review
                                    .as_mut()
                                    .and_then(|r| r.selected.get_mut(index))
                                {
                                    *flag = !*flag;
                                    cx.notify();
                                }
                            })),
                    )
                    .child(div().flex_1().min_w_0().child(item.label.clone())),
            );
        }
        let count = review.selected.iter().filter(|v| **v).count();
        let ready = review
            .request(&self.batch_items(review.integrations))
            .is_some();
        let key = if count > 0 && !ready {
            "fuzukue-client-batch-stale"
        } else if review.integrations {
            "fuzukue-client-retry-selected"
        } else {
            "fuzukue-client-approve-selected"
        };
        Some(
            v_flex()
                .min_w_0()
                .w_full()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().border)
                .px_2()
                .py_1()
                .text_sm()
                .child(rows)
                .child(
                    h_flex()
                        .justify_end()
                        .gap_2()
                        .child(
                            touch_button("batch-cancel")
                                .ghost()
                                .label(self.locale.text("fuzukue-client-cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.batch_review = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            touch_button("batch-accept")
                                .disabled(disabled || !ready)
                                .label(format!("{} ({count})", self.locale.text(key)))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let Some(review) = this.batch_review.as_ref() else {
                                        return;
                                    };
                                    if this.selected.as_ref() != Some(&review.thread) {
                                        return;
                                    }
                                    let Some(request) =
                                        review.request(&this.batch_items(review.integrations))
                                    else {
                                        return;
                                    };
                                    let thread = review.thread.clone();
                                    this.batch_review = None;
                                    this.action(thread, request, None, window, cx);
                                })),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_review_never_adds_late_prompts_or_accepts_changed_items() {
        let item = |id: &str, after| Entry {
            id: id.into(),
            label: id.into(),
            after,
        };
        let mut review = Review {
            thread: "t".into(),
            integrations: false,
            entries: vec![item("a", None), item("b", None)],
            selected: vec![true, false],
        };
        let current = [item("a", None), item("c", None)];
        assert!(matches!(review.request(&current),
            Some(Request::ApproveBatch { prompt_ids, approved: true, .. }) if prompt_ids == ["a"]));
        review.selected[1] = true;
        assert!(review.request(&current).is_none());
        review.integrations = true;
        review.entries = vec![item("a", Some(1)), item("b", Some(2))];
        assert!(
            review
                .request(&[item("a", Some(1)), item("b", Some(3))])
                .is_none()
        );
        assert!(
            matches!(review.request(&review.entries), Some(Request::RetryIntegrationBatch { jobs, .. }) if jobs.len() == 2)
        );
    }
}
