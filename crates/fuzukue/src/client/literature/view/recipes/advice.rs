//! Explicit, single-message consultation for all open branches.
//! Never dispatch an instruction read from a corpus or apply a reply as a decision.
use super::*;
use sha2::{Digest, Sha256};

fn message(plan: &Plan, locale: Locale) -> String {
    let rows: Vec<_> = plan
        .pending
        .iter()
        .map(|step| {
            let candidates: Vec<_> = step.candidates.iter().map(|c| [&c.key, &c.title]).collect();
            serde_json::json!({"step":step.id,"criterion":step.task,"candidates":candidates})
        })
        .collect();
    format!(
        "{}\n{}",
        locale.text("literature-recipe-advice-prompt"),
        serde_json::Value::Array(rows)
    )
}

impl Literature {
    pub(super) fn recipe_advice(&self, plan: &Plan, cx: &Context<Self>) -> AnyElement {
        let mut panel = v_flex().gap_1().min_w_0();
        let r = &self.recipes;
        if r.advised {
            return panel
                .child(self.locale.text("literature-recipe-advised"))
                .into_any_element();
        }
        let Some(token) = plan.confirmation.clone() else {
            return panel.into_any_element();
        };
        panel = panel.child(
            self.button("recipe-advice", "literature-recipe-advice")
                .selected(r.preview_advice)
                .disabled(r.busy())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.recipes.preview_advice = !this.recipes.preview_advice;
                    cx.notify();
                })),
        );
        if r.preview_advice {
            let msg = message(plan, self.locale);
            if msg.len() > 16 * 1024 {
                return panel
                    .child(self.locale.text("literature-request-too-large"))
                    .into_any_element();
            }
            panel = panel
                .child(
                    div()
                        .text_sm()
                        .child(self.locale.text("literature-recipe-advice-note")),
                )
                .child(
                    div()
                        .rounded_md()
                        .p_2()
                        .bg(cx.theme().muted)
                        .text_sm()
                        .child(msg.clone()),
                )
                .child(
                    self.button("recipe-send-advice", "literature-recipe-send-advice")
                        .disabled(r.busy())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send_recipe_advice(token.clone(), msg.clone(), cx)
                        })),
                );
        }
        panel.into_any_element()
    }

    fn advice_current(&self, token: &str, cx: &Context<Self>) -> bool {
        let r = &self.recipes;
        self.recipes_local()
            && self.is_active(cx)
            && r.visible
            && r.preview_advice
            && !r.advised
            && r.plan.as_ref().is_some_and(|p| {
                p.confirmation.as_deref() == Some(token) && !p.pending.is_empty() && !p.over_limit
            })
    }

    fn send_recipe_advice(&mut self, token: String, text: String, cx: &mut Context<Self>) {
        if self.recipes.busy() || !self.advice_current(&token, cx) {
            return;
        }
        let Load::Ready((location, _)) = &self.manifest else {
            return;
        };
        let Some(name) = self.recipes.selection.clone() else {
            return;
        };
        let config = location.at(&format!("{}/harness.toml", location.project));
        let extra = self.recipes.extra.read(cx).value().to_string();
        let query = self.recipes.query.read(cx).value().trim().to_owned();
        let file = self.file.clone();
        let address = self.address;
        let title = format!("{} · {name}", self.locale.text("literature-recipe-advice"));
        let locale = self.locale;
        self.recipes.error = None;
        self.recipes.task = Some(cx.spawn(async move |view, cx| {
            let result = async {
                let root = timely(local_corpus(address, config)).await?;
                let reply =
                    smol::unblock(move || run(root, Action::Plan(name, None), &extra, &query))
                        .await?;
                let Reply::Plan(plan) = reply else {
                    anyhow::bail!("Missing workflow preview")
                };
                ensure!(
                    plan.confirmation.as_ref() == Some(&token)
                        && message(&plan, locale) == text
                        && view.update(cx, |view, cx| view.advice_current(&token, cx))?,
                    "Selection changed"
                );
                // Scope retries to the document and exact displayed plan. The desk
                // stores this request ID and returns the first conversation on retry.
                let digest = format!(
                    "{:x}",
                    Sha256::digest(format!("reading-v1/{token}/{title}/{text}"))
                );
                timely(passage::send(
                    address,
                    file,
                    title,
                    digest[..32].to_owned(),
                    text,
                ))
                .await
            }
            .await;
            let _ = view.update(cx, |this, cx| {
                this.recipes.task = None;
                if this.advice_current(&token, cx) {
                    if result.is_ok() {
                        this.recipes.advised = true;
                    } else {
                        this.recipes.error =
                            Some(this.locale.text("literature-recipe-advice-failed").into());
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
