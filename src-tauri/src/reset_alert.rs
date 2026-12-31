use serde::Deserialize;
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const MIN_REMAINING_GAIN: f64 = 1.0;
const SIGNAL_PAIRING_SECONDS: i64 = 60;

#[derive(Clone, Copy)]
enum ResetSignal {
    Scheduled,
    Replenished,
    Both,
}

struct Window {
    used_percent: f64,
    resets_at: Option<i64>,
    last_alert: Option<(i64, ResetSignal)>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BankedResets {
    available_count: u64,
    credits: Option<Vec<ResetCredit>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResetCredit {
    id: String,
    status: String,
    granted_at: i64,
}

#[derive(Default)]
pub(crate) struct ResetAlert {
    pending: Vec<(i64, String, String, String, &'static str, i64)>,
    scope: Option<(String, String, String)>,
    windows: BTreeMap<i64, Window>,
    banked: Option<(i64, BankedResets)>,
    at: i64,
}

impl ResetAlert {
    pub(crate) fn flush_evidence(&mut self, db_path: &Path) -> rusqlite::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut db = rusqlite::Connection::open(db_path)?;
        db.busy_timeout(std::time::Duration::from_millis(500))?;
        let tx = db.transaction()?;
        tx.execute_batch("CREATE TABLE IF NOT EXISTS quota_reset_events_v3(at INTEGER NOT NULL,scope TEXT NOT NULL,plan TEXT NOT NULL,limit_id TEXT NOT NULL,kind TEXT NOT NULL,minutes INTEGER NOT NULL,PRIMARY KEY(at,scope,plan,limit_id,kind,minutes))")?;
        for (at, account, plan, limit, kind, minutes) in &self.pending {
            tx.execute(
                "INSERT OR IGNORE INTO quota_reset_events_v3 VALUES(?1,?2,?3,?4,?5,?6)",
                rusqlite::params![at, account, plan, limit, kind, minutes],
            )?;
        }
        tx.commit()?;
        self.pending.clear();
        Ok(())
    }
    pub(crate) fn observe(&mut self, snapshot: &Value, reset_credits: Option<&Value>) -> bool {
        let Some(at) = snapshot["at"].as_i64() else {
            return false;
        };
        if at <= self.at || snapshot["stale"].as_bool() != Some(false) {
            return false;
        }
        let value = &snapshot["value"];
        let scope = value["account_key"]
            .as_str()
            .filter(|account| !account.is_empty())
            .map(|account| {
                (
                    account.to_owned(),
                    value["limit_id"].as_str().unwrap_or("codex").to_owned(),
                    value["plan_type"].as_str().unwrap_or("").to_owned(),
                )
            });
        let mut windows: BTreeMap<_, _> = ["primary", "secondary"]
            .into_iter()
            .filter_map(|key| {
                let window = &value[key];
                let minutes = window["window_minutes"].as_i64()?;
                let used_percent = window["used_percent"].as_f64()?;
                (matches!(minutes, 300 | 10080) && (0. ..=100.).contains(&used_percent)).then_some(
                    (
                        minutes,
                        Window {
                            used_percent,
                            resets_at: window["resets_at"].as_i64().filter(|reset| *reset > 0),
                            last_alert: None,
                        },
                    ),
                )
            })
            .collect();
        let same_scope = scope.is_some() && scope == self.scope;
        let mut fired = false;
        let mut signals = Vec::new();
        if same_scope {
            for (minutes, next) in &mut windows {
                let Some(old) = self.windows.get(minutes) else {
                    continue;
                };
                next.last_alert = old.last_alert;
                let scheduled = old
                    .resets_at
                    .zip(next.resets_at)
                    .is_some_and(|(old, new)| old <= at && at < new);
                let replenished = (next.used_percent == 0. && old.used_percent > 0.)
                    || old.used_percent - next.used_percent > MIN_REMAINING_GAIN + 1e-9;
                if scheduled {
                    signals.push(("scheduled", *minutes));
                }
                if replenished {
                    signals.push(("replenished", *minutes));
                }
                let signal = match (scheduled, replenished) {
                    (true, true) => ResetSignal::Both,
                    (true, false) => ResetSignal::Scheduled,
                    (false, true) => ResetSignal::Replenished,
                    (false, false) => continue,
                };
                let paired = old.last_alert.is_some_and(|(last_at, last_signal)| {
                    at - last_at <= SIGNAL_PAIRING_SECONDS
                        && matches!(
                            (last_signal, signal),
                            (ResetSignal::Scheduled, ResetSignal::Replenished)
                                | (
                                    ResetSignal::Replenished,
                                    ResetSignal::Scheduled | ResetSignal::Both
                                )
                        )
                });
                if paired {
                    next.last_alert = None;
                } else {
                    next.last_alert = Some((at, signal));
                    fired = true;
                }
            }
        }
        if !same_scope {
            self.banked = None;
        }
        if let Some(next) = reset_credits.and_then(|data| BankedResets::deserialize(data).ok()) {
            if let Some((old_at, old)) = &self.banked {
                let old_rows = old.credits.as_deref().unwrap_or_default();
                let mut grant = next.available_count > old.available_count;
                let mut redeemed = false;
                for credit in next.credits.iter().flatten() {
                    let previous = old_rows.iter().find(|row| row.id == credit.id);
                    match credit.status.as_str() {
                        "available" => {
                            grant |=
                                previous.is_none() && (*old_at..=at).contains(&credit.granted_at);
                        }
                        "redeemed" => {
                            redeemed |= previous.is_some_and(|row| {
                                matches!(row.status.as_str(), "available" | "redeeming")
                            })
                        }
                        _ => (),
                    }
                }
                if grant {
                    signals.push(("banked_grant", 0));
                }
                if redeemed {
                    signals.push(("banked_redeemed", 0));
                }
                fired |= grant || redeemed;
            }
            self.banked = Some((at, next));
        }
        if let Some((account, limit, plan)) = &scope {
            self.pending
                .extend(signals.into_iter().map(|(kind, minutes)| {
                    (
                        at,
                        account.clone(),
                        plan.clone(),
                        limit.clone(),
                        kind,
                        minutes,
                    )
                }));
        }
        self.scope = scope;
        self.windows = windows;
        self.at = at;
        fired
    }
}

#[cfg(windows)]
pub(crate) fn play(directory: &Path) {
    use std::sync::{mpsc, OnceLock};
    use windows_sys::Win32::Media::Audio::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};
    static PLAYER: OnceLock<mpsc::SyncSender<()>> = OnceLock::new();
    let player = PLAYER.get_or_init(|| {
        let path = directory.join("reset-chime.wav");
        let (tx, rx) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            let bytes = std::fs::metadata(&path)
                .ok()
                .filter(|meta| meta.is_file() && meta.len() <= 4 * 1024 * 1024)
                .and_then(|_| std::fs::read(path).ok())
                .filter(|bytes| bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"))
                .unwrap_or_else(|| include_bytes!("../assets/reset-chime.wav").to_vec());
            for () in rx {
                unsafe {
                    PlaySoundW(
                        bytes.as_ptr().cast(),
                        std::ptr::null_mut(),
                        SND_MEMORY | SND_NODEFAULT,
                    );
                }
            }
        });
        tx
    });
    let _ = player.try_send(());
}

