#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
fn write_report(output: &str, report: Result<serde_json::Value, String>) {
    let result = report.and_then(|value| {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
            .map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(file, &value).map_err(|e| e.to_string())
    });
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "--weekly-replay") {
        let [_, _, backup, end, out, rest @ ..] = args.as_slice() else {
            std::process::exit(2)
        };
        let Ok(end) = end.parse::<i64>() else {
            std::process::exit(2)
        };
        if rest.len() > 1
            || rest.first().is_some_and(|path| {
                !qufu_dashboard::pricing::load_cached_tariff(std::path::Path::new(path))
            })
        {
            std::process::exit(2);
        }
        let report =
            qufu_dashboard::limits::replay_weekly_backup(std::path::Path::new(backup), end).map(
                |mut report| {
                    report["tariffGeneration"] =
                        serde_json::json!(qufu_dashboard::pricing::tariff_generation());
                    report
                },
            );
        write_report(out, report);
        return;
    }
    if args.get(1).is_some_and(|arg| arg == "--period-report") {
        let [_, _, directory, scope, start, end, out, rest @ ..] = args.as_slice() else {
            std::process::exit(2)
        };
        let (Ok(start), Ok(end)) = (start.parse::<i64>(), end.parse::<i64>()) else {
            std::process::exit(2)
        };
        let subscription_fee = rest
            .first()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.);
        if start >= end || rest.len() > 1 || (!rest.is_empty() && subscription_fee.is_none()) {
            std::process::exit(2)
        }
        write_report(
            out,
            qufu_dashboard::limits::period_report(
                std::path::Path::new(directory),
                scope,
                start,
                end,
            )
            .map(|mut report| {
                report["userSuppliedSubscriptionUsd"] = serde_json::json!(subscription_fee);
                report
            }),
        );
        return;
    }
    if args.get(1).map(String::as_str) == Some("--usage-diagnose") {
        let Some(out) = args.get(2) else {
            std::process::exit(2)
        };
        let Some(dir) = std::env::var_os("QUFU_DIAGNOSTICS_DIR")
            .map(std::path::PathBuf::from)
            .or_else(|| {
                std::env::var_os("APPDATA")
                    .map(|v| std::path::PathBuf::from(v).join("com.qufu.codexdashboard"))
            })
        else {
            std::process::exit(2)
        };
        let report = qufu_dashboard::native_usage::report(
            &dir.join("quota-learning.sqlite3"),
            args.get(3).map(String::as_str),
        );
        write_report(out, Ok(report));
        return;
    }
    if std::env::args().any(|a| a == "--prices-diagnose") {
        if let Some(path) = std::env::args().nth(2) {
            let path = std::path::PathBuf::from(path);
            let parent = path.parent().unwrap();
            qufu_dashboard::pricing::start(parent.to_path_buf());
            for _ in 0..40 {
                if !qufu_dashboard::pricing::info()["checking"]
                    .as_bool()
                    .unwrap_or(false)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(500));
            }
            std::fs::write(
                path,
                serde_json::to_vec_pretty(&qufu_dashboard::pricing::info()).unwrap(),
            )
            .unwrap();
        }
        return;
    }
    if std::env::args().any(|a| a == "--quota-diagnose") {
        let feed = qufu_dashboard::quota::Feed::default();
        feed.start();
        let mut result = None;
        for _ in 0..60 {
            if let Some(v) = feed.snapshot() {
                result = Some(v);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        feed.stop();
        if let Some(p) = std::env::args().nth(2) {
            std::fs::write(p, serde_json::to_vec_pretty(&result).unwrap()).unwrap();
        }
        if result.is_none() {
            std::process::exit(1);
        }
        return;
    }
    if std::env::args().any(|a| a == "--diagnose") {
        match qufu_dashboard::diagnose() {
            Ok(v) => {
                if let Some(p) = std::env::args().nth(2) {
                    std::fs::write(p, serde_json::to_vec_pretty(&v).unwrap()).unwrap();
                }
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    qufu_dashboard::run();
}
