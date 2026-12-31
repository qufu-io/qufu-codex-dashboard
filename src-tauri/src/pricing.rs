use crate::data::Usage;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    sync::{OnceLock, RwLock},
    time::Duration,
};

const URL: &str = "https://developers.openai.com/api/docs/pricing.md";

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Rate {
    input: f64,
    cache: Option<f64>,
    write: Option<f64>,
    output: f64,
    #[serde(default)]
    write_long: Option<f64>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Catalog {
    #[serde(default)]
    pub schema_version: u32,
    pub updated_at: i64,
    pub source: String,
    pub rates: BTreeMap<String, Rate>,
    #[serde(default)]
    retained: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    revisions: BTreeMap<i64, BTreeMap<String, Option<Rate>>>,
}
#[derive(Clone)]
struct State {
    catalog: Catalog,
    generation: String,
    origin: String,
    checking: bool,
    coverage: BTreeMap<String, bool>,
}
static STATE: OnceLock<RwLock<State>> = OnceLock::new();
fn state() -> &'static RwLock<State> {
    STATE.get_or_init(|| {
        let catalog = serde_json::from_str(include_str!("../prices.json")).unwrap_or_default();
        RwLock::new(State {
            generation: catalog_generation(&catalog),
            catalog,
            origin: "bundled".into(),
            checking: false,
            coverage: BTreeMap::new(),
        })
    })
}
fn catalog_generation(catalog: &Catalog) -> String {
    use sha2::{Digest, Sha256};
    let evidence = serde_json::to_vec(&(
        FIXED_TARIFF_VERSION,
        &catalog.rates,
        &catalog.revisions,
        &catalog.retained,
    ))
    .expect("serializable tariff table");
    format!("{FIXED_TARIFF_VERSION}:{:x}", Sha256::digest(evidence))
}
pub fn tariff_generation() -> String {
    state().read().unwrap().generation.clone()
}
fn money(s: &str) -> Option<f64> {
    s.trim()
        .strip_prefix('$')?
        .replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n >= 0.)
}
fn key(model: &str, tier: &str, long: bool) -> String {
    format!("{model}|{tier}|{}", if long { "long" } else { "short" })
}
pub fn normalize_model(model: &str) -> String {
    let mut name = model.trim().trim_matches('`').to_ascii_lowercase();
    if let Some(v) = name.strip_prefix("openai/") {
        name = v.into();
    }
    loop {
        let previous = name.clone();
        name = name.trim_end_matches([')', ']']).trim().to_owned();
        for effort in [
            "very_high",
            "very-high",
            "xhigh",
            "medium",
            "minimal",
            "high",
            "low",
            "none",
            "max",
            "ultra",
        ] {
            for separator in [
                "-reasoning-",
                "_reasoning_",
                "-reasoning-effort-",
                "_reasoning_effort_",
                " reasoning_effort=",
                " reasoning=",
                "-",
                "_",
                " ",
                " (",
                " [",
                "/",
            ] {
                if let Some(v) = name.strip_suffix(&format!("{separator}{effort}")) {
                    name = v.trim().into();
                }
            }
        }
        if name == previous {
            break;
        }
    }
    name
}
pub fn normalize_tier(tier: &str) -> String {
    match tier.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "standard" => "standard".into(),
        "priority" => "fast".into(),
        v => v.into(),
    }
}

const ULTRAFAST_62_LIST_START: i64 = 1_803_888_000; // 2027-03-01 00:00 PST
const ASTRA_63_LAUNCH_DAY: i64 = 1_796_947_200;
const FIXED_TARIFF_AT: i64 = 1_798_675_200;
pub const FIXED_TARIFF_VERSION: &str = "openai-list-2026-12-31-v1";

#[derive(Clone, Copy)]
pub enum TariffBasis {
    AtEvent,
    Fixed,
}

pub fn event_tariff_version(at: i64) -> i64 {
    if at <= 0 {
        return 0;
    }
    let state = state().read().unwrap();
    let observed = state
        .catalog
        .revisions
        .range(..=at)
        .next_back()
        .map_or(1, |(&date, _)| date);
    [ASTRA_63_LAUNCH_DAY, ULTRAFAST_62_LIST_START]
        .into_iter()
        .filter(|&date| date <= at)
        .fold(observed, i64::max)
}

pub(crate) fn pricing_tier_at(model: &str, tier: &str, at: i64) -> String {
    let tier = normalize_tier(tier);
    if tier != "ultrafast"
        || !matches!(
            model_base(&normalize_model(model)).as_str(),
            "gpt-6.2-sol" | "gpt-6.2-astra"
        )
    {
        return tier;
    }
    match at {
        ..=0 => "ultrafast-undated",
        ULTRAFAST_62_LIST_START.. => "ultrafast-list",
        _ => "ultrafast-promotion",
    }
    .into()
}

