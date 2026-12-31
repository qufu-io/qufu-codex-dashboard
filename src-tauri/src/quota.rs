use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Duration,
};

const POLL_INTERVAL: Duration = Duration::from_secs(10);

#[derive(Clone, Default)]
pub struct Feed {
    pub latest: Arc<Mutex<Option<Value>>>,
    child: Arc<Mutex<Option<Child>>>,
    stopped: Arc<AtomicBool>,
}
#[cfg(windows)]
fn desktop_executable() -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr};
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        Storage::Packaging::Appx::{GetPackagePathByFullName, GetPackagesByPackageFamily},
    };
    let family: Vec<u16> = "OpenAI.Codex_2p2nqsd0c76g0\0".encode_utf16().collect();
    let (mut count, mut length) = (0, 0);
    unsafe {
        if GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            ptr::null_mut(),
            &mut length,
            ptr::null_mut(),
        ) != ERROR_INSUFFICIENT_BUFFER
        {
            return None;
        }
        let mut names = vec![ptr::null_mut(); count as usize];
        let mut buffer = vec![0u16; length as usize];
        if GetPackagesByPackageFamily(
            family.as_ptr(),
            &mut count,
            names.as_mut_ptr(),
            &mut length,
            buffer.as_mut_ptr(),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        for name in names.into_iter().take(count as usize) {
            let mut size = 0;
            if GetPackagePathByFullName(name, &mut size, ptr::null_mut())
                != ERROR_INSUFFICIENT_BUFFER
            {
                continue;
            }
            let mut path = vec![0u16; size as usize];
            if GetPackagePathByFullName(name, &mut size, path.as_mut_ptr()) == ERROR_SUCCESS
                && size > 1
            {
                let binary = PathBuf::from(OsString::from_wide(&path[..size as usize - 1]))
                    .join("app/resources/codex.exe");
                if binary.is_file() {
                    return Some(binary);
                }
            }
        }
    }
    None
}
fn executable() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        static DESKTOP: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
        if let Some(binary) = DESKTOP
            .get_or_init(desktop_executable)
            .as_ref()
            .filter(|p| p.is_file())
        {
            return Some(binary.clone());
        }
    }
    let mut candidates = vec![];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("Programs/OpenAI/Codex/bin/codex.exe"));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(
            std::env::split_paths(&path)
                .map(|p| p.join(if cfg!(windows) { "codex.exe" } else { "codex" })),
        );
    }
    candidates.into_iter().find(|p| p.is_file())
}
fn normalized(v: &Value) -> Value {
    let window = |w: &Value| json!({"used_percent":w["usedPercent"],"window_minutes":w["windowDurationMins"],"resets_at":w["resetsAt"]});
    json!({"primary":window(&v["primary"]),"secondary":window(&v["secondary"]),"plan_type":v["planType"],"limit_id":v["limitId"]})
}
fn scoped_snapshot(result: &Value) -> Option<Value> {
    use sha2::{Digest, Sha256};
    let raw = result
        .pointer("/rateLimitsByLimitId/codex")
        .or_else(|| result.get("rateLimits"))?;
    let mut value = normalized(raw);
    if let Some(id) = result["accountId"].as_str().filter(|s| !s.is_empty()) {
        value["account_key"] = json!(format!(
            "{:x}",
            Sha256::digest(format!("qufu-account-v1:{id}"))
        ));
    }
    Some(value)
}
fn request(
    input: &mut ChildStdin,
    rx: &mpsc::Receiver<Value>,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value, ()> {
    writeln!(
        input,
        "{}",
        json!({"id":id,"method":method,"params":params})
    )
    .map_err(|_| ())?;
    input.flush().map_err(|_| ())?;
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    while let Some(left) = deadline.checked_duration_since(std::time::Instant::now()) {
        let v = rx.recv_timeout(left).map_err(|_| ())?;
        if v["id"].as_u64() == Some(id) {
            return v.get("result").cloned().ok_or(());
        }
    }
    Err(())
}
impl Feed {
    pub fn start(&self) {
        self.start_with(|_, _| {});
    }

    pub(crate) fn start_with(
        &self,
        mut on_reading: impl FnMut(&Value, Option<&Value>) + Send + 'static,
    ) {
        let feed = self.clone();
        std::thread::spawn(move || {
            while !feed.stopped.load(Ordering::Relaxed) {
                let next_poll = std::time::Instant::now() + POLL_INTERVAL;
                let reading = feed.connected().ok().flatten();
                feed.disconnect();
                if let Some((reading, reset_credits)) = reading {
                    if let Ok(mut latest) = feed.latest.lock() {
                        *latest = Some(reading.clone());
                    }
                    if !feed.stopped.load(Ordering::Relaxed) {
                        on_reading(&reading, reset_credits.as_ref());
                    }
                }
                while let Some(left) = next_poll.checked_duration_since(std::time::Instant::now()) {
                    if feed.is_stopped() {
                        return;
                    }
                    std::thread::sleep(left.min(Duration::from_secs(1)));
                }
            }
        });
    }
    fn connect(&self) -> Result<(ChildStdin, mpsc::Receiver<Value>), ()> {
        let exe = executable().ok_or(())?;
        let mut cmd = Command::new(exe);
        cmd.args(["app-server", "--listen", "stdio://"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("OPENAI_API_KEY");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd.spawn().map_err(|_| ())?;
        let mut input = child.stdin.take().ok_or(())?;
        let output = child.stdout.take().ok_or(())?;
        *self.child.lock().map_err(|_| ())? = Some(child);
        let (tx, rx) = mpsc::sync_channel(32);
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if tx.send(v).is_err() {
                        break;
                    }
                }
            }
        });
        request(
            &mut input,
            &rx,
            1,
            "initialize",
            json!({"clientInfo":{"name":"qufu_codex_dashboard","title":"Qufu Codex Dashboard","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":true}}),
        )?;
        writeln!(input, "{}", json!({"method":"initialized","params":{}})).map_err(|_| ())?;
        Ok((input, rx))
    }
    fn connected(&self) -> Result<Option<(Value, Option<Value>)>, ()> {
        let (mut input, rx) = self.connect()?;
        let mut result = request(&mut input, &rx, 2, "account/rateLimits/read", json!({}))?;
        let value = scoped_snapshot(&result).ok_or(())?;
        if value["primary"]["used_percent"].is_number()
            || value["secondary"]["used_percent"].is_number()
        {
            let reset_credits = result.get_mut("rateLimitResetCredits").map(Value::take);
            return Ok(Some((
                json!({"at":chrono::Utc::now().timestamp(),"value":value,"source":"Codex account/rateLimits/read","stale":false}),
                reset_credits,
            )));
        }
        Ok(None)
    }
    fn disconnect(&self) {
        if let Ok(mut p) = self.child.lock() {
            if let Some(mut c) = p.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
    }
    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
        self.disconnect();
    }
    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }
    pub fn snapshot(&self) -> Option<Value> {
        let mut v = self.latest.lock().ok()?.clone()?;
        v["stale"] = json!(chrono::Utc::now().timestamp() - v["at"].as_i64().unwrap_or(0) > 90);
        Some(v)
    }
}

