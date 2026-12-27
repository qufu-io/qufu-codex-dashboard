use crate::data;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};
use std::{
    hash::{Hash, Hasher},
    io::Read,
};

#[derive(Clone, Debug)]
struct Sample {
    id: String,
    at: i64,
    group: String,
    x: [f64; 3],
}
impl Sample {
    fn tokens(&self) -> f64 {
        self.x.iter().sum()
    }
}
#[derive(Clone, Debug)]
struct Point {
    at: i64,
    minutes: i64,
    reset: i64,
    percent: f64,
    plan: Option<String>,
    limit: String,
    scope: String,
    epoch: i64,
}
#[derive(Clone)]
struct Interval {
    reset: i64,
    at: i64,
    start: i64,
    x: [f64; 3],
    groups: BTreeMap<String, [f64; 3]>,
    percent: f64,
    weight: f64,
}
#[derive(Clone)]
struct Model {
    common: [f64; 3],
    groups: BTreeMap<String, [f64; 3]>,
    regression: bool,
}
impl Model {
    fn predict(&self, groups: &BTreeMap<String, [f64; 3]>) -> f64 {
        groups
            .iter()
            .map(|(name, x)| dot(self.groups.get(name).unwrap_or(&self.common), x) / 100_000.)
            .sum()
    }
}
fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    (0..3).map(|j| a[j] * b[j]).sum()
}
// Project the raw-token allowance for an observed N/C/O mix. This is not an
// official, fixed token limit; changing the mix changes the projection.
fn projected_raw_capacity(weights: &[f64; 3], mix: &[f64; 3]) -> Option<f64> {
    let total = mix.iter().sum::<f64>();
    let weighted = dot(weights, mix);
    if !total.is_finite() || total <= 0. || !weighted.is_finite() || weighted <= 0. {
        return None;
    }
    let capacity = 100. * 100_000. * total / weighted;
    capacity
        .is_finite()
        .then_some(capacity)
        .filter(|c| (1. ..=1e13).contains(c))
}
fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let n = values.len();
    if n % 2 == 0 {
        (values[n / 2 - 1] + values[n / 2]) / 2.
    } else {
        values[n / 2]
    }
}
fn intervals_with_threshold(
    samples: &[Sample],
    points: &[Point],
    minutes: i64,
    plan: Option<&str>,
    minimum: f64,
) -> Vec<Interval> {
    let mut timeline = BTreeMap::<i64, Vec<&Point>>::new();
    for p in points.iter().filter(|p| {
        p.minutes == minutes
            && p.percent.is_finite()
            && (0. ..=100.).contains(&p.percent)
            && p.at < p.reset
            && p.at >= p.reset - minutes * 60
    }) {
        timeline.entry(p.at).or_default().push(p);
    }
    let mut out = Vec::new();
    let mut anchor: Option<Point> = None;
    let mut last_observed: Option<Point> = None;
    for observations in timeline.into_values() {
        let resets: BTreeSet<_> = observations.iter().map(|p| p.reset).collect();
        let plans: BTreeSet<_> = observations
            .iter()
            .filter_map(|p| p.plan.as_deref())
            .collect();
        if resets.len() != 1 || plans.len() > 1 {
            anchor = None;
            last_observed = None;
            continue;
        }
        let p = (*observations
            .into_iter()
            .max_by(|a, b| {
                a.percent
                    .total_cmp(&b.percent)
                    .then(a.plan.is_some().cmp(&b.plan.is_some()))
            })
            .unwrap())
        .clone();
        if plan.zip(p.plan.as_deref()).is_some_and(|(a, b)| a != b) {
            anchor = None;
            last_observed = None;
            continue;
        }
        let interrupted = last_observed.as_ref().is_some_and(|last| {
            last.reset != p.reset
                || last.epoch != p.epoch
                || last.scope != p.scope
                || last.limit != p.limit
                || last
                    .plan
                    .as_ref()
                    .zip(p.plan.as_ref())
                    .is_some_and(|(a, b)| a != b)
                || p.percent < last.percent
        });
        last_observed = Some(p.clone());
        if interrupted {
            anchor = Some(p);
            continue;
        }
        let Some(a) = anchor.as_ref() else {
            anchor = Some(p);
            continue;
        };
        if a.reset != p.reset
            || a.epoch != p.epoch
            || a.scope != p.scope
            || a.plan
                .as_ref()
                .zip(p.plan.as_ref())
                .is_some_and(|(a, b)| a != b)
            || a.limit != p.limit
            || p.percent < a.percent
            || p.percent >= 99.
            || a.percent >= 99.
        {
            anchor = Some(p);
            continue;
        }
        if p.percent - a.percent < minimum || p.at - a.at < 30 {
            continue;
        }
        let lo = samples.partition_point(|s| s.at <= a.at);
        let hi = samples.partition_point(|s| s.at <= p.at);
        let mut x = [0.; 3];
        let mut groups = BTreeMap::<String, [f64; 3]>::new();
        for sample in &samples[lo..hi] {
            let mut fields = sample.group.splitn(3, '|');
            let model = fields.next().unwrap_or("");
            let tier = fields.next().unwrap_or("");
            let pricing_tier = crate::pricing::pricing_tier_at(model, tier, sample.at);
            let key = if matches!(
                pricing_tier.as_str(),
                "ultrafast-promotion" | "ultrafast-list" | "ultrafast-undated"
            ) {
                format!("{model}|{pricing_tier}|{}", fields.next().unwrap_or(""))
            } else {
                sample.group.clone()
            };
            let group = groups.entry(key).or_default();
            for j in 0..3 {
                x[j] += sample.x[j];
                group[j] += sample.x[j];
            }
        }
        if x.iter().sum::<f64>() > 0. {
            out.push(Interval {
                reset: p.reset,
                at: p.at,
                start: a.at,
                x,
                groups,
                percent: p.percent - a.percent,
                weight: if a.plan.is_some() && p.plan.is_some() {
                    1.
                } else {
                    0.25
                },
            });
        }
        anchor = Some(p);
    }
    out.sort_by_key(|v| v.at);
    out
}
fn intervals(
    samples: &[Sample],
    points: &[Point],
    minutes: i64,
    plan: Option<&str>,
) -> Vec<Interval> {
    let mut rows = intervals_with_threshold(samples, points, minutes, plan, 3.);
    if rows.len() > 240 {
        rows.drain(..rows.len() - 240);
    }
    rows
}
fn fit_coefficients(rows: &[&Interval], regression: bool) -> [f64; 3] {
    let mut ratios: Vec<_> = rows
        .iter()
        .map(|r| r.percent * 100_000. / r.x.iter().sum::<f64>())
        .collect();
    let base = median(&mut ratios);
    let mut beta = [base; 3];
    if !regression {
        return beta;
    }
    let mut weights: Vec<_> = rows.iter().map(|r| r.weight).collect();
    for _ in 0..6 {
        for _ in 0..500 {
            let old = beta;
            for j in 0..3 {
                let mut numerator = 0.0001 * base;
                let mut denominator = 0.0001;
                for (r, w) in rows.iter().zip(&weights) {
                    let x = r.x.map(|v| v / 100_000.);
                    let residual = r.percent - dot(&beta, &x) + beta[j] * x[j];
                    numerator += w * x[j] * residual;
                    denominator += w * x[j] * x[j];
                }
                beta[j] = (numerator / denominator).clamp(0., base * 50.);
            }
            if (0..3).map(|j| (beta[j] - old[j]).abs()).sum::<f64>() < 1e-8 {
                break;
            }
        }
        let mut residuals: Vec<_> = rows
            .iter()
            .map(|r| r.percent - dot(&beta, &r.x) / 100_000.)
            .collect();
        let center = median(&mut residuals);
        let mut deviations: Vec<_> = residuals.iter().map(|v| (v - center).abs()).collect();
        let cutoff = (1.4826 * median(&mut deviations) * 1.5).max(0.5);
        for (i, r) in rows.iter().enumerate() {
            let error = (r.percent - dot(&beta, &r.x) / 100_000.).abs();
            weights[i] = r.weight * (cutoff / error.max(cutoff));
        }
    }
    beta
}
fn fit(rows: &[&Interval]) -> Model {
    let regression = rows.len() >= 12
        && rows.iter().map(|r| r.reset).collect::<BTreeSet<_>>().len() >= 3
        && identifiable(rows);
    let m = Model {
        common: fit_coefficients(rows, regression),
        groups: BTreeMap::new(),
        regression,
    };
    m
}
fn validation(rows: &[Interval], regression: bool) -> (Option<f64>, Option<f64>, usize) {
    validation_with(rows, regression, 2, fit)
}
fn validation_with(
    rows: &[Interval],
    regression: bool,
    skip: usize,
    fit_model: fn(&[&Interval]) -> Model,
) -> (Option<f64>, Option<f64>, usize) {
    let resets: BTreeSet<_> = rows.iter().map(|r| r.reset).collect();
    let mut errors = Vec::new();
    for reset in resets.into_iter().skip(skip) {
        let start = rows
            .iter()
            .filter(|r| r.reset == reset)
            .map(|r| r.start)
            .min()
            .unwrap();
        let train: Vec<_> = rows
            .iter()
            .filter(|r| r.reset != reset && r.at + 30 < start)
            .collect();
        if train.len() < 4 {
            continue;
        }
        let model = fit_model(&train);
        if model.regression != regression {
            continue;
        }
        for r in rows.iter().filter(|r| r.reset == reset) {
            errors.push((model.predict(&r.groups) - r.percent).abs() / r.percent * 100.);
        }
    }
    if errors.len() < 4 {
        return (None, None, errors.len());
    }
    let typical = median(&mut errors);
    let p90 = errors[((errors.len() - 1) as f64 * 0.9).ceil() as usize];
    (Some(typical), Some(p90), errors.len())
}
fn identifiable(rows: &[&Interval]) -> bool {
    let mut g = [[0.; 3]; 3];
    for r in rows {
        for j in 0..3 {
            for k in 0..3 {
                g[j][k] += r.x[j] * r.x[k];
            }
        }
    }
    if (0..3).any(|j| g[j][j] <= 0.) {
        return false;
    }
    let d = g[0][0] * g[1][1] * g[2][2] + 2. * g[0][1] * g[1][2] * g[0][2]
        - g[0][0] * g[1][2].powi(2)
        - g[1][1] * g[0][2].powi(2)
        - g[2][2] * g[0][1].powi(2);
    d / (g[0][0] * g[1][1] * g[2][2]) > 0.001
}
fn estimate(
    samples: &[Sample],
    points: &[Point],
    window: &Value,
    plan: Option<&str>,
    at: i64,
) -> Value {
    let (Some(minutes), Some(reset), Some(percent)) = (
        window["window_minutes"].as_i64(),
        window["resets_at"].as_i64(),
        window["used_percent"].as_f64(),
    ) else {
        return Value::Null;
    };
    if ![300, 10080].contains(&minutes)
        || !percent.is_finite()
        || !(0. ..=100.).contains(&percent)
        || at >= reset
        || at < reset - minutes * 60
    {
        return Value::Null;
    }
    let scope = window["_account_scope"].as_str().unwrap_or("");
    let group = points
        .iter()
        .filter(|p| {
            p.at <= at
                && p.scope == scope
                && p.minutes == minutes
                && plan.zip(p.plan.as_deref()).is_none_or(|(a, b)| a == b)
        })
        .max_by_key(|p| p.at)
        .map(|p| p.limit.as_str())
        .unwrap_or("");
    let past: Vec<_> = points
        .iter()
        .filter(|p| p.at <= at && p.limit == group && p.scope == scope)
        .cloned()
        .collect();
    let all_rows = intervals_with_threshold(samples, &past, minutes, plan, 3.);
    let rows: Vec<_> = all_rows
        .iter()
        .rev()
        .take(240)
        .cloned()
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let observed: Vec<_> = past.iter().filter(|p| p.minutes == minutes).collect();
    let belongs = |t: i64| {
        scope.is_empty()
            || observed.windows(2).any(|p| {
                p[0].epoch == p[1].epoch
                    && p[0].reset == reset
                    && p[1].reset == reset
                    && plan.is_none_or(|plan| {
                        p[0].plan.as_deref() == Some(plan) && p[1].plan.as_deref() == Some(plan)
                    })
                    && t > p[0].at
                    && t <= p[1].at
            })
    };
    let mut local = None;
    let mut current_mix = [0.; 3];
    let mut local_usd = Some(0.);
    for s in samples
        .iter()
        .filter(|s| s.at > reset - minutes * 60 && s.at <= at && belongs(s.at))
    {
        *local.get_or_insert(0.) += s.tokens();
        let mut fields = s.group.split('|');
        let model = fields.next().unwrap_or("");
        let tier = fields.next().unwrap_or("");
        let model = if model.eq_ignore_ascii_case("codex-auto-review")
            && crate::pricing::normalize_tier(tier) == "standard"
        {
            "gpt-5.4"
        } else {
            model
        };
        local_usd = local_usd
            .zip(crate::pricing::quota_short_usd(
                model,
                &crate::pricing::pricing_tier_at(model, tier, s.at),
                s.x,
            ))
            .map(|(a, b)| a + b);
        for (j, n) in s.x.iter().enumerate() {
            current_mix[j] += n;
        }
    }
    let mut value = json!({"used":null,"capacity":null,"localTokens":local,"percent":percent,"reset":reset,"approximate":true,"intervals":rows.len(),"resets":rows.iter().map(|r|r.reset).collect::<BTreeSet<_>>().len(),"medianErrorPercent":null,"p90ErrorPercent":null,"validationCount":0,"reliability":"insufficient","method":"initial-ratio","priceIndependent":true,"reference":"uncached-input-equivalent","weights":null,"calibrationMode":"independent-v1","windowMinutes":minutes,"accountScoped":!scope.is_empty(),"localUsageScope":if scope.is_empty(){"legacy-unattributed"}else{"observed-account-intervals"}});
    if rows.is_empty() {
        return value;
    }
    let model = fit(&rows.iter().collect::<Vec<_>>());
    let (typical, p90, count) = validation(&rows, model.regression);
    value["medianErrorPercent"] = json!(typical);
    value["p90ErrorPercent"] = json!(p90);
    value["validationCount"] = json!(count);
    value["weights"] = json!(model.common.map(|c| c / 100_000.));
    value["identifiable"] = json!(model.regression);
    let mut model_mix = BTreeMap::<String, f64>::new();
    for sample in samples
        .iter()
        .filter(|s| s.at > reset - minutes * 60 && s.at <= at && belongs(s.at))
    {
        *model_mix.entry(sample.group.clone()).or_default() += sample.tokens();
    }
    let total = model_mix.values().sum::<f64>();
    if total > 0. {
        for n in model_mix.values_mut() {
            *n /= total;
        }
    }
    value["modelMix"] = json!(model_mix);
    if model.regression {
        let mut ranges = [[f64::INFINITY, f64::NEG_INFINITY]; 3];
        for reset in rows.iter().map(|r| r.reset).collect::<BTreeSet<_>>() {
            let training: Vec<_> = rows.iter().filter(|r| r.reset != reset).collect();
            if training.len() < 12 || !identifiable(&training) {
                continue;
            }
            let coefficients = fit_coefficients(&training, true);
            for j in 0..3 {
                ranges[j][0] = ranges[j][0].min(coefficients[j] / 100000.);
                ranges[j][1] = ranges[j][1].max(coefficients[j] / 100000.);
            }
        }
        if ranges.iter().all(|r| r[0].is_finite() && r[1].is_finite()) {
            value["leaveOneWindowRanges"] = json!(ranges);
        }
    }
    value["method"] = json!(if model.regression {
        "robust-ridge-independent"
    } else {
        "initial-ratio"
    });
    if typical.is_some_and(|v| v > 35.) || p90.is_some_and(|v| v > 100.) {
        value["reliability"] = json!("unstable");
        return value;
    }
    if model.common[0] <= 0. {
        return value;
    }
    let capacity = 100. * 100_000. / model.common[0];
    if !capacity.is_finite() || !(1. ..=1e13).contains(&capacity) {
        return value;
    }
    value["capacity"] = json!(capacity);
    value["used"] = json!(capacity * percent / 100.);
    // The reference capacity uses uncached input only. Project a separate raw
    // allowance from the *observed account/window* token mix for the UI.
    // Never treat this as a permanent allowance or mix with reference history.
    if let Some(raw) = projected_raw_capacity(&model.common, &current_mix) {
        value["rawCapacity"] = json!(raw);
        value["rawUsed"] = json!(raw * percent / 100.);
        let total = current_mix.iter().sum::<f64>();
        value["rawMix"] = json!(current_mix.map(|v| v / total));
        value["rawCapacityBasis"] = json!("current-observed-window-mix");
        if let Some(usd) = local_usd.filter(|_| total > 0.) {
            value["apiUsdCapacity"] = json!(raw * usd / total);
            value["apiUsdUsed"] = json!(raw * usd / total * percent / 100.);
        }
    }
    value["reliability"] = json!(if model.regression && count >= 8 {
        "validated"
    } else {
        "learning"
    });
    value
}
fn account_estimate(samples: &[Sample], points: &[Point], quota: &Value, key: &str) -> Value {
    let mut window = quota["value"][key].clone();
    let Some(scope) = quota["value"]["account_key"]
        .as_str()
        .filter(|s| !s.is_empty())
    else {
        return Value::Null;
    };
    if !window.is_object() {
        return Value::Null;
    }
    window["_account_scope"] = json!(scope);
    estimate(
        samples,
        points,
        &window,
        quota["value"]["plan_type"].as_str(),
        quota["at"].as_i64().unwrap_or(0),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SolBasis {
    #[cfg(test)]
    Strict,
    Review54,
}
impl SolBasis {
    fn id(self) -> &'static str {
        match self {
            #[cfg(test)]
            Self::Strict => "sol-6.2-api-short-v1",
            Self::Review54 => "sol-6.2-api-short-review54-scalar-v1",
        }
    }
    fn review_proxy(self) -> Option<&'static str> {
        match self {
            #[cfg(test)]
            Self::Strict => None,
            Self::Review54 => Some("gpt-5.4"),
        }
    }
}
fn fit_scalar(rows: &[&Interval]) -> Model {
    Model {
        common: fit_coefficients(rows, false),
        groups: BTreeMap::new(),
        regression: false,
    }
}

