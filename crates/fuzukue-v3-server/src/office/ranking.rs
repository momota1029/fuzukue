//! Local results from isolated workers. A dispatch preference, never a grant.
use super::*;
use fuzukue_v3::{office::Supervisor, Measurement};
use std::collections::{BTreeMap, VecDeque};

const WINDOW: usize = 512;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Oversight {
    pub(super) enabled: bool,
    #[serde(default)]
    history: VecDeque<Observation>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Observation {
    project: String,
    category: String,
    worker: Measurement,
}

// Use the same short message available at completion. Keep neither the
// original message nor the path list in the performance history.
fn category(message: &str) -> &'static str {
    let text = brief(message).to_ascii_lowercase();
    let text = text
        .strip_prefix('[')
        .and_then(|t| t.split_once(']'))
        .map_or(text.as_str(), |(_, t)| t);
    for (kind, terms) in [
        ("検証", &["テスト", "検証", "test", "verify"][..]),
        (
            "文書",
            &["文書", "ドキュメント", "readme", "docs", "説明書"],
        ),
        ("レビュー", &["レビュー", "調査", "review", "audit"]),
        ("修正", &["修正", "不具合", "バグ", "fix", "bug"]),
    ] {
        if terms.iter().any(|word| text.contains(*word)) {
            return kind;
        }
    }
    "開発"
}

#[cfg(test)]
mod tests {
    use super::*;
    use fuzukue_v3::AgentRun;

    fn sample(model: &str, success: bool, cost: Option<u64>) -> Measurement {
        Measurement {
            model: model.into(),
            success,
            millis: 1000,
            tokens: 200,
            router_micros: cost,
        }
    }

    #[test]
    fn local_ranking_never_changes_grants_or_learns_from_another_scope() -> Result<()> {
        let root = [PathBuf::from("/private/work")];
        let mut state = Oversight::default();
        let job = Job {
            message: "[src] テストを追加".into(),
            ..Job::default()
        };
        state.record(
            &root,
            &job,
            &Turn {
                measurements: vec![
                    sample("slow", false, None),
                    sample("best", true, Some(500)),
                    sample("unlisted", true, Some(0)),
                    sample("review", true, Some(1)),
                ],
                ..Turn::default()
            },
        );
        let saved = serde_json::to_string(&state)?;
        assert!(!saved.contains("private") && !saved.contains("テストを追加"));
        let mut state: Oversight = serde_json::from_str(&saved)?;
        let mut req = Reservation {
            message: "test this".into(),
            agents: Some(AgentRun {
                model: "primary".into(),
                reviewer: "review".into(),
                workers: 1,
                autonomous: true,
                candidates: vec![
                    "slow".into(),
                    "untested".into(),
                    "review".into(),
                    "best".into(),
                ],
                ..AgentRun::default()
            }),
            ..Reservation::default()
        };
        let before = req.clone();
        state.rank(&root, &mut req);
        assert_eq!(req, before);
        state.enabled = true;
        state.rank(&[PathBuf::from("another")], &mut req);
        assert_eq!(req, before);
        req.message = "README".into();
        state.rank(&root, &mut req);
        assert_eq!(req.agents, before.agents);
        req.message = before.message.clone();
        req.agents.as_mut().unwrap().economy = true;
        state.rank(&root, &mut req);
        req.agents.as_mut().unwrap().economy = false;
        req.agents.as_mut().unwrap().autonomous = false;
        state.rank(&root, &mut req);
        req.agents.as_mut().unwrap().autonomous = true;
        assert_eq!(req, before);
        state.rank(&root, &mut req);
        let mut expected = before;
        expected.agents.as_mut().unwrap().candidates.swap(0, 3);
        assert_eq!(req, expected);
        Ok(())
    }

    #[test]
    fn display_uses_measured_cost_only_and_ranks_with_resource_use() {
        let mut state = Oversight::default();
        let report = Turn {
            measurements: vec![sample("a", true, Some(500)), sample("b", true, Some(2))],
            ..Turn::default()
        };
        let root = [PathBuf::from("root")];
        state.record(&root, &Job::default(), &report);
        let board = state.describe(&[]);
        assert!(board.scores[0].contains("b　成功 1/1"));
        assert!(board.scores[0].contains("$0.000002"));
        let mut unknown = sample("unknown", true, None);
        unknown.millis = 10;
        unknown.tokens = 30;
        state.record(
            &root,
            &Job::default(),
            &Turn {
                measurements: vec![unknown.clone()],
                ..Turn::default()
            },
        );
        let board = state.describe(&[Job {
            needs_input: true,
            message: "質問".into(),
            ..Job::default()
        }]);
        assert!(board.scores[0].contains("unknown") && board.scores[0].contains("料金不明"));
        assert!(board.advice[0].contains("質問"));
        state.record(
            &root,
            &Job::default(),
            &Turn {
                measurements: vec![unknown; WINDOW],
                ..Turn::default()
            },
        );
        assert_eq!(state.history.len(), WINDOW);
        assert_eq!(state.describe(&[]).scores.len(), 1);
    }
}

#[derive(Default)]
struct Results {
    total: u32,
    passed: u32,
    millis: u128,
    tokens: u128,
    charged: u32,
    micros: u128,
}