#[cfg(not(windows))]
pub(crate) fn play(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn observe(alert: &mut ResetAlert, snapshot: &Value) -> bool {
        alert.observe(snapshot, None)
    }

    fn reading(at: i64, account: &str, hourly: f64, weekly: f64) -> Value {
        json!({"at": at, "stale": false, "value": {
            "account_key": account, "limit_id": "codex", "plan_type": "plus",
            "primary": {"window_minutes": 300, "used_percent": hourly},
            "secondary": {"window_minutes": 10080, "used_percent": weekly}
        }})
    }

    #[test]
    fn both_windows_notify_once_and_follow_the_window_even_if_slots_swap() {
        let mut alert = ResetAlert::default();
        assert!(!observe(&mut alert, &reading(100, "a", 35., 70.)));
        let mut next = reading(131, "a", 0., 0.);
        let primary = next["value"]["primary"].clone();
        next["value"]["primary"] = next["value"]["secondary"].clone();
        next["value"]["secondary"] = primary;
        assert!(observe(&mut alert, &next));
        assert!(!observe(&mut alert, &next));
        assert!(!observe(&mut alert, &reading(160, "a", 0., 0.)));
    }

    #[test]
    fn weekly_only_account_resets_with_unchanged_deadline() {
        let weekly = |at, reset, percent| {
            json!({"at": at, "stale": false, "value": {
                "account_key": "a", "limit_id": "codex", "plan_type": "prolite",
                "primary": {"window_minutes": 10080, "used_percent": percent, "resets_at": reset}
            }})
        };
        let mut alert = ResetAlert::default();
        assert!(!observe(&mut alert, &weekly(100, 520_000, 100)));
        assert!(observe(&mut alert, &weekly(110, 520_000, 0)));
        assert!(!observe(&mut alert, &weekly(120, 604_921, 0)));
    }

    #[test]
    fn remaining_quota_gain_must_exceed_one_percentage_point() {
        let mut alert = ResetAlert::default();
        assert!(!observe(&mut alert, &reading(100, "a", 0., 82.)));
        assert!(!observe(&mut alert, &reading(110, "a", 0., 81.)));
        assert!(!observe(&mut alert, &reading(120, "a", 0., 80.5)));
        assert!(observe(&mut alert, &reading(130, "a", 0., 72.)));
        assert!(!observe(&mut alert, &reading(140, "a", 0., 80.)));
    }

    #[test]
    fn full_automatic_reset_rings_even_below_the_partial_gain_threshold() {
        let mut alert = ResetAlert::default();
        assert!(!observe(&mut alert, &reading(100, "a", 0., 1.)));
        assert!(observe(&mut alert, &reading(110, "a", 0., 0.)));
        assert!(!observe(&mut alert, &reading(120, "a", 0., 0.)));
    }

    #[test]
    fn evidence_distinguishes_a_banked_grant_from_replenishment() {
        let mut alert = ResetAlert::default();
        let path = std::env::temp_dir().join(format!(
            "qufu-reset-evidence-{}.sqlite",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let empty = json!({"availableCount":0});
        let one = json!({"availableCount":1});
        assert!(!alert.observe(&reading(100, "test", 0., 90.), Some(&empty)));
        assert!(alert.observe(&reading(110, "test", 0., 90.), Some(&one)));
        assert!(alert.observe(&reading(120, "test", 0., 1.), Some(&empty)));
        alert.flush_evidence(&path).unwrap();
        alert.flush_evidence(&path).unwrap();
        let db = rusqlite::Connection::open(&path).unwrap();
        let signals: Vec<(String, i64)> = db
            .prepare("SELECT kind,minutes FROM quota_reset_events_v3 ORDER BY at")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            signals,
            vec![("banked_grant".into(), 0), ("replenished".into(), 10080)]
        );
        drop(db);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn grant_and_redemption_ring_even_without_a_quota_change() {
        let mut alert = ResetAlert::default();
        let empty = json!({"availableCount":0,"credits":[]});
        let available = json!({"availableCount":1,"credits":[{"id":"credit-a","status":"available","grantedAt":105}]});
        let redeeming = json!({"availableCount":0,"credits":[{"id":"credit-a","status":"redeeming","grantedAt":105}]});
        let redeemed = json!({"availableCount":0,"credits":[{"id":"credit-a","status":"redeemed","grantedAt":105}]});
        assert!(!alert.observe(&reading(100, "a", 0., 80.), Some(&empty)));
        assert!(alert.observe(&reading(110, "a", 0., 80.), Some(&available)));
        assert!(!alert.observe(&reading(120, "a", 0., 80.), Some(&redeeming)));
        assert!(alert.observe(&reading(130, "a", 0., 80.), Some(&redeemed)));
        assert!(!alert.observe(&reading(140, "a", 0., 80.), Some(&redeemed)));
    }

    #[test]
    fn balance_only_responses_detect_grants_but_not_expiry_or_account_switches() {
        let mut alert = ResetAlert::default();
        let none = json!({"availableCount":0});
        let one = json!({"availableCount":1,"credits":null});
        let two = json!({"availableCount":2});
        assert!(!alert.observe(&reading(100, "a", 0., 80.), Some(&one)));
        assert!(!alert.observe(&reading(110, "a", 0., 80.), None));
        assert!(alert.observe(&reading(120, "a", 0., 80.), Some(&two)));
        assert!(!alert.observe(&reading(130, "a", 0., 80.), Some(&one)));
        assert!(!alert.observe(&reading(140, "b", 0., 80.), Some(&two)));
        assert!(alert.observe(&reading(150, "b", 0., 0.), Some(&none)));
    }

    #[test]
    fn new_grant_with_the_same_balance_is_distinct_from_an_older_row_resurfacing() {
        let mut alert = ResetAlert::default();
        let capped = json!({"availableCount":2,"credits":[{"id":"old-a","status":"available","grantedAt":20}]});
        let older = json!({"availableCount":2,"credits":[{"id":"old-b","status":"available","grantedAt":10}]});
        let granted = json!({"availableCount":2,"credits":[{"id":"new","status":"available","grantedAt":115}]});
        assert!(!alert.observe(&reading(100, "a", 0., 80.), Some(&capped)));
        assert!(!alert.observe(&reading(110, "a", 0., 80.), Some(&older)));
        assert!(alert.observe(&reading(120, "a", 0., 80.), Some(&granted)));
        assert!(!alert.observe(&reading(130, "a", 0., 80.), Some(&granted)));
    }

    #[test]
    fn scheduled_reset_and_delayed_quota_gain_ring_once_in_either_order() {
        let weekly = |at, reset, used| {
            let mut snapshot = reading(at, "a", 0., used);
            snapshot["value"]["secondary"]["resets_at"] = json!(reset);
            snapshot
        };
        let mut deadline_first = ResetAlert::default();
        assert!(!observe(&mut deadline_first, &weekly(100, 125, 70.)));
        assert!(!observe(&mut deadline_first, &weekly(110, 120, 70.)));
        assert!(observe(&mut deadline_first, &weekly(130, 604_930, 70.)));
        assert!(!observe(&mut deadline_first, &weekly(140, 604_930, 12.)));

        let mut usage_first = ResetAlert::default();
        assert!(!observe(&mut usage_first, &weekly(100, 125, 70.)));
        assert!(observe(&mut usage_first, &weekly(110, 125, 12.)));
        assert!(!observe(&mut usage_first, &weekly(130, 604_930, 10.)));
        assert!(observe(&mut usage_first, &weekly(150, 604_930, 8.)));
    }

    #[test]
    fn fresh_readings_detect_a_reset_after_a_polling_gap() {
        let mut alert = ResetAlert::default();
        assert!(!observe(&mut alert, &reading(100, "a", 23., 40.)));
        let mut stale = reading(400, "a", 0., 40.);
        stale["stale"] = json!(true);
        assert!(!observe(&mut alert, &stale));
        assert!(!observe(&mut alert, &reading(90, "a", 0., 40.)));
        assert!(observe(&mut alert, &reading(410, "a", 0., 40.)));
    }

    #[test]
    fn no_alarm_on_first_reading_account_or_plan_change_or_missing_usage() {
        let mut alert = ResetAlert::default();
        assert!(!observe(&mut alert, &reading(100, "a", 0., 0.)));
        assert!(!observe(&mut alert, &reading(110, "a", 35., 70.)));
        assert!(!observe(&mut alert, &reading(120, "b", 0., 0.)));
        assert!(!observe(&mut alert, &reading(130, "b", 15., 45.)));
        let mut changed_plan = reading(140, "b", 0., 0.);
        changed_plan["value"]["plan_type"] = json!("pro");
        assert!(!observe(&mut alert, &changed_plan));
        assert!(!observe(&mut alert, &reading(150, "b", 15., 45.)));
        let mut missing = reading(160, "b", 0., 0.);
        missing["value"]["primary"]["used_percent"] = Value::Null;
        missing["value"]["secondary"]["used_percent"] = json!(-1);
        assert!(!observe(&mut alert, &missing));
        assert!(!observe(&mut alert, &reading(170, "b", 0., 0.)));
    }
}
