//! Persistent desktop timers and events. An occurrence is a normal queue
//! entry. Its id and the advanced trigger cursor are published by the same
//! atomic office.json replacement, before any agent can start.
use super::*;
use chrono::{Datelike, Days, Local, TimeZone};
use fuzukue_v3::office::{Schedule, ScheduleControl, Trigger};
use std::{collections::BTreeMap, time::Duration};

#[cfg(test)]
mod tests;

const MAX_RULES: usize = 64;
const MAX_WATCH_ENTRIES: usize = 512;
const POLL: u64 = 10;
const SOURCE: &str = "元の予約、対話、作業先が変わりました。設定を確認してください";
const WATCH: &str = "監視対象には作業先内の通常ファイルまたはフォルダを指定してください";
const CLOCK: &str = "実行する時刻または曜日を確認してください";
const MISSING: &str = "定期実行の設定が見つかりません";

pub(super) fn generated(id: &str) -> bool {
    id.starts_with("scheduled/")
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Rule {
    state: Schedule,
    // Includes the approved workspace locations, not only their aliases.
    source: String,
    stamp: String,
    unsettled: bool,
    // Do not persist every poll. Inspect watches again on restart.
    #[serde(skip)]
    poll_at: u64,
}

fn validate_trigger(trigger: &Trigger, limit: u32) -> Result<()> {
    ensure!((1..=365).contains(&limit), "実行回数は 1〜365 回です");
    match trigger {
        Trigger::Interval { minutes } => {
            ensure!((1..=525600).contains(minutes), "間隔は 1〜525600 分です");
        }
        Trigger::Daily { hour, minute } | Trigger::Weekly { hour, minute, .. } => {
            ensure!(*hour < 24 && *minute < 60, CLOCK);
            if let Trigger::Weekly { weekday, .. } = trigger {
                ensure!((1..=7).contains(weekday), CLOCK);
            }
        }
        Trigger::Changed { path } => {
            ensure!(
                fuzukue_v3::office::valid_area(path)
                    && path.split('/').all(fuzukue_v3_chat::project_component),
                WATCH
            );
        }
        Trigger::After { id } => {
            ensure!(
                limit == 1 && !id.is_empty(),
                "完了時は 1 回だけ実行できます"
            );
        }
    }
    Ok(())
}

// Compute the next wall-clock time instead of adding 24 hours. Skip a
// nonexistent time at a DST change and take a repeated time only once.
fn calendar<T: TimeZone>(
    zone: T,
    now: u64,
    weekday: Option<u8>,
    hour: u8,
    minute: u8,
) -> Result<u64> {
    let today = zone
        .timestamp_opt(i64::try_from(now)?, 0)
        .single()
        .context(CLOCK)?
        .date_naive();
    for days in 0..=14 {
        let day = today.checked_add_days(Days::new(days)).context(CLOCK)?;
        if weekday.is_some_and(|n| day.weekday().number_from_monday() != u32::from(n)) {
            continue;
        }
        let time = day
            .and_hms_opt(hour.into(), minute.into(), 0)
            .context(CLOCK)?;
        if let Some(next) = zone.from_local_datetime(&time).earliest() {
            if let Ok(seconds) = u64::try_from(next.timestamp()) {
                if seconds > now {
                    return Ok(seconds);
                }
            }
        }
    }
    bail!(CLOCK)
}

fn following(trigger: &Trigger, previous: u64, now: u64) -> Result<u64> {
    match trigger {
        Trigger::Interval { minutes } => {
            let period = u64::from(*minutes) * 60;
            // Coalesce missed ticks to one job without drifting the cadence.
            let span = if previous == 0 {
                0
            } else {
                now.saturating_sub(previous)
            };
            now.checked_add(period - span % period).context(CLOCK)
        }
        Trigger::Daily { hour, minute } => calendar(Local, now, None, *hour, *minute),
        Trigger::Weekly {
            weekday,
            hour,
            minute,
        } => calendar(Local, now, Some(*weekday), *hour, *minute),
        Trigger::After { .. } | Trigger::Changed { .. } => Ok(0),
    }
}

fn ordinary(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    !meta.is_symlink() && (meta.is_file() || meta.is_dir())
}

// No file contents, process output, names or events are added to the prompt.
// A bounded, non-recursive listing never follows symlinks or junctions.
fn fingerprint(root: &Path, relative: &str) -> Result<String> {
    ensure!(ordinary(&root.symlink_metadata()?), WATCH);
    let root = root.canonicalize()?;
    let mut path = root.clone();
    for part in relative.split('/') {
        path.push(part);
        ensure!(
            ordinary(&path.symlink_metadata()?) && path.canonicalize()? == path,
            WATCH
        );
    }
    let target = path.symlink_metadata()?;
    ensure!(ordinary(&target), WATCH);
    if target.is_file() {
        return store::key(&("file", target.len(), target.modified()?));
    }
    let mut entries = BTreeMap::new();
    for (index, entry) in fs::read_dir(&path)?.enumerate() {
        ensure!(
            index < MAX_WATCH_ENTRIES,
            "監視対象の直下は 512 項目までです"
        );
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !fuzukue_v3_chat::project_component(&name) {
            continue;
        }
        let info = entry.path().symlink_metadata()?;
        if ordinary(&info) {
            entries.insert(name, (info.is_dir(), info.len(), info.modified()?));
        }
    }
    store::key(&("directory", entries))
}

fn signature(entry: &Entry) -> Result<String> {
    store::key(&(
        &entry.request,
        &entry.job.file,
        &entry.job.after,
        &entry.roots,
        entry.demo,
    ))
}

impl Rule {
    pub(super) fn references(&self) -> impl Iterator<Item = &String> {
        let dependency = match &self.state.trigger {
            Trigger::After { id } => Some(id),
            _ => None,
        };
        std::iter::once(&self.state.id)
            .chain((!self.state.last_job.is_empty()).then_some(&self.state.last_job))
            .chain(dependency)
    }

    pub(super) fn snapshot(&self) -> Schedule {
        self.state.clone()
    }

    fn active(&self) -> bool {
        !self.state.paused && self.state.issued < self.state.limit
    }

    pub(super) fn schedules_job(&self, id: &str) -> bool {
        self.active() && self.state.id == id
    }

    fn pause(&mut self, detail: &str) {
        self.state.paused = true;
        self.state.next_at = 0;
        self.state.detail = detail.to_owned();
    }

    fn source<'a>(&self, queue: &'a Queue, store: &Store, demo: bool) -> Result<&'a Entry> {
        let entry = queue.schedule_entry(&self.state.id).context(SOURCE)?;
        ensure!(
            !generated(&entry.job.id) && entry.demo == demo && self.source == signature(entry)?,
            SOURCE
        );
        check_thread(store.thread(&entry.job.file)?, &entry.request)?;
        for (alias, original) in entry.request.workspaces.iter().zip(&entry.roots) {
            ensure!(
                store.folders.development_path(alias).as_ref().ok() == Some(original),
                SOURCE
            );
        }
        Ok(entry)
    }

    fn watch(&self, source: &Entry) -> Result<String> {
        let Trigger::Changed { path } = &self.state.trigger else {
            return Ok(String::new());
        };
        let [root] = &source.roots[..] else {
            bail!("監視には作業先が 1 つ必要です")
        };
        fingerprint(root, path).map_err(|_| anyhow::anyhow!(WATCH))
    }

    fn arm(&mut self, queue: &Queue, store: &Store, demo: bool, now: u64) -> Result<()> {
        let entry = self.source(queue, store, demo)?;
        self.stamp = self.watch(entry)?;
        self.poll_at = now.saturating_add(POLL);
        self.state.next_at = following(&self.state.trigger, 0, now)?;
        self.state.detail.clear();
        self.state.paused = false;
        Ok(())
    }

    // An existing occurrence always wins over a timer. Its terminal state
    // wakes the dispatcher just like the completion of any other reservation.
    fn delay(&self, queue: &Queue, now: u64) -> Option<u64> {
        if !self.active() {
            return None;
        }
        if !self.state.last_job.is_empty() {
            let last = queue.schedule_entry(&self.state.last_job)?;
            if matches!(
                last.job.status,
                Status::Held | Status::Queued | Status::Running
            ) {
                return None;
            }
            if self.unsettled {
                return Some(0);
            }
        }
        match &self.state.trigger {
            Trigger::After { id } => {
                let dep = queue.schedule_entry(id)?;
                (dep.job.status == Status::Done).then_some(0)
            }
            Trigger::Changed { .. } => Some(self.poll_at.saturating_sub(now).min(POLL)),
            _ => Some(self.state.next_at.saturating_sub(now).min(300)),
        }
    }

    fn advance(
        &mut self,
        queue: &Queue,
        store: &Store,
        demo: bool,
        now: u64,
    ) -> Result<Option<Reservation>> {
        let entry = self.source(queue, store, demo)?;
        if self.unsettled {
            let last = queue
                .schedule_entry(&self.state.last_job)
                .context(MISSING)?;
            self.unsettled = false;
            ensure!(
                last.job.status == Status::Done,
                "前回の実行が中断または判断待ちになりました"
            );
            // A writer must not repeatedly trigger itself. Changes made
            // while a job owns the watch are covered by that occurrence.
            self.stamp = self.watch(entry)?;
            self.poll_at = now.saturating_add(POLL);
            if self.state.next_at != 0 && self.state.next_at <= now {
                // Do not run back-to-back copies of a slow task.
                self.state.next_at = following(&self.state.trigger, self.state.next_at, now)?;
            }
            return Ok(None);
        }
        if matches!(self.state.trigger, Trigger::Changed { .. }) {
            let stamp = self.watch(entry)?;
            self.poll_at = now.saturating_add(POLL);
            if self.stamp == stamp {
                return Ok(None);
            }
            self.stamp = stamp;
        }
        let mut request = entry.request.clone();
        request.file.clone_from(&entry.job.file);
        request.after.clone_from(&entry.job.after);
        if let Trigger::After { id } = &self.state.trigger {
            if !request.after.contains(id) {
                request.after.push(id.clone());
            }
        }
        request.held = false;
        self.state.issued += 1;
        request.id = format!("scheduled/{}/{}", self.state.generation, self.state.issued);
        ensure!(
            queue.schedule_entry(&request.id).is_none() && !queue.retired.contains_key(&request.id),
            "この回の予約は作成済みです"
        );
        self.state.last_job.clone_from(&request.id);
        self.unsettled = true;
        self.state.next_at = if self.active() {
            following(&self.state.trigger, self.state.next_at, now)?
        } else {
            0
        };
        Ok(Some(request))
    }
}

