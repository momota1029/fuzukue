//! Opt-in, local desk timing. The `last` token count is one reported model
//! invocation, never a reconstructed turn total.
use serde_json::{json, Value};
use std::{fs, path::{Path, PathBuf}, sync::Mutex, time::Instant};

const LIMIT: usize = 64;
const MAX_BYTES: u64 = 64 * 1024;
static FILE_LOCK: Mutex<()> = Mutex::new(());

// Count distinct, attributable last-call reports only. The provider total can
// include prior turns. Use it solely as an increasing sequence marker.
#[derive(Default)]
struct Observed {
    watermark: Option<u64>,
    calls: u64,
    input: u64,
    cached: u64,
    output: u64,
    invalid: bool,
}

impl Observed {
    fn add(&mut self, usage: &Value, input: u64, output: u64, cached: Option<u64>) {
        let Some(marker) = usage["total"]["totalTokens"].as_u64() else {
            self.invalid = true;
            return;
        };
        if self.watermark.is_some_and(|prior| prior >= marker) { return; }
        self.watermark = Some(marker);
        let Some(cached) = cached.filter(|&n| n <= input) else {
            self.invalid = true;
            return;
        };
        if input.checked_add(output).is_none_or(|n| n > marker) {
            self.invalid = true;
            return;
        }
        self.calls += 1;
        self.input = self.input.saturating_add(input);
        self.cached = self.cached.saturating_add(cached);
        self.output = self.output.saturating_add(output);
    }

    fn record(&self) -> Value {
        if self.invalid || self.calls == 0 { return Value::Null; }
        json!({"calls":self.calls,"input":self.input,"cached":self.cached,
               "uncached":self.input-self.cached,"output":self.output})
    }

    fn sanitize(row: &Value) -> Value {
        let (Some(calls),Some(input),Some(cached),Some(output)) =
            (row["calls"].as_u64(),row["input"].as_u64(),row["cached"].as_u64(),row["output"].as_u64())
        else { return Value::Null };
        Self { calls, input, cached, output, invalid: cached > input, watermark: None }.record()
    }
}

pub(super) struct TurnMeasurement {
    observed: Observed,
    path: PathBuf,
    started: Instant,
    pub(super) turn_text_bytes: Option<usize>,
    first_response_ms: Option<u64>,
    last_input_tokens: Option<u64>,
    last_cached_input_tokens: Option<u64>,
    last_output_tokens: Option<u64>,
    steer_started: Option<Instant>,
    steers_submitted: u64,
    steers_confirmed: u64,
    max_steer_confirm_ms: Option<u64>,
}

impl TurnMeasurement {
    pub(super) fn new(home: &Path) -> Option<Self> {
        fuzukue_server_protocol::trace_ms().then(|| Self::at(home.join("diagnostics/codex-desk-turns.json")))
    }

    fn at(path: PathBuf) -> Self {
        Self { observed: Observed::default(), path, started: Instant::now(), turn_text_bytes: None, first_response_ms: None,
            last_input_tokens: None, last_cached_input_tokens: None, last_output_tokens: None,
            steer_started: None, steers_submitted: 0, steers_confirmed: 0, max_steer_confirm_ms: None }
    }

    // Steering permits only one outstanding post. Its durable ID and text
    // never enter this diagnostic record.
    pub(super) fn steer_submitted(&mut self) {
        self.steer_started = Some(Instant::now());
        self.steers_submitted += 1;
    }

    pub(super) fn steer_confirmed(&mut self) {
        let Some(started) = self.steer_started.take() else { return };
        self.steers_confirmed += 1;
        let elapsed = started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
        self.max_steer_confirm_ms = Some(elapsed.max(self.max_steer_confirm_ms.unwrap_or(0)));
    }