pub fn native_usage(thread: Option<&str>) -> Result<Value, String> {
    let feed = Feed::default();
    let read = || -> Result<Value, String> {
        let (mut input, rx) = feed.connect().map_err(|_| "initialize_unavailable")?;
        let scope = |value: &Value| {
            scoped_snapshot(value).and_then(|v| v["account_key"].as_str().map(str::to_owned))
        };
        let before = request(&mut input, &rx, 2, "account/rateLimits/read", json!({}))
            .ok()
            .and_then(|v| scope(&v))
            .ok_or("account_unverified")?;
        let account = request(&mut input, &rx, 3, "account/usage/read", json!({}))
            .map_err(|_| "usage_rpc_unavailable")?;
        let mut result = json!({"observedAt":chrono::Utc::now().timestamp(),"scope":before,"summary":account["summary"],"dailyUsageBuckets":account["dailyUsageBuckets"],"threadUsage":null,"threadStatus":"not_requested"});
        if let Some(exe) = executable() {
            let mut version = Command::new(exe);
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                version.creation_flags(0x08000000);
            }
            if let Ok(output) = version.arg("--version").output() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(value) = stdout.trim().strip_prefix("codex-cli ") {
                    result["cliVersion"] = json!(value);
                }
            }
        }
        if let Some(thread) = thread {
            match request(
                &mut input,
                &rx,
                4,
                "account/usage/read",
                json!({"threadId":thread}),
            ) {
                Ok(v) if v["threadUsage"]["threadId"].as_str() == Some(thread) => {
                    result["threadUsage"] = v["threadUsage"].clone();
                    result["threadStatus"] = json!("available");
                }
                Ok(_) => result["threadStatus"] = json!("no_matching_thread_usage"),
                Err(_) => result["threadStatus"] = json!("thread_rpc_unavailable"),
            }
        }
        let after = request(&mut input, &rx, 5, "account/rateLimits/read", json!({}))
            .ok()
            .and_then(|v| scope(&v));
        if after.as_deref() != Some(&before) {
            return Err("account_changed_or_unverified".into());
        }
        Ok(result)
    }();
    feed.disconnect();
    read
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn account_scope_uses_only_explicit_snapshot_identity() {
        let raw = json!({"rateLimits":{"primary":{"windowDurationMins":10080,"usedPercent":16,"resetsAt":800000}}});
        assert!(scoped_snapshot(&raw).unwrap()["account_key"].is_null());
        let mut a = raw.clone();
        a["accountId"] = json!("synthetic-account-A");
        let mut b = raw.clone();
        b["accountId"] = json!("synthetic-account-B");
        let x = scoped_snapshot(&a).unwrap();
        assert_eq!(x["primary"]["window_minutes"], 10080);
        assert!(x["secondary"]["used_percent"].is_null());
        assert_eq!(x["account_key"].as_str().unwrap().len(), 64);
        assert_ne!(
            x["account_key"],
            scoped_snapshot(&b).unwrap()["account_key"]
        );
        assert!(!x.to_string().contains("synthetic-account-A"));
    }
    #[test]
    fn normalize_does_not_swap_windows() {
        let n = normalized(
            &json!({"planType":"pro","primary":{"usedPercent":42,"windowDurationMins":300,"resetsAt":100},"secondary":{"usedPercent":68,"windowDurationMins":10080,"resetsAt":200}}),
        );
        assert_eq!(n["primary"]["window_minutes"], 300);
        assert_eq!(n["plan_type"], "pro");
        assert_eq!(n["secondary"]["used_percent"], 68);
    }
}