fn quota_catalog() -> &'static Catalog {
    static BASIS_CATALOG: OnceLock<Catalog> = OnceLock::new();
    BASIS_CATALOG
        .get_or_init(|| serde_json::from_str(include_str!("../prices.json")).unwrap_or_default())
}
pub fn quota_short_usd(model: &str, tier: &str, raw: [f64; 3]) -> Option<f64> {
    let (rate, _) = tariff_at(
        quota_catalog(),
        model,
        &normalize_tier(tier),
        false,
        FIXED_TARIFF_AT,
        false,
    )?;
    let mut usd = 0.;
    for (tokens, price) in raw
        .into_iter()
        .zip([Some(rate.input), rate.cache, Some(rate.output)])
    {
        if !tokens.is_finite() || tokens < 0. {
            return None;
        }
        if tokens > 0. {
            let price = price.filter(|p| p.is_finite() && *p >= 0.)?;
            usd += tokens * price / 1_000_000.;
        }
    }
    usd.is_finite().then_some(usd)
}
pub(crate) const QUOTA_REFERENCE_MODEL: &str = "gpt-6.2-sol";

fn cells(line: &str) -> Vec<String> {
    line.trim_matches('|')
        .split('|')
        .map(|v| v.trim().trim_matches('`').to_ascii_lowercase())
        .collect()
}
pub fn parse(markdown: &str) -> Result<Catalog, String> {
    let mut book = Catalog {
        schema_version: 2,
        updated_at: chrono::Utc::now().timestamp(),
        source: URL.into(),
        rates: BTreeMap::new(),
        retained: BTreeSet::new(),
        revisions: BTreeMap::new(),
    };
    let mut tier = String::new();
    let mut headers = Vec::<String>::new();
    for line in markdown.lines().map(str::trim) {
        let heading = line.trim_start_matches('#').trim().to_ascii_lowercase();
        if let Some(section) = match heading.as_str() {
            "ultrafast promotion pricing data" => Some("ultrafast-promotion"),
            "ultrafast list pricing data" => Some("ultrafast-list"),
            _ => None,
        } {
            tier = section.into();
            headers.clear();
            continue;
        }
        if let Some(t) = ["standard", "priority", "fast", "ultrafast", "batch", "flex"]
            .iter()
            .find(|t| heading == **t || heading == format!("{t} pricing data"))
        {
            tier = normalize_tier(t);
            continue;
        }
        if !line.starts_with('|') {
            continue;
        }
        let raw: Vec<_> = line.trim_matches('|').split('|').map(str::trim).collect();
        let names = cells(line);
        if names.iter().any(|v| v == "model") {
            headers = names;
            continue;
        }
        let Some(model_index) = headers.iter().position(|v| v == "model") else {
            continue;
        };
        if tier.is_empty()
            || raw.len() != headers.len()
            || headers.iter().any(|h| {
                matches!(
                    h.as_str(),
                    "training" | "modality" | "use case" | "estimated cost"
                )
            })
        {
            continue;
        }
        let model = raw[model_index]
            .trim_matches('`')
            .split_whitespace()
            .next()
            .unwrap_or("");
        if !(model.starts_with("gpt-")
            || model.starts_with("o1")
            || model.starts_with("o3")
            || model.starts_with("o4"))
        {
            continue;
        }
        for long in [false, true] {
            let mut r = Rate::default();
            let mut has_input = false;
            let mut has_output = false;
            let mut occurrences = BTreeMap::<String, usize>::new();
            for (index, header) in headers.iter().enumerate() {
                if index == model_index {
                    continue;
                }
                let kind = if header.contains("write") {
                    if header.contains("12h") || header.contains("24h") {
                        "write_long"
                    } else {
                        "write"
                    }
                } else if header.contains("cache") {
                    "cache"
                } else if header.contains("output") {
                    "output"
                } else if header.contains("input") {
                    "input"
                } else {
                    continue;
                };
                let occurrence = occurrences.entry(kind.into()).or_default();
                let is_long = header.contains("long")
                    || (!header.contains("short") && !header.contains("long") && *occurrence > 0);
                *occurrence += 1;
                if is_long != long {
                    continue;
                }
                let value = money(raw[index]);
                match kind {
                    "input" => {
                        if let Some(v) = value {
                            r.input = v;
                            has_input = true;
                        }
                    }
                    "output" => {
                        if let Some(v) = value {
                            r.output = v;
                            has_output = true;
                        }
                    }
                    "cache" => r.cache = value,
                    "write" => r.write = value,
                    "write_long" => r.write_long = value,
                    _ => {}
                }
            }
            if has_input && has_output {
                let explicit_long = raw[model_index].contains("(long context)");
                let effective_tier = pricing_tier_at(model, &tier, book.updated_at);
                book.rates
                    .insert(key(model, &effective_tier, long || explicit_long), r);
            }
        }
    }
    if !valid(&book) {
        return Err("Unrecognized price table".into());
    }
    Ok(book)
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quote {
    pub usd: Option<f64>,
    pub approximate: bool,
    pub partial: bool,
    pub priced_tokens: u64,
    pub total_tokens: u64,
}
impl Quote {
    pub fn combine(values: impl IntoIterator<Item = Quote>) -> Self {
        let mut out = Self::default();
        let mut found = false;
        for v in values {
            out.approximate |= v.approximate;
            out.partial |= v.partial;
            out.priced_tokens += v.priced_tokens;
            out.total_tokens += v.total_tokens;
            if let Some(n) = v.usd {
                *out.usd.get_or_insert(0.) += n;
                found = true;
            } else if v.total_tokens > 0 {
                out.partial = true;
            }
        }
        if out.priced_tokens == 0 && out.total_tokens > 0 {
            out.usd = None;
            out.partial = true;
        } else if !found && out.total_tokens == 0 {
            out.usd = Some(0.);
        }
        out
    }
}
fn family(model: &str) -> Option<(String, u32)> {
    let suffix = model.strip_prefix("gpt-")?;
    let (version, flavor) = suffix.split_once('-')?;
    if !matches!(flavor, "sol" | "astra" | "luna" | "terra") {
        return None;
    }
    let (major, minor) = version.split_once('.').unwrap_or((version, "0"));
    Some((format!("{major}-{flavor}"), minor.parse().ok()?))
}
fn model_base(normalized: &str) -> String {
    let mut base = normalized
        .strip_suffix("-latest")
        .unwrap_or(normalized)
        .to_owned();
    let parts: Vec<_> = base.rsplitn(4, '-').collect();
    if parts.len() == 4
        && parts[0].len() == 2
        && parts[1].len() == 2
        && parts[2].len() == 4
        && parts[..3]
            .iter()
            .all(|v| v.bytes().all(|c| c.is_ascii_digit()))
    {
        base = parts[3].into();
    }
    base
}
fn resolve<'a>(book: &'a Catalog, model: &str, tier: &str, long: bool) -> Option<(&'a Rate, bool)> {
    if let Some(r) = book.rates.get(&key(model, tier, long)) {
        return Some((r, book.retained.contains(&key(model, tier, long))));
    }
    let normalized = normalize_model(model);
    if let Some(r) = book.rates.get(&key(&normalized, tier, long)) {
        return Some((r, book.retained.contains(&key(&normalized, tier, long))));
    }
    let base = model_base(&normalized);
    if base != normalized {
        if let Some(r) = book.rates.get(&key(&base, tier, long)) {
            return Some((r, true));
        }
    }
    if matches!(
        tier,
        "ultrafast-promotion" | "ultrafast-list" | "ultrafast-undated"
    ) || book.rates.contains_key(&key(&base, "standard", false))
    {
        return None;
    }
    let (group, minor) = family(&base)?;
    let candidates: Vec<_> = book
        .rates
        .iter()
        .filter_map(|(k, r)| {
            let mut p = k.split('|');
            let name = p.next()?;
            if p.next()? != tier || p.next()? != if long { "long" } else { "short" } {
                return None;
            }
            let (g, m) = family(name)?;
            (g == group && m.abs_diff(minor) == 1).then_some((m.abs_diff(minor), r))
        })
        .collect();
    for component in [0, 1] {
        let min = candidates
            .iter()
            .map(|(_, r)| if component == 0 { r.input } else { r.output })
            .fold(f64::INFINITY, f64::min);
        let max = candidates
            .iter()
            .map(|(_, r)| if component == 0 { r.input } else { r.output })
            .fold(0., f64::max);
        if max > min * 2. {
            return None;
        }
    }
    candidates
        .into_iter()
        .min_by_key(|(d, _)| *d)
        .map(|(_, r)| (r, true))
}
pub fn quote_in(book: &Catalog, model: &str, tier: &str, usage: &Usage, long: bool) -> Quote {
    quote_in_at(book, model, tier, usage, long, i64::MAX, true)
}

