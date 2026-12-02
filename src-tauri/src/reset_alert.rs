use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

#[derive(Default)]
pub(crate) struct ResetAlert {
    scope: Option<(String, String, String)>,
    windows: BTreeMap<i64, i64>,
    at: i64,
}

impl ResetAlert {
    pub(crate) fn observe(&mut self, snapshot: &Value) -> bool {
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
        let windows: BTreeMap<_, _> = ["primary", "secondary"]
            .into_iter()
            .filter_map(|key| {
                let window = &value[key];
                let minutes = window["window_minutes"].as_i64()?;
                let reset = window["resets_at"].as_i64()?;
                let used = window["used_percent"].as_f64()?;
                (matches!(minutes, 300 | 10080) && reset > 0 && (0. ..=100.).contains(&used))
                    .then_some((minutes, reset))
            })
            .collect();
        let fired = scope.is_some()
            && scope == self.scope
            && at - self.at <= 120
            && windows.iter().any(|(minutes, next)| {
                self.windows
                    .get(minutes)
                    .is_some_and(|old| *old <= at && *next > at && *next > *old)
            });
        self.scope = scope;
        self.windows = windows;
        self.at = at;
        fired
    }
}

#[cfg(windows)]
pub(crate) fn play(directory: &Path) {
    use windows_sys::Win32::Media::Audio::{
        PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP,
    };
    static CHIME: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    let bytes = CHIME.get_or_init(|| {
        let path = directory.join("reset-chime.wav");
        std::fs::metadata(&path)
            .ok()
            .filter(|meta| meta.is_file() && meta.len() <= 4 * 1024 * 1024)
            .and_then(|_| std::fs::read(path).ok())
            .filter(|bytes| bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE"))
            .unwrap_or_else(|| include_bytes!("../assets/reset-chime.wav").to_vec())
    });
    unsafe {
        PlaySoundW(
            bytes.as_ptr().cast(),
            std::ptr::null_mut(),
            SND_ASYNC | SND_MEMORY | SND_NODEFAULT | SND_NOSTOP,
        );
    }
}

#[cfg(not(windows))]
pub(crate) fn play(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reading(at: i64, account: &str, hourly: i64, weekly: i64) -> Value {
        json!({"at": at, "stale": false, "value": {
            "account_key": account, "limit_id": "codex", "plan_type": "plus",
            "primary": {"window_minutes": 300, "used_percent": 0, "resets_at": hourly},
            "secondary": {"window_minutes": 10080, "used_percent": 0, "resets_at": weekly}
        }})
    }

    #[test]
    fn both_windows_notify_once_and_follow_the_window_even_if_slots_swap() {
        let mut alert = ResetAlert::default();
        assert!(!alert.observe(&reading(100, "a", 130, 130)));
        let mut next = reading(131, "a", 18130, 604930);
        let primary = next["value"]["primary"].clone();
        next["value"]["primary"] = next["value"]["secondary"].clone();
        next["value"]["secondary"] = primary;
        assert!(alert.observe(&next));
        assert!(!alert.observe(&next));
        assert!(!alert.observe(&reading(160, "a", 18130, 604930)));
    }

    #[test]
    fn no_alarm_on_reschedule_account_change_missing_identity_or_large_gap() {
        let mut alert = ResetAlert::default();
        assert!(!alert.observe(&reading(100, "a", 130, 500)));
        assert!(!alert.observe(&reading(115, "a", 150, 500)));
        assert!(!alert.observe(&reading(151, "b", 180, 560)));
        assert!(!alert.observe(&reading(181, "", 210, 590)));
        assert!(!alert.observe(&reading(211, "b", 240, 620)));
        assert!(!alert.observe(&reading(400, "b", 18240, 620)));
    }
}
