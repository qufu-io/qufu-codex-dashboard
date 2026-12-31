use super::{median, Point};
use crate::{data, pricing};
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

mod regression;
pub(super) const METHOD: &str = "observed-reset-period-v1";
const WEEK: i64 = 7 * 86400;

pub(super) fn current_period(
    calls: &[Call],
    points: &[Point],
    scope: &str,
    plan: &str,
    limit: &str,
    at: i64,
    reset: i64,
    percent: f64,
) -> Value {
    let mut result = json!({"method":METHOD,"basis":METHOD,"percent":percent,"reliability":"insufficient",
        "used":null,"capacity":null,"apiUsdUsed":null,"apiUsdCapacity":null,
        "intervals":0,"observedIntervals":0,"resets":1,"validationCount":0});
    if scope.is_empty()
        || plan.is_empty()
        || limit.is_empty()
        || !(0. ..=100.).contains(&percent)
        || reset <= at
        || reset.saturating_sub(at) > WEEK
    {
        return result;
    }
    let start = reset - WEEK;
    let lo = points.partition_point(|p| p.at < start - 90);
    let hi = points.partition_point(|p| p.at <= at);
    let mut previous: Option<&Point> = None;
    let mut dollars = 0.;
    let mut raw = 0.;
    let mut priced = 0usize;
    let mut unknown = 0usize;
    let mut gaps = 0usize;
    let mut last_matched = None;
    let mut boundary = start;
    let mut saw_start = false;
    for point in points[lo..hi]
        .iter()
        .filter(|p| p.minutes == 10080 && p.limit == limit && !p.scope.is_empty())
    {
        let prior = previous.replace(point);
        if point.at < start
            || point.scope != scope
            || point.plan.as_deref() != Some(plan)
            || point.reset.abs_diff(reset) > 90
        {
            continue;
        }
        let Some(old) = prior else {
            saw_start = point.percent == 0.;
            continue;
        };
        let same_account = old.scope == scope
            && old.plan.as_deref() == Some(plan)
            && old.epoch == point.epoch
            && point.epoch > 0;
        if !same_account || point.at <= old.at || point.at - old.at > 90 {
            gaps += 1;
            continue;
        }
        if old.at >= start
            && (old.reset.abs_diff(reset) > 90 || (old.percent > 0. && point.percent == 0.))
        {
            dollars = 0.;
            raw = 0.;
            priced = 0;
            unknown = 0;
            gaps = 0;
            last_matched = None;
            boundary = point.at;
            saw_start = true;
            continue;
        }
        if old.at < start || old.percent == 0. && old.at == start {
            saw_start = true;
        }
        let from = calls.partition_point(|call| call.at <= old.at || call.at < boundary);
        let until = calls.partition_point(|call| call.at <= point.at);
        for call in &calls[from..until] {
            if call.free_review {
                continue;
            }
            if let Some(cost) = call
                .event_usd
                .filter(|v| call.complete && v.is_finite() && *v >= 0.)
            {
                dollars += cost;
                raw += call.tokens;
                priced += 1;
            } else {
                unknown += 1;
            }
        }
        last_matched = Some(point.at);
    }
    result["intervals"] = json!(priced);
    result["observedIntervals"] = json!(priced + unknown);
    result["unpricedResponses"] = json!(unknown);
    result["observationGaps"] = json!(gaps);
    result["periodStart"] = json!(boundary);
    if priced > 0 {
        result["apiUsdUsed"] = json!(dollars);
        result["used"] = json!(raw);
    } else if saw_start && percent == 0. && unknown == 0 && gaps == 0 {
        result["apiUsdUsed"] = json!(0.);
        result["used"] = json!(0.);
    }
    if percent > 0. && dollars > 0. && last_matched == Some(at) {
        result["apiUsdCapacity"] = json!(100. * dollars / percent);
        result["capacity"] = json!(100. * raw / percent);
        result["reliability"] = json!(if gaps > 0 || !saw_start || unknown > 0 || percent < 5. {
            "unstable"
        } else {
            "limited"
        });
    }
    result
}

#[derive(Default, Debug)]
pub(super) struct Call {
    pub model: String,
    pub at: i64,
    pub tokens: f64,
    pub event_usd: Option<f64>,
    pub fixed_usd: Option<f64>,
    pub free_review: bool,
    pub complete: bool,
    pub proxy: bool,
}

#[derive(Debug)]
pub(super) struct Observation {
    astra_prior: bool,
    by_model: BTreeMap<String, f64>,
    start: i64,
    end: i64,
    reset: i64,
    delta: f64,
    end_percent: f64,
    event: f64,
    fixed: f64,
    raw: f64,
    responses: usize,
    proxy: usize,
    rejected: Option<&'static str>,
}

pub(super) fn observations(
    calls: &[Call],
    points: &[Point],
    scope: &str,
    plan: &str,
    limit: &str,
) -> Vec<Observation> {
    let mut result = Vec::new();
    let mut anchor: Option<&Point> = None;
    let mut previous: Option<&Point> = None;
    for point in points
        .iter()
        .filter(|p| p.minutes == 10080 && p.scope == scope && p.limit == limit)
    {
        let invalid = if point.plan.as_deref() != Some(plan) {
            Some("plan_change_or_unknown")
        } else if !(0. ..100.).contains(&point.percent) {
            Some("saturation_or_invalid_percent")
        } else if point.at >= point.reset || point.at < point.reset - WEEK {
            Some("outside_window")
        } else {
            None
        };
        let crossing = previous.and_then(|p| {
            if p.reset != point.reset {
                Some("reset_changed")
            } else if point.percent < p.percent {
                Some("replenishment")
            } else if point.at <= p.at
                || point.epoch == 0
                || p.epoch != point.epoch
                || point.at - p.at > 90
            {
                Some("account_or_observation_gap")
            } else {
                None
            }
        });
        if let (Some(p), Some(reason)) = (previous, invalid.or(crossing)) {
            result.push(Observation {
                astra_prior: false,
                by_model: BTreeMap::new(),
                start: p.at,
                end: point.at,
                reset: point.reset,
                delta: 0.,
                end_percent: point.percent,
                event: 0.,
                fixed: 0.,
                raw: 0.,
                responses: 0,
                proxy: 0,
                rejected: Some(reason),
            });
        }
        if invalid.is_some() {
            anchor = None;
            previous = None;
            continue;
        }
        let continuous = previous.is_some() && crossing.is_none();
        previous = Some(point);
        let Some(start) = anchor.filter(|_| continuous) else {
            anchor = Some(point);
            continue;
        };
        let delta = point.percent - start.percent;
        if delta < 5. {
            continue;
        }
        anchor = Some(point);
        let lo = calls.partition_point(|c| c.at <= start.at);
        let hi = calls.partition_point(|c| c.at <= point.at);
        let mut obs = Observation {
            astra_prior: matches!(
                plan,
                "plus"
                    | "pro"
                    | "prolite"
                    | "promax"
                    | "business"
                    | "business_standard"
                    | "business_premium"
            ),
            by_model: BTreeMap::new(),
            start: start.at,
            end: point.at,
            reset: point.reset,
            delta,
            end_percent: point.percent,
            event: 0.,
            fixed: 0.,
            raw: 0.,
            responses: hi - lo,
            proxy: 0,
            rejected: None,
        };
        for call in &calls[lo..hi] {
            if call.free_review {
                continue;
            }
            if !call.complete {
                obs.rejected = Some("unverified_role_model_price_or_usage");
                continue;
            }
            if let (Some(event), Some(fixed)) = (call.event_usd, call.fixed_usd) {
                obs.event += event;
                obs.fixed += fixed;
                *obs.by_model.entry(call.model.clone()).or_default() += fixed;
                obs.raw += call.tokens;
                obs.proxy += usize::from(call.proxy);
            } else {
                obs.rejected = Some("unpriced_response");
            }
        }
        if delta > 15. || point.at - start.at < 30 {
            obs.rejected = Some("abrupt_percentage_change")
        }
        if (obs.event <= 0. || obs.fixed <= 0.) && obs.rejected.is_none() {
            obs.rejected = Some("no_eligible_local_spend")
        }
        result.push(obs);
    }
    result
}