fn sol_intervals(rows: Vec<Interval>, basis: SolBasis) -> (Vec<Interval>, usize) {
    let observed = rows.len();
    let mut accepted = Vec::new();
    for mut row in rows {
        let mut x = [0.; 3];
        let mut normalized = BTreeMap::new();
        for (group, raw) in &row.groups {
            let mut fields = group.split('|');
            let model = fields.next().unwrap_or("");
            let tier = fields.next().unwrap_or("");
            let model = if model.eq_ignore_ascii_case("codex-auto-review")
                && crate::pricing::normalize_tier(tier) == "standard"
            {
                basis.review_proxy().unwrap_or(model)
            } else {
                model
            };
            let Some(eq) = crate::pricing::sol_short_equivalent(model, tier, *raw) else {
                break;
            };
            for j in 0..3 {
                x[j] += eq[j];
            }
            normalized.insert(group.clone(), eq);
        }
        // Omitting a model while keeping the entire official delta would
        // incorrectly attribute its quota consumption to the known models.
        if normalized.len() != row.groups.len() || x.iter().sum::<f64>() <= 0. {
            continue;
        }
        row.x = x;
        row.groups = normalized;
        accepted.push(row);
    }
    (accepted, observed)
}

fn sol_fit(rows: &[Interval], observed: usize, at: i64, percent: f64, basis: SolBasis) -> Value {
    let hi = rows.partition_point(|r| r.at <= at);
    let rows = &rows[hi.saturating_sub(240)..hi];
    let mut result = json!({
        "basis": basis.id(), "capacity": null, "used": null, "reviewProxy": basis.review_proxy(),
        "proxyIntervals": if basis.review_proxy().is_some() { rows.iter().filter(|r| r.groups.keys().any(|key| key.split('|').next().is_some_and(|name| name.eq_ignore_ascii_case("codex-auto-review")))).count() } else { 0 },
        "intervals": rows.len(), "observedIntervals": observed,
        "resets": rows.iter().map(|r| r.reset).collect::<BTreeSet<_>>().len(),
        "weights": null, "reliability": "insufficient", "method": if basis == SolBasis::Review54 { "fixed-price-scalar" } else { "initial-ratio" },
        "identifiable": false, "validationCount": 0, "percent": percent,
    });
    if rows.is_empty() {
        return result;
    }
    let refs = rows.iter().collect::<Vec<_>>();
    let (model, (typical, p90, count)) = match basis {
        #[cfg(test)]
        SolBasis::Strict => {
            let m = fit(&refs);
            let metrics = validation(rows, m.regression);
            (m, metrics)
        }
        SolBasis::Review54 => (
            fit_scalar(&refs),
            validation_with(rows, false, 1, fit_scalar),
        ),
    };
    let enough_cohorts = rows.iter().map(|r| r.reset).collect::<BTreeSet<_>>().len() >= 3;
    result["medianErrorPercent"] = json!(typical);
    result["p90ErrorPercent"] = json!(p90);
    result["validationCount"] = json!(count);
    result["weights"] = json!(model.common.map(|c| c / 100_000.));
    result["identifiable"] = json!(model.regression);
    if model.regression {
        result["method"] = json!("robust-ridge-independent");
    }
    let unstable = typical.is_some_and(|v| v > 35.) || p90.is_some_and(|v| v > 100.);
    let capacity = 100. * 100_000. / model.common[0];
    if capacity.is_finite() && (1. ..=1e13).contains(&capacity) {
        if !unstable {
            result["capacity"] = json!(capacity);
            result["used"] = json!(capacity * percent / 100.);
        }
        let mix = rows.iter().fold([0.; 3], |mut sum, r| {
            for j in 0..3 {
                sum[j] += r.x[j];
            }
            sum
        });
        if let Some(raw) = projected_raw_capacity(&model.common, &mix) {
            if let Some(usd) = crate::pricing::quota_short_usd(
                crate::pricing::QUOTA_REFERENCE_MODEL,
                "standard",
                mix,
            ) {
                let usd_capacity = raw * usd / mix.iter().sum::<f64>();
                result["apiUsdCapacity"] = json!(usd_capacity);
                result["apiUsdUsed"] = json!(usd_capacity * percent / 100.);
                result["usdProvisional"] = json!(unstable);
            }
        }
        result["reliability"] = json!(if count < 8
            || match basis {
                #[cfg(test)]
                SolBasis::Strict => !model.regression,
                SolBasis::Review54 => !enough_cohorts,
            } {
            "learning"
        } else if observed > hi || typical.is_some_and(|v| v > 20.) || p90.is_some_and(|v| v > 50.)
        {
            "limited"
        } else {
            "validated"
        });
    }
    if unstable {
        result["reliability"] = json!("unstable");
    }
    result
}

fn account_display_estimate(
    samples: &[Sample],
    points: &[Point],
    quota: &Value,
    key: &str,
) -> Value {
    let mut raw = account_estimate(samples, points, quota, key);
    if raw.is_object() && raw["windowMinutes"] == 10080 {
        let scope = quota["value"]["account_key"].as_str().unwrap_or("");
        let limit = quota["value"]["limit_id"].as_str().unwrap_or("");
        let plan = quota["value"]["plan_type"]
            .as_str()
            .filter(|p| !p.is_empty());
        let at = quota["at"].as_i64().unwrap_or(0);
        if !scope.is_empty() && !limit.is_empty() && plan.is_some() {
            let past: Vec<_> = points
                .iter()
                .filter(|p| {
                    p.scope == scope && p.limit == limit && p.at <= at && p.plan.as_deref() == plan
                })
                .cloned()
                .collect();
            let all = intervals_with_threshold(samples, &past, 10080, plan, 3.);
            let (rows, count) = sol_intervals(all, SolBasis::Review54);
            raw["solEquivalent"] = sol_fit(
                &rows,
                count,
                at,
                raw["percent"].as_f64().unwrap_or(0.),
                SolBasis::Review54,
            );
        }
    }
    raw
}

fn sol_daily_history(
    data: &Observations,
    scope: &str,
    saved: &[Value],
    basis: SolBasis,
) -> Vec<Value> {
    let mut cohorts = BTreeMap::new();
    let mut checkpoints = BTreeMap::new();
    for saved in saved {
        let (Some(at), Some(plan), Some(limit), Some(reset)) = (
            saved["at"].as_i64(),
            saved["plan"].as_str(),
            saved["limitId"].as_str(),
            saved["reset"].as_i64(),
        ) else {
            continue;
        };
        if plan.is_empty() || limit.is_empty() {
            continue;
        }
        let Some(at_date) = chrono::DateTime::from_timestamp(at, 0) else {
            continue;
        };
        let day = at_date.with_timezone(&chrono::Local).date_naive();
        // Daily points plus the earliest and latest saved records on each
        // split reset window, to show the boundary without replaying every poll.
        let entry = checkpoints
            .entry((plan, limit, day, reset))
            .or_insert((saved, saved));
        entry.1 = saved;
    }
    let mut result = Vec::new();
    for ((plan, limit, _, _), (first, last)) in checkpoints {
        let (rows, original) = cohorts.entry((plan, limit)).or_insert_with(|| {
            let points: Vec<_> = data
                .points
                .iter()
                .filter(|p| p.scope == scope && p.limit == limit && p.plan.as_deref() == Some(plan))
                .cloned()
                .collect();
            let all = intervals_with_threshold(&data.samples, &points, 10080, Some(plan), 3.);
            let timestamps: Vec<_> = all.iter().map(|r| r.at).collect();
            let (accepted, _) = sol_intervals(all, basis);
            (accepted, timestamps)
        });
        for point in [first, last] {
            if let (Some(at), Some(percent)) = (point["at"].as_i64(), point["percent"].as_f64()) {
                let mut value = sol_fit(
                    rows,
                    original.partition_point(|t| *t <= at),
                    at,
                    percent,
                    basis,
                );
                value["at"] = json!(at);
                value["plan"] = json!(plan);
                value["limitId"] = json!(limit);
                value["reset"] = point["reset"].clone();
                value["epoch"] = point["epoch"].clone();
                result.push(value);
            }
        }
    }
    result.sort_by_key(|value| value["at"].as_i64());
    result.dedup_by(|a, b| {
        a["at"] == b["at"]
            && a["plan"] == b["plan"]
            && a["limitId"] == b["limitId"]
            && a["reset"] == b["reset"]
    });
    result
}

