//! A short index of explicit visits. No text, access grants or review decisions.
//! Independent of the draft lock so reading in a second window can't invalidate a draft.
use super::*;
use chrono::{Local as Clock, NaiveDate};
use fuzukue_server_protocol::source_reference::SourceReference;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct Visit {
    pub thread: String,
    pub question: String,
    pub time: i64,
    pub cursor: Option<u64>,
    pub source: Option<SourceReference>,
    pub manuscript: Option<String>,
}

impl Visit {
    pub fn stamp(&self, l: fuzukue_i18n::Locale) -> String {
        let Some(time) = chrono::DateTime::from_timestamp(self.time, 0) else {
            return String::new();
        };
        let time = time.with_timezone(&Clock);
        let day = day_label(time.date_naive(), Clock::now().date_naive());
        match day {
            Some(key) => format!("{} {}", l.text(key), time.format("%H:%M")),
            None => time.format("%Y-%m-%d %H:%M").to_string(),
        }
    }
}

fn day_label(date: NaiveDate, today: NaiveDate) -> Option<&'static str> {
    match today.signed_duration_since(date).num_days() {
        0 => Some("research-today"),
        1 => Some("research-yesterday"),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Resume {
    pub active: bool,
    pub visits: Vec<Visit>,
    pub disk_error: bool,
}

fn path(root: &Path, address: SocketAddr) -> PathBuf {
    let server = Sha256::digest(address.to_string());
    root.join("research-desk")
        .join(format!("resume-{server:x}.json"))
}

fn read(path: &Path) -> anyhow::Result<Vec<Visit>> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

fn update(
    path: &Path,
    thread: &str,
    question: &str,
    next: Option<Visit>,
) -> anyhow::Result<Vec<Visit>> {
    fs::create_dir_all(path.parent().unwrap())?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_extension("lock"))?;
    file.try_lock()?;
    let mut visits = read(path)?;
    let old = visits
        .iter()
        .position(|v| v.thread == thread && v.question == question)
        .map(|index| visits.remove(index));
    if let Some(mut next) = next {
        if let Some(old) = old {
            next.source = next.source.or(old.source);
            next.manuscript = next.manuscript.or(old.manuscript);
        }
        visits.insert(0, next);
        visits.truncate(96);
    }
    crate::preferences::save(path, &visits)?;
    Ok(visits)
}

impl Resume {
    fn install(&mut self, result: anyhow::Result<Vec<Visit>>) {
        self.disk_error = result.is_err();
        if let Ok(visits) = result {
            self.visits = visits;
        }
    }
    pub fn visit(&self, thread: &str, id: &str) -> Option<&Visit> {
        self.visits
            .iter()
            .find(|v| v.thread == thread && v.question == id)
    }

    pub fn entries<'a>(&self, thread: &str, board: &'a Board) -> Vec<&'a Entry> {
        let order: HashMap<_, _> = self
            .visits
            .iter()
            .enumerate()
            .filter(|(_, v)| v.thread == thread)
            .map(|(i, v)| (v.question.as_str(), i))
            .collect();
        let mut entries: Vec<_> = board
            .entries
            .iter()
            .filter(|e| {
                let q = &e.question;
                !q.content.archived || q.latest_cursor > q.content.reviewed_through
            })
            .collect();
        entries.sort_by_key(|e| {
            order
                .get(e.question.question_id.as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
        entries
    }
}

impl Client {
    pub(super) fn show_resume(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_marked_text(cx) {
            return;
        }
        self.research
            .resume
            .install(read(&path(&client_state_dir(), self.address)));
        self.research.resume.active = true;
        if let Some(b) = self.research.board_mut() {
            b.preview = None;
            b.pinned = None;
        }
        self.tab_focus.focus(window, cx);
        self.refresh_research(cx);
        cx.notify();
    }

    pub(crate) fn remember_question(
        &mut self,
        thread: &str,
        id: &str,
        source: Option<SourceReference>,
        manuscript: Option<String>,
    ) {
        let cursor = self
            .research
            .boards
            .get(thread)
            .filter(|b| b.status() == Connection::Ready)
            .and_then(|b| b.entry(id))
            .map(|e| e.history.cursor);
        let visit = Visit {
            thread: thread.to_owned(),
            question: id.to_owned(),
            time: Clock::now().timestamp(),
            cursor,
            source,
            manuscript,
        };
        self.research.resume.install(update(
            &path(&client_state_dir(), self.address),
            thread,
            id,
            Some(visit),
        ));
    }

    pub(super) fn forget_new_draft(&mut self, thread: &str, id: &str) {
        self.research.resume.install(update(
            &path(&client_state_dir(), self.address),
            thread,
            id,
            None,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar_boundaries_include_a_short_night_year_change_and_long_gap() {
        let before = NaiveDate::from_ymd_opt(2026, 12, 31)
            .unwrap()
            .and_hms_opt(23, 59, 59)
            .unwrap();
        let after = before + chrono::Duration::seconds(1);
        assert_eq!(
            day_label(before.date(), before.date()),
            Some("research-today")
        );
        assert_eq!(
            day_label(before.date(), after.date()),
            Some("research-yesterday")
        );
        assert_eq!(
            day_label(before.date(), after.date() + chrono::Duration::days(10)),
            None
        );
        assert_eq!(day_label(after.date(), before.date()), None);
    }

    #[test]
    fn restart_preserves_exact_location_without_storing_the_passage_across_threads() {
        let root = tempfile::tempdir().unwrap();
        let file = path(root.path(), "127.0.0.1:9".parse().unwrap());
        let bytes = "初雪\r\n初雪".as_bytes();
        let target =
            SourceReference::new("a", "doc", bytes, sources::span(8..14).unwrap()).unwrap();
        let mut v = Visit {
            thread: "a".into(),
            question: "q".into(),
            time: 1,
            cursor: Some(7),
            source: Some(target.clone()),
            manuscript: Some("manuscript".into()),
        };
        update(&file, "a", "q", Some(v.clone())).unwrap();
        v.source = None;
        v.manuscript = None;
        v.thread = "b".into();
        update(&file, "b", "q", Some(v.clone())).unwrap();
        v.thread = "a".into();
        v.time += 9 * 86400;
        update(&file, "a", "q", Some(v)).unwrap();
        let visits = read(&file).unwrap();
        assert_eq!(visits.len(), 2);
        assert_eq!(visits[0].thread, "a");
        assert_eq!(visits[0].source, Some(target));
        assert_eq!(visits[0].manuscript.as_deref(), Some("manuscript"));
        assert_eq!(
            visits[0].source.as_ref().unwrap().utf8_selection(bytes),
            Some("初雪")
        );
        assert!(visits[1].source.is_none() && visits[1].manuscript.is_none());
        assert!(!fs::read_to_string(&file).unwrap().contains("初雪"));
        assert!(read(&path(root.path(), "127.0.0.1:8".parse().unwrap()))
            .unwrap()
            .is_empty());
        update(&file, "b", "q", None).unwrap();
        assert_eq!(read(&file).unwrap(), visits[..1]);
        fs::write(&file, "{").unwrap();
        assert!(update(&file, "a", "q", None).is_err());
        assert_eq!(fs::read_to_string(file).unwrap(), "{");
    }
}
