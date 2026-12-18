//! Home owns summary data only. It never selects a board or touches the outbox.
use super::*;
use fuzukue_server_protocol::research_desk::{OverviewPage, OverviewRow, OVERVIEW_PAGE};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Overview {
    pub rows: Vec<OverviewRow>,
    pub chat: Option<String>,
    pub paper: Option<String>,
    pub page: usize,
    pub results: bool,
    pub active_only: bool,
    pub checked: Option<(Instant, String)>,
    pub connection: Connection,
    pub read: Option<Task<()>>,
    generation: Option<String>,
    cursor: u64,
    sweep: Sweep,
}

#[derive(Default)]
struct Sweep {
    generation: Option<String>,
    through: Option<u64>,
    started: Option<(Instant, String)>,
    rows: Vec<OverviewRow>,
    seen: HashSet<(String, String)>,
}

impl Overview {
    pub fn status(&self) -> Connection {
        self.connection.at(self.checked.as_ref().map(|c| c.0))
    }

    pub fn visible(&self, row: &OverviewRow) -> bool {
        self.matches_filters(row)
            && if self.results {
                Self::has_results(row)
            } else if self.active_only {
                Self::active(row)
            } else {
                !row.archived
            }
    }

    pub fn has_results(row: &OverviewRow) -> bool {
        let a = &row.activity;
        a.results > 0 || a.evidence > 0 || !a.outcome.is_empty()
    }

    pub fn active(row: &OverviewRow) -> bool {
        let a = &row.activity;
        a.running > 0 || a.waiting > 0 || a.accepted > 0
    }

    pub fn matches_filters(&self, row: &OverviewRow) -> bool {
        self.chat.as_ref().is_none_or(|t| t == &row.thread_id)
            && self.paper.as_ref().is_none_or(|p| row.sources.contains(p))
    }

    fn after(&self) -> u64 {
        self.sweep.rows.last().map_or(self.cursor, |r| r.sequence)
    }

    // Install only a complete sweep. Updates replace their original slots.
    fn page(&mut self, page: OverviewPage) -> Result<bool, Connection> {
        let mut after = self.after();
        if page.generation.is_empty()
            || self
                .generation
                .as_ref()
                .or(self.sweep.generation.as_ref())
                .is_some_and(|g| g != &page.generation)
            || page.through < after
            || self.sweep.through.is_some_and(|t| t != page.through)
            || page.rows.len() > OVERVIEW_PAGE
            || (page.has_more && page.rows.is_empty())
        {
            return Err(Connection::Stale);
        }
        self.sweep.generation = Some(page.generation);
        self.sweep.through = Some(page.through);
        for row in page.rows {
            if row.sequence <= after
                || row.sequence > page.through
                || row.thread_id.is_empty()
                || row.question_id.is_empty()
                || !self
                    .sweep
                    .seen
                    .insert((row.thread_id.clone(), row.question_id.clone()))
            {
                return Err(Connection::Stale);
            }
            after = row.sequence;
            self.sweep.rows.push(row);
        }
        if page.has_more {
            if after >= page.through {
                return Err(Connection::Stale);
            }
            return Ok(true);
        }
        let sweep = std::mem::take(&mut self.sweep);
        if self.generation.is_none() {
            self.rows.clear();
        }
        if !sweep.rows.is_empty() {
            let slots: HashMap<_, _> = self
                .rows
                .iter()
                .enumerate()
                .map(|(i, r)| ((r.thread_id.clone(), r.question_id.clone()), i))
                .collect();
            for row in sweep.rows {
                if let Some(i) = slots.get(&(row.thread_id.clone(), row.question_id.clone())) {
                    self.rows[*i] = row;
                } else {
                    self.rows.push(row);
                }
            }
        }
        self.generation = sweep.generation;
        self.cursor = page.through;
        self.connection = Connection::Ready;
        self.checked = sweep.started.or_else(|| {
            Some((
                Instant::now(),
                chrono::Local::now().format("%H:%M:%S").to_string(),
            ))
        });
        Ok(false)
    }

    fn failed(&mut self, status: Connection) {
        self.connection = status;
        self.sweep = Sweep::default();
        if matches!(status, Connection::Stale | Connection::Unsupported) {
            self.generation = None;
            self.cursor = 0;
            self.rows.clear();
        }
    }
}