    pub(super) fn observe(&mut self, frame: &Value, turn: &str) {
        let params = &frame["params"];
        // An untagged update may belong to a different turn on this thread.
        if params["turnId"] != turn { return; }
        match frame["method"].as_str() {
            Some("item/agentMessage/delta") if params["delta"].as_str().is_some_and(|s| !s.is_empty()) => {
                if self.first_response_ms.is_none() { self.first_response_ms = Some(self.elapsed_ms()); }
            }
            Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                if self.first_response_ms.is_none() { self.first_response_ms = Some(self.elapsed_ms()); }
            }
            Some("thread/tokenUsage/updated") => {
                let last = &params["tokenUsage"]["last"];
                // Replace only when a new complete last-invocation report arrives.
                if let (Some(input), Some(output)) = (last["inputTokens"].as_u64(), last["outputTokens"].as_u64()) {
                    self.last_input_tokens = Some(input);
                    self.last_output_tokens = Some(output);
                    self.last_cached_input_tokens = last["cachedInputTokens"].as_u64().filter(|&n| n <= input);
                    self.observed.add(&params["tokenUsage"], input, output, self.last_cached_input_tokens);
                }
            }
            _ => {}
        }
    }

    fn elapsed_ms(&self) -> u64 { self.started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64 }

    fn record(&self) -> Value {
        json!({"wall_ms":self.elapsed_ms(), "first_response_ms":self.first_response_ms,
            "turn_text_bytes":self.turn_text_bytes,
            "steers_submitted":self.steers_submitted, "steers_confirmed":self.steers_confirmed,
            "max_steer_confirm_ms":self.max_steer_confirm_ms,
            "first_response_scope":"turn/start request to first nonempty agent message delta or completed agent message",
            "usage_scope": if self.last_input_tokens.is_some() { "last_reported_invocation" } else { "unknown" },
            "observed_calls":self.observed.record(),
            "last_input_tokens":self.last_input_tokens,
            "last_cached_input_tokens":self.last_cached_input_tokens,
            "last_output_tokens":self.last_output_tokens})
    }

    fn save(&self) -> std::io::Result<()> {
        let _guard = FILE_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut rows: Vec<Value> = fs::metadata(&self.path).ok().filter(|m| m.len() <= MAX_BYTES)
            .and_then(|_| fs::read(&self.path).ok())
            .and_then(|bytes| serde_json::from_slice::<Vec<Value>>(&bytes).ok())
            .unwrap_or_default().into_iter().filter_map(|row| {
                let wall = row["wall_ms"].as_u64()?;
                Some(json!({"wall_ms":wall,
                    "turn_text_bytes":row["turn_text_bytes"].as_u64(),
                    "steers_submitted":row["steers_submitted"].as_u64(),
                    "steers_confirmed":row["steers_confirmed"].as_u64(),
                    "max_steer_confirm_ms":row["max_steer_confirm_ms"].as_u64(),
                    "first_response_ms":row["first_response_ms"].as_u64(),
                    "first_response_scope":"turn/start request to first nonempty agent message delta or completed agent message",
                    "usage_scope": if row["usage_scope"] == "last_reported_invocation" { "last_reported_invocation" } else { "unknown" },
                    "observed_calls":Observed::sanitize(&row["observed_calls"]),
                    "last_input_tokens":row["last_input_tokens"].as_u64(),
                    "last_cached_input_tokens":row["last_cached_input_tokens"].as_u64(),
                    "last_output_tokens":row["last_output_tokens"].as_u64()}))
            }).collect();
        rows.truncate(LIMIT - 1);
        rows.insert(0, self.record());
        let bytes = serde_json::to_vec(&rows).map_err(std::io::Error::other)?;
        if let Some(parent) = self.path.parent() { fs::create_dir_all(parent)?; }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, bytes)?;
        fs::rename(tmp, &self.path)
    }
}

impl Drop for TurnMeasurement {
    fn drop(&mut self) { let _ = self.save(); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn repeated_and_unattributed_reports_do_not_inflate_usage() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.json");
        let mut m = TurnMeasurement::at(path.clone());
        for (turn, marker, input, cached) in [("other", 900, 800, 0), ("t", 150, 21, 11),
            ("t", 150, 21, 11), ("t", 172, 17, 5), ("t", 150, 21, 11)] {
            m.observe(&json!({"method":"thread/tokenUsage/updated", "params":{"turnId":turn,
               "tokenUsage":{"total":{"totalTokens":marker},"last":{"inputTokens":input,
                    "cachedInputTokens":cached,"outputTokens":5}}}}), "t");
        }
        drop(m);
        drop(TurnMeasurement::at(path.clone()));
        let rows: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(rows[1]["observed_calls"],json!({"calls":2,"input":38,"cached":16,"uncached":22,"output":10}));
        for cached in [None, Some(12)] {
            let mut observed = Observed::default();
            observed.add(&json!({"total":{"totalTokens":99}}), 10, 1, cached);
            assert!(observed.record().is_null());
        }
    }

