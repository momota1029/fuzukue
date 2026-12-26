//! OpenRouter metadata. Listing the public catalog never sends a credential.
//! The connection check reads account metadata only and never runs a model.
use anyhow::{anyhow, ensure, Context, Result};
use fuzukue_v3::router::{RouterAccount, RouterModel};
use serde_json::Value;
use std::{collections::BTreeMap, sync::LazyLock, time::Duration};

const MODELS: &str = "https://openrouter.ai/api/v1/models";
const KEY: &str = "https://openrouter.ai/api/v1/key";
const CREDITS: &str = "https://openrouter.ai/api/v1/credits";
const INVALID: &str = "OpenRouter の応答を確認できません";

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .https_only(true)
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into()
});

// Discard upstream errors and JSON diagnostics. Either may contain the key.
fn get(agent: &ureq::Agent, url: &str, key: Option<&str>, limit: u64) -> Result<Value> {
    let mut request = agent.get(url).header("Accept", "application/json");
    if let Some(key) = key {
        ensure!(
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
            "OpenRouter の API キーを確認してください"
        );
        let mut bearer = ureq::http::HeaderValue::from_str(&format!("Bearer {key}"))
            .map_err(|_| anyhow!("OpenRouter の API キーを確認してください"))?;
        bearer.set_sensitive(true);
        request = request.header("Authorization", bearer);
    }
    let mut response = request
        .call()
        .map_err(|_| anyhow!("OpenRouter に接続できません"))?;
    let status = response.status().as_u16();
    ensure!(status == 200, "OpenRouter HTTP {status}");
    let raw = response
        .body_mut()
        .with_config()
        .limit(limit)
        .read_to_vec()
        .map_err(|_| anyhow!(INVALID))?;
    let mut reply: Value = serde_json::from_slice(&raw).map_err(|_| anyhow!(INVALID))?;
    ensure!(reply.get("data").is_some(), INVALID);
    Ok(reply["data"].take())
}

pub(super) fn inspect(key: &str) -> Result<RouterAccount> {
    let mut info = account(&get(&AGENT, KEY, Some(key), 64 * 1024)?)?;
    // Organization keys can pass /key but lack account-wide credit access.
    // Restricted, expiring grants are not part of the purchased balance.
    info.balance = get(&AGENT, CREDITS, Some(key), 64 * 1024)
        .ok()
        .and_then(|v| balance(&v));
    Ok(info)
}

fn account(data: &Value) -> Result<RouterAccount> {
    ensure!(
        data["is_management_key"] != true && data["is_provisioning_key"] != true,
        "OpenRouter の管理用キーは使えません。推論用の API キーを指定してください"
    );
    Ok(RouterAccount {
        usage: data["usage"].as_f64().context(INVALID)?,
        monthly: data["usage_monthly"].as_f64(),
        remaining: data["limit_remaining"].as_f64(),
        balance: None,
    })
}

fn balance(data: &Value) -> Option<f64> {
    let remaining = data["total_credits"].as_f64()? - data["total_usage"].as_f64()?;
    remaining.is_finite().then_some(remaining)
}

pub(super) fn models() -> Result<Vec<RouterModel>> {
    catalog(&get(&AGENT, MODELS, None, 4 * 1024 * 1024)?)
}

fn catalog(data: &Value) -> Result<Vec<RouterModel>> {
    let rows = data.as_array().context(INVALID)?;
    ensure!(rows.len() <= 4096, INVALID);
    let mut entries = BTreeMap::new();
    for row in rows {
        if let Some(id) = row["id"].as_str() {
            // Never make pricing depend on the order of duplicate records.
            entries
                .entry(id)
                .and_modify(|entry| *entry = None)
                .or_insert_with(|| model(id, row));
        }
    }
    let result: Vec<_> = entries.into_values().flatten().collect();
    ensure!(
        !result.is_empty(),
        "OpenRouter の対話モデルを取得できません"
    );
    Ok(result)
}