fn ratio(rows: &[&Observation], cost: impl Fn(&Observation) -> f64) -> f64 {
    let mut capacities = rows
        .iter()
        .map(|r| 100. * cost(r) / r.delta)
        .collect::<Vec<_>>();
    median(&mut capacities)
}

pub(super) fn fit(history: &[Observation], at: i64, current_reset: i64, percent: f64) -> Value {
    let all = &history[..history.partition_point(|r| r.end <= at)];
    let mut result = fit_period(all, at, current_reset, percent);
    let mut windows = vec![current_reset];
    let mut start = 0;
    for (index, row) in all.iter().enumerate().rev() {
        if row.delta <= 0. || windows.iter().any(|reset| reset.abs_diff(row.reset) <= 90) {
            continue;
        }
        if windows.len() == 3 {
            start = index + 1;
            break;
        }
        windows.push(row.reset);
    }
    while start < all.len()
        && all[start].delta <= 0.
        && !windows
            .iter()
            .any(|reset| reset.abs_diff(all[start].reset) <= 90)
    {
        start += 1;
    }
    let recent = if start == 0 {
        result.clone()
    } else {
        fit_period(&all[start..], at, current_reset, percent)
    };
    let mut diagnostics = json!({"windowCount":windows.len(),"resetTimes":windows});
    for key in [
        "reliability",
        "intervals",
        "observedIntervals",
        "matchedPercentagePointFraction",
        "validationCount",
        "validationCohorts",
        "medianErrorPercent",
        "p90ErrorPercent",
        "apiUsdCapacity",
        "apiUsdUsed",
        "rejections",
    ] {
        diagnostics[key] = recent[key].clone();
    }
    result["recentThreeWindows"] = diagnostics;
    result
}

fn fit_period(all: &[Observation], at: i64, current_reset: i64, percent: f64) -> Value {
    let accepted: Vec<_> = all.iter().filter(|r| r.rejected.is_none()).collect();
    let mut rejected = BTreeMap::new();
    for reason in all.iter().filter_map(|r| r.rejected) {
        *rejected.entry(reason).or_insert(0usize) += 1;
    }
    let resets: BTreeSet<_> = accepted.iter().map(|r| r.reset).collect();
    let mut result = json!({"basis":"per-model-fixed-usd-v4","method":"per-model-fixed-usd-v4","percent":percent,"used":null,"capacity":null,"apiUsdUsed":null,"apiUsdCapacity":null,"intervals":accepted.len(),"observedIntervals":all.len(),"resets":resets.len(),"reliability":"insufficient","validationCount":0,"rejections":rejected,"pricedProxyResponses":accepted.iter().map(|r|r.proxy).sum::<usize>(),"observedResponseCount":all.iter().map(|r|r.responses).sum::<usize>(),"tariffBasis":"response-time","reviewProxy":null});
    let mut errors = Vec::new();
    let mut tested_windows = 0;
    for reset in &resets {
        let test: Vec<_> = accepted
            .iter()
            .copied()
            .filter(|r| r.reset == *reset)
            .collect();
        let start = test.iter().map(|r| r.start).min().unwrap();
        let train: Vec<_> = accepted
            .iter()
            .copied()
            .filter(|r| r.reset.abs_diff(*reset) > 90 && r.end.saturating_add(30) < start)
            .collect();
        if train.len() < 3 {
            continue;
        }
        let model = regression::Model::train(&train);
        tested_windows += 1;
        for r in test {
            errors.push((model.predict(r) - r.delta).abs() / r.delta * 100.);
        }
    }
    let high_error = if errors.len() >= 4 {
        let typical = median(&mut errors);
        let p90 = errors[((errors.len() - 1) as f64 * 0.9).ceil() as usize];
        result["medianErrorPercent"] = json!(typical);
        result["p90ErrorPercent"] = json!(p90);
        typical > 35. || p90 > 100.
    } else {
        false
    };
    result["validationCount"] = json!(errors.len());
    result["validationCohorts"] = json!(tested_windows);
    result["observedIntervals"] = json!(all.iter().filter(|r| r.delta > 0.).count());
    result["excludedBoundaries"] = json!(all.iter().filter(|r| r.delta == 0.).count());
    result["deltaRoundingUncertaintyPp"] = json!(1.);
    let candidate_points: f64 = all.iter().map(|r| r.delta).sum();
    let matched_points: f64 = accepted.iter().map(|r| r.delta).sum();
    let coverage = (candidate_points > 0.).then(|| matched_points / candidate_points);
    result["matchedPercentagePointFraction"] = json!(coverage);
    let unstable = high_error || coverage.is_some_and(|v| v < 0.5);
    result["coverageBasis"]=json!("Complete local price/role evidence within continuous non-saturated same-plan, same-account, same-bucket and same-reset observations. Missing or off-device work cannot be ruled out.");
    let Some(last) = accepted.last() else {
        return result;
    };
    if accepted.len() < 3
        || last.end < at - WEEK
        || all.last().is_some_and(|r| r.rejected.is_some())
        || last.reset != current_reset
        || percent >= 100.
        || percent < last.end_percent
        || percent - last.end_percent >= 5.
    {
        return result;
    }
    let model = regression::Model::train(&accepted);
    let mix: Vec<_> = accepted
        .iter()
        .copied()
        .filter(|r| r.reset == current_reset)
        .collect();
    let predicted: f64 = mix.iter().map(|row| model.predict(row)).sum();
    if predicted <= 0. || !predicted.is_finite() {
        return result;
    }
    let capacity = 100. * mix.iter().map(|row| row.event).sum::<f64>() / predicted;
    let fixed = 100. * mix.iter().map(|row| row.fixed).sum::<f64>() / predicted;
    let raw = 100. * mix.iter().map(|row| row.raw).sum::<f64>() / predicted;
    result["modelFit"] = model.diagnostics(&mix);
    result["currentMixIntervals"] = json!(mix.len());
    result["previousMedianUsd"] = json!(ratio(&accepted, |row| row.event));
    let unstable = unstable || model.has_unvalidated_component(&mix);
    result["apiUsdCapacity"] = json!(capacity);
    result["apiUsdUsed"] = json!(capacity * percent / 100.);
    result["fixedApiUsdCapacity"] = json!(fixed);
    result["reliability"] = json!(if unstable {
        "unstable"
    } else if resets.len() < 3 || errors.len() < 8 {
        "learning"
    } else {
        "limited"
    });
    if !unstable {
        result["capacity"] = json!(raw);
        result["used"] = json!(raw * percent / 100.);
    }
    result["usdProvisional"] = json!(true);
    let mut values: Vec<_> = accepted.iter().map(|r| 100. * r.event / r.delta).collect();
    values.sort_by(f64::total_cmp);
    result["observedP10P90Usd"] = json!([
        values[(values.len() - 1) / 10],
        values[((values.len() - 1) as f64 * 0.9).ceil() as usize]
    ]);
    result
}

