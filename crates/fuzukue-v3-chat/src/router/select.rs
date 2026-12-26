//! Server-local ranking of the caller's already affordable OpenRouter candidates.
use fuzukue_v3::router::RouterModel;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, time::Duration};

// Only aggregate inference measurements are retained. Timing includes queue,
// network, and prompt latency, since those affect the user waiting for a reply.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct History {
    tokens_per_second: Option<f64>,
    failure_rate: f64,
    last_failure: i64,
}

impl History {
    pub(super) fn observe(&mut self, elapsed: Duration, output: u64, success: bool) {
        // A new call contributes one quarter of each moving average.
        self.failure_rate = 0.75 * self.failure_rate + if success { 0. } else { 0.25 };
        if !success {
            self.last_failure = chrono::Utc::now().timestamp();
        }
        if success && output != 0 && !elapsed.is_zero() {
            let rate = output as f64 / elapsed.as_secs_f64();
            self.tokens_per_second = Some(
                self.tokens_per_second
                    .map_or(rate, |old| 0.75 * old + 0.25 * rate),
            );
        }
    }
}

enum Priority {
    Balanced,
    Speed,
    Quality,
    Cost,
}

fn priority(id: &str) -> Option<Priority> {
    match id {
        "fuzukue/auto-balanced" => Some(Priority::Balanced),
        "fuzukue/auto-speed" => Some(Priority::Speed),
        "fuzukue/auto-quality" => Some(Priority::Quality),
        "fuzukue/auto-cost" => Some(Priority::Cost),
        _ => None,
    }
}

pub(super) fn automatic(id: &str) -> bool {
    priority(id).is_some()
}

fn eligible(id: &str) -> bool {
    // The catalog already requires the chat endpoint and text output. Avoid
    // delegated routers, moving aliases, and task-specific transformation APIs.
    let Some((provider, model)) = id.split_once('/') else {
        return false;
    };
    let slug = model.strip_suffix(":free").unwrap_or(model);
    !matches!(
        provider,
        "" | "fuzukue" | "openrouter" | "scaledown" | "relace"
    ) && !provider.starts_with('~')
        && !matches!(slug, "" | "auto" | "router")
        && !slug.contains(':')
        && !slug.ends_with("-router")
}