fn tariff_at<'a>(
    book: &'a Catalog,
    model: &str,
    tier: &str,
    long: bool,
    at: i64,
    family_proxy: bool,
) -> Option<(&'a Rate, bool)> {
    let normalized = normalize_model(model);
    let base = model_base(&normalized);
    if (base == "gpt-6.3-astra" && (at < ASTRA_63_LAUNCH_DAY || tier.starts_with("ultrafast")))
        || (matches!(
            base.as_str(),
            "gpt-6.3-astra" | "gpt-6.2-astra" | "gpt-6.2-sol"
        ) && tier == "flex")
    {
        return None;
    }
    let flat = long
        && (book.rates.contains_key(&key(&normalized, tier, false))
            || book.rates.contains_key(&key(&base, tier, false)))
        && !book.rates.contains_key(&key(&normalized, tier, true))
        && !book.rates.contains_key(&key(&base, "standard", true))
        && !book.rates.contains_key(&key(&base, tier, true));
    let long = long && !flat;
    for candidate in [&normalized, &base] {
        let k = key(candidate, tier, long);
        if let Some(current) = book.rates.get(&k) {
            let prior = book
                .revisions
                .range((std::ops::Bound::Excluded(at), std::ops::Bound::Unbounded))
                .find_map(|(_, changes)| changes.get(&k));
            let rate = match prior {
                Some(None) if !quota_catalog().rates.contains_key(&k) => book
                    .revisions
                    .values()
                    .find_map(|changes| changes.get(&k).and_then(Option::as_ref))
                    .unwrap_or(current),
                Some(before) => before.as_ref()?,
                None => current,
            };
            return Some((
                rate,
                candidate != &normalized || prior.is_some() || book.retained.contains(&k),
            ));
        }
    }
    if family_proxy {
        resolve(book, model, tier, long)
    } else {
        None
    }
}