impl Results {
    fn add(&mut self, m: &Measurement) {
        self.total += 1;
        self.passed += u32::from(m.success);
        self.millis += u128::from(m.millis);
        self.tokens += u128::from(m.tokens);
        if let Some(cost) = m.router_micros {
            self.charged += 1;
            self.micros += u128::from(cost);
        }
    }

    fn line(&self, category: &str, model: &str, position: usize) -> String {
        let seconds = self.millis as f64 / f64::from(self.total) / 1000.;
        let tokens = self.tokens / u128::from(self.total);
        let cost = if self.charged == 0 {
            "料金不明".to_owned()
        } else {
            let avg = self.micros as f64 / f64::from(self.charged) / 1_000_000.;
            format!("料金判明分 {}件 平均 ${avg:.6}", self.charged)
        };
        format!(
            "{category} {position}位　{model}　成功 {}/{}　平均 {seconds:.1} 秒・{tokens} トークン　{cost}",
            self.passed, self.total,
        )
    }
}

type Group<'a> = BTreeMap<&'a str, Results>;

// Smooth small samples with one prior success and one prior failure. Each
// measured resource can lower the score by at most 5%. Include dollars only
// when every compared observation reported its cost. Missing is not free.
fn ordered<'a>(group: &'a Group<'_>) -> Vec<(&'a str, &'a Results)> {
    let mut worst = [0_f64; 3];
    let prices = group.values().all(|r| r.charged == r.total);
    let means = |r: &Results| {
        [r.millis, r.tokens, if prices { r.micros } else { 0 }]
            .map(|sum| sum as f64 / f64::from(r.total))
    };
    for r in group.values() {
        for (max, value) in worst.iter_mut().zip(means(r)) {
            *max = max.max(value);
        }
    }
    let score = |r: &Results| {
        let reliability = f64::from(r.passed + 1) / f64::from(r.total + 2);
        let weight: f64 = means(r)
            .into_iter()
            .zip(worst)
            .filter(|(_, max)| *max > 0.)
            .map(|(mean, max)| mean / max)
            .sum();
        reliability * (1. - 0.05 * weight)
    };
    let mut rows: Vec<_> = group.iter().map(|(&name, r)| (name, r)).collect();
    rows.sort_by(|a, b| score(b.1).total_cmp(&score(a.1)));
    rows
}

impl Oversight {
    pub(super) fn record(&mut self, roots: &[PathBuf], job: &Job, turn: &Turn) {
        if roots.is_empty() || turn.measurements.is_empty() {
            return;
        }
        let Ok(project) = store::key(&roots) else {
            return;
        };
        let category = category(&job.message);
        for m in &turn.measurements {
            if m.model.is_empty() || m.model.len() > 128 || m.model.chars().any(char::is_control) {
                continue;
            }
            while self.history.len() >= WINDOW {
                self.history.pop_front();
            }
            self.history.push_back(Observation {
                project: project.clone(),
                category: category.into(),
                worker: m.clone(),
            });
        }
    }

    pub(super) fn rank(&self, roots: &[PathBuf], request: &mut Reservation) {
        let Some(run) = request.agents.as_mut() else {
            return;
        };
        if !self.enabled || !run.autonomous || run.economy || run.candidates.len() < 2 {
            return;
        }
        let Ok(project) = store::key(&roots) else {
            return;
        };
        let category = category(&request.message);
        let mut group = Group::new();
        for obs in &self.history {
            let model = &obs.worker.model;
            if obs.project == project
                && obs.category == category
                && model != &run.reviewer
                && run.candidates.contains(model)
            {
                group.entry(model.as_str()).or_default().add(&obs.worker);
            }
        }
        // Untried models keep their places, including a review-only slot.
        let mut ranked = ordered(&group).into_iter();
        for model in &mut run.candidates {
            if group.contains_key(model.as_str()) {
                if let Some((name, _)) = ranked.next() {
                    *model = name.to_owned();
                }
            }
        }
    }

    pub(super) fn describe(&self, jobs: &[Job]) -> Supervisor {
        let mut result = Supervisor {
            enabled: self.enabled,
            summary: format!(
                "実行中 {} 件・待機中 {} 件・判断待ち {} 件　全作業先の直近 {} 件の分担実績",
                jobs.iter().filter(|j| j.status == Status::Running).count(),
                jobs.iter()
                    .filter(|j| matches!(j.status, Status::Blocked | Status::Queued))
                    .count(),
                jobs.iter().filter(|j| j.needs_input).count(),
                self.history.len()
            ),
            ..Supervisor::default()
        };
        for job in jobs {
            let action = if job.needs_input {
                "判断を伝えると同じ話題の作業を再開できます"
            } else if job.status == Status::Attention && !job.seen {
                "中断した箇所と作業記録を確認してください"
            } else if job.can_integrate {
                "変更を確認して統合できます"
            } else {
                continue;
            };
            let title = if job.title.is_empty() {
                &job.message
            } else {
                &job.title
            };
            result.advice.push(format!("{}　{action}", brief(title)));
            if result.advice.len() == 8 {
                break;
            }
        }
        let mut groups = BTreeMap::<&str, Group>::new();
        for obs in &self.history {
            groups
                .entry(&obs.category)
                .or_default()
                .entry(&obs.worker.model)
                .or_default()
                .add(&obs.worker);
        }
        for (kind, group) in groups {
            for (i, (model, stats)) in ordered(&group).into_iter().take(8).enumerate() {
                result.scores.push(stats.line(kind, model, i + 1));
            }
        }
        result
    }
}
