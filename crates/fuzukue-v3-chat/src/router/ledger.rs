//! Reserve before dispatch. A lost process leaves a conservative charge on
//! disk; a cancelled turn still settles in the blocking HTTP task.
use super::{select, RouterModel, RouterState, Session};
use anyhow::{ensure, Context, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Instant};

const BUDGET: &str = "OpenRouter: budget";
const MAX_OUT: u64 = 16_384;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Chat {
    budget: Option<f64>,
    spent: f64,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Ledger {
    pub(super) revision: u64,
    pub(super) saved: bool,
    pub(super) free_only: bool,
    monthly: Option<f64>,
    month: String,
    spent: f64,
    chats: BTreeMap<String, Chat>,
    history: BTreeMap<String, select::History>,
    estimated: bool,
    outstanding: u64,
    #[serde(skip)]
    pending: f64,
}

fn month() -> String {
    Utc::now().format("%Y-%m").to_string()
}
impl Ledger {
    pub(super) fn describe(&self, chat: &str, status: &mut RouterState) {
        let entry = self.chats.get(chat);
        status.chat = entry.and_then(|v| v.budget);
        status.chat_spent = entry.map_or(0., |v| v.spent);
        status.monthly = self.monthly;
        status.month_spent = if self.month == month() {
            self.spent
        } else {
            0.
        };
        status.pending = self.pending;
        status.estimated = self.estimated || self.outstanding > 0;
    }
    pub(super) fn set_policy(
        &mut self,
        file: &str,
        monthly: Option<f64>,
        chat: Option<f64>,
        free_only: bool,
    ) -> Result<()> {
        ensure!(
            monthly
                .into_iter()
                .chain(chat)
                .all(|n| n.is_finite() && n > 0.0 && n <= 1e9),
            BUDGET
        );
        if !file.is_empty() {
            self.chats.entry(file.to_owned()).or_default().budget = chat;
        } else {
            ensure!(chat.is_none(), BUDGET)
        }
        self.monthly = monthly;
        self.free_only = free_only;
        Ok(())
    }
    fn remaining(&self, file: &str, month: &str) -> Option<f64> {
        self.monthly
            .map(|n| n - if self.month == month { self.spent } else { 0. })
            .into_iter()
            .chain(
                self.chats
                    .get(file)
                    .and_then(|c| c.budget.map(|n| n - c.spent)),
            )
            .reduce(f64::min)
            .map(|n| n.max(0.))
    }
    fn book(&mut self, file: &str, period: &str, reserve: f64) {
        if self.month != period {
            self.month = period.to_owned();
            self.spent = 0.;
        }
        self.spent += reserve;
        if !file.is_empty() {
            self.chats.entry(file.to_owned()).or_default().spent += reserve;
        }
        self.pending += reserve;
        self.outstanding += 1;
    }
    fn settle(&mut self, file: &str, period: &str, reserve: f64, charged: f64, estimated: bool) {
        if self.month == period {
            self.spent = (self.spent - reserve).max(0.) + charged;
        }
        if let Some(chat) = self.chats.get_mut(file) {
            chat.spent = (chat.spent - reserve).max(0.) + charged;
        }
        self.pending = (self.pending - reserve).max(0.);
        self.outstanding = self.outstanding.saturating_sub(1);
        self.estimated |= estimated;
    }
}

fn cost(model: &RouterModel, input: u64, output: u64) -> f64 {
    model.request + (input as f64 * model.input + output as f64 * model.output) / 1_000_000.
}

fn quote(
    model: &RouterModel,
    free_only: bool,
    limit: Option<f64>,
    input: u64,
) -> Option<(u64, f64)> {
    if free_only && (!model.free || cost(model, 1, 1) != 0.) {
        return None;
    }
    let mut output = MAX_OUT.min(model.context.checked_sub(input)?);
    if let Some(remaining) = limit {
        let available = remaining - cost(model, input, 0);
        if available < 0. {
            return None;
        }
        if model.output > 0. {
            output = output.min((available * 1_000_000. / model.output).floor() as u64);
        }
    }
    let price = cost(model, input, output);
    (output >= 128 && price.is_finite() && price >= 0. && limit.is_none_or(|l| price <= l))
        .then_some((output, price))
}

struct Reservation {
    period: String,
    max_tokens: u64,
    reserve: f64,
    model: Option<RouterModel>,
    capped: bool,
    free_only: bool,
}
impl Reservation {
    fn apply(&self, body: &mut Value) {
        body["max_tokens"] = json!(self.max_tokens);
        if self.capped {
            let model = self.model.as_ref().unwrap();
            let max = if self.free_only {
                json!({"prompt":0,"completion":0,"request":0})
            } else {
                json!({"prompt":model.input,"completion":model.output,"request":model.request})
            };
            body["provider"] = json!({"max_price":max});
        }
    }
    fn charge(&self, raw: Option<&Value>) -> (f64, bool) {
        let Some(data) = raw else {
            return (self.reserve, true);
        };
        let usage = &data["usage"];
        if let Some(c) = usage["cost"].as_f64().filter(|c| c.is_finite() && *c >= 0.) {
            return (c, false);
        }
        if let (Some(m), Some(i), Some(o)) = (
            &self.model,
            usage["prompt_tokens"].as_u64(),
            usage["completion_tokens"].as_u64(),
        ) {
            return (cost(m, i, o), true);
        }
        (self.reserve, true)
    }
}
impl Session {
    pub(crate) async fn resolve(&self, run: &mut fuzukue_v3::AgentRun, input: u64) -> Result<()> {
        let auto = |m: &String| m.strip_prefix("openrouter:").is_some_and(select::automatic);
        let required = [&run.model, &run.front, &run.reviewer]
            .into_iter()
            .any(auto);
        let optional = |m: &String| m.starts_with("openrouter:");
        if !required && !run.candidates.iter().any(optional) {
            return Ok(());
        }
        if !self.available() {
            ensure!(!required, "OpenRouter の API キーが必要です");
            run.candidates.retain(|m| !optional(m));
            return Ok(());
        }
        let restricted = self.restricted();
        if required || restricted || run.candidates.iter().any(auto) {
            let service = self.service.clone();
            if let Err(error) = tokio::task::spawn_blocking(move || service.refresh(false)).await? {
                if required {
                    return Err(error);
                }
                run.candidates
                    .retain(|m| !(auto(m) || restricted && optional(m)));
                return Ok(());
            }
        }
        let state = self.service.inner.lock().unwrap();
        let ledger = &state.ledger;
        let limit = ledger.remaining(&self.chat, &month());
        let choose = |model: &mut String, exclude: &[&str]| -> Result<()> {
            if !auto(model) {
                return Ok(());
            }
            let choices = state.catalog.models.iter().filter(|m| {
                !exclude
                    .iter()
                    .any(|id| id.strip_prefix("openrouter:") == Some(m.id.as_str()))
                    && quote(m, ledger.free_only, limit, input).is_some()
            });
            let picked = select::choose(
                model.trim_start_matches("openrouter:"),
                choices,
                &ledger.history,
                input,
            )
            .context("OpenRouter の予算、無料限定、入力長に合うモデルがありません")?;
            *model = format!("openrouter:{}", picked.id);
            Ok(())
        };
        choose(&mut run.front, &[])?;
        choose(&mut run.model, &[&run.reviewer])?;
        // A missing optional worker must not veto another provider's turn.
        run.candidates.retain_mut(|model| {
            if auto(model) {
                return choose(model, &[&run.reviewer]).is_ok();
            }
            let Some(id) = model.strip_prefix("openrouter:") else {
                return true;
            };
            state
                .catalog
                .models
                .iter()
                .find(|m| m.id == id)
                .map_or(!restricted, |m| {
                    quote(m, ledger.free_only, limit, input).is_some()
                })
        });
        let mut seen = std::collections::HashSet::new();
        run.candidates
            .retain(|m| m != &run.model && seen.insert(m.clone()));
        let mut workers = vec![run.model.as_str()];
        workers.extend(run.candidates.iter().map(String::as_str));
        choose(&mut run.reviewer, &workers)?;
        run.validate()
    }

    pub(crate) fn restricted(&self) -> bool {
        let state = self.service.inner.lock().unwrap();
        state.ledger.free_only || state.ledger.remaining(&self.chat, &month()).is_some()
    }

    fn reserve(&self, id: &str, input: u64) -> Result<(String, Reservation)> {
        let service = &self.service;
        let period = month();
        let mut state = service.inner.lock().unwrap();
        ensure!(!state.broken, "OpenRouter: settings");
        let secret = self.key(&state)?;
        let restricted =
            state.ledger.free_only || state.ledger.remaining(&self.chat, &period).is_some();
        if restricted && !state.catalog.fresh() {
            let revision = self.revision(&state);
            drop(state);
            service.refresh(false)?;
            state = service.inner.lock().unwrap();
            ensure!(revision == self.revision(&state), super::STALE);
        }
        let mut next = state.ledger.clone();
        let free_only = next.free_only;
        let limit = next.remaining(&self.chat, &period);
        let model = state.catalog.models.iter().find(|m| m.id == id).cloned();
        let (max_tokens, reserve) = match &model {
            Some(m) => quote(m, free_only, limit, input)
                .context("OpenRouter の無料限定・予算・入力長のいずれかが上限に合いません")?,
            None if restricted => {
                anyhow::bail!("料金を確認できないモデルは無料限定・予算設定中に使用できません")
            }
            None => (MAX_OUT, 0.),
        };
        next.book(&self.chat, &period, reserve);
        service.commit(&mut state, next)?;
        Ok((
            secret,
            Reservation {
                period,
                max_tokens,
                reserve,
                model,
                capped: restricted,
                free_only,
            },
        ))
    }

    /// Runs inside the non-cancellable HTTP task. No lock is held over the network.
    pub(crate) fn infer(
        &self,
        id: &str,
        mut body: Value,
        post: impl FnOnce(&str, &str) -> Result<Vec<u8>>,
    ) -> Result<Vec<u8>> {
        // Use bytes plus message framing as a conservative prompt token estimate.
        let bytes = body["messages"][0]["content"]
            .as_str()
            .context("Missing text prompt")?
            .len();
        let (key, hold) = self.reserve(id, bytes as u64 + 256)?;
        hold.apply(&mut body);
        let start = Instant::now();
        let result = post(&key, &body.to_string());
        let response = result
            .as_ref()
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(raw).ok());
        let success = response
            .as_ref()
            .is_some_and(|v| v["choices"][0]["finish_reason"] == "stop");
        let tokens = response
            .as_ref()
            .and_then(|v| v["usage"]["completion_tokens"].as_u64())
            .unwrap_or(0);
        let rejected = result
            .as_ref()
            .err()
            .is_some_and(|e| e.is::<super::super::providers::Rejected>());
        let (charged, estimated) = if rejected {
            (0., false)
        } else {
            hold.charge(response.as_ref())
        };
        let mut state = self.service.inner.lock().unwrap();
        let mut next = state.ledger.clone();
        next.history
            .entry(id.to_owned())
            .or_default()
            .observe(start.elapsed(), tokens, success);
        next.settle(&self.chat, &hold.period, hold.reserve, charged, estimated);
        self.service.commit(&mut state, next)?;
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::{Catalog, RouterAction, STATE};
    use fuzukue_v3::AgentRun;
    use std::sync::Arc;

    fn paid() -> RouterModel {
        RouterModel {
            id: "example/paid".into(),
            input: 1.,
            output: 2.,
            context: 8192,
            ..Default::default()
        }
    }

    fn setup(home: &std::path::Path) -> Session {
        let mut s = Session::open(home, "fixture").for_chat(":dialogue");
        let service = Arc::get_mut(&mut s.service).unwrap();
        service.environment = Some("test-only-secret".into());
        service.inner.get_mut().unwrap().catalog = Catalog {
            updated: Utc::now().timestamp(),
            models: vec![
                paid(),
                RouterModel {
                    id: "example/free".into(),
                    free: true,
                    context: 8192,
                    ..Default::default()
                },
            ],
        };
        s
    }

    fn status(s: &Session) -> RouterState {
        s.settings(true, false, "", RouterAction::Status).unwrap()
    }

    fn policy(s: &Session, free_only: bool, monthly: f64, chat: f64) {
        s.settings(
            true,
            false,
            &status(s).revision,
            RouterAction::Policy {
                monthly: Some(monthly),
                chat: Some(chat),
                free_only,
            },
        )
        .unwrap();
    }

    fn prompt() -> Value {
        json!({"messages":[{"role":"user","content":"test"}]})
    }

    #[test]
    fn quotes_bound_context_input_request_and_completion() {
        let mut m = paid();
        assert_eq!(quote(&m, false, None, 8192 - 256).unwrap().0, 256);
        assert!(quote(&m, false, None, 8192).is_none());
        assert!(quote(&m, false, Some(0.0002), 200).is_none());
        m.request = 0.01;
        assert!(quote(&m, false, Some(0.009), 100).is_none());
        m.free = true;
        assert!(quote(&m, true, None, 10).is_none());
        let (n, price) = quote(&m, false, Some(0.011), 100).unwrap();
        assert!((449..=450).contains(&n) && price <= 0.011);
    }

    #[test]
    fn workers_share_durable_reservations_and_refund_unused_budget() -> Result<()> {
        let home = tempfile::tempdir()?;
        let s = setup(home.path());
        let sibling = s.clone().for_chat(":other");
        policy(&s, false, 0.001, 0.001);
        let id = "example/paid";
        s.infer(id, prompt(), |key, text| {
            assert!(key == "test-only-secret" && !text.contains(key));
            let request: Value = serde_json::from_str(text)?;
            assert_eq!(request["provider"]["max_price"]["completion"], 2.);
            assert!(request["max_tokens"].as_u64().unwrap() <= 370);
            for worker in [&s, &sibling] {
                assert!(worker
                    .infer(id, prompt(), |_, _| panic!("double spent"))
                    .is_err());
            }
            let outstanding = status(&s);
            assert!(outstanding.pending > 0. && outstanding.estimated);
            let after_crash = setup(home.path());
            assert!(after_crash.reserve(id, 260).is_err());
            assert!(status(&after_crash).estimated);
            Ok(
                json!({"usage":{"cost":0.00025},"choices":[{"finish_reason":"stop"}]})
                    .to_string()
                    .into_bytes(),
            )
        })?;
        let settled = status(&s);
        assert_eq!(
            (settled.chat_spent, settled.month_spent, settled.pending),
            (0.00025, 0.00025, 0.)
        );
        assert!(!settled.estimated);
        assert_eq!(status(&sibling).chat_spent, 0.);
        assert_eq!(status(&setup(home.path())).month_spent, 0.00025);
        let disk = std::fs::read_to_string(home.path().join(STATE))?;
        assert!(!disk.contains("test-only-secret") && !disk.contains(":dialogue"));
        Ok(())
    }

    #[test]
    fn unknown_or_paid_models_stop_before_post_and_lost_responses_retain_reservation() -> Result<()>
    {
        let home = tempfile::tempdir()?;
        let s = setup(home.path());
        policy(&s, true, 1., 0.005);
        for id in ["example/paid", "example/unknown:free"] {
            assert!(s
                .infer(id, prompt(), |_, _| panic!("sent paid call"))
                .is_err());
        }
        s.infer("example/free", prompt(), |_, text| {
            let data: Value = serde_json::from_str(text)?;
            assert_eq!(
                data["provider"]["max_price"],
                json!({"prompt":0,"completion":0,"request":0})
            );
            Ok(br#"{"usage":{"cost":0}}"#.to_vec())
        })?;
        assert_eq!(status(&s).month_spent, 0.);
        policy(&s, false, 1., 0.005);
        assert!(s
            .infer("example/paid", prompt(), |_, _| anyhow::bail!("lost"))
            .is_err());
        let state = status(&s);
        assert!(state.estimated && state.chat_spent > 0.0049 && state.pending == 0.);
        assert!(s.reserve("example/paid", 260).is_err());
        assert!(s
            .clone()
            .for_chat(":other")
            .reserve("example/paid", 260)
            .is_ok());
        Ok(())
    }

    #[test]
    fn rollover_preserves_chat_limit_and_old_calls_settle_in_their_own_month() {
        let mut l = Ledger::default();
        l.set_policy("a", Some(10.), Some(8.), false).unwrap();
        l.book("a", "2026-12", 5.);
        l.book("b", "2027-01", 2.);
        l.settle("a", "2026-12", 5., 1., false);
        assert_eq!(l.remaining("a", "2027-01"), Some(7.));
        assert_eq!(l.remaining("b", "2027-01"), Some(8.));
    }

    #[tokio::test]
    async fn automatic_roles_respect_free_policy_without_blocking_unrelated_workers() -> Result<()>
    {
        let home = tempfile::tempdir()?;
        let mut s = setup(home.path());
        let auto = "openrouter:fuzukue/auto-speed";
        policy(&s, true, 1., 0.1);
        let mut run = AgentRun {
            workers: 1,
            front: auto.into(),
            model: "codex".into(),
            candidates: vec!["openrouter:example/paid".into(), auto.into()],
            ..Default::default()
        };
        s.resolve(&mut run, 256).await?;
        assert_eq!(run.front, "openrouter:example/free");
        assert_eq!(run.candidates, ["openrouter:example/free"]);
        Arc::get_mut(&mut s.service).unwrap().environment = None;
        run.front.clear();
        run.candidates = vec![auto.into()];
        s.resolve(&mut run, 256).await?;
        assert!(run.candidates.is_empty());
        run.model = auto.into();
        assert!(s.resolve(&mut run, 256).await.is_err());
        Ok(())
    }
}
