//! Standard Method pacing over read-only weekly percentage observations.
//! Incomplete, invalid or expired records cannot be treated as zero usage.
use super::*;

const RESERVE_RATE: f64 = 1.1;

#[derive(Clone, Copy)]
struct Sample {
    at: f64,
    used: f64,
}

fn points(a: Sample, b: Sample) -> f64 {
    // Round the actual difference to nine decimal places. Scaling by 1e9
    // first can turn a near tie into a tie at a budget threshold.
    let difference = b.used - a.used;
    let scaled = difference * 1e9;
    if scaled.fract() != 0.5 {
        return scaled.round() / 1e9;
    }
    format!("{difference:.9}")
        .parse()
        .expect("finite decimal points")
}

fn assess(file: &Path, now: f64) -> std::result::Result<Json, &'static str> {
    let raw = bounded(file, 16 << 20).map_err(|_| "unreadable_meter")?;
    let raw = std::str::from_utf8(&raw).map_err(|_| "unreadable_meter")?;
    let mut rows = Vec::<Sample>::new();
    let (mut lo, mut hi) = (0f64, 0f64);
    let mut reset_observed = false;
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let data: Json = serde_json::from_str(line).map_err(|_| "unreadable_meter")?;
        let num = |s: &str| {
            data[s]
                .as_f64()
                .filter(|x| x.is_finite())
                .ok_or("invalid_reading")
        };
        let (at, used, reset) = (num("at")?, num("used")?, num("reset")?);
        if !(0.0..=100.0).contains(&used)
            || at > now
            || at >= reset
            || at < 0.
            || rows.len() >= 200_000
        {
            return Err("invalid_reading");
        }
        if let Some(&last) = rows.last() {
            if hi.max(reset) - lo.min(reset) <= 60. {
                lo = lo.min(reset);
                hi = hi.max(reset);
                if at == last.at && used == last.used {
                    continue;
                }
                if at <= last.at {
                    return Err("unordered_readings");
                }
                if used < last.used {
                    return Err("usage_decreased");
                }
            } else {
                if at < lo {
                    return Err("inconsistent_reset");
                }
                if at <= last.at {
                    return Err("unordered_readings");
                }
                reset_observed = true;
                rows.clear();
            }
        }
        if rows.is_empty() {
            lo = reset;
            hi = reset;
        }
        rows.push(Sample { at, used });
    }
    let last = *rows.last().ok_or("no_readings")?;
    let age = now - last.at;
    let mut holds = Vec::<String>::new();
    let mut pace = Vec::<String>::new();
    if now >= lo {
        holds.push("awaiting_reset_reading".into())
    }
    if age > 900. {
        holds.push("stale_reading".into())
    }
    if last.used == 100. {
        holds.push("weekly_limit_reached".into())
    }
    if rows.len() == 1 {
        pace.push("limited_start".into())
    }
    let since = |seconds: f64| &rows[rows.partition_point(|x| x.at < now - seconds)..];
    let hour = since(3600.);
    let mut gaps = hour
        .windows(2)
        .map(|w| w[1].at - w[0].at)
        .collect::<Vec<_>>();
    gaps.sort_by(f64::total_cmp);
    let n = gaps.len();
    let median = if n > 0 {
        (gaps[n / 2] + gaps[(n - 1) / 2]) / 2.
    } else {
        0.
    };
    let slow = median > 300. && median <= 900.;
    let jump = hour
        .windows(2)
        .map(|w| points(w[0], w[1]))
        .fold(0., f64::max);
    let margin = if slow && jump >= 0.75 {
        1.25
    } else if slow || n < 5 {
        1.
    } else {
        jump.clamp(0.5, 1.)
    };
    let mut used = 0.;
    let mut coverage = "empty";
    let mut windows = json!({});
    for (label, seconds, target, ceiling) in [("1h", 3600., 1., 2.), ("10h", 36000., 10., 12.)] {
        let cut = now - seconds;
        let inside = since(seconds);
        let baseline = rows
            .iter()
            .rev()
            .find(|r| r.at <= cut)
            .copied()
            .filter(|_| !inside.is_empty());
        let observed = (inside.len() > 1).then(|| points(inside[0], last));
        let possible = baseline.map(|r| points(r, last));
        let total = observed.unwrap_or(0.).max(possible.unwrap_or(0.));
        let gap = inside.windows(2).map(|w| w[1].at - w[0].at).fold(
            age.max(baseline.map(|b| inside[0].at - b.at).unwrap_or(0.)),
            f64::max,
        );
        let status = if inside.is_empty() {
            "empty"
        } else if gap > 1800. {
            "sparse"
        } else if baseline.is_none() {
            "partial"
        } else {
            "complete"
        };
        if status != "complete" {
            pace.push(format!("{label}_{status}_history"))
        }
        if observed.unwrap_or(0.) >= ceiling {
            holds.push(format!("{label}_ceiling"))
        } else if total >= ceiling {
            holds.push(format!("{label}_possible_ceiling"))
        } else if total + margin > ceiling {
            holds.push(format!("{label}_headroom"))
        } else if total >= target {
            pace.push(format!("{label}_pace"))
        }
        if label == "1h" {
            used = total;
            coverage = status;
        }
        windows[label] = json!({
            "cutoff": cut, "coverage": status, "sample_count": inside.len(),
            "baseline_at": baseline.map(|b| b.at),
            "first_inside_at": inside.first().map(|s| s.at),
            "max_gap_seconds": (!inside.is_empty()).then_some(gap),
            "observed_points": observed, "possible_points": possible,
            "pace_points": target, "ceiling_points": ceiling
        });
    }
    let resume = since(36000.)
        .iter()
        .filter(|s| now - s.at >= 3600. && points(**s, last) >= 3.)
        .map(|s| s.at + (points(*s, last) - 1.) * 3600. / RESERVE_RATE)
        .fold(0., f64::max);
    if resume > now {
        holds.push("10h_reserve".into())
    }
    let recent = since(900.);
    if recent.windows(2).filter(|w| w[1].used > w[0].used).count() >= 2
        && points(recent[0], last) >= 0.5
    {
        pace.push("short_burst".into())
    }
    if slow && windows["10h"]["observed_points"].as_f64().unwrap_or(0.) > 0. {
        pace.push("slow_observations".into())
    }
    let hold = !holds.is_empty() || used >= 1.;
    let paced = !pace.is_empty() && !(pace.len() == 1 && pace[0] == "10h_partial_history");
    holds.extend(pace);
    if used >= 1. {
        holds.push("method_hour_target".into())
    }
    Ok(json!({"profile":"standard","reserve_rate":RESERVE_RATE,
        "hold":hold,"paced":paced,"points":used,"coverage":coverage,"reasons":holds,"windows":windows,
        "headroom_points":margin,"reserve_until":(resume>now).then_some(resume),
        "latest":{"at":last.at,"used":last.used,"reset":lo,"age_seconds":age,"reset_observed":reset_observed,
          "resolution":if rows.iter().all(|x|x.used.fract()==0.){"whole_points_only"}else{"fractional_seen"}}}))
}

pub(super) fn read(file: &Path, now: f64) -> Json {
    assess(file, now).unwrap_or_else(|reason| {
        json!({"hold":true,"reasons":[reason],"coverage":"unknown","points":null,"latest":null,"windows":{}})
    })
}