fn quote_in_at(
    book: &Catalog,
    model: &str,
    tier: &str,
    usage: &Usage,
    long: bool,
    at: i64,
    family_proxy: bool,
) -> Quote {
    let mut q = Quote {
        total_tokens: usage.total,
        partial: usage.total > 0,
        ..Default::default()
    };
    if usage
        .cache
        .checked_add(usage.write)
        .is_none_or(|v| v > usage.input)
        || usage
            .write_long
            .checked_add(usage.write_unknown)
            .is_none_or(|known| known > usage.write)
    {
        return q;
    }
    let Some((r, approximate)) =
        tariff_at(book, model, &normalize_tier(tier), long, at, family_proxy)
    else {
        return q;
    };
    let input = if usage.cache_missing {
        0
    } else {
        usage.input - usage.cache - usage.write
    };
    q.partial = usage.cache_missing || usage.write_unknown > 0;
    let mut total = input as f64 * r.input + usage.output as f64 * r.output;
    let mut priced = input + usage.output;
    for (count, rate) in [
        (usage.cache, r.cache),
        (
            usage.write - usage.write_long - usage.write_unknown,
            r.write,
        ),
        (usage.write_long, r.write_long),
    ] {
        if count > 0 {
            if let Some(rate) = rate {
                total += count as f64 * rate;
                priced += count;
            } else {
                q.partial = true;
            }
        }
    }
    q.usd = if priced > 0 || usage.total == 0 {
        Some(total / 1e6)
    } else {
        None
    };
    q.approximate = approximate;
    q.priced_tokens = priced;
    q
}
pub fn quote(model: &str, tier: &str, usage: &Usage, long: bool) -> Quote {
    quote_at(model, tier, usage, long, chrono::Utc::now().timestamp())
}
pub fn quote_at(model: &str, tier: &str, usage: &Usage, long: bool, at: i64) -> Quote {
    response_bucket_quote(model, tier, usage, long, at)
}

pub fn response_bucket_quote(model: &str, tier: &str, usage: &Usage, long: bool, at: i64) -> Quote {
    let tier = pricing_tier_at(model, tier, at);
    let q = quote_in_at(
        &state().read().unwrap().catalog,
        model,
        &tier,
        usage,
        long,
        at,
        false,
    );
    if usage.total > 0 {
        state().write().unwrap().coverage.insert(
            key(&normalize_model(model), &tier, long),
            q.usd.is_some() && !q.partial,
        );
    }
    q
}
#[cfg(test)]
pub fn cost(model: &str, tier: &str, usage: &Usage, long: bool) -> Option<f64> {
    quote(model, tier, usage, long).usd
}
pub fn long_context(_model: &str, _tier: &str, total_input: u64) -> bool {
    total_input > 272_000
}

pub fn response_quote(
    model: &str,
    tier: &str,
    usage: &Usage,
    at: i64,
    basis: TariffBasis,
) -> Quote {
    let long = long_context(model, tier, usage.input);
    match basis {
        TariffBasis::AtEvent => {
            let tier = pricing_tier_at(model, tier, at);
            quote_in_at(
                &state().read().unwrap().catalog,
                model,
                &tier,
                usage,
                long,
                at,
                false,
            )
        }
        TariffBasis::Fixed => {
            let tier = pricing_tier_at(model, tier, FIXED_TARIFF_AT);
            let frozen = quote_in_at(
                quota_catalog(),
                model,
                &tier,
                usage,
                long,
                FIXED_TARIFF_AT,
                false,
            );
            if frozen.usd.is_some()
                || quota_catalog()
                    .rates
                    .contains_key(&key(&normalize_model(model), &tier, false))
            {
                return frozen;
            }
            // For models launched after the bundle, anchor to the first observed exact tariff.
            quote_in_at(
                &state().read().unwrap().catalog,
                model,
                &tier,
                usage,
                long,
                FIXED_TARIFF_AT,
                false,
            )
        }
    }
}