pub(super) fn migrate(db: &Connection) -> rusqlite::Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS usage_superseded_v2(id TEXT PRIMARY KEY,by_id TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS project_threads_v2(thread TEXT PRIMARY KEY,project_id TEXT,cwd TEXT,parent TEXT);
        CREATE TABLE IF NOT EXISTS project_paths_v2(thread TEXT NOT NULL,cwd TEXT NOT NULL,PRIMARY KEY(thread,cwd));
        CREATE TABLE IF NOT EXISTS project_roots_v2(thread TEXT NOT NULL,cwd TEXT NOT NULL,PRIMARY KEY(thread,cwd));
        CREATE TABLE IF NOT EXISTS response_quote_inputs_v2(id TEXT PRIMARY KEY,price_model TEXT NOT NULL,session_id TEXT);
        CREATE TABLE IF NOT EXISTS response_quote_generation_v2(key INTEGER PRIMARY KEY CHECK(key=1),generation TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS response_quote_history_v2(id TEXT NOT NULL,generation TEXT NOT NULL,event_usd REAL,fixed_usd REAL,complete INTEGER NOT NULL,event_tariff INTEGER NOT NULL,fixed_tariff TEXT NOT NULL,PRIMARY KEY(id,generation));
        CREATE TABLE IF NOT EXISTS response_evidence_v2(
            id TEXT PRIMARY KEY,thread TEXT NOT NULL,at INTEGER NOT NULL,turn_id TEXT,root_turn_id TEXT,
            requested_model TEXT,served_model TEXT,rerouted_model TEXT,model_source TEXT NOT NULL,role TEXT NOT NULL,
            tier TEXT NOT NULL,tier_source TEXT NOT NULL,effort TEXT,cache_ttl TEXT,usage_json TEXT NOT NULL,
            event_usd REAL,fixed_usd REAL,eligible INTEGER NOT NULL,complete INTEGER NOT NULL,
            event_tariff INTEGER NOT NULL,fixed_tariff TEXT NOT NULL, raw INTEGER NOT NULL,method TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS response_evidence_time ON response_evidence_v2(at);
        CREATE TABLE IF NOT EXISTS verified_guardians_v4(thread TEXT PRIMARY KEY);")
}

pub(super) fn recover_guardians(
    db: &Connection,
    threads: &[data::Thread],
) -> rusqlite::Result<bool> {
    let mut changed = false;
    let mut add = db.prepare_cached("INSERT OR IGNORE INTO verified_guardians_v4 VALUES(?1)")?;
    let mut revoke = db.prepare_cached("DELETE FROM verified_guardians_v4 WHERE thread=?1")?;
    for thread in threads {
        if thread.id.is_empty() {
            continue;
        }
        let source = serde_json::from_str(&thread.source).unwrap_or_else(|_| json!(&thread.source));
        match data::role_from_source(&source) {
            "safety_review" => changed |= add.execute([&thread.id])? > 0,
            "unknown" => (),
            _ => changed |= revoke.execute([&thread.id])? > 0,
        }
    }
    Ok(changed)
}

fn path_key(path: &str) -> String {
    if path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\") {
        path.replace('\\', "/").trim_end_matches('/').to_lowercase()
    } else {
        path.trim_end_matches('/').to_string()
    }
}

pub(super) fn record_project(
    db: &Connection,
    thread: &data::Thread,
    rollout: &data::Rollout,
) -> rusqlite::Result<()> {
    let cwd = rollout
        .project_cwd
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&thread.workspace);
    db.execute("INSERT INTO project_threads_v2 VALUES(?1,?2,?3,?4) ON CONFLICT(thread) DO UPDATE SET project_id=coalesce(excluded.project_id,project_threads_v2.project_id),cwd=coalesce(nullif(project_threads_v2.cwd,''),excluded.cwd),parent=coalesce(excluded.parent,project_threads_v2.parent) WHERE (excluded.project_id IS NOT NULL AND excluded.project_id IS NOT project_threads_v2.project_id) OR (excluded.parent IS NOT NULL AND excluded.parent IS NOT project_threads_v2.parent) OR (project_threads_v2.cwd='' AND excluded.cwd!='')",params![thread.id,thread.project_id,path_key(cwd),thread.parent])?;
    let mut stmt = db.prepare_cached("INSERT OR IGNORE INTO project_paths_v2 VALUES(?1,?2)")?;
    for path in rollout
        .cwd_history
        .iter()
        .map(String::as_str)
        .chain([cwd, thread.workspace.as_str()])
        .filter(|s| !s.is_empty())
    {
        stmt.execute(params![thread.id, path_key(path)])?;
    }
    for path in [cwd, thread.workspace.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
    {
        db.execute(
            "INSERT OR IGNORE INTO project_roots_v2 VALUES(?1,?2)",
            params![thread.id, path_key(path)],
        )?;
    }
    Ok(())
}

pub(super) fn record_call(
    db: &Connection,
    thread: &data::Thread,
    s: &data::UsageSample,
) -> rusqlite::Result<()> {
    if s.id.is_empty() || s.at <= 0 {
        return Ok(());
    }
    if let Some(legacy) = &s.supersedes_legacy {
        db.execute(
            "INSERT OR IGNORE INTO usage_superseded_v2 VALUES(?1,?2)",
            params![legacy, s.id],
        )?;
    }
    let event = pricing::response_quote(
        &s.model,
        &s.tier,
        &s.usage,
        s.at,
        pricing::TariffBasis::AtEvent,
    );
    let fixed = pricing::response_quote(
        &s.model,
        &s.tier,
        &s.usage,
        s.at,
        pricing::TariffBasis::Fixed,
    );
    let eligible = match s.role.as_str() {
        "safety_review" => 0,
        role if s.model.eq_ignore_ascii_case("codex-auto-review") && role != "user_review" => -1,
        "main" | "child" | "nested_child" | "user_review" => 1,
        _ => -1,
    };
    let complete = qualifies(
        &s.id,
        eligible,
        &s.usage,
        &s.model_source,
        &s.tier_source,
        &event,
        &fixed,
    );
    let raw = i64::try_from(s.usage.raw_total())
        .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
    let role = if s.role == "child" && s.agent_depth.is_some_and(|d| d > 1) {
        "nested_child"
    } else {
        s.role.as_str()
    };
    db.prepare_cached("INSERT OR IGNORE INTO response_quote_inputs_v2 VALUES(?1,?2,?3)")?
        .execute(params![s.id, s.model, s.session_id])?;
    let inserted=db.prepare_cached("INSERT OR IGNORE INTO response_evidence_v2 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23)")?.execute(params![s.id,thread.id,s.at,s.turn_id,s.root_turn_id,s.requested_model,s.served_model,s.rerouted_model,s.model_source,role,s.tier,s.tier_source,s.effort,s.cache_ttl,json!(s.usage).to_string(),event.usd,fixed.usd,eligible,complete,pricing::event_tariff_version(s.at),pricing::FIXED_TARIFF_VERSION,raw,METHOD])?;
    if inserted == 0 {
        let (owner,known_json,source,served,old_complete,old_role):(String,String,String,Option<String>,bool,String)=db.query_row("SELECT thread,usage_json,model_source,served_model,complete,role FROM response_evidence_v2 WHERE id=?1",[&s.id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
        let known: Option<data::Usage> = serde_json::from_str(&known_json).ok();
        let incompatible = owner != thread.id
            || known.as_ref().is_none_or(|u| {
                u.input != s.usage.input
                    || u.output != s.usage.output
                    || (!u.cache_missing && !s.usage.cache_missing && u.cache != s.usage.cache)
            })
            || served
                .as_ref()
                .zip(s.served_model.as_ref())
                .is_some_and(|(a, b)| a != b)
            || (old_role == "safety_review" && eligible == 1)
            || (eligible == 0 && !matches!(old_role.as_str(), "safety_review" | "unknown"));
        if incompatible {
            db.execute("UPDATE response_evidence_v2 SET eligible=-1,complete=0,model_source='conflict',role='unknown',event_usd=NULL,fixed_usd=NULL WHERE id=?1",[&s.id])?;
        } else if source != "conflict"
            && ((!old_complete && complete)
                || (s.served_model.is_some() && served.is_none() && complete)
                || (old_role == "unknown" && eligible == 0))
        {
            db.execute("UPDATE response_evidence_v2 SET requested_model=coalesce(?2,requested_model),served_model=coalesce(?3,served_model),model_source=?4,role=?5,tier=?6,tier_source=?7,usage_json=?8,event_usd=?9,fixed_usd=?10,eligible=?11,complete=?12,event_tariff=?13,fixed_tariff=?14 WHERE id=?1",params![s.id,s.requested_model,s.served_model,s.model_source,role,s.tier,s.tier_source,json!(s.usage).to_string(),event.usd,fixed.usd,eligible,complete,pricing::event_tariff_version(s.at),pricing::FIXED_TARIFF_VERSION])?;
            db.execute(
                "UPDATE response_quote_inputs_v2 SET price_model=?2 WHERE id=?1",
                params![s.id, s.model],
            )?;
        }
    }
    Ok(())
}

pub(super) fn refresh_prices(db: &Connection) -> rusqlite::Result<()> {
    use rusqlite::OptionalExtension;
    let generation = format!("{METHOD}:{}", pricing::tariff_generation());
    let previous: Option<String> = db
        .query_row(
            "SELECT generation FROM response_quote_generation_v2 WHERE key=1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if previous.as_ref() == Some(&generation) {
        return Ok(());
    }
    let tx = db.unchecked_transaction()?;
    let mut q=tx.prepare("SELECT e.id,p.price_model,e.tier,e.usage_json,e.at,e.eligible,e.model_source,e.tier_source,event_usd,fixed_usd,complete,event_tariff,fixed_tariff FROM response_evidence_v2 e JOIN response_quote_inputs_v2 p USING(id) WHERE e.model_source!='conflict'")?;
    let mut rows = q.query([])?;
    let mut changed = previous
        .as_ref()
        .is_some_and(|old| !old.starts_with(METHOD));
    while let Some(r) = rows.next()? {
        let (id, model, tier, at, eligible, source, tier_source): (
            String,
            String,
            String,
            i64,
            i64,
            String,
            String,
        ) = (
            r.get(0)?,
            r.get(1)?,
            r.get(2)?,
            r.get(4)?,
            r.get(5)?,
            r.get(6)?,
            r.get(7)?,
        );
        let Ok(usage) = serde_json::from_str::<data::Usage>(&r.get::<_, String>(3)?) else {
            continue;
        };
        let event =
            pricing::response_quote(&model, &tier, &usage, at, pricing::TariffBasis::AtEvent);
        let fixed = pricing::response_quote(&model, &tier, &usage, at, pricing::TariffBasis::Fixed);
        let complete = qualifies(&id, eligible, &usage, &source, &tier_source, &event, &fixed);
        let version = pricing::event_tariff_version(at);
        let old_event: Option<f64> = r.get(8)?;
        let old_fixed: Option<f64> = r.get(9)?;
        let old_complete: bool = r.get(10)?;
        let old_version: i64 = r.get(11)?;
        let old_basis: String = r.get(12)?;
        if (
            old_event,
            old_fixed,
            old_complete,
            old_version,
            old_basis.as_str(),
        ) == (
            event.usd,
            fixed.usd,
            complete,
            version,
            pricing::FIXED_TARIFF_VERSION,
        ) {
            continue;
        }
        tx.execute(
            "INSERT OR IGNORE INTO response_quote_history_v2 VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                id,
                previous.as_deref().unwrap_or("ingested"),
                old_event,
                old_fixed,
                old_complete,
                old_version,
                old_basis
            ],
        )?;
        tx.execute("UPDATE response_evidence_v2 SET event_usd=?2,fixed_usd=?3,complete=?4,event_tariff=?5,fixed_tariff=?6 WHERE id=?1",params![id,event.usd,fixed.usd,complete,version,pricing::FIXED_TARIFF_VERSION])?;
        changed = true;
    }
    drop(rows);
    drop(q);
    if changed {
        tx.execute("DELETE FROM chart_accounts_v5", [])?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO response_quote_generation_v2 VALUES(1,?1)",
        [generation],
    )?;
    tx.commit()
}

fn qualifies(
    id: &str,
    eligible: i64,
    usage: &data::Usage,
    source: &str,
    tier_source: &str,
    event: &pricing::Quote,
    fixed: &pricing::Quote,
) -> bool {
    id.starts_with("response:")
        && !id.starts_with("response:anonymous:")
        && eligible >= 0
        && !usage.cache_missing
        && usage.cache <= usage.input
        && matches!(tier_source, "response" | "record" | "turn")
        && matches!(source, "response" | "record" | "reroute")
        && !event.partial
        && !fixed.partial
        && event.usd.is_some()
        && fixed.usd.is_some()
}

pub(super) fn load_calls(db: &Connection) -> rusqlite::Result<Vec<Call>> {
    let mut q=db.prepare("SELECT e.at,e.raw,e.event_usd,e.fixed_usd,e.eligible=0,e.complete,e.model_source!='response',p.price_model,e.tier FROM response_evidence_v2 e LEFT JOIN response_quote_inputs_v2 p USING(id) WHERE NOT EXISTS(SELECT 1 FROM usage_superseded_v2 s WHERE s.id=e.id)
        UNION ALL SELECT at,noncached+cached+output,NULL,NULL,g.thread IS NOT NULL,0,1,NULL,NULL
        FROM usage u LEFT JOIN verified_guardians_v4 g ON g.thread=u.thread
          AND u.id GLOB 'response:?*' AND u.id NOT GLOB 'response:anonymous:*'
        WHERE NOT EXISTS(SELECT 1 FROM response_evidence_v2 e WHERE e.id=u.id) AND NOT EXISTS(SELECT 1 FROM usage_superseded_v2 s WHERE s.id=u.id) AND NOT EXISTS(SELECT 1 FROM usage_superseded s WHERE s.id=u.id) ORDER BY at")?;
    let rows = q.query_map([], |r| {
        Ok(Call {
            model: regression::group(
                r.get::<_, Option<String>>(7)?
                    .as_deref()
                    .unwrap_or_default(),
                r.get::<_, Option<String>>(8)?
                    .as_deref()
                    .unwrap_or_default(),
            ),
            at: r.get(0)?,
            tokens: r.get(1)?,
            event_usd: r.get(2)?,
            fixed_usd: r.get(3)?,
            free_review: r.get(4)?,
            complete: r.get(5)?,
            proxy: r.get(6)?,
        })
    })?;
    rows.collect()
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Totals {
    responses: usize,
    raw_tokens: f64,
    observed_eligible_api_usd: Option<f64>,
    selected_model_proxy_usd: Option<f64>,
    selected_model_proxy_responses: usize,
    fixed_basis_eligible_usd: Option<f64>,
    known_partial_or_proxy_usd: Option<f64>,
    verified_free_responses: usize,
    incomplete_responses: usize,
}

impl Totals {
    fn add(
        &mut self,
        raw: f64,
        eligible: i64,
        complete: bool,
        event: Option<f64>,
        fixed: Option<f64>,
        model_proxy: bool,
    ) {
        self.responses += 1;
        self.raw_tokens += raw;
        if eligible == 0 {
            self.verified_free_responses += 1;
            return;
        }
        if eligible == 1 && complete {
            if let Some(value) = event {
                *self.observed_eligible_api_usd.get_or_insert(0.) += value;
                if model_proxy {
                    *self.selected_model_proxy_usd.get_or_insert(0.) += value;
                    self.selected_model_proxy_responses += 1;
                }
            }
            if let Some(value) = fixed {
                *self.fixed_basis_eligible_usd.get_or_insert(0.) += value;
            }
        } else {
            self.incomplete_responses += 1;
            if let (1, Some(value)) = (eligible, event) {
                *self.known_partial_or_proxy_usd.get_or_insert(0.) += value;
            }
        }
    }
}

pub fn period_report(
    directory: &std::path::Path,
    scope: &str,
    from: i64,
    until: i64,
) -> Result<Value, String> {
    if scope.is_empty() || from <= 0 || until <= from {
        return Err("Expected an account and a nonempty half-open period".into());
    }
    let db = Connection::open_with_flags(
        directory.join("quota-learning.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|e| e.to_string())?;
    // A single read transaction pins the same database snapshot for identity, pricing and reset evidence.
    db.execute_batch("BEGIN").map_err(|e| e.to_string())?;
    summarize_period(&db, scope, from, until).map_err(|e| e.to_string())
}

fn project_keys(db: &Connection) -> rusqlite::Result<BTreeMap<String, String>> {
    let mut query=db.prepare("SELECT p.thread,p.project_id,p.cwd,r.cwd FROM project_threads_v2 p LEFT JOIN project_roots_v2 r ON r.thread=p.thread")?;
    let rows = query.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut by_thread = BTreeMap::new();
    let mut edges = BTreeMap::<String, BTreeSet<String>>::new();
    let mut ids = BTreeMap::<String, BTreeSet<String>>::new();
    for row in rows {
        let (thread, id, cwd, other) = row?;
        if let Some(path) = other.filter(|p| !p.is_empty() && !cwd.is_empty()) {
            edges.entry(cwd.clone()).or_default().insert(path.clone());
            edges.entry(path).or_default().insert(cwd.clone());
        }
        if let Some(pid) = &id {
            ids.entry(cwd.clone()).or_default().insert(pid.clone());
        }
        by_thread.insert(thread, (id, cwd));
    }
    let mut canonical = BTreeMap::new();
    for root in edges.keys() {
        if canonical.contains_key(root) {
            continue;
        }
        let mut work = vec![root];
        let mut paths = BTreeSet::new();
        let mut pids = BTreeSet::new();
        while let Some(path) = work.pop() {
            if paths.insert(path) {
                work.extend(edges[path].iter());
                if let Some(set) = ids.get(path) {
                    pids.extend(set.iter());
                }
            }
        }
        for path in &paths {
            let selected = if pids.len() == 1 {
                (*pids.first().unwrap()).clone()
            } else if pids.is_empty() {
                (*paths.first().unwrap()).clone()
            } else {
                (*path).clone()
            };
            canonical.insert((*path).clone(), selected);
        }
    }
    Ok(by_thread
        .into_iter()
        .map(|(thread, (id, cwd))| {
            let key = id
                .or_else(|| canonical.get(&cwd).cloned())
                .unwrap_or_else(|| {
                    if cwd.is_empty() {
                        format!("thread:{thread}")
                    } else {
                        cwd
                    }
                });
            (thread, key)
        })
        .collect())
}

pub(super) fn summarize_period(
    db: &Connection,
    scope: &str,
    from: i64,
    until: i64,
) -> rusqlite::Result<Value> {
    use rusqlite::OptionalExtension;
    let mut ticks_query=db.prepare("SELECT at,MIN(scope),MIN(epoch),COUNT(*) FROM account_ticks WHERE at BETWEEN ?1 AND ?2 GROUP BY at ORDER BY at")?;
    let ticks: Vec<(i64, String, i64, i64)> = ticks_query
        .query_map(
            params![from.saturating_sub(90), until.saturating_add(90)],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )?
        .collect::<Result<_, _>>()?;
    let project_map = project_keys(db)?;
    let has_events = db
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='quota_reset_events_v3'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    let banked_segments: Vec<(i64, i64)> = if has_events {
        let mut q=db.prepare("SELECT DISTINCT w.at,MIN(p.reset, COALESCE((SELECT MIN(next.at) FROM quota_reset_events_v3 next WHERE next.scope=w.scope AND next.limit_id=w.limit_id AND next.minutes=10080 AND next.kind IN ('replenished','scheduled') AND next.at>w.at),p.reset))
            FROM quota_reset_events_v3 w JOIN account_points p ON p.at=w.at AND p.scope=w.scope AND p.limit_id=w.limit_id AND p.plan=w.plan AND p.minutes=10080
            WHERE w.scope=?1 AND w.minutes=10080 AND w.kind='replenished' AND w.at>=?2 AND w.at<?3 AND EXISTS(SELECT 1 FROM quota_reset_events_v3 b WHERE b.scope=w.scope AND b.plan=w.plan AND b.limit_id=w.limit_id AND b.kind='banked_redeemed' AND b.at BETWEEN w.at-60 AND w.at+60 AND b.at<?3) ORDER BY w.at")?;
        let rows = q.query_map(params![scope, from.saturating_sub(WEEK), until], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?;
        rows.collect::<Result<_, _>>()?
    } else {
        vec![]
    };
    let mut banked_period = Totals::default();
    let mut q=db.prepare("SELECT e.at,e.raw,e.eligible,e.complete,e.event_usd,e.fixed_usd,e.role,e.thread,e.model_source!='response' FROM response_evidence_v2 e WHERE e.at>=?1 AND e.at<?2 AND NOT EXISTS(SELECT 1 FROM usage_superseded_v2 s WHERE s.id=e.id)
        UNION ALL SELECT u.at,u.noncached+u.cached+u.output,CASE WHEN g.thread IS NULL THEN -1 ELSE 0 END,0,NULL,NULL,
          CASE WHEN g.thread IS NULL THEN 'unknown' ELSE 'safety_review' END,u.thread,1
        FROM usage u LEFT JOIN verified_guardians_v4 g ON g.thread=u.thread
          AND u.id GLOB 'response:?*' AND u.id NOT GLOB 'response:anonymous:*'
        WHERE u.at>=?1 AND u.at<?2 AND NOT EXISTS(SELECT 1 FROM response_evidence_v2 e WHERE e.id=u.id) AND NOT EXISTS(SELECT 1 FROM usage_superseded s WHERE s.id=u.id) AND NOT EXISTS(SELECT 1 FROM usage_superseded_v2 s WHERE s.id=u.id) ORDER BY 1")?;
    let mut all = Totals::default();
    let mut projects = BTreeMap::<String, Totals>::new();
    let mut roles = BTreeMap::<String, usize>::new();
    let mut unattributed = 0;
    let mut other = 0;
    let mut records = q.query(params![from, until])?;
    while let Some(r) = records.next()? {
        let at: i64 = r.get(0)?;
        let right = ticks.partition_point(|t| t.0 < at);
        let after = ticks.get(right);
        let before = after
            .filter(|t| t.0 == at)
            .or_else(|| right.checked_sub(1).and_then(|i| ticks.get(i)));
        let Some((a, b)) = before.zip(after).filter(|(a, b)| {
            a.3 == 1 && b.3 == 1 && a.1 == b.1 && !a.1.is_empty() && a.2 == b.2 && b.0 - a.0 <= 90
        }) else {
            unattributed += 1;
            continue;
        };
        if a.1 != scope {
            other += 1;
            continue;
        }
        let _ = b;
        let (raw, eligible, complete, event, fixed) =
            (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?);
        all.add(raw, eligible, complete, event, fixed, r.get(8)?);
        if banked_segments
            .iter()
            .any(|(start, end)| *start <= at && at < *end)
        {
            banked_period.add(raw, eligible, complete, event, fixed, r.get(8)?);
        }
        let thread: String = r.get(7)?;
        let project = project_map
            .get(&thread)
            .cloned()
            .unwrap_or_else(|| format!("thread:{thread}"));
        projects
            .entry(project)
            .or_default()
            .add(raw, eligible, complete, event, fixed, r.get(8)?);
        *roles.entry(r.get(6)?).or_default() += 1;
    }
    let snapshot=db.query_row("SELECT sol FROM chart_daily_v5 WHERE minutes=10080 AND scope=?1 AND at>=?2 AND at<?3 AND sol IS NOT NULL ORDER BY at DESC LIMIT 1",params![scope,from,until],|r|r.get::<_,String>(0)).optional()?.and_then(|s|serde_json::from_str::<Value>(&s).ok());
    let cap = snapshot
        .as_ref()
        .filter(|v| v["at"].as_i64().is_some_and(|at| until - at <= WEEK))
        .and_then(|v| v["apiUsdCapacity"].as_f64());
    let reset_events = if has_events {
        let mut q=db.prepare("SELECT at,kind,minutes FROM quota_reset_events_v3 WHERE scope=?1 AND at>=?2 AND at<?3 ORDER BY at")?;
        let events=q.query_map(params![scope,from,until],|r|Ok(json!({"at":r.get::<_,i64>(0)?,"kind":r.get::<_,String>(1)?,"minutes":r.get::<_,i64>(2)?})))?;
        Some(events.collect::<Result<Vec<_>, _>>()?)
    } else {
        None
    };
    Ok(
        json!({"method":METHOD,"fromInclusive":from,"untilExclusive":until,"observedActiveAccount":all,"projects":projects,"roles":roles,"unattributedLocalResponses":unattributed,"otherAccountResponses":other,"weeklyProjectionAsOf":snapshot,"hypotheticalFullUseApiUsd":cap.map(|v|v*((until-from) as f64/WEEK as f64)),"hypotheticalAssumption":"Repeated full weeks at this observed mix; period duration uses requested UTC bounds","billingAmount":null,"promotionalApiUsd":null,"measuredAfterCorroboratedBankedRefresh":(!banked_segments.is_empty()).then_some(banked_period),"resetEvidence":reset_events,"attribution":"Bracketing verified account readings; cloud and concurrent off-device use remain unmeasured"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn response_quotes_distinguish_free_review_and_per_call_long_context_even_at_the_same_timestamp(
    ) {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        let mut sample = data::UsageSample {
            id: "response:short".into(),
            at: 1797033600,
            session_id: None,
            supersedes_legacy: None,
            model: "gpt-6.3-astra".into(),
            tier: "standard".into(),
            usage: data::Usage {
                input: 272000,
                cache: 72000,
                output: 1000,
                total: 273000,
                ..Default::default()
            },
            turn_id: None,
            root_turn_id: None,
            effort: None,
            requested_model: Some("gpt-6.3-astra".into()),
            served_model: None,
            model_source: "record".into(),
            rerouted_model: None,
            role: "main".into(),
            tier_source: "record".into(),
            cache_ttl: None,
            agent_depth: None,
        };
        let thread = data::Thread {
            id: "root".into(),
            title: String::new(),
            workspace: "workspace".into(),
            group: String::new(),
            path: String::new(),
            source: "cli".into(),
            archived: false,
            tokens: None,
            updated: 0,
            parent: None,
            project_id: None,
        };
        record_call(&db, &thread, &sample).unwrap();
        sample.id = "response:long".into();
        sample.usage.input += 1;
        sample.usage.total += 1;
        record_call(&db, &thread, &sample).unwrap();
        sample.id = "response:safety".into();
        sample.role = "safety_review".into();
        record_call(&db, &thread, &sample).unwrap();
        sample.id = "response:userreview".into();
        sample.role = "user_review".into();
        record_call(&db, &thread, &sample).unwrap();
        let quote = |id: &str| {
            db.query_row(
                "SELECT event_usd,eligible,complete FROM response_evidence_v2 WHERE id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, f64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, bool>(2)?,
                    ))
                },
            )
            .unwrap()
        };
        assert!((quote("response:short").0 - 1.6688).abs() < 1e-9);
        assert!((quote("response:long").0 - 3.317616).abs() < 1e-9);
        assert_eq!(quote("response:safety").1, 0);
        assert_eq!(quote("response:userreview").1, 1);
        assert!(quote("response:long").2);
        sample.id = "response:default-tier".into();
        sample.tier_source = "default".into();
        record_call(&db, &thread, &sample).unwrap();
        assert!(!quote("response:default-tier").2);
        sample.id = "response:long".into();
        sample.usage.input += 5;
        record_call(&db, &thread, &sample).unwrap();
        assert_eq!(
            db.query_row(
                "SELECT model_source FROM response_evidence_v2 WHERE id='response:long'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "conflict"
        );
    }

    #[test]
    fn project_aliases_follow_confirmed_thread_roots_and_not_common_basenames() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        for (t, cwd) in [
            ("moved", "c:/src/demo"),
            ("later", "e:/src/demo"),
            ("other", "c:/unrelated/demo"),
        ] {
            db.execute(
                "INSERT INTO project_threads_v2 VALUES(?1,NULL,?2,NULL)",
                params![t, cwd],
            )
            .unwrap();
            db.execute(
                "INSERT INTO project_roots_v2 VALUES(?1,?2)",
                params![t, cwd],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO project_roots_v2 VALUES('moved','e:/src/demo')",
            [],
        )
        .unwrap();
        let keys = project_keys(&db).unwrap();
        assert_eq!(keys["moved"], keys["later"]);
        assert_ne!(keys["moved"], keys["other"]);
    }
    fn point(at: i64, reset: i64, percent: f64) -> Point {
        Point {
            at,
            reset,
            percent,
            minutes: 10080,
            plan: Some("pro".into()),
            limit: "codex".into(),
            scope: "a".into(),
            epoch: 1,
        }
    }
    fn call(at: i64, usd: f64) -> Call {
        Call {
            model: "synthetic".into(),
            at,
            tokens: 10000.,
            event_usd: Some(usd),
            fixed_usd: Some(usd * 2.),
            complete: true,
            ..Default::default()
        }
    }
    fn cohort(points: &mut Vec<Point>, calls: &mut Vec<Call>, base: i64, cost: f64) {
        for i in 0..=5 {
            points.push(point(base + i * 60, base + 400, (i * 5) as f64));
            if i > 0 {
                calls.push(call(base + i * 60 - 1, cost));
            }
        }
    }
    #[test]
    fn recent_reliability_includes_rejected_windows_and_excludes_older_evidence() {
        let (mut points, mut calls) = (Vec::new(), Vec::new());
        for i in 1..=4 {
            cohort(
                &mut points,
                &mut calls,
                1000 * i,
                if i == 1 { 60. } else { 10. },
            );
        }
        for call in &mut calls[5..10] {
            call.complete = false;
        }
        let rows = observations(&calls, &points, "a", "pro", "codex");
        let result = fit(&rows, 4300, 4400, 25.);
        let recent = &result["recentThreeWindows"];
        assert_eq!(recent["resetTimes"], json!([4400, 3400, 2400]));
        assert_eq!(recent["intervals"], 10);
        assert_eq!(recent["observedIntervals"], 15);
        assert_eq!(recent["validationCount"], 5);
        assert_eq!(recent["medianErrorPercent"], 0.);
        assert_eq!(result["intervals"], 15);
        assert_eq!(result["observedIntervals"], 20);
        assert_eq!(
            fit(&rows, 3300, 3400, 25.)["recentThreeWindows"]["resetTimes"],
            json!([3400, 2400, 1400])
        );
    }

    #[test]
    fn guardian_recovery_is_scoped_idempotent_and_never_guesses_legacy_or_review_roles() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db.execute_batch("CREATE TABLE usage(id TEXT PRIMARY KEY,thread TEXT,at INTEGER,noncached REAL,cached REAL,output REAL);
            CREATE TABLE usage_superseded(id TEXT PRIMARY KEY);
            INSERT INTO usage VALUES('response:known','g',1,1,2,3),('response:anonymous:x','g',2,1,2,3),
                ('legacy:other','g',3,1,2,3),('response:user','u',4,1,2,3);").unwrap();
        let thread = |id: &str, source: Value| data::Thread {
            id: id.into(),
            title: String::new(),
            workspace: String::new(),
            group: String::new(),
            path: String::new(),
            source: source.to_string(),
            archived: true,
            tokens: None,
            updated: 0,
            parent: None,
            project_id: None,
        };
        let threads = [
            thread("g", json!({"subagent":{"other":"guardian"}})),
            thread("u", json!({"subagent":"review"})),
        ];
        assert!(recover_guardians(&db, &threads).unwrap());
        assert!(!recover_guardians(&db, &threads).unwrap());
        let calls = load_calls(&db).unwrap();
        assert_eq!(calls.len(), 4);
        assert_eq!(calls[0].tokens, 6.);
        assert!(calls[0].free_review);
        assert!(calls[1..]
            .iter()
            .all(|call| !call.free_review && !call.complete));
        assert!(recover_guardians(&db, &[thread("g", json!("cli"))]).unwrap());
        assert!(!load_calls(&db).unwrap()[0].free_review);
    }

    #[test]
    fn weekly_amount_is_the_sum_since_reset_even_between_percentage_changes() {
        let reset = 604900;
        let points = vec![
            point(90, 100, 99.),
            point(100, reset, 0.),
            point(110, reset + 1, 1.),
            point(120, reset, 1.),
            point(130, reset, 4.),
            point(140, reset, 100.),
        ];
        let calls = vec![
            call(95, 99.),
            call(105, 2.),
            call(115, 1.),
            Call {
                free_review: true,
                ..call(117, 10.)
            },
            call(125, 5.),
            call(135, 4.),
        ];
        let at = |time, pct| current_period(&calls, &points, "a", "pro", "codex", time, reset, pct);
        assert!(at(100, 0.)["apiUsdCapacity"].is_null());
        assert_eq!(at(110, 1.)["apiUsdUsed"], 2.);
        assert_eq!(at(120, 1.)["apiUsdUsed"], 3.);
        assert_eq!(at(130, 4.)["apiUsdCapacity"], 200.);
        assert_eq!(at(140, 100.)["apiUsdCapacity"], 12.);
    }

    #[test]
    fn early_reset_clears_old_usage_and_excludes_unattributed_calls() {
        let reset = 604900;
        let points = vec![
            point(100, reset, 0.),
            point(110, reset, 70.),
            point(120, reset, 0.),
            point(130, reset, 5.),
            point(300, reset, 6.),
            point(310, reset, 10.),
        ];
        let calls = vec![
            call(105, 99.),
            call(125, 2.),
            call(210, 999.),
            call(305, 3.),
        ];
        let result = current_period(&calls, &points, "a", "pro", "codex", 310, reset, 10.);
        assert_eq!(result["apiUsdUsed"], 5.);
        assert_eq!(result["apiUsdCapacity"], 50.);
        assert_eq!(result["reliability"], "unstable");
        assert!(
            current_period(&calls, &points, "b", "pro", "codex", 310, reset, 10.)["apiUsdUsed"]
                .is_null()
        );
    }

    #[test]
    fn standard_astra_starts_at_three_and_learns_a_different_ratio() {
        let (mut points, mut calls) = (Vec::new(), Vec::new());
        for i in 1..=20 {
            let is_old = i % 2 == 1;
            let first = calls.len();
            cohort(
                &mut points,
                &mut calls,
                i * 1000,
                if is_old { 25. } else { 50. },
            );
            for call in &mut calls[first..] {
                call.model = if is_old {
                    "gpt-6.2-astra"
                } else {
                    "gpt-6.3-astra"
                }
                .into();
            }
        }
        let rows = observations(&calls, &points, "a", "pro", "codex");
        let old = &rows[0];
        let new = rows
            .iter()
            .find(|r| r.delta > 0. && r.reset == 2400)
            .unwrap();
        let initial = regression::Model::train(&[old]);
        assert!((initial.predict(old) / initial.predict(new) * 2. - 3.).abs() < 1e-8);
        let accepted = rows
            .iter()
            .filter(|r| r.rejected.is_none())
            .collect::<Vec<_>>();
        let trained = regression::Model::train(&accepted);
        assert!((trained.predict(old) / trained.predict(new) * 2. - 2.).abs() < 0.1);
        assert_ne!(regression::group("gpt-6.3-astra", "fast"), "gpt-6.3-astra");
        assert_eq!(
            regression::group("gpt-6.3-astra", "default"),
            "gpt-6.3-astra"
        );
        for point in &mut points {
            point.plan = Some("enterprise".into());
        }
        let other = observations(&calls, &points, "a", "enterprise", "codex");
        let no_prior = regression::Model::train(&[&other[0]]);
        assert!((no_prior.predict(old) / no_prior.predict(new) * 2. - 1.).abs() < 1e-8);
    }

    #[test]
    fn model_regression_uses_early_evidence_and_projects_current_window_mix() {
        let (mut points, mut calls) = (Vec::new(), Vec::new());
        for i in 1..=52 {
            let base = i * 1000;
            let first = calls.len();
            let is_b = i <= 2 || i == 52;
            cohort(&mut points, &mut calls, base, if is_b { 25. } else { 100. });
            for c in &mut calls[first..] {
                c.model = if is_b { "b" } else { "a" }.into();
            }
        }
        let rows = observations(&calls, &points, "a", "pro", "codex");
        let v = fit(&rows, 52300, 52400, 25.);
        assert_eq!(v["intervals"], 260);
        assert_eq!(v["modelFit"]["resetCohorts"]["b"], 3);
        assert!((v["apiUsdCapacity"].as_f64().unwrap() - 500.).abs() < 15.);
        assert_eq!(v["previousMedianUsd"], 2000.);
    }

    #[test]
    fn collinear_model_costs_remain_pooled() {
        let (mut points, mut calls) = (Vec::new(), Vec::new());
        cohort(&mut points, &mut calls, 1000, 10.);
        let mut copies: Vec<_> = calls.iter().map(|c| call(c.at, 10.)).collect();
        for c in &mut copies {
            c.model = "second".into();
        }
        calls.extend(copies);
        calls.sort_by_key(|c| c.at);
        let v = fit(
            &observations(&calls, &points, "a", "pro", "codex"),
            1300,
            1400,
            25.,
        );
        assert_eq!(v["modelFit"]["percentagePointsPerFixedUsd"], json!({}));
        assert_eq!(v["reliability"], "unstable");
    }

    #[test]
    fn five_point_observations_hold_out_entire_past_reset_windows_and_ignore_future_data() {
        let (mut points, mut calls) = (Vec::new(), Vec::new());
        cohort(&mut points, &mut calls, 1000, 10.);
        cohort(&mut points, &mut calls, 2000, 10.);
        cohort(&mut points, &mut calls, 3000, 10.);
        calls.push(Call {
            free_review: true,
            ..call(3290, 99999.)
        });
        calls.sort_by_key(|c| c.at);
        let rows = observations(&calls, &points, "a", "pro", "codex");
        let result = fit(&rows, 3300, 3400, 25.);
        assert_eq!(result["apiUsdCapacity"], 200.);
        assert_eq!(result["fixedApiUsdCapacity"], 400.);
        assert_eq!(result["validationCohorts"], 2);
        assert_eq!(result["validationCount"], 10);
        assert_eq!(result["medianErrorPercent"], 0.);
        assert_eq!(result["used"], 50000.);
        cohort(&mut points, &mut calls, 4000, 90.);
        assert_eq!(
            fit(
                &observations(&calls, &points, "a", "pro", "codex"),
                3300,
                3400,
                25.
            ),
            result
        );
        assert!(fit(&rows, 3350, 3400, 30.)["apiUsdCapacity"].is_null());
        assert!(fit(&rows, 3350, 3400, 100.)["apiUsdCapacity"].is_null());
        assert!(fit(&rows, 3401, 3800, 0.)["apiUsdCapacity"].is_null());
    }
    #[test]
    fn unknown_or_external_spend_breaks_projection_and_small_changes_accumulate() {
        let (mut points, mut calls) = (Vec::new(), Vec::new());
        cohort(&mut points, &mut calls, 1000, 3.);
        points.push(point(1350, 1400, 26.));
        points.push(point(1380, 1400, 30.));
        calls.push(Call {
            complete: false,
            ..call(1370, 1.)
        });
        let rows = observations(&calls, &points, "a", "pro", "codex");
        assert_eq!(rows.len(), 6);
        assert_eq!(
            rows[5].rejected,
            Some("unverified_role_model_price_or_usage")
        );
        assert!(fit(&rows, 1380, 1400, 30.)["apiUsdCapacity"].is_null());
        calls.pop();
        assert_eq!(
            observations(&calls, &points, "a", "pro", "codex")
                .last()
                .unwrap()
                .rejected,
            Some("no_eligible_local_spend")
        );
        let gapped = vec![point(5000, 6000, 0.), point(5500, 6000, 6.)];
        assert_eq!(
            observations(&calls, &gapped, "a", "pro", "codex")[0].rejected,
            Some("account_or_observation_gap")
        );
    }
    #[test]
    fn future_tariff_reprices_saved_usage_without_reopening_rollouts() {
        // Keep the process-wide test catalog isolated from tests running in parallel.
        if std::env::var_os("QUFU_TEST_FUTURE_RATE").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("QUFU_TEST_FUTURE_RATE", "1")
                .args(["--exact", "limits::weekly::tests::future_tariff_reprices_saved_usage_without_reopening_rollouts"])
                .status().unwrap();
            assert!(status.success());
            return;
        }
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE chart_accounts_v5(scope TEXT PRIMARY KEY);
            INSERT INTO chart_accounts_v5 VALUES('a');
            INSERT INTO response_quote_inputs_v2 VALUES('response:new','gpt-6.4-astra',NULL);",
        )
        .unwrap();
        let usage = data::Usage {
            input: 1000,
            cache: 500,
            output: 40,
            total: 1040,
            ..Default::default()
        };
        db.execute("INSERT INTO response_evidence_v2(id,thread,at,model_source,role,tier,tier_source,usage_json,eligible,complete,event_tariff,fixed_tariff,raw,method)
            VALUES('response:new','test',1799000000,'record','main','standard','record',?1,1,0,0,'test',1040,'test')",[json!(usage).to_string()]).unwrap();
        refresh_prices(&db).unwrap();
        let read = || {
            db.query_row(
                "SELECT event_usd,fixed_usd,complete,raw FROM response_evidence_v2",
                [],
                |r| {
                    Ok((
                        r.get::<_, Option<f64>>(0)?,
                        r.get::<_, Option<f64>>(1)?,
                        r.get::<_, bool>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .unwrap()
        };
        assert_eq!(read(), (None, None, false, 1040));
        let mut catalog: Value = serde_json::from_str(include_str!("../../prices.json")).unwrap();
        catalog["updated_at"] = json!(1800000000);
        catalog["rates"]["gpt-6.4-astra|standard|short"] =
            json!({"input":8.,"cache":0.4,"output":40.});
        let path = std::env::temp_dir().join(format!("qufu-rate-{}.json", std::process::id()));
        std::fs::write(&path, catalog.to_string()).unwrap();
        assert!(pricing::load_cached_tariff(&path));
        std::fs::remove_file(path).unwrap();
        refresh_prices(&db).unwrap();
        assert_eq!(read(), (Some(0.0058), Some(0.0058), true, 1040));
        assert_eq!(
            db.query_row("SELECT count(*) FROM chart_accounts_v5", [], |r| r
                .get::<_, i64>(0))
                .unwrap(),
            0
        );
    }

    #[test]
    fn billing_period_uses_only_bracketed_unique_calls_and_keeps_unknown_separate() {
        let p = std::env::temp_dir().join(format!(
            "qufu-period-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&p).unwrap();
        let store = super::super::Store::open(&p.join("quota-learning.sqlite3")).unwrap();
        let db = &store.connection;
        for (at, scope, epoch) in [(100, "a", 1), (110, "a", 1), (120, "b", 2), (130, "b", 2)] {
            db.execute(
                "INSERT INTO account_ticks VALUES(?1,?2,?3)",
                params![at, scope, epoch],
            )
            .unwrap();
        }
        for at in [102, 106, 115, 127, 130] {
            db.execute(
                "INSERT INTO usage VALUES(?1,'t',?2,'unknown','unknown',200,60,10)",
                params![format!("legacy:{at}"), at],
            )
            .unwrap();
        }
        drop(store);
        let r = period_report(&p, "a", 100, 130).unwrap();
        assert_eq!(r["observedActiveAccount"]["responses"], 2);
        assert_eq!(r["observedActiveAccount"]["rawTokens"], 540.);
        assert_eq!(r["unattributedLocalResponses"], 1);
        assert_eq!(r["otherAccountResponses"], 1);
        assert!(r["observedActiveAccount"]["verifiedEligibleUsd"].is_null());
        assert!(r["hypotheticalFullUseApiUsd"].is_null());
        std::fs::remove_dir_all(p).unwrap();
    }
}
