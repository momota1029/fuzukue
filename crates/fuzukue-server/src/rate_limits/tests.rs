use super::*;

const OBSERVED: i64 = 1_893_448_800;
const FIVE_HOUR_RESET: i64 = 1_893_456_000;
const WEEKLY_RESET: i64 = 1_893_888_000;

fn parse(fixture: &str) -> Value {
    serde_json::from_str(fixture).unwrap()
}

#[test]
fn claude_stream_reads_remaining_and_rejection() {
    let frame = parse(include_str!("fixtures/claude-event.json"));
    let limits = RateLimits::claude_event(&frame, OBSERVED);
    assert_eq!(limits.provider, ConversationBackend::Claude);
    let windows = &limits.windows;
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].name, "five_hour");
    assert_eq!(windows[0].remaining_percent, 15);
    assert_eq!(windows[0].resets_at, FIVE_HOUR_RESET);
    assert_eq!(windows[0].observed_at, OBSERVED);
    assert_eq!(limits.tightest(OBSERVED).unwrap().remaining_percent, 0);

    let single = serde_json::json!({"type":"rate_limit_event","rate_limit_info":{
        "rateLimitType":"five_hour", "utilization":0.2, "resetsAt":FIVE_HOUR_RESET
    }});
    assert_eq!(
        RateLimits::claude_event(&single, OBSERVED).windows[0].remaining_percent,
        80
    );
}

#[test]
fn claude_caches_read_percentages_and_keep_only_dated_windows() {
    let cache = parse(include_str!("fixtures/claude-cache.json"));
    let limits = RateLimits::claude_cache(&cache);
    assert_eq!(limits.windows.len(), 3);
    let window = limits.tightest(OBSERVED).unwrap();
    assert_eq!(window.remaining_percent, 38);
    assert_eq!(window.observed_at, OBSERVED);
    assert_eq!(window.resets_at, FIVE_HOUR_RESET);
    assert!(limits
        .windows
        .iter()
        .any(|window| window.scope.as_deref() == Some("Opus")));

    let state = serde_json::json!({"captured_at": OBSERVED,
        "five_hour":{"used_percentage":0, "resets_at":FIVE_HOUR_RESET}});
    assert_eq!(
        RateLimits::claude_cache(&state).windows[0].remaining_percent,
        100
    );
}

#[test]
fn codex_duration_identifies_windows_and_keeps_separate_scopes() {
    let frame = parse(include_str!("fixtures/codex-account.json"));
    let limits = RateLimits::codex_account(&frame, OBSERVED);
    assert_eq!(limits.provider, ConversationBackend::Codex);
    assert_eq!(limits.windows.len(), 3);
    let window = limits.tightest(OBSERVED).unwrap();
    assert_eq!(window.name, "seven_day");
    assert_eq!(window.minutes, Some(10080));
    assert_eq!(window.remaining_percent, 72);
    assert_eq!(window.resets_at, WEEKLY_RESET);
    assert_eq!(
        RateLimits::codex_account(&frame["params"], OBSERVED),
        limits
    );
}

#[test]
fn codex_rollout_uses_each_windows_last_observation() {
    let dir = tempfile::tempdir().unwrap();
    let day = dir.path().join("2029/12/31");
    fs::create_dir_all(&day).unwrap();
    fs::write(
        day.join("rollout-2029-12-31.jsonl"),
        include_str!("fixtures/codex-rollout.jsonl"),
    )
    .unwrap();
    let limits = codex_cache(dir.path(), OBSERVED).unwrap();
    assert_eq!(limits.windows.len(), 2);
    let tightest = limits.tightest(OBSERVED).unwrap();
    assert_eq!(tightest.name, "seven_day");
    assert_eq!(tightest.remaining_percent, 62);
    assert_eq!(tightest.observed_at, OBSERVED + 300);
    assert_eq!(
        limits
            .windows
            .iter()
            .find(|window| window.name == "five_hour")
            .unwrap()
            .observed_at,
        OBSERVED
    );
}

#[test]
fn codex_cache_skips_unrelated_frames_and_partial_lines_in_large_tails() {
    let dir = tempfile::tempdir().unwrap();
    let day = dir.path().join("2029/12/31");
    fs::create_dir_all(&day).unwrap();
    let unrelated = format!("{{\"text\":\"{}\"}}\n", "x".repeat(4096));
    let frames = include_str!("fixtures/codex-rollout.jsonl").trim_end();
    let body = format!(
        "{}{{\"rate_limits\":invalid}}\n{frames}",
        unrelated.repeat(130)
    );
    for index in 0..12 {
        fs::write(day.join(format!("rollout-{index}.jsonl")), &body).unwrap();
    }
    let start = Instant::now();
    let limits = codex_cache(dir.path(), OBSERVED).unwrap();
    eprintln!(
        "rate_cache files=12 elapsed_ms={:.3}",
        start.elapsed().as_secs_f64() * 1000.
    );
    assert_eq!(limits.windows.len(), 2);
    assert_eq!(limits.tightest(OBSERVED).unwrap().remaining_percent, 62);
}

#[test]
fn expired_windows_cannot_set_headroom_or_keep_a_provider_visible() {
    let limits = RateLimits::claude_cache(&parse(include_str!("fixtures/claude-cache.json")));
    assert_eq!(
        limits
            .tightest(FIVE_HOUR_RESET - 1)
            .unwrap()
            .remaining_percent,
        38
    );
    assert_eq!(
        limits.tightest(FIVE_HOUR_RESET).unwrap().remaining_percent,
        54
    );
    assert_eq!(active(&limits, FIVE_HOUR_RESET).unwrap().windows.len(), 2);
    assert!(limits.tightest(WEEKLY_RESET).is_none());
    assert!(active(&limits, WEEKLY_RESET).is_none());
}