    #[test]
    fn multiple_updates_keep_only_last_reported_invocation() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = TurnMeasurement::at(dir.path().join("records.json"));
        for (turn, input, output) in [("other", 999, 999), ("current", 12, 4), ("current", 7, 2)] {
            m.observe(&json!({"method":"thread/tokenUsage/updated","params":{"turnId":turn,
                "tokenUsage":{"total":{"inputTokens":1000},"last":{"inputTokens":input,"outputTokens":output,"cachedInputTokens":3}}}}), "current");
        }
        let row = m.record();
        assert_eq!(row["last_input_tokens"], 7);
        assert_eq!(row["last_output_tokens"], 2);
        assert_eq!(row["last_cached_input_tokens"], 3);
        assert!(row.get("total_tokens").is_none());
    }

    #[test]
    fn missing_and_unattributed_usage_stays_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = TurnMeasurement::at(dir.path().join("records.json"));
        m.observe(&json!({"method":"thread/tokenUsage/updated","params":{"tokenUsage":{"last":{"inputTokens":50,"outputTokens":2}}}}), "current");
        m.observe(&json!({"method":"thread/tokenUsage/updated","params":{"turnId":"current","tokenUsage":{"last":{"inputTokens":50}}}}), "current");
        assert_eq!(m.record()["usage_scope"], "unknown");
    }

    #[test]
    fn first_response_ignores_other_turn_and_empty_delta() {
        let dir = tempfile::tempdir().unwrap();
        let mut m = TurnMeasurement::at(dir.path().join("records.json"));
        m.started = Instant::now() - std::time::Duration::from_millis(20);
        m.observe(&json!({"method":"item/agentMessage/delta","params":{"turnId":"other","delta":"hello"}}), "current");
        m.observe(&json!({"method":"item/agentMessage/delta","params":{"turnId":"current","delta":""}}), "current");
        assert!(m.first_response_ms.is_none());
        m.observe(&json!({"method":"item/completed","params":{"turnId":"current","item":{"type":"agentMessage"}}}), "current");
        assert!(m.first_response_ms.is_some());
        assert!(m.first_response_ms.unwrap() >= 20);
        assert!(m.record()["wall_ms"].as_u64().unwrap() >= m.first_response_ms.unwrap());
    }

    #[test]
    fn steering_counts_confirmations_only_once_and_preserves_missing_timings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.json");
        let mut m = TurnMeasurement::at(path.clone());
        m.turn_text_bytes = Some("確認".len());
        m.steer_submitted();
        assert!(m.record()["max_steer_confirm_ms"].is_null());
        m.steer_started = Some(Instant::now() - std::time::Duration::from_millis(20));
        m.steer_confirmed();
        m.steer_confirmed();
        m.steer_submitted();
        drop(m);
        drop(TurnMeasurement::at(path.clone()));
        let rows: Vec<Value> = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(rows[0]["steers_submitted"], 0);
        assert!(rows[0]["turn_text_bytes"].is_null());
        assert_eq!(rows[1]["turn_text_bytes"], 6);
        assert!(rows[0]["max_steer_confirm_ms"].is_null());
        assert_eq!(rows[1]["steers_submitted"], 2);
        assert_eq!(rows[1]["steers_confirmed"], 1);
        assert!(rows[1]["max_steer_confirm_ms"].as_u64().unwrap() >= 20);
    }

    #[test]
    fn bounded_numeric_records_contain_no_identifiers_or_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.json");
        for _ in 0..70 {
            let mut m = TurnMeasurement::at(path.clone());
            m.observe(&json!({"method":"item/agentMessage/delta","params":{"turnId":"private-id","delta":"private text"}}), "private-id");
        }
        let bytes = fs::read(path).unwrap();
        let rows: Vec<Value> = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(rows.len(), LIMIT);
        assert!(!String::from_utf8(bytes).unwrap().contains("private"));
    }

    #[test]
    fn preexisting_extra_fields_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("records.json");
        fs::write(&path, br#"[{"wall_ms":2,"private":"secret"}]"#).unwrap();
        drop(TurnMeasurement::at(path.clone()));
        assert!(!fs::read_to_string(path).unwrap().contains("secret"));
    }
}
