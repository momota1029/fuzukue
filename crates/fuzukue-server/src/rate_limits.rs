use fuzukue_server_protocol::{
    rate_limits::{self, RateLimits},
    ConversationBackend,
};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

const PROVIDERS: [ConversationBackend; 2] =
    [ConversationBackend::Claude, ConversationBackend::Codex];
const CACHE_INTERVAL: Duration = Duration::from_secs(30);
const CACHE_BYTES: u64 = 512 * 1024;

#[derive(Default)]
pub(crate) struct Usage {
    live: Mutex<Vec<Reading>>,
    caches: tokio::sync::Mutex<Cache>,
}

struct Reading {
    worker_host: Option<String>,
    limits: RateLimits,
}

#[derive(Default)]
struct Cache {
    refreshed: Option<Instant>,
    providers: Vec<RateLimits>,
}

impl Usage {
    pub(crate) fn record(&self, worker_host: Option<&str>, mut limits: RateLimits) {
        let now = rate_limits::now();
        limits.windows.retain(|window| window.resets_at > now);
        if limits.windows.is_empty() {
            return;
        }
        let mut live = self.live.lock().expect("rate-limit observations");
        for reading in &mut *live {
            reading
                .limits
                .windows
                .retain(|window| window.resets_at > now);
        }
        live.retain(|reading| !reading.limits.windows.is_empty());
        if let Some(reading) = live.iter_mut().find(|reading| {
            reading.worker_host.as_deref() == worker_host
                && reading.limits.provider == limits.provider
        }) {
            reading.limits.merge(limits);
        } else {
            live.push(Reading {
                worker_host: worker_host.map(str::to_owned),
                limits,
            });
        }
    }

    pub(crate) async fn current(&self) -> Vec<RateLimits> {
        let mut providers = self.live_at(rate_limits::now());
        if providers.len() < PROVIDERS.len() {
            let mut caches = self.caches.lock().await;
            if caches
                .refreshed
                .is_none_or(|time| time.elapsed() >= CACHE_INTERVAL)
            {
                caches.providers = tokio::task::spawn_blocking(read_caches)
                    .await
                    .unwrap_or_default();
                caches.refreshed = Some(Instant::now());
            }
            let now = rate_limits::now();
            providers = self.live_at(now);
            for limits in &caches.providers {
                if providers
                    .iter()
                    .all(|live| live.provider != limits.provider)
                {
                    if let Some(limits) = active(limits, now) {
                        providers.push(limits);
                    }
                }
            }
        }
        providers.sort_by_key(|limits| limits.provider.as_str());
        providers
    }

    fn live_at(&self, now: i64) -> Vec<RateLimits> {
        let live = self.live.lock().expect("rate-limit observations");
        PROVIDERS
            .into_iter()
            .filter_map(|provider| {
                live.iter()
                    .filter(|reading| reading.limits.provider == provider)
                    .filter_map(|reading| {
                        let latest = latest_observation(&reading.limits, now)?;
                        Some((reading.worker_host.is_none(), latest, &reading.limits))
                    })
                    .max_by_key(|(desk, latest, _)| (*latest, *desk))
                    .and_then(|(_, _, limits)| active(limits, now))
            })
            .collect()
    }
}

fn active(limits: &RateLimits, now: i64) -> Option<RateLimits> {
    let mut windows: Vec<_> = limits.current(now).cloned().collect();
    windows.sort_by(|a, b| (&a.scope, a.minutes, &a.name).cmp(&(&b.scope, b.minutes, &b.name)));
    (!windows.is_empty()).then_some(RateLimits {
        provider: limits.provider,
        windows,
    })
}

fn latest_observation(limits: &RateLimits, now: i64) -> Option<i64> {
    limits.current(now).map(|window| window.observed_at).max()
}

fn config_home(variable: &str, default: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(default)))
}

fn read_caches() -> Vec<RateLimits> {
    let now = rate_limits::now();
    let claude = config_home("CLAUDE_CONFIG_DIR", ".claude").and_then(|home| {
        ["usage-limits-live.json", "usage_state.json"]
            .into_iter()
            .filter_map(|name| read_json(&home.join(name)))
            .map(|value| RateLimits::claude_cache(&value))
            .filter_map(|limits| Some((latest_observation(&limits, now)?, limits)))
            .max_by_key(|(observed_at, _)| *observed_at)
            .map(|(_, limits)| limits)
    });
    let codex = config_home("CODEX_HOME", ".codex")
        .and_then(|home| codex_cache(&home.join("sessions"), now));
    claude.into_iter().chain(codex).collect()
}

fn read_json(path: &Path) -> Option<Value> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(CACHE_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= CACHE_BYTES)
        .then(|| serde_json::from_slice(&bytes).ok())
        .flatten()
}

fn recent_entries(path: &Path, count: usize, directories: bool) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let kind = entry.file_type().ok()?;
            let matches = if directories {
                kind.is_dir() && name.bytes().all(|byte| byte.is_ascii_digit())
            } else {
                kind.is_file() && name.starts_with("rollout-") && name.ends_with(".jsonl")
            };
            matches.then(|| entry.path())
        })
        .collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    paths.truncate(count);
    paths
}

fn codex_cache(sessions: &Path, now: i64) -> Option<RateLimits> {
    recent_entries(sessions, 2, true)
        .into_iter()
        .flat_map(|year| recent_entries(&year, 2, true))
        .flat_map(|month| recent_entries(&month, 8, true))
        .flat_map(|day| recent_entries(&day, 12, false))
        .take(12)
        .filter_map(|path| codex_rollout(&path))
        .filter_map(|limits| Some((latest_observation(&limits, now)?, limits)))
        .max_by_key(|(observed_at, _)| *observed_at)
        .map(|(_, limits)| limits)
}

fn codex_rollout(path: &Path) -> Option<RateLimits> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let start = length.saturating_sub(CACHE_BYTES);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::with_capacity((length - start) as usize);
    file.take(CACHE_BYTES).read_to_end(&mut bytes).ok()?;
    let mut tail = bytes.as_slice();
    if start > 0 {
        // Skip the partial first line when the read starts inside a frame.
        tail = &tail[memchr::memchr(b'\n', tail)? + 1..];
    }
    let mut limits = RateLimits::empty(ConversationBackend::Codex);
    // Most frames are unrelated. Search the entire tail once, parsing each
    // candidate line at most once even if it mentions the key several times.
    let key = memchr::memmem::Finder::new(b"\"rate_limits\"");
    while let Some(hit) = key.find(tail) {
        let begin = memchr::memrchr(b'\n', &tail[..hit]).map_or(0, |i| i + 1);
        let end = memchr::memchr(b'\n', &tail[hit..]).map_or(tail.len(), |i| hit + i + 1);
        if let Ok(frame) = serde_json::from_slice(&tail[begin..end]) {
            limits.merge(RateLimits::codex_session(&frame));
        }
        tail = &tail[end..];
    }
    (!limits.windows.is_empty()).then_some(limits)
}

#[cfg(test)]
mod tests;