fn legacy_raw_projection(value: &mut Value) {
    if !value["rawCapacity"].is_null() || value["method"] != "initial-ratio" {
        return;
    }
    let Some(weights) = value["weights"].as_array().filter(|w| w.len() == 3) else {
        return;
    };
    let Some(a) = weights[0].as_f64().filter(|a| a.is_finite() && *a > 0.) else {
        return;
    };
    if !weights.iter().all(|w| {
        w.as_f64()
            .is_some_and(|w| w.is_finite() && (w / a - 1.).abs() < 1e-9)
    }) {
        return;
    }
    if let Some(capacity) = value["capacity"]
        .as_f64()
        .filter(|c| c.is_finite() && *c > 0. && (c * a / 100. - 1.).abs() < 1e-6)
    {
        value["rawCapacity"] = json!(capacity);
        value["rawCapacityBasis"] = json!("equal-weight-legacy");
    }
}
fn capacity_change(previous: &Value, current: &Value) -> Value {
    let Some((a, b)) = previous["capacity"]
        .as_f64()
        .zip(current["capacity"].as_f64())
        .filter(|(a, b)| *a > 0. && *b > 0.)
    else {
        return json!({"status":"insufficient","backendChangeVerified":false});
    };
    let delta = (b / a - 1.) * 100.;
    let error = previous["p90ErrorPercent"]
        .as_f64()
        .zip(current["p90ErrorPercent"].as_f64())
        .map(|(a, b)| a.max(b) * 2.);
    let weights_changed = (1..3).any(|j| {
        let norm = |v: &Value| {
            v["weights"][j]
                .as_f64()
                .zip(v["weights"][0].as_f64())
                .filter(|(_, n)| *n > 0.)
                .map(|(v, n)| v / n)
        };
        norm(previous)
            .zip(norm(current))
            .is_none_or(|(a, b)| (b - a).abs() > 0.15 * a.abs().max(0.01))
    });
    let mix_changed = previous["modelMix"] != current["modelMix"];
    let raw_mix_changed = previous["rawMix"] != current["rawMix"];
    let raw_delta = previous["rawCapacity"]
        .as_f64()
        .zip(current["rawCapacity"].as_f64())
        .filter(|(a, b)| a.is_finite() && b.is_finite() && *a > 0. && *b > 0.)
        .map(|(a, b)| (b / a - 1.) * 100.);
    let status = if !previous["identifiable"].as_bool().unwrap_or(false)
        || !current["identifiable"].as_bool().unwrap_or(false)
        || error.is_none()
    {
        "insufficient"
    } else if previous["calibrationMode"] != current["calibrationMode"] {
        "calibration_changed"
    } else if weights_changed {
        "weights_relearned"
    } else if mix_changed {
        "usage_mix_changed"
    } else if delta.abs() > error.unwrap().max(20.) {
        "estimated_capacity_change"
    } else {
        "within_model_error"
    };
    json!({"status":status,"relativeChangePercent":delta,"reference":"uncached-input-equivalent","rawRelativeChangePercent":raw_delta,"rawMixChanged":raw_mix_changed,"rawChangeStatus":if raw_delta.is_none(){"insufficient"}else if raw_mix_changed{"usage_mix_changed"}else{"model_projection_changed"},"empiricalErrorThresholdPercent":error,"backendChangeVerified":false})
}
fn fingerprint(path: &Path, length: u64) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(length)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != length {
        return None;
    }
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hash);
    Some(format!("{:x}", hash.finish()))
}
struct Store {
    connection: Connection,
}
impl Store {
    fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let c = Connection::open(path).map_err(|e| e.to_string())?;
        c.busy_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())?;
        c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE IF NOT EXISTS cursors(thread TEXT PRIMARY KEY,state TEXT NOT NULL,head_length INTEGER NOT NULL,fingerprint TEXT NOT NULL); CREATE TABLE IF NOT EXISTS usage(id TEXT PRIMARY KEY,thread TEXT NOT NULL,at INTEGER NOT NULL,model TEXT NOT NULL,tier TEXT NOT NULL,noncached REAL NOT NULL,cached REAL NOT NULL,output REAL NOT NULL); CREATE INDEX IF NOT EXISTS usage_at ON usage(at); CREATE INDEX IF NOT EXISTS usage_thread ON usage(thread); CREATE TABLE IF NOT EXISTS points(at INTEGER NOT NULL,minutes INTEGER NOT NULL,reset INTEGER NOT NULL,percent REAL NOT NULL,plan TEXT NOT NULL,PRIMARY KEY(at,minutes,reset,plan));").map_err(|e|e.to_string())?;
        let version: i64 = c
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|e| e.to_string())?;
        if version < 4 {
            if c.query_row("SELECT COUNT(*) FROM usage", [], |r| r.get::<_, i64>(0))
                .unwrap_or(0)
                > 0
            {
                let backup = path.with_extension(format!(
                    "pre-v4-{}.sqlite3",
                    chrono::Utc::now().timestamp_millis()
                ));
                c.execute("VACUUM INTO ?1", [backup.to_string_lossy().as_ref()])
                    .map_err(|e| e.to_string())?;
            }
            c.execute_batch("BEGIN IMMEDIATE;
                CREATE TABLE IF NOT EXISTS quota_points(at INTEGER NOT NULL,minutes INTEGER NOT NULL,reset INTEGER NOT NULL,percent REAL NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,PRIMARY KEY(at,minutes,reset,plan,limit_id));
                INSERT OR IGNORE INTO quota_points SELECT at,minutes,reset,percent,plan,'' FROM points;
                CREATE TABLE IF NOT EXISTS usage_superseded(id TEXT PRIMARY KEY,by_id TEXT NOT NULL);
                CREATE TABLE IF NOT EXISTS usage_metadata(id TEXT PRIMARY KEY,turn_id TEXT,root_turn_id TEXT,effort TEXT,raw_model TEXT NOT NULL);
                CREATE TABLE IF NOT EXISTS turn_measurements(thread TEXT NOT NULL,id TEXT NOT NULL,data TEXT NOT NULL,updated INTEGER NOT NULL,PRIMARY KEY(thread,id));
                CREATE TABLE IF NOT EXISTS calibration_history(at INTEGER NOT NULL,minutes INTEGER NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(at,minutes,plan,limit_id));
                CREATE TABLE IF NOT EXISTS observation_intervals(start INTEGER NOT NULL,at INTEGER NOT NULL,reset INTEGER NOT NULL,minutes INTEGER NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(start,at,reset,minutes,plan,limit_id));
                CREATE TABLE IF NOT EXISTS interval_diagnostics(start INTEGER NOT NULL,at INTEGER NOT NULL,minutes INTEGER NOT NULL,reason TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(start,at,minutes,reason));
                PRAGMA user_version=4; COMMIT;").map_err(|e|e.to_string())?;
        }
        c.execute_batch("CREATE TABLE IF NOT EXISTS account_ticks(at INTEGER NOT NULL,scope TEXT NOT NULL,epoch INTEGER NOT NULL,PRIMARY KEY(at,scope));
            CREATE TABLE IF NOT EXISTS account_points(at INTEGER NOT NULL,minutes INTEGER NOT NULL,reset INTEGER NOT NULL,percent REAL NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,scope TEXT NOT NULL,epoch INTEGER NOT NULL,PRIMARY KEY(at,minutes,reset,scope,limit_id));
            CREATE TABLE IF NOT EXISTS account_calibrations(at INTEGER NOT NULL,minutes INTEGER NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,data TEXT NOT NULL,scope TEXT NOT NULL,PRIMARY KEY(at,minutes,plan,limit_id,scope));
            CREATE INDEX IF NOT EXISTS chart_source_calibrations ON account_calibrations(scope,minutes,at);
            CREATE INDEX IF NOT EXISTS chart_source_points ON account_points(scope,minutes,at);
            CREATE TABLE IF NOT EXISTS chart_accounts(scope TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS chart_daily(scope TEXT NOT NULL,minutes INTEGER NOT NULL,day INTEGER NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,at INTEGER NOT NULL,fit TEXT NOT NULL,sol TEXT,PRIMARY KEY(scope,minutes,day,plan,limit_id));").map_err(|e|e.to_string())?;
        Ok(Self { connection: c })
    }
    fn point(&self, at: i64, q: &Value) -> Result<(), String> {
        if let Some(scope) = q["account_key"].as_str().filter(|s| !s.is_empty()) {
            let last:Option<(i64,String,i64)>=self.connection.query_row("SELECT at,scope,epoch FROM account_ticks WHERE at<=?1 ORDER BY at DESC,rowid DESC LIMIT 1",[at],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?;
            let epoch = last
                .filter(|(t, s, _)| s == scope && at - *t <= 90)
                .map(|(_, _, e)| e)
                .unwrap_or(at);
            self.connection
                .execute(
                    "INSERT OR IGNORE INTO account_ticks VALUES(?1,?2,?3)",
                    params![at, scope, epoch],
                )
                .map_err(|e| e.to_string())?;
            for key in ["primary", "secondary"] {
                let w = &q[key];
                if let (Some(m), Some(r), Some(p)) = (
                    w["window_minutes"].as_i64(),
                    w["resets_at"].as_i64(),
                    w["used_percent"].as_f64(),
                ) {
                    if [300, 10080].contains(&m)
                        && p.is_finite()
                        && (0. ..=100.).contains(&p)
                        && at > 0
                        && r > at
                    {
                        self.connection.execute("INSERT OR IGNORE INTO account_points VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",params![at,m,r,p,q["plan_type"].as_str().unwrap_or(""),q["limit_id"].as_str().unwrap_or(""),scope,epoch]).map_err(|e|e.to_string())?;
                    }
                }
            }
            return Ok(());
        }
        for key in ["primary", "secondary"] {
            let w = &q[key];
            if let (Some(m), Some(r), Some(p)) = (
                w["window_minutes"].as_i64(),
                w["resets_at"].as_i64(),
                w["used_percent"].as_f64(),
            ) {
                if [300, 10080].contains(&m)
                    && p.is_finite()
                    && (0. ..=100.).contains(&p)
                    && at > 0
                    && r > at
                {
                    self.connection
                        .execute(
                            "INSERT OR IGNORE INTO points VALUES(?1,?2,?3,?4,?5)",
                            params![at, m, r, p, q["plan_type"].as_str().unwrap_or("")],
                        )
                        .map_err(|e| e.to_string())?;
                    self.connection
                        .execute(
                            "INSERT OR IGNORE INTO quota_points VALUES(?1,?2,?3,?4,?5,?6)",
                            params![
                                at,
                                m,
                                r,
                                p,
                                q["plan_type"].as_str().unwrap_or(""),
                                q["limit_id"].as_str().unwrap_or("")
                            ],
                        )
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    }
    fn observe_account(&self, quota: &Value) -> Result<(), String> {
        let Some(at) = quota["at"].as_i64().filter(|t| *t > 0) else {
            return Ok(());
        };
        if quota["stale"].as_bool().unwrap_or(true) {
            return Ok(());
        }
        if quota["value"]["account_key"].as_str().is_none() {
            self.connection
                .execute("INSERT OR IGNORE INTO account_ticks VALUES(?1,'',?1)", [at])
                .map_err(|e| e.to_string())?;
            return Ok(());
        }
        self.point(at, &quota["value"])
    }
    fn collect(
        &mut self,
        reader: &mut data::Reader,
        quota: &Value,
    ) -> Result<Observations, String> {
        let (threads, _) = reader.catalog()?;
        let transaction = self.connection.transaction().map_err(|e| e.to_string())?;
        let mut historical = Vec::new();
        let mut unreadable = 0;
        for thread in threads {
            let path = reader.rollout_path(&thread);
            if !reader.cache.contains_key(&thread.id) {
                if let Ok(Some((state, length, head))) = transaction
                    .query_row(
                        "SELECT state,head_length,fingerprint FROM cursors WHERE thread=?1",
                        [&thread.id],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, i64>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()
                {
                    if (0..=4096).contains(&length)
                        && fingerprint(&path, length as u64).as_ref() == Some(&head)
                    {
                        if let Ok(state) = serde_json::from_str::<Value>(&state) {
                            if state["cursorVersion"] == 2 {
                                reader.cache.insert(
                                    thread.id.clone(),
                                    data::Rollout::restore_cursor(&state),
                                );
                            }
                        }
                    }
                }
            }
            let read_ok = reader.read_thread(&thread).is_ok();
            if !read_ok {
                unreadable += 1;
            }
            let Some(r) = reader.cache.get_mut(&thread.id) else {
                continue;
            };
            for s in &r.window_samples {
                if s.usage.cache_missing || s.usage.cache > s.usage.input || s.at <= 0 {
                    continue;
                }
                transaction
                    .execute(
                        "INSERT OR IGNORE INTO usage VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                        params![
                            s.id,
                            thread.id,
                            s.at,
                            crate::pricing::normalize_model(&s.model),
                            crate::pricing::normalize_tier(&s.tier),
                            (s.usage.input - s.usage.cache) as f64,
                            s.usage.cache as f64,
                            s.usage.output as f64
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            for sample in r
                .window_samples
                .iter()
                .filter(|s| s.id.starts_with("response:"))
            {
                transaction.execute("INSERT OR IGNORE INTO usage_superseded SELECT id,?1 FROM usage WHERE thread=?2 AND id LIKE 'legacy:%' AND at=?3 AND noncached=?4 AND cached=?5 AND output=?6 AND id NOT IN (SELECT id FROM usage_superseded) AND NOT EXISTS (SELECT 1 FROM usage_superseded WHERE by_id=?1) ORDER BY id LIMIT 1",params![sample.id,thread.id,sample.at,sample.usage.input.saturating_sub(sample.usage.cache) as f64,sample.usage.cache as f64,sample.usage.output as f64]).map_err(|e|e.to_string())?;
            }
            for turn in r.turns.turns.values() {
                transaction.execute("INSERT INTO turn_measurements VALUES(?1,?2,?3,?4) ON CONFLICT(thread,id) DO UPDATE SET data=excluded.data,updated=excluded.updated WHERE turn_measurements.data!=excluded.data",params![thread.id,turn.id,serde_json::to_string(turn).map_err(|e|e.to_string())?,chrono::Utc::now().timestamp()]).map_err(|e|e.to_string())?;
            }
            for sample in &r.window_samples {
                transaction
                    .execute(
                        "INSERT OR IGNORE INTO usage_metadata VALUES(?1,?2,?3,?4,?5)",
                        params![
                            sample.id,
                            sample.turn_id,
                            sample.root_turn_id,
                            sample.effort,
                            sample.model
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            historical.extend(r.quota_history.iter().cloned());
            r.turns.compact_scanner_state();
            if read_ok {
                let length = r.offset.min(4096);
                if let Some(head) = fingerprint(&path, length) {
                    transaction
                        .execute(
                            "INSERT OR REPLACE INTO cursors VALUES(?1,?2,?3,?4)",
                            params![thread.id, r.cursor().to_string(), length as i64, head],
                        )
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        transaction.commit().map_err(|e| e.to_string())?;
        for (at, q) in historical {
            self.point(at, &q)?;
        }
        for r in reader.cache.values_mut() {
            r.window_samples.clear();
            r.quota_history.clear();
        }
        let mut data = self.load(unreadable)?;
        data.estimates = self.save_calibration(&data, quota)?;
        Ok(data)
    }
    fn save_calibration(&self, data: &Observations, quota: &Value) -> Result<Value, String> {
        let mut estimates = json!({});
        let plan = quota["value"]["plan_type"].as_str();
        let at = quota["at"].as_i64().unwrap_or(0);
        let scope = quota["value"]["account_key"].as_str().unwrap_or("");
        let limit = quota["value"]["limit_id"].as_str().unwrap_or("");
        if at > 0 && !quota["stale"].as_bool().unwrap_or(true) {
            for key in ["primary", "secondary"] {
                let w = &quota["value"][key];
                let mut v = if scope.is_empty() {
                    estimate(&data.samples, &data.points, w, plan, at)
                } else {
                    account_display_estimate(&data.samples, &data.points, quota, key)
                };
                if !v.is_object() {
                    continue;
                }
                let previous:Option<String>=if scope.is_empty(){
                    self.connection.query_row("SELECT data FROM calibration_history WHERE minutes=?1 AND plan=?2 AND limit_id=?3 AND at<?4 ORDER BY at DESC LIMIT 1",params![w["window_minutes"].as_i64(),plan.unwrap_or(""),limit,at],|r|r.get(0)).optional()
                }else{
                    self.connection.query_row("SELECT data FROM account_calibrations WHERE minutes=?1 AND plan=?2 AND limit_id=?3 AND at<?4 AND scope=?5 ORDER BY at DESC LIMIT 1",params![w["window_minutes"].as_i64(),plan.unwrap_or(""),limit,at,scope],|r|r.get(0)).optional()
                }.map_err(|e|e.to_string())?;
                if let Some(old) = previous.and_then(|p| serde_json::from_str::<Value>(&p).ok()) {
                    v["changeAnalysis"] = capacity_change(&old, &v);
                }
                v["epoch"] = json!(data
                    .points
                    .iter()
                    .filter(|p| p.scope == scope
                        && p.minutes == w["window_minutes"].as_i64().unwrap_or(0)
                        && p.at <= at)
                    .max_by_key(|p| p.at)
                    .map(|p| p.epoch));
                v["localComplete"] = json!(data.unreadable == 0 && scope.is_empty());
                if !scope.is_empty() {
                    v["accountAttribution"]=json!("observed-active-account; concurrent or unobserved switches cannot be excluded");
                }
                if data.unreadable > 0 && v["reliability"] == "validated" {
                    v["reliability"] = json!("limited");
                }
                let sol = v.as_object_mut().and_then(|v| v.remove("solEquivalent"));
                if scope.is_empty() {
                    self.connection.execute(
                        "INSERT OR IGNORE INTO calibration_history VALUES(?1,?2,?3,?4,?5)",
                        params![
                            at,
                            w["window_minutes"].as_i64(),
                            plan.unwrap_or(""),
                            limit,
                            v.to_string()
                        ],
                    )
                } else {
                    self.connection.execute(
                        "INSERT OR IGNORE INTO account_calibrations VALUES(?1,?2,?3,?4,?5,?6)",
                        params![
                            at,
                            w["window_minutes"].as_i64(),
                            plan.unwrap_or(""),
                            limit,
                            v.to_string(),
                            scope
                        ],
                    )
                }
                .map_err(|e| e.to_string())?;
                if !scope.is_empty() {
                    if let Some(sol) = sol {
                        v["solEquivalent"] = sol;
                    }
                    estimates[key] = v;
                }
            }
        }
        for minutes in [300, 10080] {
            let same_group: Vec<_> = data
                .points
                .iter()
                .filter(|p| p.scope == scope && p.limit == limit && p.at <= at)
                .cloned()
                .collect();
            let rows = intervals(&data.samples, &same_group, minutes, plan);
            if rows.is_empty() {
                continue;
            }
            let model = fit(&rows.iter().collect::<Vec<_>>());
            for row in &rows {
                let predicted = model.predict(&row.groups);
                let residual = predicted - row.percent;
                let evidence = json!({"noncached":row.x[0],"cached":row.x[1],"output":row.x[2],"groups":row.groups,"deltaPercent":row.percent,"predictedDeltaPercent":predicted,"residualPercentagePoints":residual,"roundingUncertaintyPercentagePoints":1.,"quality":if residual.abs()>row.percent*0.35+1.{"suspect_unobserved_usage_or_model_change"}else{"usable"},"weight":row.weight,"calibrationMode":"account-independent-v1"});
                self.connection
                    .execute(
                        "INSERT OR IGNORE INTO observation_intervals VALUES(?1,?2,?3,?4,?5,?6,?7)",
                        params![
                            row.start,
                            row.at,
                            row.reset,
                            minutes,
                            plan.unwrap_or(""),
                            format!("{scope}|{limit}"),
                            evidence.to_string()
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        let mut prefix = vec![0.];
        for sample in &data.samples {
            prefix.push(prefix.last().copied().unwrap_or(0.) + sample.tokens());
        }
        for minutes in [300, 10080] {
            let timeline: Vec<_> = data
                .points
                .iter()
                .filter(|p| p.minutes == minutes && p.scope == scope)
                .collect();
            for pair in timeline.windows(2) {
                let (a, b) = (pair[0], pair[1]);
                let lo = data.samples.partition_point(|s| s.at <= a.at);
                let hi = data.samples.partition_point(|s| s.at <= b.at);
                let n = prefix[hi] - prefix[lo];
                let reason = if a.epoch != b.epoch {
                    "account_switch_or_observation_gap"
                } else if a.reset != b.reset {
                    "reset_or_window_shift"
                } else if a.plan != b.plan {
                    "plan_change"
                } else if a.limit != b.limit {
                    "limit_group_change"
                } else if b.percent < a.percent {
                    "expired_usage"
                } else if b.percent >= 99. {
                    "saturation"
                } else if b.percent > a.percent && n == 0. {
                    "unobserved_account_usage"
                } else if b.percent - a.percent < 3. {
                    "rounding_or_insufficient_delta"
                } else {
                    "candidate"
                };
                self.connection
                    .execute(
                        "INSERT OR IGNORE INTO interval_diagnostics VALUES(?1,?2,?3,?4,?5)",
                        params![
                            a.at,
                            b.at,
                            minutes,
                            reason,
                            json!({"localTokens":n,"deltaPercent":b.percent-a.percent}).to_string()
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(estimates)
    }
    fn load(&self, unreadable: usize) -> Result<Observations, String> {
        Self::load_connection(&self.connection, unreadable)
    }
    fn load_connection(connection: &Connection, unreadable: usize) -> Result<Observations, String> {
        let mut query = connection
            .prepare("SELECT u.id,u.at,COALESCE(m.raw_model,u.model),u.tier,u.noncached,u.cached,u.output,COALESCE(m.effort,'') FROM usage u LEFT JOIN usage_metadata m ON m.id=u.id WHERE u.id NOT IN (SELECT id FROM usage_superseded) ORDER BY u.at,u.id")
            .map_err(|e| e.to_string())?;
        let samples: Vec<Sample> = query
            .query_map([], |r| {
                Ok(Sample {
                    id: r.get(0)?,
                    at: r.get(1)?,
                    group: format!(
                        "{}|{}|{}",
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(7)?
                    ),
                    x: [r.get(4)?, r.get(5)?, r.get(6)?],
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut unique = BTreeSet::new();
        let samples = samples
            .into_iter()
            .filter(|s| unique.insert(s.id.clone()))
            .collect();
        let mut query = connection
            .prepare("SELECT at,minutes,reset,percent,plan,limit_id,'',0 FROM quota_points UNION ALL SELECT at,minutes,reset,percent,plan,limit_id,scope,epoch FROM account_points ORDER BY at")
            .map_err(|e| e.to_string())?;
        let points = query
            .query_map([], |r| {
                let plan: String = r.get(4)?;
                Ok(Point {
                    scope: r.get(6)?,
                    epoch: r.get(7)?,
                    at: r.get(0)?,
                    minutes: r.get(1)?,
                    reset: r.get(2)?,
                    percent: r.get(3)?,
                    plan: if plan.is_empty() { None } else { Some(plan) },
                    limit: r.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        Ok(Observations {
            samples,
            points,
            unreadable,
            estimates: Value::Null,
        })
    }
}
struct Observations {
    samples: Vec<Sample>,
    points: Vec<Point>,
    unreadable: usize,
    estimates: Value,
}

fn store_chart_fit(
    db: &Connection,
    scope: &str,
    minutes: i64,
    fit: &Value,
    sol: Option<&Value>,
) -> rusqlite::Result<()> {
    let at = fit["at"].as_i64().unwrap_or(0);
    let plan = fit["plan"].as_str().unwrap_or("");
    let limit = fit["limitId"].as_str().unwrap_or("");
    db.execute(
        "INSERT INTO chart_daily VALUES(?1,?2,?3,?4,?5,?6,?7,?8)
         ON CONFLICT(scope,minutes,day,plan,limit_id) DO UPDATE SET
           at=excluded.at,fit=excluded.fit,sol=excluded.sol WHERE excluded.at>=chart_daily.at",
        params![
            scope,
            minutes,
            at.div_euclid(86400),
            plan,
            limit,
            at,
            fit.to_string(),
            sol.map(Value::to_string)
        ],
    )?;
    Ok(())
}

fn rebuild_chart_cache(db: &Connection, scope: &str, data: &Observations) -> Result<(), String> {
    let ready = db
        .query_row(
            "SELECT 1 FROM chart_accounts WHERE scope=?1",
            [scope],
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| e.to_string())?;
    if ready.is_some() {
        return Ok(());
    }
    let mut query = db
        .prepare(
            "WITH daily AS (SELECT MAX(at) at,minutes,plan,limit_id FROM account_calibrations
         WHERE scope=?1 GROUP BY minutes,plan,limit_id,at/86400)
         SELECT a.at,a.minutes,a.plan,a.limit_id,a.data FROM daily d JOIN account_calibrations a
         USING(at,minutes,plan,limit_id) WHERE a.scope=?1 ORDER BY a.at",
        )
        .map_err(|e| e.to_string())?;
    let mut saved = Vec::new();
    let mut weekly = Vec::new();
    let rows = query
        .query_map([scope], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in rows {
        let (at, minutes, plan, limit, json) = row.map_err(|e| e.to_string())?;
        let Ok(mut fit) = serde_json::from_str::<Value>(&json) else {
            continue;
        };
        legacy_raw_projection(&mut fit);
        fit["at"] = json!(at);
        fit["plan"] = json!(plan);
        fit["limitId"] = json!(limit);
        if minutes == 10080 {
            weekly.push(fit.clone());
        }
        saved.push((minutes, fit));
    }
    drop(query);
    let key = |fit: &Value| {
        (
            fit["at"].as_i64(),
            fit["plan"].to_string(),
            fit["limitId"].to_string(),
        )
    };
    let sol: BTreeMap<_, _> = sol_daily_history(data, scope, &weekly, SolBasis::Review54)
        .into_iter()
        .map(|fit| (key(&fit), fit))
        .collect();
    let transaction = db.unchecked_transaction().map_err(|e| e.to_string())?;
    for (minutes, fit) in saved {
        store_chart_fit(
            &transaction,
            scope,
            minutes,
            &fit,
            if minutes == 10080 {
                sol.get(&key(&fit))
            } else {
                None
            },
        )
        .map_err(|e| e.to_string())?;
    }
    transaction
        .execute("INSERT INTO chart_accounts VALUES(?1)", [scope])
        .map_err(|e| e.to_string())?;
    transaction.commit().map_err(|e| e.to_string())
}

struct ScanResult {
    quota: Value,
    estimates: Value,
    samples: usize,
    points: usize,
    unreadable: usize,
    chart_error: Option<String>,
}

fn update_chart_cache(
    db: &Connection,
    quota: &Value,
    data: &Observations,
    estimates: &Value,
) -> Result<(), String> {
    let Some(scope) = quota["value"]["account_key"]
        .as_str()
        .filter(|scope| !scope.is_empty())
    else {
        return Ok(());
    };
    let at = quota["at"].as_i64().unwrap_or(0);
    if at <= 0 || quota["stale"].as_bool() != Some(false) {
        return Ok(());
    }
    rebuild_chart_cache(db, scope, data)?;
    for key in ["primary", "secondary"] {
        let mut fit = estimates[key].clone();
        let Some(minutes) = fit["windowMinutes"].as_i64() else {
            continue;
        };
        let sol = fit
            .as_object_mut()
            .and_then(|fit| fit.remove("solEquivalent"));
        fit["at"] = json!(at);
        fit["plan"] = quota["value"]["plan_type"].clone();
        fit["limitId"] = quota["value"]["limit_id"].clone();
        fit["epoch"] = json!(data
            .points
            .iter()
            .rev()
            .find(|point| point.scope == scope && point.minutes == minutes && point.at <= at)
            .map(|point| point.epoch));
        let sol = sol.map(|mut sol| {
            for key in ["at", "plan", "limitId", "epoch", "reset"] {
                sol[key] = fit[key].clone();
            }
            sol
        });
        store_chart_fit(db, scope, minutes, &fit, sol.as_ref()).map_err(|e| e.to_string())?;
    }
    Ok(())
}
enum Job {
    Observe(Value),
    Scan(Value),
}
pub struct Estimator {
    directory: PathBuf,
    account_scope: Option<String>,
    observed_snapshot: Option<(i64, Option<String>)>,
    jobs: Sender<Job>,
    incoming: Receiver<Result<ScanResult, String>>,
    scanning: bool,
    last_scan: i64,
    latest: Option<ScanResult>,
    error: Option<String>,
}
impl Default for Estimator {
    fn default() -> Self {
        let directory = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| {
                        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                            .join(".local/share")
                    })
            })
            .join("com.qufu.codexdashboard");
        Self::new(directory)
    }
}
impl Estimator {
    pub fn new(directory: PathBuf) -> Self {
        let (jobs, requests) = mpsc::channel::<Job>();
        let (outputs, incoming) = mpsc::channel();
        let worker_directory = directory.clone();
        std::thread::spawn(move || {
            let directory = worker_directory;
            let mut reader = data::Reader::new();
            let mut store = Store::open(&directory.join("quota-learning.sqlite3"));
            while let Ok(job) = requests.recv() {
                match job {
                    Job::Observe(quota) => {
                        if let Ok(s) = &store {
                            if let Err(e) = s.observe_account(&quota) {
                                store = Err(e);
                            }
                        }
                    }
                    Job::Scan(quota) => {
                        let result = match &mut store {
                            Ok(s) => s.collect(&mut reader, &quota).map(|data| {
                                let chart_error = update_chart_cache(
                                    &s.connection,
                                    &quota,
                                    &data,
                                    &data.estimates,
                                )
                                .err();
                                ScanResult {
                                    quota,
                                    estimates: data.estimates,
                                    samples: data.samples.len(),
                                    points: data.points.len(),
                                    unreadable: data.unreadable,
                                    chart_error,
                                }
                            }),
                            Err(e) => Err(e.clone()),
                        };
                        if outputs.send(result).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        Self {
            directory,
            account_scope: None,
            observed_snapshot: None,
            jobs,
            incoming,
            scanning: false,
            last_scan: 0,
            latest: None,
            error: None,
        }
    }
    fn accept(&mut self, result: Result<ScanResult, String>) {
        match result {
            Ok(v) => {
                self.latest = Some(v);
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
        self.scanning = false;
    }
    #[cfg(test)]
    fn history(&self, metric: &str, selected: Option<&str>) -> Result<Value, String> {
        Self::read_history(
            &self.directory,
            self.account_scope.as_deref(),
            metric,
            selected,
        )
    }
    pub fn read_history(
        directory: &Path,
        scope: Option<&str>,
        metric: &str,
        selected: Option<&str>,
    ) -> Result<Value, String> {
        let c = Connection::open_with_flags(
            directory.join("quota-learning.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|e| e.to_string())?;
        if matches!(metric, "turns" | "context") {
            let Some(thread) = selected else {
                return Ok(json!([]));
            };
            let mut q = c
                .prepare("SELECT data FROM turn_measurements WHERE thread=?1 ORDER BY updated,id")
                .map_err(|e| e.to_string())?;
            let rows = q
                .query_map([thread], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            let mut turns = Vec::new();
            for row in rows {
                if let Ok(turn) =
                    serde_json::from_str::<crate::turns::Turn>(&row.map_err(|e| e.to_string())?)
                {
                    turns.push(turn);
                }
            }
            turns.sort_by_key(|t| (t.started_at.or(t.completed_at), t.sequence));
            return Ok(json!(turns
                .iter()
                .map(crate::turns::Turn::value)
                .collect::<Vec<_>>()));
        }
        let minutes = match metric {
            "five" => 300,
            "week" => 10080,
            _ => return Err("Unknown history metric".into()),
        };
        let Some(scope) = scope else {
            return Ok(json!({"fits":[],"points":[],"accountVerified":false}));
        };
        let mut q=c.prepare("SELECT fit,sol FROM chart_daily WHERE minutes=?1 AND scope=?2 ORDER BY at,plan,limit_id").map_err(|e|e.to_string())?;
        let rows = q
            .query_map(params![minutes, scope], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
            })
            .map_err(|e| e.to_string())?;
        let mut fits = Vec::new();
        let mut sol_fits = Vec::new();
        for row in rows {
            let (data, sol) = row.map_err(|e| e.to_string())?;
            if let Ok(v) = serde_json::from_str::<Value>(&data) {
                fits.push(v);
            }
            if let Some(sol) = sol.and_then(|data| serde_json::from_str::<Value>(&data).ok()) {
                sol_fits.push(sol);
            }
        }
        let mut q=c.prepare("WITH limits AS (
            SELECT MIN(at) first, MAX(at) last, MIN(printf('%020.9f:%020d',percent,at)) low,
                   MAX(printf('%020.9f:%020d',percent,at)) high
            FROM account_points WHERE minutes=?1 AND scope=?2 GROUP BY at/3600,plan,limit_id
          ), times AS (
            SELECT first at FROM limits UNION SELECT last FROM limits
            UNION SELECT CAST(substr(low,22) AS INTEGER) FROM limits
            UNION SELECT CAST(substr(high,22) AS INTEGER) FROM limits
          ) SELECT p.at,p.reset,p.percent,p.plan,p.limit_id,p.epoch
          FROM times t CROSS JOIN account_points p INDEXED BY chart_source_points
          ON p.at=t.at AND p.minutes=?1 AND p.scope=?2 ORDER BY p.at").map_err(|e|e.to_string())?;
        let rows=q.query_map(params![minutes,scope],|r|Ok(json!({"at":r.get::<_,i64>(0)?,"reset":r.get::<_,i64>(1)?,"percent":r.get::<_,f64>(2)?,"plan":r.get::<_,String>(3)?,"limitId":r.get::<_,String>(4)?,"epoch":r.get::<_,i64>(5)?}))).map_err(|e|e.to_string())?;
        let points = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let preparing = c
            .query_row(
                "SELECT 1 FROM chart_accounts WHERE scope=?1",
                [scope],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .is_none();
        Ok(json!({"fits":fits,"points":points,"solFits":sol_fits,"preparing":preparing}))
    }
    pub fn update_blocking(&mut self, quota: &Value) -> Value {
        self.update(quota);
        if self.scanning {
            if let Ok(v) = self.incoming.recv_timeout(Duration::from_secs(120)) {
                self.accept(v);
            }
        }
        self.update(quota)
    }
    pub fn diagnostics(&self, quota: &Value) -> Value {
        let estimates = self.display(quota);
        json!({"samples":self.latest.as_ref().map_or(0, |scan| scan.samples),"points":self.latest.as_ref().map_or(0, |scan| scan.points),"unreadable":self.latest.as_ref().map_or(0, |scan| scan.unreadable),"error":self.error,"chartError":self.latest.as_ref().and_then(|scan| scan.chart_error.as_ref()),"primary":estimates["primary"],"secondary":estimates["secondary"]})
    }
    fn display(&self, quota: &Value) -> Value {
        let Some(scan) = &self.latest else {
            return Value::Null;
        };
        let current = &quota["value"];
        let previous = &scan.quota["value"];
        if ["account_key", "limit_id", "plan_type"]
            .iter()
            .any(|key| current[*key] != previous[*key])
        {
            return Value::Null;
        }
        let mut display = json!({});
        for key in ["primary", "secondary"] {
            let window = &current[key];
            let Some(percent) = window["used_percent"]
                .as_f64()
                .filter(|p| (0. ..=100.).contains(p))
            else {
                continue;
            };
            let Some(previous_key) = ["primary", "secondary"]
                .into_iter()
                .find(|old| previous[*old]["window_minutes"] == window["window_minutes"])
            else {
                continue;
            };
            let mut estimate = scan.estimates[previous_key].clone();
            if !estimate.is_object() {
                continue;
            }
            for (capacity, used) in [
                ("capacity", "used"),
                ("rawCapacity", "rawUsed"),
                ("apiUsdCapacity", "apiUsdUsed"),
            ] {
                if let Some(value) = estimate[capacity].as_f64() {
                    estimate[used] = json!(value * percent / 100.);
                }
                if let Some(value) = estimate["solEquivalent"][capacity].as_f64() {
                    estimate["solEquivalent"][used] = json!(value * percent / 100.);
                }
            }
            estimate["percent"] = json!(percent);
            if previous[previous_key]["resets_at"] != window["resets_at"] {
                estimate["localTokens"] = Value::Null;
            }
            display[key] = estimate;
        }
        display
    }
    pub fn update(&mut self, quota: &Value) -> Value {
        let account_changed =
            self.account_scope.as_deref() != quota["value"]["account_key"].as_str();
        if account_changed {
            self.last_scan = 0;
        }
        self.account_scope = quota["value"]["account_key"].as_str().map(str::to_owned);
        let observation = quota["at"]
            .as_i64()
            .map(|at| (at, self.account_scope.clone()));
        if observation.is_some() && observation != self.observed_snapshot {
            self.observed_snapshot = observation;
            let _ = self.jobs.send(Job::Observe(quota.clone()));
        }
        let now = chrono::Utc::now().timestamp();
        if let Ok(v) = self.incoming.try_recv() {
            self.accept(v);
        }
        if (now - self.last_scan >= 10 || account_changed) && !self.scanning {
            self.last_scan = now;
            self.scanning = self.jobs.send(Job::Scan(quota.clone())).is_ok();
        }
        self.display(quota)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chart_cache_imports_once_then_upserts_only_the_current_day() {
        let directory = std::env::temp_dir().join(format!(
            "qufu-chart-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let store = Store::open(&directory.join("quota-learning.sqlite3")).unwrap();
        let db = &store.connection;
        let observations = Observations {
            samples: vec![],
            points: vec![],
            unreadable: 0,
            estimates: Value::Null,
        };
        for at in [10, 20, 90000] {
            let raw = json!({"windowMinutes":10080,"reset":604800,"percent":15});
            db.execute(
                "INSERT INTO account_calibrations VALUES(?1,10080,'pro','codex',?2,'a')",
                params![at, raw.to_string()],
            )
            .unwrap();
        }
        rebuild_chart_cache(db, "a", &observations).unwrap();
        let started = Estimator::read_history(&directory, Some("a"), "week", None).unwrap();
        assert_eq!(started["fits"].as_array().unwrap().len(), 2);
        assert_eq!(started["fits"][0]["at"], 20);
        for (at, percent) in [(21, 20.), (22, 1.), (23, 80.), (24, 10.)] {
            db.execute(
                "INSERT INTO account_points VALUES(?1,10080,604800,?2,'pro','codex','a',1)",
                params![at, percent],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO account_calibrations VALUES(180000,10080,'pro','codex','{}','a')",
            [],
        )
        .unwrap();
        rebuild_chart_cache(db, "a", &observations).unwrap();
        let current = json!({"at":90010,"plan":"pro","limitId":"codex","percent":60});
        let sol = json!({"at":90010,"apiUsdCapacity":250.,"reliability":"unstable"});
        store_chart_fit(db, "a", 10080, &current, Some(&sol)).unwrap();
        let changed = Estimator::read_history(&directory, Some("a"), "week", None).unwrap();
        assert_eq!(changed["fits"].as_array().unwrap().len(), 2);
        assert_eq!(changed["fits"][0], started["fits"][0]);
        assert_eq!(changed["fits"][1]["at"], 90010);
        assert_eq!(changed["solFits"][1]["apiUsdCapacity"], 250.);
        assert_eq!(
            changed["points"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p["percent"].as_f64().unwrap())
                .collect::<Vec<_>>(),
            vec![20., 1., 80., 10.]
        );
        assert_eq!(
            Estimator::read_history(&directory, Some("b"), "week", None).unwrap()["fits"],
            json!([])
        );
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn unstable_weekly_fit_retains_only_the_provisional_dollar_projection() {
        let rows: Vec<_> = (0..24)
            .map(|i| {
                let cohort = i / 6;
                let at = (cohort + 1) * 10000 + i * 100;
                Interval {
                    at,
                    start: at - 60,
                    reset: (cohort + 2) * 10000,
                    x: [300., 100., 50.],
                    groups: BTreeMap::from([(
                        "gpt-6.2-sol|standard|medium".into(),
                        [300., 100., 50.],
                    )]),
                    percent: if cohort % 2 == 0 { 3. } else { 30. },
                    weight: 1.,
                }
            })
            .collect();
        let fit = sol_fit(&rows, rows.len(), 50000, 60., SolBasis::Review54);
        assert_eq!(fit["reliability"], "unstable");
        assert!(fit["capacity"].is_null());
        assert_eq!(fit["usdProvisional"], true);
        let capacity = fit["apiUsdCapacity"].as_f64().unwrap();
        assert!(capacity > 0.);
        assert!((fit["apiUsdUsed"].as_f64().unwrap() / capacity - 0.6).abs() < 1e-9);
    }

    #[test]
    fn sol_basis_excludes_partial_intervals_and_replays_without_future_evidence() {
        let point = |at, groups: BTreeMap<String, [f64; 3]>| Interval {
            at,
            start: at - 60,
            reset: 600,
            x: [100.; 3],
            groups,
            percent: 3.,
            weight: 1.,
        };
        let standard = |model: &str| format!("{model}|standard|medium");
        let rows = vec![
            point(100, BTreeMap::from([(standard("gpt-6.1-sol"), [100.; 3])])),
            point(
                200,
                BTreeMap::from([
                    (standard("gpt-6.1-sol"), [100.; 3]),
                    (standard("codex-auto-review"), [10.; 3]),
                ]),
            ),
            point(300, BTreeMap::from([(standard("gpt-6-astra"), [100.; 3])])),
        ];
        let (normalized, observed) = sol_intervals(rows.clone(), SolBasis::Strict);
        let (proxy, _) = sol_intervals(rows, SolBasis::Review54);
        assert_eq!(proxy.len(), 3);
        assert_eq!(proxy[1].x, [112.5, 125., 115.]);
        let audited = sol_fit(&proxy, observed, 350, 9., SolBasis::Review54);
        assert_eq!(audited["method"], "fixed-price-scalar");
        assert_eq!(audited["reviewProxy"], "gpt-5.4");
        assert_eq!(audited["proxyIntervals"], 1);
        assert_eq!(audited["intervals"], 3);
        assert_eq!(audited["reliability"], "learning");
        assert_eq!(audited["weights"][0], audited["weights"][1]);
        assert_eq!(audited["weights"][1], audited["weights"][2]);
        let mix = proxy.iter().fold([0.; 3], |mut sum, r| {
            for j in 0..3 {
                sum[j] += r.x[j];
            }
            sum
        });
        let expected_usd = audited["capacity"].as_f64().unwrap()
            * crate::pricing::quota_short_usd(
                crate::pricing::QUOTA_REFERENCE_MODEL,
                "standard",
                mix,
            )
            .unwrap()
            / mix.iter().sum::<f64>();
        assert!((audited["apiUsdCapacity"].as_f64().unwrap() - expected_usd).abs() < 1e-10);
        assert!((audited["apiUsdUsed"].as_f64().unwrap() - expected_usd * 0.09).abs() < 1e-10);
        assert_eq!(observed, 3);
        assert_eq!(normalized.len(), 2);
        assert_eq!(normalized[0].x, [100.; 3]);
        assert_eq!(normalized[1].x, [500., 1000., 500.]);
        let old = sol_fit(&normalized, 2, 250, 6., SolBasis::Strict);
        let old_without_future = sol_fit(&normalized[..1], 2, 250, 6., SolBasis::Strict);
        assert_eq!(old["apiUsdCapacity"], old_without_future["apiUsdCapacity"]);
        let new = sol_fit(&normalized, 3, 350, 9., SolBasis::Strict);
        assert_eq!(old["intervals"], 1);
        assert_eq!(old["observedIntervals"], 2);
        assert_eq!(old["reliability"], "learning");
        assert_eq!(new["intervals"], 2);
        assert_ne!(old["capacity"], new["capacity"]);
        assert_eq!(
            crate::pricing::sol_short_equivalent("gpt-6-luna", "standard", [100.; 3]),
            Some([5., 10., 5.])
        );
    }

    #[test]
    fn weekly_fit_accepts_gpt62_and_prices_mixed_ultrafast_periods() {
        let cutoff = 1_803_888_000;
        let scope = "account";
        let reset = cutoff + 86400;
        let make_point = |at, percent| Point {
            at,
            minutes: 10080,
            reset,
            percent,
            plan: Some("pro".into()),
            limit: "codex".into(),
            scope: scope.into(),
            epoch: 1,
        };
        let points = vec![make_point(cutoff - 45, 10.), make_point(cutoff + 40, 15.)];
        let make_sample = |at: i64, group: &str| Sample {
            id: at.to_string(),
            at,
            group: group.into(),
            x: [1_000_000.; 3],
        };
        let samples = vec![
            make_sample(cutoff - 3, "gpt-6.2-sol|standard|high"),
            make_sample(cutoff - 2, "gpt-6.2-astra|ultrafast|high"),
            make_sample(cutoff + 1, "gpt-6.2-astra|ultrafast|high"),
        ];
        let quota = json!({"at":cutoff+40,"value":{"account_key":scope,"plan_type":"pro","limit_id":"codex","secondary":{"used_percent":15.,"window_minutes":10080,"resets_at":reset}}});
        let estimate = account_display_estimate(&samples, &points, &quota, "secondary");
        let weekly = &estimate["solEquivalent"];
        assert_eq!(weekly["intervals"], 1);
        assert!((weekly["capacity"].as_f64().unwrap() - 2_220_000_000.).abs() < 1e-5);
        let observed_usd = 12.10 * (1. + 4. * 3. + 4. * 6.);
        assert!((weekly["apiUsdCapacity"].as_f64().unwrap() - observed_usd * 20.).abs() < 1e-8);
        assert!((weekly["apiUsdUsed"].as_f64().unwrap() - observed_usd * 3.).abs() < 1e-8);
    }

    #[test]
    fn raw_capacity_respects_mix_without_changing_reference_capacity() {
        let weights = [0.2, 0.02, 1.0];
        let reference = 100. * 100_000. / weights[0];
        assert_eq!(reference, 50_000_000.);
        assert_eq!(
            projected_raw_capacity(&weights, &[100., 0., 0.]),
            Some(reference)
        );
        let mixed = projected_raw_capacity(&weights, &[2., 97., 1.]).unwrap();
        let expected = 100. * 100_000. * 100. / (0.2 * 2. + 0.02 * 97. + 1.0);
        assert!((mixed - expected).abs() < 1e-7);
        assert!(mixed > reference);
        assert_eq!(projected_raw_capacity(&weights, &[0.; 3]), None);
        assert_eq!(projected_raw_capacity(&[0.; 3], &[1., 1., 1.]), None);
    }

    fn fixture(minutes: i64, multiplier: f64) -> (Vec<Sample>, Vec<Point>, Value, i64) {
        let mut samples = Vec::new();
        let mut points = Vec::new();
        let mut last_at = 0;
        let mut window = Value::Null;
        for w in 0..7 {
            let start = 1_700_000_000 + w * minutes * 60;
            let reset = start + minutes * 60;
            let mut percent = 0.;
            points.push(Point {
                scope: String::new(),
                epoch: 0,
                at: start + 1,
                minutes,
                reset,
                percent,
                plan: Some("pro".into()),
                limit: "codex".into(),
            });
            for j in 0..6 {
                let i = w * 6 + j;
                let at = start + 60 + (j + 1) * 600;
                let x = [
                    (10_000 + (i % 3) * 7_000) as f64 * multiplier,
                    (30_000 + (i * 3 % 7) * 5_000) as f64 * multiplier,
                    (10_000 + (i * 5 % 4) * 4_000) as f64 * multiplier,
                ];
                let coefficients = [
                    0.00004 / multiplier,
                    0.000004 / multiplier,
                    0.0002 / multiplier,
                ];
                percent += dot(&coefficients, &x);
                samples.push(Sample {
                    id: format!("response:{minutes}:{i}"),
                    at,
                    group: "unknown-model|standard".into(),
                    x,
                });
                points.push(Point {
                    scope: String::new(),
                    epoch: 0,
                    at,
                    minutes,
                    reset,
                    percent,
                    plan: Some("pro".into()),
                    limit: "codex".into(),
                });
                last_at = at;
            }
            window = json!({"window_minutes":minutes,"resets_at":reset,"used_percent":percent});
        }
        (samples, points, window, last_at)
    }
    #[test]
    fn observed_account_transitions_are_queued_during_slow_scans() {
        let (jobs, requests) = mpsc::channel();
        let (_outputs, incoming) = mpsc::channel();
        let mut estimator = Estimator {
            directory: PathBuf::new(),
            account_scope: None,
            observed_snapshot: None,
            jobs,
            incoming,
            scanning: true,
            last_scan: 0,
            latest: None,
            error: None,
        };
        for (at, scope) in [(1, Some("a")), (31, Some("b")), (61, None), (91, Some("a"))] {
            estimator.update(&json!({"at":at,"stale":false,"value":{"account_key":scope}}));
        }
        let scopes: Vec<_> = requests
            .try_iter()
            .map(|job| match job {
                Job::Observe(q) => q["value"]["account_key"].clone(),
                Job::Scan(_) => panic!("busy scan must not duplicate"),
            })
            .collect();
        assert_eq!(
            scopes,
            vec![json!("a"), json!("b"), Value::Null, json!("a")]
        );
    }
    #[test]
    fn unknown_account_observation_breaks_an_existing_account_epoch() {
        let path = std::env::temp_dir().join(format!(
            "qufu-unknown-{}.sqlite3",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let store = Store::open(&path).unwrap();
        let q = |at, scope: Value| json!({"at":at,"stale":false,"value":{"account_key":scope,"primary":{"window_minutes":10080,"resets_at":604800,"used_percent":5.}}});
        store.observe_account(&q(1, json!("a"))).unwrap();
        store.observe_account(&q(31, Value::Null)).unwrap();
        store.observe_account(&q(61, json!("a"))).unwrap();
        let epochs: Vec<i64> = store
            .connection
            .prepare("SELECT epoch FROM account_points WHERE scope='a' ORDER BY at")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(epochs, vec![1, 61]);
        drop(store);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn account_switches_gaps_and_unknown_history_never_cross_train() {
        let path = std::env::temp_dir().join(format!(
            "qufu-accounts-{}.sqlite3",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let store = Store::open(&path).unwrap();
        let sample = |id: &str, at| Sample {
            id: id.into(),
            at,
            group: "model|standard".into(),
            x: [10000., 20000., 10000.],
        };
        let samples = vec![
            sample("a1", 50),
            sample("b1", 110),
            sample("a2", 170),
            sample("gap", 300),
        ];
        let quota = |account: &str, at, percent| json!({"at":at,"stale":false,"value":{"account_key":account,"plan_type":"plus","limit_id":"codex","primary":{"window_minutes":10080,"resets_at":604800,"used_percent":percent}}});
        for (a, t, p) in [
            ("a", 1, 0.),
            ("a", 61, 5.),
            ("b", 91, 0.),
            ("b", 121, 10.),
            ("a", 151, 10.),
            ("a", 181, 15.),
            ("a", 400, 25.),
        ] {
            store.point(t, &quota(a, t, p)["value"]).unwrap();
        }
        store.point(30,&json!({"plan_type":"plus","limit_id":"codex","primary":{"window_minutes":10080,"resets_at":604800,"used_percent":90}})).unwrap();
        let data = store.load(0).unwrap();
        let ea = account_estimate(&samples, &data.points, &quota("a", 400, 25.), "primary");
        assert_eq!(ea["intervals"], 2, "{ea}");
        assert_eq!(ea["localTokens"], 80000.);
        assert!((ea["capacity"].as_f64().unwrap() - 800000.).abs() < 1.);
        let eb = account_estimate(&samples, &data.points, &quota("b", 400, 10.), "primary");
        assert_eq!(eb["intervals"], 1, "{eb}");
        assert_eq!(eb["localTokens"], 40000.);
        assert!((eb["capacity"].as_f64().unwrap() - 400000.).abs() < 1.);
        let mut missing = quota("a", 400, 25.);
        missing["value"]["account_key"] = Value::Null;
        assert!(account_estimate(&samples, &data.points, &missing, "primary").is_null());
        assert!(account_estimate(
            &samples,
            &data.points,
            &quota("new-account", 400, 25.),
            "primary"
        )["capacity"]
            .is_null());
        store
            .save_calibration(
                &Observations {
                    samples,
                    points: data.points,
                    unreadable: 0,
                    estimates: Value::Null,
                },
                &quota("a", 400, 25.),
            )
            .unwrap();
        drop(store);
        let reopened = Store::open(&path).unwrap();
        let saved: String = reopened
            .connection
            .query_row(
                "SELECT data FROM account_calibrations WHERE scope='a'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&saved).unwrap()["intervals"],
            2
        );
        assert_eq!(
            reopened
                .connection
                .query_row("SELECT COUNT(*) FROM quota_points", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn independent_weekly_fit_and_legacy_history_survive_restart() {
        let path = std::env::temp_dir().join(format!(
            "qufu-independent-{}.sqlite3",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let (samples, points, window, at) = fixture(10080, 4.);
        let data = Observations {
            samples,
            points,
            unreadable: 0,
            estimates: Value::Null,
        };
        let store = Store::open(&path).unwrap();
        let legacy = json!({"capacity":1000000.,"weeklyRatio":0.15});
        store
            .connection
            .execute(
                "INSERT INTO calibration_history VALUES(?1,10080,'pro','codex',?2)",
                params![at - 1, legacy.to_string()],
            )
            .unwrap();
        store.save_calibration(&data,&json!({"at":at,"stale":false,"value":{"plan_type":"pro","limit_id":"codex","secondary":window}})).unwrap();
        let count: i64 = store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM observation_intervals WHERE minutes=10080",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(count > 0);
        let count: i64 = store
            .connection
            .query_row(
                "SELECT COUNT(*) FROM observation_intervals WHERE minutes=300",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        drop(store);
        let reopened = Store::open(&path).unwrap();
        let saved: String = reopened
            .connection
            .query_row(
                "SELECT data FROM calibration_history WHERE at=?1",
                [at],
                |r| r.get(0),
            )
            .unwrap();
        let saved: Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(saved["calibrationMode"], "independent-v1");
        assert_eq!(saved["reliability"], "validated");
        let prior: String = reopened
            .connection
            .query_row(
                "SELECT data FROM calibration_history WHERE at=?1",
                [at - 1],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(serde_json::from_str::<Value>(&prior).unwrap(), legacy);
        drop(reopened);
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn weekly_calibration_is_independent_of_hourly_points() {
        let (samples, points, window, at) = fixture(10080, 4.);
        let weekly = estimate(&samples, &points, &window, Some("pro"), at);
        assert_eq!(weekly["reliability"], "validated", "{weekly}");
        assert!(weekly["capacity"].as_f64().unwrap() > 0.);
        for (j, expected) in [0.00001, 0.000001, 0.00005].into_iter().enumerate() {
            assert!(
                (weekly["weights"][j].as_f64().unwrap() / expected - 1.).abs() < 0.2,
                "{weekly}"
            );
        }
        let mut mixed = points.clone();
        mixed.extend(points.iter().map(|p| Point {
            minutes: 300,
            reset: p.at + 18000,
            percent: 99.,
            limit: "different-hourly-group".into(),
            ..p.clone()
        }));
        let unchanged = estimate(&samples, &mixed, &window, Some("pro"), at);
        assert_eq!(weekly, unchanged);
        assert!(weekly.get("weeklyRatio").is_none());
    }
    #[test]
    fn initial_ratio_has_a_fixed_reference_and_missing_own_window_stays_unknown() {
        let samples = vec![Sample {
            id: "r".into(),
            at: 100,
            group: "no-api-rate|standard".into(),
            x: [10000., 20000., 10000.],
        }];
        let points = vec![
            Point {
                scope: String::new(),
                epoch: 0,
                at: 1,
                minutes: 300,
                reset: 18000,
                percent: 0.,
                plan: Some("pro".into()),
                limit: "codex".into(),
            },
            Point {
                scope: String::new(),
                epoch: 0,
                at: 100,
                minutes: 300,
                reset: 18000,
                percent: 5.,
                plan: Some("pro".into()),
                limit: "codex".into(),
            },
        ];
        let value = estimate(
            &samples,
            &points,
            &json!({"window_minutes":300,"resets_at":18000,"used_percent":5}),
            Some("pro"),
            100,
        );
        assert!((value["capacity"].as_f64().unwrap() - 800000.).abs() < 1e-6);
        assert_eq!(value["localTokens"], 40000.);
        assert_eq!(value["reliability"], "learning");
        assert_eq!(value["identifiable"], false);
        assert!(value["medianErrorPercent"].is_null());
        let no_hour = estimate(
            &samples,
            &[],
            &json!({"window_minutes":10080,"resets_at":604800,"used_percent":2}),
            Some("pro"),
            100,
        );
        assert!(no_hour["capacity"].is_null());
        assert_eq!(no_hour["localTokens"], 40000.);
    }
    #[test]
    fn each_window_recovers_its_own_weights_and_capacity() {
        for (minutes, multiplier) in [(300, 1.), (10080, 4.)] {
            let (samples, points, window, at) = fixture(minutes, multiplier);
            let value = estimate(&samples, &points, &window, Some("pro"), at);
            assert_eq!(value["method"], "robust-ridge-independent");
            assert_eq!(value["reliability"], "validated", "{value}");
            assert!(value["medianErrorPercent"].as_f64().unwrap() < 10.);
            for (j, truth) in [0.00004, 0.000004, 0.0002].into_iter().enumerate() {
                assert!(
                    (value["weights"][j].as_f64().unwrap() / (truth / multiplier) - 1.).abs() < 0.2,
                    "{value}"
                );
            }
            assert!(
                (value["capacity"].as_f64().unwrap()
                    - 100. / value["weights"][0].as_f64().unwrap())
                .abs()
                    < 1e-5
            );
        }
    }
    #[test]
    fn api_projection_uses_the_observed_mix_and_rejects_unknown_prices() {
        for minutes in [300, 10080] {
            let (mut samples, points, window, at) = fixture(minutes, 1.);
            for sample in &mut samples {
                sample.group = "gpt-6.1-sol|standard|high".into();
            }
            let value = estimate(&samples, &points, &window, Some("pro"), at);
            let reset = window["resets_at"].as_i64().unwrap();
            let local: Vec<_> = samples
                .iter()
                .filter(|s| s.at > reset - minutes * 60 && s.at <= at)
                .collect();
            let tokens = local.iter().map(|s| s.tokens()).sum::<f64>();
            let usd = local
                .iter()
                .map(|s| (s.x[0] * 2. + s.x[1] * 0.1 + s.x[2] * 10.) / 1_000_000.)
                .sum::<f64>();
            let expected = value["rawCapacity"].as_f64().unwrap() * usd / tokens;
            assert!((value["apiUsdCapacity"].as_f64().unwrap() - expected).abs() < 1e-7);
            assert!(
                (value["apiUsdUsed"].as_f64().unwrap()
                    - expected * window["used_percent"].as_f64().unwrap() / 100.)
                    .abs()
                    < 1e-7
            );
            samples.last_mut().unwrap().group = "unpriced-model|standard|high".into();
            let unknown = estimate(&samples, &points, &window, Some("pro"), at);
            assert!(unknown["apiUsdCapacity"].is_null());
            assert!(unknown["rawCapacity"].as_f64().is_some());
        }
    }
    #[test]
    fn hourly_calibration_is_independent_of_weekly_points() {
        let (samples, mut points, window, at) = fixture(300, 1.);
        let expected = estimate(&samples, &points, &window, Some("pro"), at);
        points.extend(points.clone().iter().map(|p| Point {
            minutes: 10080,
            reset: p.at + 604800,
            percent: 99.,
            limit: "weekly-only-group".into(),
            ..p.clone()
        }));
        assert_eq!(
            expected,
            estimate(&samples, &points, &window, Some("pro"), at)
        );
    }
    #[test]
    fn collinear_observations_cannot_claim_three_identified_coefficients() {
        let (mut samples, points, window, at) = fixture(300, 1.);
        for s in &mut samples {
            s.x = [10000., 20000., 1000.];
        }
        let estimate = estimate(&samples, &points, &window, Some("pro"), at);
        assert_eq!(estimate["identifiable"], false);
        assert_ne!(estimate["reliability"], "validated");
        assert!(estimate.get("weeklyRatio").is_none());
    }
    #[test]
    fn an_intermediate_drop_invalidates_an_accumulating_cohort() {
        for (minimum, levels) in [
            (3., [20., 22., 21., 23., 24.]),
            (10., [20., 29., 24., 30., 34.]),
        ] {
            let points: Vec<_> = levels
                .into_iter()
                .enumerate()
                .map(|(i, percent)| Point {
                    scope: String::new(),
                    epoch: 0,
                    at: 1 + i as i64 * 30,
                    minutes: 300,
                    reset: 18000,
                    percent,
                    plan: Some("pro".into()),
                    limit: "codex".into(),
                })
                .collect();
            let samples: Vec<_> = (1..5)
                .map(|i| Sample {
                    id: format!("r{i}"),
                    at: 1 + i * 30,
                    group: "model".into(),
                    x: [1000., 0., 0.],
                })
                .collect();
            let rows = intervals_with_threshold(&samples, &points, 300, Some("pro"), minimum);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].start, 61);
            assert_eq!(rows[0].at, 121);
            assert_eq!(rows[0].percent, minimum);
            assert_eq!(rows[0].x[0], 2000.);
        }
    }
    #[test]
    fn future_observations_cannot_change_a_historical_estimate() {
        let (mut samples, mut points, window, at) = fixture(300, 1.);
        let before = estimate(&samples, &points, &window, Some("pro"), at);
        samples.push(Sample {
            id: "future".into(),
            at: at + 100,
            group: "new-model|fast|high".into(),
            x: [10000000., 10000000., 10000000.],
        });
        points.push(Point {
            scope: String::new(),
            epoch: 0,
            at: at + 100,
            minutes: 300,
            reset: at + 18000,
            percent: 99.,
            plan: Some("pro".into()),
            limit: "new-group".into(),
        });
        assert_eq!(
            estimate(&samples, &points, &window, Some("pro"), at),
            before
        );
    }
    #[test]
    fn resets_plan_changes_missing_intervals_and_expiring_usage_do_not_train_as_spend() {
        for minutes in [300, 10080] {
            let (s, mut p, w, at) = fixture(minutes, 1.);
            let valid = intervals(&s, &p, minutes, Some("pro")).len();
            p[2].percent = 0.;
            assert!(intervals(&s, &p, minutes, Some("pro")).len() < valid);
            assert!(estimate(&s, &p, &w, Some("plus"), at)["capacity"].is_null());
            assert!(
                estimate(&s, &p, &w, Some("pro"), w["resets_at"].as_i64().unwrap())["capacity"]
                    .is_null()
            );
            assert!(estimate(&[], &p, &w, Some("pro"), at)["localTokens"].is_null());
            assert!(intervals(&[], &p, minutes, Some("pro")).is_empty());
            let mut bad = w.clone();
            bad["used_percent"] = json!(105);
            assert!(estimate(&s, &p, &bad, Some("pro"), at).is_null());
        }
    }
    #[test]
    fn one_outlier_and_a_new_unpriced_model_do_not_destroy_the_robust_fit() {
        let (mut s, mut p, w, at) = fixture(300, 1.);
        for point in p
            .iter_mut()
            .filter(|p| p.reset == p_reset(300, 3) && p.at >= 1_700_000_000 + 3 * 300 * 60 + 1260)
        {
            point.percent += 25.;
        }
        for sample in s.iter_mut().rev().take(3) {
            sample.group = "brand-new-unpriced|priority".into();
        }
        let e = estimate(&s, &p, &w, Some("pro"), at);
        assert!(e["capacity"].is_number(), "{e}");
        assert!(e["medianErrorPercent"].as_f64().unwrap() < 20., "{e}");
    }
    fn p_reset(minutes: i64, w: i64) -> i64 {
        1_700_000_000 + (w + 1) * minutes * 60
    }
    #[test]
    fn incompatible_external_usage_is_rejected_by_held_out_error() {
        let (s, mut p, w, at) = fixture(300, 1.);
        for point in &mut p {
            if point.reset > p_reset(300, 2) {
                point.percent *= 3.;
            }
        }
        let e = estimate(&s, &p, &w, Some("pro"), at);
        assert_eq!(e["reliability"], "unstable");
        assert!(e["capacity"].is_null());
        assert!(e["localTokens"].as_f64().unwrap() > 0.);
    }
    #[test]
    fn persistent_store_deduplicates_responses_and_retains_old_history() {
        let dir = std::env::temp_dir().join(format!(
            "qufu-regression-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = dir.join("learn.sqlite3");
        {
            let store = Store::open(&path).unwrap();
            for thread in ["main", "child", "copied"] {
                store.connection.execute("INSERT OR IGNORE INTO usage VALUES('response:shared',?1,100,'no-price','standard',10000,20000,10000)",[thread]).unwrap();
            }
            let q = json!({"plan_type":"pro","primary":{"window_minutes":300,"resets_at":18000,"used_percent":5}});
            store.point(100, &q).unwrap();
            store.point(100, &q).unwrap();
        }
        let store = Store::open(&path).unwrap();
        let data = store.load(0).unwrap();
        assert_eq!(data.samples.len(), 1);
        assert_eq!(data.samples[0].tokens(), 40_000.);
        assert_eq!(data.points.len(), 1);
        assert_eq!(data.samples[0].at, 100);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn scanner_restart_resumes_persisted_history_and_only_adds_new_responses() {
        let dir = std::env::temp_dir().join(format!(
            "qufu-cursor-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let home = dir.join("codex");
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("rollout-root.jsonl");
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id TEXT PRIMARY KEY,name TEXT,title TEXT,cwd TEXT,rollout_path TEXT,source TEXT,archived INTEGER,tokens_used INTEGER,updated_at INTEGER);").unwrap();
        db.execute(
            "INSERT INTO threads VALUES('root','Example','Example','/example',?1,'cli',0,100,1)",
            [file.to_string_lossy()],
        )
        .unwrap();
        drop(db);
        let record = |id: &str, total: u64, raw: u64| {
            json!({"type":"token_usage_record","timestamp":"2020-01-01T00:00:01Z","payload":{"thread_id":"root","response_id":id,"usage":{"input_tokens":raw,"cached_input_tokens":0,"output_tokens":0},"thread_token_usage":{"input_tokens":total,"output_tokens":0}}}).to_string()
        };
        let header = json!({"type":"turn_context","payload":{"model":"no-api-price"}}).to_string();
        let first = format!("{header}\n{}\n", record("r1", 100, 100));
        std::fs::write(&file, &first).unwrap();
        let mut store = Store::open(&dir.join("learning.sqlite3")).unwrap();
        let mut a = data::Reader::new();
        a.home = home.clone();
        let data = store.collect(&mut a, &Value::Null).unwrap();
        assert_eq!(data.samples.len(), 1);
        assert!(data.samples[0].at < chrono::Utc::now().timestamp() - 14 * 86400);
        let mut b = data::Reader::new();
        b.home = home.clone();
        let data = store.collect(&mut b, &Value::Null).unwrap();
        assert_eq!(data.samples.len(), 1);
        assert!(b.cache["root"].seen.is_empty());
        std::fs::write(&file, format!("{first}{}\n", record("r2", 150, 50))).unwrap();
        let data = store.collect(&mut b, &Value::Null).unwrap();
        assert_eq!(data.samples.len(), 2);
        assert_eq!(data.samples.iter().map(Sample::tokens).sum::<f64>(), 150.);
        std::fs::write(
            &file,
            format!(
                "{}\n{}\n",
                json!({"type":"turn_context","payload":{"model":"different-unpriced-model"}}),
                record("r3", 20, 20)
            ),
        )
        .unwrap();
        let mut c = data::Reader::new();
        c.home = home;
        let data = store.collect(&mut c, &Value::Null).unwrap();
        assert_eq!(data.samples.len(), 3);
        assert!(c.cache["root"].seen.contains("r3"));
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn interleaved_resets_do_not_create_overlapping_training_intervals() {
        let samples: Vec<_> = (1..=4)
            .map(|i| Sample {
                id: format!("r{i}"),
                at: i * 100,
                group: "unknown|standard".into(),
                x: [40000., 0., 0.],
            })
            .collect();
        let points: Vec<_> = [
            (50, 18000, 0.),
            (150, 18100, 0.),
            (250, 18000, 5.),
            (350, 18100, 5.),
        ]
        .into_iter()
        .map(|(at, reset, percent)| Point {
            scope: String::new(),
            epoch: 0,
            at,
            reset,
            percent,
            minutes: 300,
            plan: Some("pro".into()),
            limit: "codex".into(),
        })
        .collect();
        assert!(intervals(&samples, &points, 300, Some("pro")).is_empty());
    }
    #[test]
    fn old_database_migrates_without_loss_and_backs_up_before_schema_changes() {
        let dir = std::env::temp_dir().join(format!(
            "qufu-migration-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("quota-learning.sqlite3");
        let c = Connection::open(&path).unwrap();
        c.execute_batch("CREATE TABLE usage(id TEXT PRIMARY KEY,thread TEXT NOT NULL,at INTEGER NOT NULL,model TEXT NOT NULL,tier TEXT NOT NULL,noncached REAL NOT NULL,cached REAL NOT NULL,output REAL NOT NULL);CREATE TABLE points(at INTEGER,minutes INTEGER,reset INTEGER,percent REAL,plan TEXT,PRIMARY KEY(at,minutes,reset,plan));INSERT INTO usage VALUES('legacy:a:100:40000','a',100,'model','standard',10000,20000,10000);INSERT INTO points VALUES(100,300,18000,5,'pro');").unwrap();
        drop(c);
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store
                .connection
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            4
        );
        let data = store.load(0).unwrap();
        assert_eq!(data.samples.len(), 1);
        assert_eq!(data.points.len(), 1);
        assert_eq!(data.samples[0].tokens(), 40000.);
        assert_eq!(
            store
                .connection
                .query_row("SELECT COUNT(*) FROM points", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert!(std::fs::read_dir(&dir).unwrap().any(|p| p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains("pre-v4")));
        let mut turn = crate::turns::Turn::default();
        turn.id = "t".into();
        turn.status = "completed".into();
        turn.usage = Some(data::Usage {
            input: 100,
            output: 20,
            total: 120,
            ..Default::default()
        });
        store
            .connection
            .execute(
                "INSERT INTO turn_measurements VALUES('a','t',?1,100)",
                [serde_json::to_string(&turn).unwrap()],
            )
            .unwrap();
        store.save_calibration(&data,&json!({"at":100,"stale":false,"value":{"plan_type":"pro","limit_id":"codex","primary":{"window_minutes":300,"resets_at":18000,"used_percent":5}}})).unwrap();
        drop(store);
        let estimator = Estimator::new(dir.clone());
        assert_eq!(
            estimator.history("turns", Some("a")).unwrap()[0]["rawTotal"],
            120
        );
        let history = estimator.history("five", None).unwrap();
        assert!(history["points"].as_array().unwrap().is_empty());
        assert_eq!(history["accountVerified"], false);
        let preserved = Store::open(&dir.join("quota-learning.sqlite3")).unwrap();
        assert_eq!(
            preserved
                .connection
                .query_row("SELECT percent FROM quota_points LIMIT 1", [], |r| r
                    .get::<_, f64>(0))
                .unwrap(),
            5.
        );
        assert_eq!(
            preserved
                .connection
                .query_row("SELECT COUNT(*) FROM calibration_history", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        drop(estimator);
    }
    #[test]
    fn capacity_changes_never_assert_backend_changes_and_control_relearning() {
        let original = json!({"capacity":1000000.,"identifiable":true,"weights":[0.0001,0.00001,0.0003],"weeklyRatio":0.15,"p90ErrorPercent":5.,"modelMix":{"gpt|standard":1.}});
        let mut next = original.clone();
        next["capacity"] = json!(1400000.);
        let change = capacity_change(&original, &next);
        assert_eq!(change["status"], "estimated_capacity_change");
        assert_eq!(change["backendChangeVerified"], false);
        next["weights"][1] = json!(0.00008);
        assert_eq!(
            capacity_change(&original, &next)["status"],
            "weights_relearned"
        );
        next = original.clone();
        next["calibrationMode"] = json!("independent-v1");
        assert_eq!(
            capacity_change(&original, &next)["status"],
            "calibration_changed"
        );
        next = original.clone();
        next["p90ErrorPercent"] = Value::Null;
        assert_eq!(capacity_change(&original, &next)["status"], "insufficient");
    }
    #[test]
    fn legacy_raw_overlay_requires_verified_equal_weights() {
        let original = json!({"method":"initial-ratio","weights":[0.000001,0.000001,0.000001],"capacity":100000000.,"reliability":"learning"});
        let mut valid = original.clone();
        legacy_raw_projection(&mut valid);
        assert_eq!(valid["rawCapacity"], 100000000.);
        assert_eq!(valid["rawCapacityBasis"], "equal-weight-legacy");
        assert_eq!(valid["reliability"], "learning");
        for field in ["method", "weights", "capacity"] {
            let mut invalid = original.clone();
            invalid[field] = Value::Null;
            legacy_raw_projection(&mut invalid);
            assert!(invalid["rawCapacity"].is_null());
        }
        let mut unequal = original;
        unequal["weights"][1] = json!(0.0000001);
        legacy_raw_projection(&mut unequal);
        assert!(unequal["rawCapacity"].is_null());
    }
    #[test]
    fn raw_mix_changes_do_not_become_reference_quota_changes() {
        let original = json!({"capacity":60000000.,"rawCapacity":367000000.,"rawMix":[0.04,0.95,0.01],"identifiable":true,"weights":[0.0000016667,0.0000001,0.000005],"calibrationMode":"independent-v1","p90ErrorPercent":5.,"modelMix":{"gpt|standard":1.}});
        let mut next = original.clone();
        next["rawCapacity"] = json!(284000000.);
        next["rawMix"] = json!([0.08, 0.90, 0.02]);
        let change = capacity_change(&original, &next);
        assert_eq!(change["status"], "within_model_error");
        assert_eq!(change["relativeChangePercent"], 0.);
        assert_eq!(change["rawChangeStatus"], "usage_mix_changed");
        assert_eq!(change["backendChangeVerified"], false);
    }
    #[test]
    fn validation_cannot_validate_new_regression_with_equal_weight_folds() {
        let (samples, points, _, _) = fixture(300, 1.);
        let rows = intervals(&samples, &points, 300, Some("pro"));
        let first_three: Vec<_> = rows
            .iter()
            .take_while(|r| {
                r.reset
                    <= points
                        .iter()
                        .map(|p| p.reset)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .nth(2)
                        .unwrap()
            })
            .cloned()
            .collect();
        assert!(fit(&first_three.iter().collect::<Vec<_>>()).regression);
        assert_eq!(validation(&first_three, true), (None, None, 0));
        assert!(validation(&rows, true).2 >= 8);
    }
    #[test]
    fn observed_mix_excludes_prior_plan_within_the_same_epoch() {
        let (samples, mut points, window, at) = fixture(300, 1.);
        for p in &mut points {
            p.scope = "account-a".into();
            p.epoch = 1;
        }
        let mut scoped = window.clone();
        scoped["_account_scope"] = json!("account-a");
        let baseline = estimate(&samples, &points, &scoped, Some("pro"), at);
        let reset = window["resets_at"].as_i64().unwrap();
        let current_first = points.iter().position(|p| p.reset == reset).unwrap();
        points[current_first].plan = Some("plus".into());
        points[current_first + 1].plan = Some("plus".into());
        let after = estimate(&samples, &points, &scoped, Some("pro"), at);
        assert!(after["localTokens"].as_f64().unwrap() < baseline["localTokens"].as_f64().unwrap());
        let expected: f64 = samples
            .iter()
            .filter(|s| s.at > points[current_first + 2].at && s.at <= at)
            .map(Sample::tokens)
            .sum();
        assert_eq!(after["localTokens"], expected);
    }
    #[test]
    fn supersession_matches_one_response_once_across_restart() {
        let dir = std::env::temp_dir().join(format!(
            "qufu-supersession-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let home = dir.join("codex");
        std::fs::create_dir_all(&home).unwrap();
        let file = home.join("rollout-root.jsonl");
        let db = Connection::open(home.join("state_5.sqlite")).unwrap();
        db.execute_batch("CREATE TABLE threads(id TEXT PRIMARY KEY,name TEXT,title TEXT,cwd TEXT,rollout_path TEXT,source TEXT,archived INTEGER,tokens_used INTEGER,updated_at INTEGER);").unwrap();
        db.execute(
            "INSERT INTO threads VALUES('root','example','example','/example',?1,'cli',0,100,1)",
            [file.to_string_lossy()],
        )
        .unwrap();
        drop(db);
        let at = data::timestamp(&json!("2026-10-27T12:00:00Z"));
        std::fs::write(&file,json!({"type":"token_usage_record","timestamp":"2026-10-27T12:00:00Z","payload":{"thread_id":"root","response_id":"one","turn_id":"task","usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":0},"thread_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":0},"turn_token_usage":{"input_tokens":100,"cached_input_tokens":0,"output_tokens":0}}}).to_string()).unwrap();
        let mut store = Store::open(&dir.join("quota-learning.sqlite3")).unwrap();
        for id in ["legacy:root:t:100", "legacy:root:t:200"] {
            store
                .connection
                .execute(
                    "INSERT INTO usage VALUES(?1,'root',?2,'model','standard',100,0,0)",
                    params![id, at],
                )
                .unwrap();
        }
        for _ in 0..2 {
            let mut reader = data::Reader::new();
            reader.home = home.clone();
            let data = store.collect(&mut reader, &Value::Null).unwrap();
            assert_eq!(data.samples.iter().map(Sample::tokens).sum::<f64>(), 200.);
        }
        assert_eq!(
            store
                .connection
                .query_row("SELECT COUNT(*) FROM usage", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            3
        );
        assert_eq!(
            store
                .connection
                .query_row("SELECT COUNT(*) FROM usage_superseded", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
        assert_eq!(
            store
                .connection
                .query_row("SELECT COUNT(*) FROM turn_measurements", [], |r| r
                    .get::<_, i64>(0))
                .unwrap(),
            1
        );
    }
}