pub(super) fn choose<'a>(
    id: &str,
    candidates: impl Iterator<Item = &'a RouterModel>,
    stats: &BTreeMap<String, History>,
    input: u64,
) -> Option<&'a RouterModel> {
    let priority = priority(id)?;
    // For ranking only. The billing guard separately reserves the maximum.
    let output = (input / 4).clamp(256, 4096);
    let needed = input.checked_add(output)?;
    let size = input as f64 / (input as f64 + 4096.);
    let now = chrono::Utc::now().timestamp();
    candidates
        .filter_map(|model| {
            if model.context < needed || !eligible(&model.id) {
                return None;
            }
            let cost = model.request
                + (input as f64 * model.input + output as f64 * model.output) / 1_000_000.;
            if !cost.is_finite() || cost < 0. {
                return None;
            }
            let history = stats.get(&model.id);
            // A transient outage must not permanently suppress an otherwise
            // good model when it cannot gather new samples during the outage.
            let failure = history
                .filter(|h| (0..900).contains(&now.saturating_sub(h.last_failure)))
                .map_or(0., |h| h.failure_rate);
            let throughput = history.and_then(|h| h.tokens_per_second);
            let headroom = 1. - needed as f64 / model.context as f64;

            // Smooth, bounded utilities keep a single expensive or fast endpoint
            // from skewing all other scores. At 25 tokens/s speed is neutral.
            // Price is neutral at $1/M input and $4/M output for this task mix.
            let reference = (input as f64 + 4. * output as f64) / 1_000_000.;
            let economy = reference / (reference + cost);
            let speed = throughput.map_or(0.5, |v| v / (v + 25.));
            // The optional Artificial Analysis index measures model capability.
            // Unmeasured models retain a conservative prior in the balanced mode.
            let quality = model.quality.unwrap_or(25.) / 100.;
            // Longer tasks shift emphasis from price and latency to capability.
            let balanced = (0.45 - 0.25 * size) * economy
                + (0.20 - 0.10 * size) * speed
                + (0.25 + 0.35 * size) * quality
                + 0.10 * headroom;
            let reliable = 1. - failure;
            let primary = match priority {
                Priority::Cost => -cost,
                Priority::Speed => speed * reliable,
                Priority::Quality => model.quality.unwrap_or_default() * reliable,
                Priority::Balanced => balanced * reliable,
            };
            // A recent failure yields to a healthy alternative. Keep the
            // candidate if all alternatives failed, so it can recover.
            Some((model, failure < 0.25, primary, balanced * reliable))
        })
        .max_by(|a, b| {
            a.1.cmp(&b.1)
                .then_with(|| a.2.total_cmp(&b.2))
                .then_with(|| a.3.total_cmp(&b.3))
                .then_with(|| b.0.id.cmp(&a.0.id))
        })
        .map(|(model, ..)| model)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(id: &str, input: f64, quality: f64) -> RouterModel {
        RouterModel {
            id: id.into(),
            input,
            output: input * 4.,
            quality: Some(quality),
            context: 128_000,
            ..Default::default()
        }
    }

    #[test]
    fn automatic_ids_are_exact_and_virtual_services_are_never_selected() {
        for id in [
            "fuzukue/auto",
            "openrouter/auto",
            "fuzukue/auto-speed:free",
            "org/auto-balanced",
        ] {
            assert!(!automatic(id));
        }
        for id in [
            "fuzukue/auto-balanced",
            "fuzukue/auto-cost",
            "fuzukue/auto-speed",
            "fuzukue/auto-quality",
        ] {
            assert!(automatic(id));
        }
        let mut candidates = [
            "fuzukue/auto-speed",
            "openrouter/free",
            "openrouter/auto",
            "org/auto",
            "org/chat:batch",
            "org/paid-router",
            "relace/relace-apply-3",
        ]
        .map(|id| model(id, 0., 99.))
        .to_vec();
        let mut small = model("org/tiny:free", 0., 99.);
        small.context = 1024;
        candidates.push(small);
        let stats = BTreeMap::new();
        assert!(choose("fuzukue/auto-cost", candidates.iter(), &stats, 1000).is_none());
        candidates.push(model("org/chat:free", 0., 50.));
        assert_eq!(
            choose("fuzukue/auto-cost", candidates.iter(), &stats, 1000)
                .unwrap()
                .id,
            "org/chat:free"
        );
        assert!(choose("org/model", candidates.iter(), &stats, 1000).is_none());
    }

    #[test]
    fn priority_and_input_size_change_the_choice() {
        let mut models = [model("org/light", 0.10, 18.), model("org/full", 2., 65.)];
        let stats = BTreeMap::new();
        let pick = |id, size| choose(id, models.iter(), &stats, size).unwrap().id.as_str();
        assert_eq!(pick("fuzukue/auto-quality", 100), "org/full");
        assert_eq!(pick("fuzukue/auto-balanced", 100), "org/light");
        assert_eq!(pick("fuzukue/auto-balanced", 32_000), "org/full");
        assert_eq!(pick("fuzukue/auto-cost", 32_000), "org/light");
        models[0].request = 0.01;
        assert_eq!(
            choose("fuzukue/auto-cost", models.iter(), &stats, 100)
                .unwrap()
                .id,
            "org/full"
        );
    }

    #[test]
    fn speed_uses_recent_successful_calls_and_avoids_recent_failures() {
        let models = [model("org/light", 0.10, 18.), model("org/full", 2., 65.)];
        let mut stats = BTreeMap::<String, History>::new();
        for (id, seconds) in [("org/light", 1), ("org/full", 5)] {
            stats
                .entry(id.into())
                .or_default()
                .observe(Duration::from_secs(seconds), 100, true);
        }
        let pick = |s: &BTreeMap<String, History>| {
            choose("fuzukue/auto-speed", models.iter(), s, 100)
                .unwrap()
                .id
                .as_str()
        };
        assert_eq!(pick(&stats), "org/light");
        stats
            .get_mut("org/light")
            .unwrap()
            .observe(Duration::ZERO, 0, false);
        assert_eq!(pick(&stats), "org/full");
        stats.get_mut("org/light").unwrap().last_failure -= 901;
        assert_eq!(pick(&stats), "org/light");
        stats
            .get_mut("org/light")
            .unwrap()
            .observe(Duration::from_secs(2), 100, true);
        assert_eq!(pick(&stats), "org/light");
        assert_eq!(stats["org/light"].tokens_per_second, Some(87.5));
    }
}