fn model(id: &str, row: &Value) -> Option<RouterModel> {
    let (provider, slug) = id.split_once('/')?;
    if provider.is_empty()
        || slug.is_empty()
        || id.len() + "openrouter:".len() > 128
        || !crate::models::valid_id(id)
    {
        return None;
    }
    // A multimodal reader can still answer plain text. Media generators
    // charge for output the chat client cannot represent.
    let architecture = &row["architecture"];
    let outputs = architecture["output_modalities"].as_array()?;
    if !architecture["input_modalities"]
        .as_array()?
        .iter()
        .any(|m| m == "text")
        || outputs.len() != 1
        || outputs[0] != "text"
    {
        return None;
    }
    if let Some(paths) = row.get("endpoints") {
        if !paths
            .as_array()?
            .iter()
            .any(|p| p == "/api/v1/chat/completions")
        {
            return None;
        }
    }
    let name = row["name"]
        .as_str()
        .map(str::trim)
        .filter(|n| !n.is_empty() && n.len() <= 256 && !n.chars().any(char::is_control))
        .unwrap_or(id);
    let context = row["context_length"]
        .as_u64()
        .or_else(|| row["top_provider"]["context_length"].as_u64())?;
    let (input, output, request, free) = prices(&row["pricing"])?;
    Some(RouterModel {
        id: id.to_owned(),
        name: name.to_owned(),
        context,
        input,
        output,
        request,
        free,
        quality: row["benchmarks"]["artificial_analysis"]["intelligence_index"]
            .as_f64()
            .filter(|index| (0.0..=100.).contains(index)),
    })
}

fn rate(value: &Value) -> Option<f64> {
    let n = match value {
        Value::String(s) => {
            let n: f64 = s.parse().ok()?;
            // Do not let underflow turn a nonzero price into a free route.
            if n == 0.
                && s.split(['e', 'E'])
                    .next()?
                    .bytes()
                    .any(|b| matches!(b, b'1'..=b'9'))
            {
                return None;
            }
            n
        }
        _ => value.as_f64()?,
    };
    // -1 is OpenRouter's sentinel for variable pricing.
    (n.is_finite() && n >= 0.).then_some(n)
}