pub fn merge(mut previous: Catalog, incoming: Catalog) -> Catalog {
    for (k, next) in &incoming.rates {
        let before = previous.rates.get(k);
        // An older local cache may predate a tariff whose release is documented in the bundle.
        if before.is_none() && quota_catalog().rates.get(k) == Some(next) {
            continue;
        }
        let has_recorded_change = incoming
            .revisions
            .iter()
            .any(|(at, changes)| *at > previous.updated_at && changes.contains_key(k));
        if before != Some(next) && incoming.updated_at > previous.updated_at && !has_recorded_change
        {
            previous
                .revisions
                .entry(incoming.updated_at)
                .or_default()
                .entry(k.clone())
                .or_insert_with(|| before.cloned());
        }
    }
    for (at, changes) in incoming.revisions {
        previous.revisions.entry(at).or_default().extend(changes);
    }
    previous.retained = previous
        .rates
        .keys()
        .filter(|k| !incoming.rates.contains_key(*k))
        .cloned()
        .chain(incoming.retained.iter().cloned())
        .collect();
    previous.schema_version = incoming.schema_version;
    previous.rates.extend(incoming.rates);
    previous.updated_at = incoming.updated_at;
    previous.source = incoming.source;
    previous
}
fn cached_catalog(bundled: Catalog, cached: Catalog) -> Catalog {
    if cached.schema_version != 2 || !valid(&cached) {
        return bundled;
    }
    if cached.updated_at >= bundled.updated_at {
        merge(bundled, cached)
    } else {
        merge(cached, bundled)
    }
}
pub fn info() -> Value {
    let s = state().read().unwrap();
    json!({"updatedAt":s.catalog.updated_at,"origin":s.origin,"checking":s.checking,"missingModels":s.coverage.values().filter(|v|!**v).count(),"matchedModels":s.coverage.values().filter(|v|**v).count(),"source":"https://developers.openai.com/api/docs/pricing"})
}
fn valid(c: &Catalog) -> bool {
    c.rates.len() >= 3
        && c.rates
            .values()
            .chain(
                c.revisions
                    .values()
                    .flat_map(|changes| changes.values().flatten()),
            )
            .all(|r| {
                r.input.is_finite()
                    && r.input >= 0.
                    && r.output.is_finite()
                    && r.output >= 0.
                    && r.cache.is_none_or(|v| v.is_finite() && v >= 0.)
                    && r.write.is_none_or(|v| v.is_finite() && v >= 0.)
                    && r.write_long.is_none_or(|v| v.is_finite() && v >= 0.)
            })
}
pub fn refresh(directory: &Path) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("QufuCodexDashboard/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(URL)
        .send()
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let mut text = String::new();
    response
        .take(2_000_001)
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    if text.len() > 2_000_000 {
        return Err("Price table too large".into());
    }
    let incoming = parse(&text)?;
    let book = merge(state().read().unwrap().catalog.clone(), incoming);
    let bytes = serde_json::to_vec(&book).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
    let temp = directory.join("prices.tmp");
    std::fs::write(&temp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(temp, directory.join("prices.json")).map_err(|e| e.to_string())?;
    let mut s = state().write().unwrap();
    s.generation = catalog_generation(&book);
    s.catalog = book;
    s.origin = "live".into();
    Ok(())
}
pub fn load_cached_tariff(path: &std::path::Path) -> bool {
    if let Some(book) = std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Catalog>(&b).ok())
        .filter(|book| book.schema_version == 2 && valid(book))
    {
        let mut s = state().write().unwrap();
        s.catalog = cached_catalog(s.catalog.clone(), book);
        s.generation = catalog_generation(&s.catalog);
        s.origin = "cache".into();
        return true;
    }
    false
}
pub fn start(directory: std::path::PathBuf) {
    load_cached_tariff(&directory.join("prices.json"));
    state().write().unwrap().checking = true;
    std::thread::spawn(move || loop {
        let ok = refresh(&directory).is_ok();
        state().write().unwrap().checking = false;
        std::thread::sleep(Duration::from_secs(if ok { 6 * 3600 } else { 1800 }));
        state().write().unwrap().checking = true;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gpt62_quota_reference_preserves_all_three_price_weights() {
        let book = quota_catalog();
        let previous = &book.rates["gpt-6.1-sol|standard|short"];
        let current = &book.rates[&key(QUOTA_REFERENCE_MODEL, "standard", false)];
        assert_eq!(
            (previous.input, previous.cache, previous.output),
            (current.input, current.cache, current.output)
        );
        let raw = [100., 200., 300.];
        let sol = quota_short_usd("gpt-6.2-sol", "standard", raw).unwrap();
        assert_eq!(quota_short_usd("gpt-6.1-sol", "standard", raw), Some(sol));
        assert_eq!(
            quota_short_usd("gpt-6.2-astra", "standard", raw),
            Some(4. * sol)
        );
    }

    #[test]
    fn ultrafast_promotion_and_list_have_separate_rates() {
        let markdown = "Ultrafast\n### Ultrafast pricing data\n\
            | Model | Input | Output | Cached input |\n\
            | gpt-6.1-sol | $12 | $60 | $0.60 |\n\
            ### Ultrafast promotion pricing data\n\
            | Model | Short context input | Short context output | Short context cached input | Short context 30m write | Short context 12h write | Long context input | Long context output | Long context cached input | Long context 30m write | Long context 12h write |\n\
            | gpt-6.2-sol | $6 | $30 | $0.30 | $7.50 | $15 | $12 | $45 | $0.60 | $15 | $30 |\n\
            ### Ultrafast list pricing data\n\
            | Model | Short context input | Short context output | Short context cached input | Short context 30m write | Short context 12h write | Long context input | Long context output | Long context cached input | Long context 30m write | Long context 12h write |\n\
            | gpt-6.2-sol | $12 | $60 | $0.60 | $15 | $30 | $24 | $90 | $1.20 | $30 | $60 |";
        let parsed = parse(markdown).unwrap();
        let cutoff = chrono::DateTime::parse_from_rfc3339("2027-03-01T00:00:00-08:00")
            .unwrap()
            .timestamp();
        let model = "gpt-6.2-sol";
        let usage = Usage {
            input: 1_000_000,
            total: 1_000_000,
            ..Default::default()
        };
        for book in [&parsed, quota_catalog()] {
            for (at, short, long) in [(cutoff - 1, 6., 12.), (cutoff, 12., 24.)] {
                let tier = pricing_tier_at(model, "ultrafast", at);
                assert_eq!(quote_in(book, model, &tier, &usage, false).usd, Some(short));
                assert_eq!(quote_in(book, model, &tier, &usage, true).usd, Some(long));
            }
            let tier = pricing_tier_at(model, "ultrafast", 0);
            assert_eq!(quote_in(book, model, &tier, &usage, false).usd, None);
        }
        assert_eq!(parsed.rates["gpt-6.1-sol|ultrafast|short"].input, 12.);
    }
    #[test]
    fn parses_separate_tiers_and_long_context() {
        let text="Standard\n| Model | Input | Cached | Write | Output | Long input | Long cached | Long write | Long output |\n| gpt-a | $2 | $0.1 | $2.5 | $10 | $4 | $0.2 | $5 | $15 |\n| gpt-b | $1 | $0.1 | - | $5 | - | - | - | - |\n| gpt-c | $1 | $0.1 | - | $5 | - | - | - | - |\nFast\n| gpt-a | $4 | $0.2 | $5 | $20 | $8 | $0.4 | $10 | $30 |";
        let c = parse(text).unwrap();
        assert_eq!(c.rates["gpt-a|standard|long"].output, 15.);
        assert_eq!(c.rates["gpt-a|fast|short"].input, 4.);
        assert!(!c.rates.contains_key("gpt-b|standard|long"));
    }
    #[test]
    fn rejects_error_pages_and_nonfinite_prices() {
        assert!(parse("<html>Access denied</html>").is_err());
        assert!(money("$NaN").is_none());
        assert!(money("-$1").is_none());
    }
    #[test]
    fn bundled_catalog_is_valid() {
        assert!(valid(
            &serde_json::from_str::<Catalog>(include_str!("../prices.json")).unwrap()
        ));
    }

    #[test]
    fn astra_63_prices_each_response_at_its_total_input_threshold() {
        let usage = Usage {
            input: 272_000,
            cache: 270_000,
            write: 1_000,
            write_long: 400,
            output: 500,
            reasoning: 123,
            total: 272_500,
            ..Default::default()
        };
        let mut longer = usage.clone();
        longer.input += 1;
        longer.total += 1;
        for basis in [TariffBasis::AtEvent, TariffBasis::Fixed] {
            for (tier, scale) in [("standard", 1.), ("priority", 2.), ("batch", 0.5)] {
                for (u, usd) in [(&usage, 0.150000), (&longer, 0.290016)] {
                    let q = response_quote("gpt-6.3-astra-ultra", tier, u, FIXED_TARIFF_AT, basis);
                    assert!(!q.partial && !q.approximate);
                    assert_eq!(q.priced_tokens, u.total);
                    assert!((q.usd.unwrap() - usd * scale).abs() < 1e-12);
                }
            }
            for tier in ["ultrafast", "flex", "unrecognized"] {
                assert!(
                    response_quote("gpt-6.3-astra", tier, &usage, FIXED_TARIFF_AT, basis)
                        .usd
                        .is_none()
                );
            }
        }
        assert!(response_quote(
            "gpt-6.3-astra",
            "fast",
            &usage,
            ASTRA_63_LAUNCH_DAY - 1,
            TariffBasis::AtEvent
        )
        .usd
        .is_none());
    }

    #[test]
    fn unknown_write_duration_preserves_only_the_identifiable_components() {
        let u = Usage {
            input: 100,
            cache: 40,
            write: 20,
            write_long: 5,
            write_unknown: 10,
            output: 20,
            total: 120,
            ..Default::default()
        };
        let q = response_quote(
            "gpt-6.3-astra",
            "standard",
            &u,
            FIXED_TARIFF_AT,
            TariffBasis::Fixed,
        );
        assert!(q.partial);
        assert_eq!(q.priced_tokens, 110);
        assert!(
            (q.usd.unwrap() - (40. * 8. + 40. * 0.4 + 5. * 10. + 5. * 20. + 20. * 40.) / 1e6).abs()
                < 1e-12
        );
    }

    #[test]
    fn newly_listed_model_uses_its_first_price_for_prelisting_estimates() {
        let mut book = Catalog::default();
        let model = "gpt-6.4-astra";
        let usage = Usage {
            input: 1_000_000,
            total: 1_000_000,
            ..Default::default()
        };
        let quoted = |c: &Catalog, at| quote_in_at(c, model, "standard", &usage, false, at, false);
        assert!(quoted(&book, 100).usd.is_none());
        for (date, price) in [(200, 8.), (300, 12.)] {
            let mut update = Catalog {
                updated_at: date,
                ..Default::default()
            };
            update.rates.insert(
                key(model, "standard", false),
                Rate {
                    input: price,
                    ..Default::default()
                },
            );
            book = merge(book, update);
        }
        assert_eq!(quoted(&book, 100).usd, Some(8.));
        assert!(quoted(&book, 100).approximate);
        assert_eq!(quoted(&book, 250).usd, Some(8.));
        assert_eq!(quoted(&book, 350).usd, Some(12.));
    }

    #[test]
    fn observed_price_changes_survive_refresh_and_restart_without_repricing_earlier_usage() {
        let book = |at, input| {
            let mut book = Catalog {
                schema_version: 2,
                updated_at: at,
                ..Default::default()
            };
            book.rates.insert(
                key("gpt-test", "standard", false),
                Rate {
                    input,
                    ..Default::default()
                },
            );
            book
        };
        let v1 = book(100, 2.);
        let v2 = merge(v1.clone(), book(200, 3.));
        let v3 = merge(v2, book(300, 8.));
        let cache = merge(v3, book(350, 8.));
        assert_eq!(
            catalog_generation(&cache),
            catalog_generation(&merge(cache.clone(), book(370, 8.)))
        );
        assert_ne!(
            catalog_generation(&cache),
            catalog_generation(&merge(cache.clone(), book(370, 9.)))
        );
        let restarted = merge(
            v1,
            serde_json::from_str(&serde_json::to_string(&cache).unwrap()).unwrap(),
        );
        for (t, p) in [
            (150, 2.),
            (200, 3.),
            (299, 3.),
            (300, 8.),
            (349, 8.),
            (350, 8.),
        ] {
            assert_eq!(
                tariff_at(&restarted, "gpt-test", "standard", false, t, false)
                    .unwrap()
                    .0
                    .input,
                p
            );
        }
    }

    #[test]
    fn current_comparison_rates_and_a_preexisting_cache_keep_distinct_eras() {
        let bundled = quota_catalog().clone();
        let u = Usage {
            input: 100_000,
            total: 100_000,
            ..Default::default()
        };
        let current = response_quote(
            "gpt-5.6-sol",
            "standard",
            &u,
            FIXED_TARIFF_AT - 1,
            TariffBasis::Fixed,
        );
        let previous = response_quote(
            "gpt-5.6-sol",
            "standard",
            &u,
            FIXED_TARIFF_AT - 1,
            TariffBasis::AtEvent,
        );
        assert_eq!(current.usd, Some(0.5));
        assert_eq!(previous.usd, Some(0.4));
        assert!(previous.approximate);
        let older_cache = Catalog {
            updated_at: ASTRA_63_LAUNCH_DAY - 1,
            schema_version: 2,
            ..Default::default()
        };
        let merged = merge(older_cache, bundled);
        let q = quote_in_at(
            &merged,
            "gpt-6.3-astra",
            "standard",
            &u,
            false,
            ASTRA_63_LAUNCH_DAY,
            false,
        );
        assert_eq!(q.usd, Some(0.8));
    }

    #[test]
    fn empty_band_does_not_turn_a_missing_price_into_zero_dollars() {
        let zero =
            response_bucket_quote("gpt-5.4", "fast", &Usage::default(), false, FIXED_TARIFF_AT);
        let usage = Usage {
            input: 275_000,
            total: 275_000,
            ..Default::default()
        };
        let unpriced = response_bucket_quote("gpt-5.4", "fast", &usage, true, FIXED_TARIFF_AT);
        assert_eq!(zero.usd, Some(0.));
        assert_eq!(unpriced.usd, None);
        let combined = Quote::combine([zero, unpriced]);
        assert_eq!(combined.usd, None);
        assert!(combined.partial);
    }

    #[test]
    fn session_and_turn_cost_match_the_individual_calls_across_tariff_and_input_bands() {
        let mut r = crate::data::Rollout::default();
        let date1 = "2026-12-30T23:59:59Z";
        let date2 = "2026-12-31T00:00:01Z";
        let mut expected = 0.;
        let mut total_input = 0u64;
        let mut total_cache = 0u64;
        let mut total_output = 0u64;
        for (index, (model, date, input, cache, output, cost)) in [
            ("gpt-5.6-sol", date1, 100000, 0, 1000, 0.42),
            ("gpt-5.6-sol", date2, 100000, 0, 1000, 0.53),
            ("gpt-6.3-astra", date2, 272000, 270000, 1000, 0.164),
            ("gpt-6.3-astra", date2, 272001, 270000, 1000, 0.308016),
        ]
        .into_iter()
        .enumerate()
        {
            expected += cost;
            total_input += input;
            total_cache += cache;
            total_output += output;
            let totals = json!({"input_tokens":total_input,"cached_input_tokens":total_cache,"output_tokens":total_output});
            let call = json!({"type":"token_usage_record","timestamp":date,"payload":{"response_id":format!("r{index}"),"thread_id":"fixture","turn_id":"task","model":"selected-model","response":{"model":model,"service_tier":"standard"},"usage":{"input_tokens":input,"cached_input_tokens":cache,"output_tokens":output},"thread_token_usage":totals,"turn_token_usage":totals}});
            r.ingest(call, "fixture");
        }
        for quote in [r.cost_quote(), r.turns.latest().unwrap().quote()] {
            assert!((quote.usd.unwrap() - expected).abs() < 1e-10);
            assert_eq!(quote.priced_tokens, total_input + total_output);
        }
    }
}

#[cfg(test)]
mod regression_tests {
    use super::*;
    fn catalog() -> Catalog {
        parse(include_str!(
            "../../tests/fixtures/openai-pricing-2026-10-26.md"
        ))
        .unwrap()
    }
    fn usage() -> Usage {
        Usage {
            input: 100_000,
            cache: 60_000,
            write: 20_000,
            output: 10_000,
            total: 110_000,
            ..Default::default()
        }
    }
    #[test]
    fn official_columns_cache_lifetimes_and_context_are_not_positional() {
        let c = catalog();
        let u = usage();
        assert!(
            (quote_in(&c, "gpt-6.1-sol", "standard", &u, false)
                .usd
                .unwrap()
                - 0.196)
                .abs()
                < 1e-10
        );
        assert!(
            (quote_in(&c, "gpt-6.1-sol", "priority", &u, false)
                .usd
                .unwrap()
                - 0.392)
                .abs()
                < 1e-10
        );
        assert!(
            (quote_in(&c, "gpt-6.1-sol", "standard", &u, true)
                .usd
                .unwrap()
                - 0.342)
                .abs()
                < 1e-10
        );
        let mut long_write = u.clone();
        long_write.write_long = 20_000;
        assert!(
            (quote_in(&c, "gpt-6.1-sol", "standard", &long_write, false)
                .usd
                .unwrap()
                - 0.246)
                .abs()
                < 1e-10
        );
        assert!(
            (quote_in(&c, "gpt-6.1-sol", "standard", &long_write, true)
                .usd
                .unwrap()
                - 0.442)
                .abs()
                < 1e-10
        );
        assert_eq!(c.rates["gpt-4o|standard|short"].output, 10.);
        assert_eq!(c.rates["gpt-5.3-codex|standard|short"].input, 1.75);
    }
    #[test]
    fn efforts_dates_and_safe_family_fallback_preserve_tiers() {
        let c = catalog();
        let u = usage();
        let exact = quote_in(&c, "gpt-6.1-sol", "standard", &u, false)
            .usd
            .unwrap();
        for name in [
            "gpt-6.1-sol-high",
            "gpt-6.1-sol (xhigh)",
            "openai/gpt-6.1-sol_very_high",
            "gpt-6.1-sol-reasoning-effort-medium",
        ] {
            let q = quote_in(&c, name, "default", &u, false);
            assert_eq!(q.usd, Some(exact));
            assert!(!q.approximate, "{name}");
        }
        assert!(quote_in(&c, "gpt-6.2-sol", "standard", &u, false).approximate);
        assert!(quote_in(&c, "gpt-6.1-sol-latest", "standard", &u, false).approximate);
        assert!(quote_in(&c, "gpt-6.1-sol-2026-10-01", "standard", &u, false).approximate);
        for name in [
            "gpt-6.2-pro",
            "gpt-7-sol",
            "gpt-6.1-sol-cyber",
            "codex-auto-review",
            "completely-unknown",
        ] {
            assert!(
                quote_in(&c, name, "standard", &u, false).usd.is_none(),
                "{name}"
            );
        }
        assert!(quote_in(&c, "gpt-6.1-sol", "mystery", &u, false)
            .usd
            .is_none());
        let plain = Usage {
            input: 1_000_000,
            total: 1_000_000,
            ..Default::default()
        };
        assert_eq!(
            quote_in(&c, "gpt-4o-2024-05-13", "standard", &plain, false).usd,
            Some(5.)
        );
        assert_eq!(
            quote_in(&c, "gpt-4o", "standard", &plain, false).usd,
            Some(2.5)
        );
    }
    #[test]
    fn merge_preserves_missing_models_but_uses_new_verified_rates() {
        let old = catalog();
        let mut incoming = old.clone();
        incoming.rates.retain(|k, _| k.starts_with("gpt-4o"));
        incoming
            .rates
            .get_mut("gpt-4o|standard|short")
            .unwrap()
            .input = 3.;
        let c = merge(old.clone(), incoming);
        assert_eq!(c.rates.len(), old.rates.len());
        assert_eq!(c.rates["gpt-4o|standard|short"].input, 3.);
        assert!(quote_in(&c, "gpt-6.1-sol", "standard", &usage(), false).approximate);
        assert!(!quote_in(&c, "gpt-4o", "standard", &usage(), false).approximate);
    }
    #[test]
    fn missing_cache_price_is_a_partial_subtotal_not_fabricated_zero() {
        let c = catalog();
        let u = usage();
        let q = quote_in(&c, "gpt-4o", "standard", &u, false);
        assert!(q.partial);
        assert_eq!(q.priced_tokens, 90_000);
        assert!((q.usd.unwrap() - 0.225).abs() < 1e-10);
        let q = Quote::combine([q, quote_in(&c, "unknown", "standard", &u, false)]);
        assert!(q.partial);
        assert_eq!(q.total_tokens, 220_000);
        assert_eq!(q.priced_tokens, 90_000);
        let mut invalid = u;
        invalid.cache = invalid.input + 1;
        assert!(quote_in(&c, "gpt-4o", "standard", &invalid, false)
            .usd
            .is_none());
    }
    #[test]
    fn family_fallback_refuses_conflicting_nearby_price_bands() {
        let mut c = catalog();
        let mut expensive = c.rates["gpt-6.1-sol|standard|short"].clone();
        expensive.input = 100.;
        expensive.output = 500.;
        c.rates
            .insert("gpt-6.3-sol|standard|short".into(), expensive);
        assert!(quote_in(&c, "gpt-6.2-sol", "standard", &usage(), false)
            .usd
            .is_none());
        assert!(quote_in(&c, "gpt-6.1-sol", "standard", &usage(), false)
            .usd
            .is_some());
    }
    #[test]
    fn pre_header_parser_cache_cannot_poison_offline_prices() {
        let current = catalog();
        let expected = quote_in(&current, "gpt-6.1-sol", "standard", &usage(), false).usd;
        let mut legacy = current.clone();
        legacy.schema_version = 0;
        legacy.updated_at = current.updated_at + 100;
        legacy
            .rates
            .get_mut("gpt-6.1-sol|standard|short")
            .unwrap()
            .output = 0.1;
        let safe = cached_catalog(current.clone(), legacy);
        assert_eq!(
            quote_in(&safe, "gpt-6.1-sol", "standard", &usage(), false).usd,
            expected
        );
        let mut old = current.clone();
        old.updated_at -= 100;
        old.rates
            .get_mut("gpt-6.1-sol|standard|short")
            .unwrap()
            .input = 99.;
        let safe = cached_catalog(current, old);
        assert_eq!(
            quote_in(&safe, "gpt-6.1-sol", "standard", &usage(), false).usd,
            expected
        );
    }
}