impl Client {
    pub(super) fn refresh_overview(&mut self, cx: &mut Context<Self>) {
        let address = self.address;
        let overview = &mut self.research.overview;
        if overview.read.is_some() {
            return;
        }
        overview.sweep.started.get_or_insert_with(|| {
            (
                Instant::now(),
                chrono::Local::now().format("%H:%M:%S").to_string(),
            )
        });
        let mut after = overview.after();
        let mut through = overview.sweep.through;
        overview.read = Some(cx.spawn(async move |view, cx| {
            let mut stream = transport::overview_stream(address).await;
            // Yield between small batches even on a very large first visit.
            let mut i = 0;
            loop {
                if i == 4 {
                    smol::Timer::after(Duration::from_millis(250)).await;
                    if !matches!(
                        view.update(cx, |this, _| {
                            if this.research.active && !this.research.questions {
                                return true;
                            }
                            this.research.overview.read = None;
                            false
                        }),
                        Ok(true)
                    ) {
                        break;
                    }
                    i = 0;
                }
                i += 1;
                let page = match &mut stream {
                    Ok(stream) => transport::overview_page(stream, after, through).await,
                    Err(status) => Err(*status),
                };
                let more = view.update(cx, |this, cx| {
                    if this.address != address {
                        return false;
                    }
                    let visible = this.research.active && !this.research.questions;
                    let overview = &mut this.research.overview;
                    let before = (overview.status(), overview.cursor);
                    match page.and_then(|page| overview.page(page)) {
                        Ok(true) if visible => {
                            after = overview.after();
                            through = overview.sweep.through;
                            return true;
                        }
                        Ok(_) => {}
                        Err(status) => overview.failed(status),
                    }
                    overview.read = None;
                    // Empty sweeps still refresh the freshness deadline. Do not
                    // repaint the desk (or a section editor) for a heartbeat.
                    if visible
                        && (before != (overview.status(), overview.cursor)
                            || before.0 == Connection::Unknown)
                    {
                        cx.notify();
                    }
                    false
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        }));
        if overview.status() != Connection::Ready {
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(seq: u64, thread: &str, paper: &str) -> OverviewRow {
        OverviewRow {
            sequence: seq,
            thread_id: thread.into(),
            title: "Same".into(),
            question_id: "q".into(),
            text: format!("question {seq}"),
            sources: vec![paper.into()],
            archived: false,
            unseen: false,
            activity: Default::default(),
        }
    }

    fn page(rows: Vec<OverviewRow>, through: u64, has_more: bool) -> OverviewPage {
        OverviewPage {
            generation: "one".into(),
            rows,
            through,
            has_more,
        }
    }

    #[test]
    fn parallel_results_stay_with_their_source_and_original_handoff() {
        // Identical chat titles, question IDs, local result names and cursors.
        let mut dev = row(1, "development", "resolver");
        let mut paper = row(2, "research", "manuscript");
        for r in [&mut dev, &mut paper] {
            r.activity.last_result = Some((1, "results".into()));
            r.activity.results = 1;
            r.activity.evidence = 1;
        }
        dev.activity.outcome = "Yulang tests".into();
        paper.activity.outcome = "mm-CLT lemma".into();
        let mut o = Overview::default();
        o.page(page(vec![dev.clone(), paper.clone()], 2, false))
            .unwrap();
        o.results = true;
        o.paper = Some("manuscript".into());
        o.chat = Some("development".into());
        assert!(!o.rows.iter().any(|r| o.visible(r)));
        o.chat = Some("research".into());
        let r = o.rows.iter().find(|r| o.visible(r)).unwrap();
        assert_eq!(r.activity.outcome, "mm-CLT lemma");
        assert_eq!(r.thread_id, "research");
        dev.sequence = 3;
        dev.activity.running = 1;
        o.page(page(vec![dev], 3, false)).unwrap();
        assert!(!o.visible(&o.rows[0]));
        assert_eq!(o.rows[1].activity.outcome, "mm-CLT lemma");
        o.chat = None;
        o.paper = Some("resolver".into());
        let r = o.rows.iter().find(|r| o.visible(r)).unwrap();
        assert_eq!(r.thread_id, "development");
        assert_eq!(r.activity.outcome, "Yulang tests");
        assert_eq!(r.activity.last_result, Some((1, "results".into())));
        assert!(Overview::active(r));
        // A check can be the only recorded evidence, with no linked artifact.
        paper.activity = Default::default();
        paper.activity.evidence = 1;
        assert!(Overview::has_results(&paper));
        paper.activity = serde_json::from_str(r#"{"outcome":"legacy"}"#).unwrap();
        assert_eq!(paper.activity.evidence, 0);
        assert!(Overview::has_results(&paper));
    }

    #[test]
    fn empty_sweep_refreshes_freshness_without_changing_slots_or_filters() {
        let mut o = Overview::default();
        o.page(page(vec![row(1, "a", "one")], 1, false)).unwrap();
        o.active_only = true;
        o.chat = Some("a".to_owned());
        o.checked.as_mut().unwrap().0 -= Duration::from_secs(14);
        let checked = o.checked.as_ref().unwrap().0;
        let before = (o.status(), o.cursor);
        o.page(page(vec![], 1, false)).unwrap();
        assert_eq!(before, (o.status(), o.cursor));
        assert!(o.checked.as_ref().unwrap().0 > checked);
        assert_eq!(o.rows[0].thread_id, "a");
        assert_eq!(o.chat.as_deref(), Some("a"));
        assert!(o.active_only);
    }

    #[test]
    fn stable_composite_slots_across_pages_filters_and_reconnect() {
        let mut o = Overview::default();
        assert!(o.page(page(vec![row(1, "a", "one")], 2, true)).unwrap());
        assert!(o.rows.is_empty());
        assert!(!o.page(page(vec![row(2, "b", "two")], 2, false)).unwrap());
        let mut first = row(4, "a", "one");
        first.activity.outcome = "lasting".into();
        o.page(page(vec![row(3, "b", "two"), first], 4, false))
            .unwrap();
        assert_eq!(o.rows[0].thread_id, "a");
        assert_eq!(o.rows[1].text, "question 3");
        o.chat = Some("b".into());
        o.paper = Some("one".into());
        assert!(!o.rows.iter().any(|r| o.visible(r)));
        o.chat = None;
        o.results = true;
        assert!(o.visible(&o.rows[0]) && !o.visible(&o.rows[1]));
        o.failed(Connection::Disconnected);
        assert_eq!(o.status(), Connection::Disconnected);
        assert_eq!(o.rows.len(), 2);
        o.page(page(vec![], 4, false)).unwrap();
        o.checked.as_mut().unwrap().0 -= Duration::from_secs(16);
        assert_eq!(o.status(), Connection::Stale);
        assert!(o.page(page(vec![row(4, "a", "one")], 5, true)).is_err());
        assert!(o.page(page(vec![], 6, true)).is_err());
    }
}