fn prices(pricing: &Value) -> Option<(f64, f64, f64, bool)> {
    let mut input = rate(&pricing["prompt"])?;
    let mut output = rate(&pricing["completion"])?;
    let mut request = 0.0_f64;
    let mut free = true;
    // Use the highest listed token rates for long prompts or timed tiers.
    // A :free suffix alone is not evidence of zero cost.
    let tiers = match pricing.get("overrides") {
        None => &[][..],
        Some(v) => v.as_array()?.as_slice(),
    };
    for tier in std::iter::once(pricing).chain(tiers) {
        for (field, value) in tier.as_object()? {
            if matches!(
                field.as_str(),
                "overrides" | "min_prompt_tokens" | "utc_start" | "utc_end"
            ) {
                continue;
            }
            let usd = rate(value)?;
            free &= usd == 0.;
            match field.as_str() {
                "prompt" => input = input.max(usd),
                "completion" | "internal_reasoning" => output = output.max(usd),
                "request" => request = request.max(usd),
                _ => (),
            }
        }
    }
    // The public API quotes USD per token. The UI and max_price use USD per million.
    let (input, output) = (input * 1_000_000., output * 1_000_000.);
    (input.is_finite() && output.is_finite()).then_some((input, output, request, free))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample(id: &str) -> Value {
        json!({
            "id": id, "name": "Reader", "context_length": 64000,
            "architecture": { "input_modalities": ["image", "text"], "output_modalities": ["text"] },
            "pricing": { "prompt": "0", "completion": "0" },
        })
    }

    #[test]
    fn chat_catalog_filters_unsupported_and_ambiguous_models() -> Result<()> {
        let mut batch = sample("org/batch");
        batch["endpoints"] = json!(["/api/v1/batches"]);
        let mut audio = sample("org/audio");
        audio["architecture"]["output_modalities"] = json!(["audio", "text"]);
        let mut paid = sample("org/paid:free");
        paid["pricing"]["request"] = json!("0.5");
        paid["benchmarks"] = json!({"artificial_analysis":{"intelligence_index":44}});
        let list = catalog(&json!([
            sample("org/name:free"),
            batch,
            audio,
            paid,
            sample("no-provider"),
            sample("org/invalid model"),
            sample(&format!("org/{}", "x".repeat(115))),
            sample("duplicate/id"),
            sample("duplicate/id")
        ]))?;
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "org/name:free");
        assert!(list[0].free);
        assert_eq!(list[0].quality, None);
        assert_eq!(list[1].id, "org/paid:free");
        assert!(!list[1].free);
        assert_eq!(list[1].quality, Some(44.));
        assert!(catalog(&json!([])).is_err());
        Ok(())
    }

    #[test]
    fn pricing_uses_conservative_tiers_and_never_guesses_free() {
        assert_eq!(
            prices(&json!({
                "prompt":"0.000001", "completion":0.000004, "request":"0.05",
                "overrides":[{"min_prompt_tokens":5000, "prompt":"0.000002","completion":"0.000008"}]
            })),
            Some((2., 8., 0.05, false))
        );
        for v in [json!("0.2"), json!(0.2)] {
            assert!(
                !prices(&json!({"prompt":"0","completion":"0","input_cache_read":v}))
                    .unwrap()
                    .3
            );
        }
        for v in [
            json!(-1),
            json!("-1"),
            json!(null),
            json!("NaN"),
            json!("1e-900"),
        ] {
            assert!(prices(&json!({"prompt":"0","completion":v})).is_none());
        }
        assert!(prices(&json!({"completion":"0"})).is_none());
        assert!(prices(&json!({"prompt":"0","completion":"0","overrides":[null]})).is_none());
    }

    #[test]
    fn account_keeps_key_and_purchased_credit_balances_separate() -> Result<()> {
        let info = account(&json!({"usage":20, "usage_monthly":2, "limit_remaining":3}))?;
        assert_eq!(
            (info.usage, info.monthly, info.remaining),
            (20., Some(2.), Some(3.))
        );
        assert_eq!(info.balance, None);
        assert_eq!(
            balance(&json!({"total_credits":100, "total_usage":55})),
            Some(45.)
        );
        assert_eq!(balance(&json!({"total_usage":0})), None);
        assert!(account(&json!({"usage":0, "is_management_key":true})).is_err());
        assert!(account(&json!({"label":"secret"})).is_err());
        Ok(())
    }

    #[test]
    fn metadata_get_is_bounded_and_does_not_disclose_upstream_errors() -> Result<()> {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            thread,
        };

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/metadata", listener.local_addr()?);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(3)))
            .max_redirects(0)
            .http_status_as_error(false)
            .build()
            .into();
        let server = thread::spawn(move || -> Result<()> {
            for (status, body, auth) in [
                ("200 OK", r#"{"data":[]}"#, false),
                ("302 Found", "test-secret", true),
                ("200 OK", "test-secret", true),
                ("200 OK", r#"{"data":"test-secret"}"#, true),
            ] {
                let (mut stream, _) = listener.accept()?;
                let mut bearer = false;
                for line in BufReader::new(&stream).lines() {
                    let line = line?.to_ascii_lowercase();
                    if line.is_empty() {
                        break;
                    }
                    if line.starts_with("authorization:") {
                        assert_eq!(line, "authorization: bearer test-secret");
                        bearer = true;
                    }
                }
                assert_eq!(bearer, auth);
                write!(stream, "HTTP/1.1 {status}\r\nConnection: close\r\nLocation: /elsewhere\r\nContent-Length: {}\r\n\r\n{body}", body.len())?;
            }
            Ok(())
        });
        assert_eq!(get(&agent, &url, None, 128)?, json!([]));
        for (limit, expected) in [(128, "OpenRouter HTTP 302"), (128, INVALID), (8, INVALID)] {
            let err = get(&agent, &url, Some("test-secret"), limit).unwrap_err();
            assert_eq!(format!("{err:#}"), expected);
        }
        server.join().unwrap()
    }
}
