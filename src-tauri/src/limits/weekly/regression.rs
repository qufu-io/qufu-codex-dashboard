use super::{ratio, Observation};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

const ASTRA_62: &str = "gpt-6.2-astra";
const ASTRA_63: &str = "gpt-6.3-astra";

pub(super) fn group(model: &str, tier: &str) -> String {
    let name = crate::pricing::normalize_model(model);
    let speed = crate::pricing::normalize_tier(tier);
    if name.is_empty() || speed == "standard" {
        name
    } else {
        format!("{name}|{speed}")
    }
}

pub(super) struct Model {
    common: f64,
    astra_base: Option<f64>,
    rates: BTreeMap<String, f64>,
    cohorts: BTreeMap<String, usize>,
}

impl Model {
    fn prior(&self, name: &str) -> f64 {
        match (self.astra_base, name) {
            (Some(rate), ASTRA_62) => rate,
            (Some(rate), ASTRA_63) => rate / 3.,
            _ => self.common,
        }
    }

    pub(super) fn train(rows: &[&Observation]) -> Self {
        let common = 100. / ratio(rows, |row| row.fixed);
        let astra: Vec<_> = rows
            .iter()
            .copied()
            .filter(|r| {
                r.astra_prior
                    && r.by_model
                        .keys()
                        .all(|key| matches!(key.as_str(), ASTRA_62 | ASTRA_63))
            })
            .collect();
        // Calibrate the shared scale before fitting independent departures from the 3× prior.
        let astra_base = if astra.is_empty() {
            rows.iter()
                .any(|r| {
                    r.astra_prior
                        && (r.by_model.contains_key(ASTRA_62) || r.by_model.contains_key(ASTRA_63))
                })
                .then_some(common)
        } else {
            Some(
                100. / ratio(&astra, |r| {
                    r.by_model.get(ASTRA_62).copied().unwrap_or_default()
                        + r.by_model.get(ASTRA_63).copied().unwrap_or_default() / 3.
                }),
            )
        };
        let mut support = BTreeMap::<String, (usize, BTreeSet<i64>)>::new();
        for row in rows {
            for (name, cost) in &row.by_model {
                if !name.is_empty() && *cost >= row.fixed * 0.05 {
                    let (count, windows) = support.entry(name.clone()).or_default();
                    *count += 1;
                    windows.insert(row.reset);
                }
            }
        }
        let names: Vec<_> = support
            .iter()
            .filter(|(_, (n, _))| *n >= 4)
            .map(|(name, _)| name.clone())
            .collect();
        let cohorts = support
            .into_iter()
            .map(|(name, (_, windows))| (name, windows.len()))
            .collect();
        let mut model = Model {
            common,
            astra_base,
            rates: BTreeMap::new(),
            cohorts,
        };
        if names.is_empty() || rows.len() < names.len() * 3 {
            return model;
        }

        // With a fixed ridge penalty, evidence dominates the prior as support grows.
        let columns: Vec<Vec<f64>> = names
            .iter()
            .map(|name| {
                rows.iter()
                    .map(|row| {
                        row.by_model.get(name).copied().unwrap_or_default() * model.prior(name)
                            / row.delta
                    })
                    .collect()
            })
            .collect();
        let mut basis: Vec<Vec<f64>> = Vec::new();
        for column in &columns {
            let mut residual = column.clone();
            for axis in &basis {
                let component = dot(&residual, axis);
                for (v, projection) in residual.iter_mut().zip(axis) {
                    *v -= component * projection;
                }
            }
            let norm = dot(&residual, &residual).sqrt();
            if norm <= 0.1 * dot(column, column).sqrt() {
                return model;
            }
            basis.push(residual.into_iter().map(|v| v / norm).collect());
        }
        let mut coefficients = vec![1.; names.len()];
        let mut residuals: Vec<_> = rows
            .iter()
            .map(|r| model.predict(r) / r.delta - 1.)
            .collect();
        for _ in 0..80 {
            let mut largest_change: f64 = 0.;
            for ((column, coefficient), name) in columns.iter().zip(&mut coefficients).zip(&names) {
                let penalty =
                    if astra_base.is_some() && matches!(name.as_str(), ASTRA_62 | ASTRA_63) {
                        1.
                    } else {
                        0.02
                    };
                let mut numerator = penalty * (1. - *coefficient);
                let mut denominator = penalty;
                for ((x, error), row) in column.iter().zip(&residuals).zip(rows) {
                    let scale = (1. / row.delta).max(0.10);
                    let weight = scale / error.abs().max(scale);
                    numerator -= weight * x * error;
                    denominator += weight * x * x;
                }
                let change = (numerator / denominator).max(-*coefficient);
                *coefficient += change;
                for (error, x) in residuals.iter_mut().zip(column) {
                    *error += x * change;
                }
                largest_change = largest_change.max(change.abs());
            }
            if largest_change < 1e-8 {
                break;
            }
        }
        for (name, coefficient) in names.into_iter().zip(coefficients) {
            if coefficient.is_finite() && coefficient > 0. {
                let rate = model.prior(&name) * coefficient;
                model.rates.insert(name, rate);
            }
        }
        model
    }

    pub(super) fn predict(&self, row: &Observation) -> f64 {
        row.by_model
            .iter()
            .map(|(name, cost)| {
                cost * self
                    .rates
                    .get(name)
                    .copied()
                    .unwrap_or_else(|| self.prior(name))
            })
            .sum()
    }

    pub(super) fn has_unvalidated_component(&self, mix: &[&Observation]) -> bool {
        mix.iter().flat_map(|r| r.by_model.keys()).any(|name| {
            !self.rates.contains_key(name) || self.cohorts.get(name).copied().unwrap_or(0) < 2
        })
    }

    pub(super) fn diagnostics(&self, mix: &[&Observation]) -> Value {
        let mut costs = BTreeMap::<&str, f64>::new();
        for row in mix {
            for (name, usd) in &row.by_model {
                *costs.entry(name).or_default() += usd;
            }
        }
        json!({"percentagePointsPerFixedUsd":self.rates,"commonRate":self.common,"astra62Prior":self.astra_base,"astra63Prior":self.astra_base.map(|rate|rate/3.),
            "resetCohorts":self.cohorts,"currentMixFixedUsd":costs})
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}