impl Queue {
    fn schedule_entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.job.id == id)
    }

    pub(super) fn check_schedules(&self) -> Result<()> {
        let mut seen = HashSet::new();
        ensure!(
            self.schedules.len() <= MAX_RULES,
            "定期実行は 64 件までです"
        );
        for rule in &self.schedules {
            let s = &rule.state;
            validate_trigger(&s.trigger, s.limit)?;
            let timer = !matches!(s.trigger, Trigger::Changed { .. } | Trigger::After { .. });
            ensure!(
                !generated(&s.id)
                    && seen.insert(&s.id)
                    && s.issued <= s.limit
                    && (s.next_at > 0) == (timer && rule.active())
                    && !matches!(&s.trigger, Trigger::After { id } if id == &s.id)
                    && (s.issued == 0) == s.last_job.is_empty()
                    && (!rule.unsettled || s.issued > 0)
                    && s.generation.len() == 32
                    && s.generation.bytes().all(|b| b.is_ascii_hexdigit())
                    && (s.issued == 0
                        || s.last_job == format!("scheduled/{}/{}", s.generation, s.issued))
                    && rule
                        .references()
                        .all(|id| self.schedule_entry(id).is_some()),
                "定期実行の登録情報が不正です"
            );
        }
        Ok(())
    }

    pub(super) fn schedule(
        &mut self,
        store: &Store,
        demo: bool,
        id: String,
        trigger: Trigger,
        limit: u32,
    ) -> Result<()> {
        validate_trigger(&trigger, limit)?;
        ensure!(!generated(&id), SOURCE);
        if let Some(saved) = self.schedules.iter().find(|r| r.state.id == id) {
            // An RPC retry cannot reset a counter, re-arm a paused rule, or
            // turn a completed one-shot into another request.
            ensure!(
                saved.state.trigger == trigger && saved.state.limit == limit,
                "この予約は登録済みです。変更するには一度登録を解除してください"
            );
            return Ok(());
        }
        ensure!(self.schedules.len() < MAX_RULES, "定期実行は 64 件までです");
        let entry = self.schedule_entry(&id).context(SOURCE)?;
        if let Trigger::After { id: dependency } = &trigger {
            ensure!(
                dependency != &id
                    && self.schedule_entry(dependency).is_some()
                    && (entry.job.after.len() < 32 || entry.job.after.contains(dependency)),
                "別の先行予約を 1 件選んでください"
            );
        }
        let mut rule = Rule {
            state: Schedule {
                generation: format!("{:032x}", rand::random::<u128>()),
                id,
                trigger,
                limit,
                issued: 0,
                paused: false,
                next_at: 0,
                last_job: String::new(),
                detail: String::new(),
            },
            source: signature(entry)?,
            stamp: String::new(),
            unsettled: false,
            poll_at: 0,
        };
        rule.arm(self, store, demo, team::now())?;
        self.schedules.push(rule);
        Ok(())
    }

    pub(super) fn control_schedule(
        &mut self,
        store: &Store,
        demo: bool,
        generation: &str,
        control: ScheduleControl,
    ) -> Result<()> {
        let index = self
            .schedules
            .iter()
            .position(|r| r.state.generation == generation)
            .context(MISSING)?;
        let mut rule = self.schedules[index].clone();
        match control {
            ScheduleControl::Delete => {
                self.schedules.remove(index);
                return Ok(());
            }
            ScheduleControl::Pause => {
                if rule.active() {
                    rule.pause("");
                }
            }
            ScheduleControl::Resume => {
                ensure!(
                    rule.state.issued < rule.state.limit,
                    "設定した回数に達しました"
                );
                if rule.state.paused {
                    rule.arm(self, store, demo, team::now())?;
                    if let Some(last) = self.schedule_entry(&rule.state.last_job) {
                        // A previous run may have been retried manually.
                        rule.unsettled = matches!(
                            last.job.status,
                            Status::Held | Status::Queued | Status::Running
                        );
                    }
                }
            }
        }
        self.schedules[index] = rule;
        Ok(())
    }

    pub(super) fn next_dispatch(&self) -> Option<Duration> {
        let now = team::now();
        self.schedules
            .iter()
            .filter_map(|rule| rule.delay(self, now))
            .map(|seconds| Duration::from_secs(seconds.max(1)))
            .chain(self.next_wake())
            .min()
    }

    pub(super) fn run_schedules(&mut self, store: &mut Store, demo: bool, now: u64) -> Result<()> {
        for index in 0..self.schedules.len() {
            let current = &self.schedules[index];
            if current.delay(self, now) != Some(0) {
                continue;
            }
            let mut rule = current.clone();
            let request = match rule.advance(self, store, demo, now) {
                Ok(job) => job,
                Err(error) => {
                    rule = current.clone();
                    rule.pause(&brief(&error.to_string()));
                    None
                }
            };
            if request.is_none()
                && rule.state == current.state
                && rule.unsettled == current.unsettled
            {
                // Merely inspecting unchanged metadata should do no disk writes.
                self.schedules[index] = rule;
                continue;
            }
            let mut staged = self.clone();
            staged.schedules[index] = rule;
            if let Some(request) = request {
                // enqueue validates the request, checks the dependency graph
                // and persists both the updated rule and new job atomically.
                if staged.enqueue(store, demo, vec![request]).is_err() {
                    staged = self.clone();
                    staged.schedules[index]
                        .pause("予約を追加できません。作業先や予約数を確認してください");
                    staged.save(&store.home)?;
                }
            } else {
                staged.save(&store.home)?;
            }
            *self = staged;
        }
        Ok(())
    }
}
