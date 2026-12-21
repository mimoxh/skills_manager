//! 工单 28：新版同步的自动同步运行时（启动同步与失败重试）。
//! 桌面正常模式在后台线程宿主，CLI `library-sync-watch` 在前台宿主；MCP 不宿主。

use crate::{error::AppResult, legacy_migration::LegacyLocations};
use serde_json::{json, Value};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// 触发与重试的时间参数；测试开关只在隔离运行时生效。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    pub poll: Duration,
    pub debounce: Duration,
    pub minute: Duration,
    pub retry_base: Duration,
    pub retry_cap: Duration,
}

fn duration_ms(value: Option<String>) -> Option<Duration> {
    value
        .and_then(|text| text.parse::<u64>().ok())
        .filter(|ms| *ms > 0)
        .map(Duration::from_millis)
}

pub fn timing_from(active: bool, get: impl Fn(&str) -> Option<String>) -> Timing {
    let mut timing = Timing {
        poll: Duration::from_millis(1_000),
        debounce: Duration::from_millis(5_000),
        minute: Duration::from_millis(60_000),
        retry_base: Duration::from_millis(30_000),
        retry_cap: Duration::from_millis(30_000 * 30),
    };
    if active {
        if let Some(value) = duration_ms(get("SKILLS_MANAGER_TEST_SYNC_POLL_MS")) {
            timing.poll = value;
        }
        if let Some(value) = duration_ms(get("SKILLS_MANAGER_TEST_SYNC_DEBOUNCE_MS")) {
            timing.debounce = value;
        }
        if let Some(value) = duration_ms(get("SKILLS_MANAGER_TEST_SYNC_MINUTE_MS")) {
            timing.minute = value;
        }
        if let Some(value) = duration_ms(get("SKILLS_MANAGER_TEST_SYNC_RETRY_MS")) {
            timing.retry_base = value;
        }
        timing.retry_cap = timing.retry_base.saturating_mul(30);
    }
    timing
}

pub fn timing() -> Timing {
    timing_from(crate::isolation::is_active(), |key| std::env::var(key).ok())
}

fn sync_configured(loc: &LegacyLocations) -> bool {
    crate::library_sync::sync_configured(loc)
}

fn trigger_label(trigger: &str) -> &str {
    match trigger {
        "startup" => "启动",
        "change" => "资源库变更",
        "retry" => "失败重试",
        "schedule" => "定时",
        "followUp" => "补传",
        other => other,
    }
}

/// 无 --json 时 watcher 输出的中文行。
pub fn describe_event(event: &Value) -> String {
    match event["event"].as_str().unwrap_or("") {
        "started" => format!(
            "新版自动同步已启动（定时间隔 {} 分钟）",
            event["intervalMinutes"]
        ),
        "idle" => "新版同步未配置，等待配置".to_string(),
        "syncStarted" => format!(
            "开始新版同步（触发：{}）",
            trigger_label(event["trigger"].as_str().unwrap_or(""))
        ),
        "syncFinished" => format!(
            "新版同步{}（触发：{}，上传 {} 项，下载 {} 项，待补传 {} 项）",
            if event["status"] == "ok" {
                "完成"
            } else {
                "需要确认"
            },
            trigger_label(event["trigger"].as_str().unwrap_or("")),
            event["uploaded"],
            event["downloaded"],
            event["pendingUploads"]
        ),
        "syncFailed" => format!(
            "新版同步失败（触发：{}）：{}，{} 毫秒后重试",
            trigger_label(event["trigger"].as_str().unwrap_or("")),
            event["error"].as_str().unwrap_or(""),
            event["retryInMs"]
        ),
        _ => event.to_string(),
    }
}

/// 全部同步数据的组合指纹（#28）：library.json、verifications.json、deletions.json、
/// library/mcp/servers 下每个文件（含文件名，按名排序），以及 library-sync.json 里
/// metaBase / decisions / mcpDecisions 三个字段的规范化序列化。缺失文件按空标记处理，
/// 这样 lastRunAt/lastResult/lastError 的写入不会触发变更。
fn library_fingerprint(loc: &LegacyLocations) -> Option<String> {
    let library = loc.data_dir.join("library");
    let mut parts: Vec<u8> = Vec::new();
    let mut push_file = |path: &std::path::Path, label: &str| {
        parts.extend_from_slice(label.as_bytes());
        parts.push(0);
        match std::fs::read(path) {
            Ok(bytes) => parts.extend_from_slice(&bytes),
            Err(_) => parts.extend_from_slice(b"<missing>"),
        }
        parts.push(0);
    };
    push_file(&library.join("library.json"), "library.json");
    push_file(&library.join("verifications.json"), "verifications.json");
    push_file(&library.join("deletions.json"), "deletions.json");
    let servers_dir = library.join("mcp/servers");
    if let Ok(entries) = std::fs::read_dir(&servers_dir) {
        let mut names: Vec<String> = entries
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
            .collect();
        names.sort();
        for name in names {
            push_file(&servers_dir.join(&name), &format!("mcp/servers/{name}"));
        }
    }
    let sync_path = loc.data_dir.join("library-sync.json");
    let sync_picked = std::fs::read(&sync_path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .map(|value| {
            let mut picked = serde_json::Map::new();
            for key in ["metaBase", "decisions", "mcpDecisions"] {
                picked.insert(
                    key.to_string(),
                    value.get(key).cloned().unwrap_or(serde_json::Value::Null),
                );
            }
            serde_json::to_string(&serde_json::Value::Object(picked)).unwrap_or_default()
        })
        .unwrap_or_else(|| "<missing>".to_string());
    parts.extend_from_slice(b"library-sync.json:picked");
    parts.push(0);
    parts.extend_from_slice(sync_picked.as_bytes());
    Some(crate::legacy_migration::sha256_bytes(&parts))
}

/// 自动同步主循环：启动后先同步一次；失败后按指数退避重试，直到 stop 置位。
pub fn run_loop(
    loc: &LegacyLocations,
    timing: &Timing,
    stop: &AtomicBool,
    mut emit: impl FnMut(&Value),
) -> AppResult<()> {
    let interval_at_start = crate::library_sync::sync_interval_minutes(loc);
    emit(&json!({"event": "started", "intervalMinutes": interval_at_start}));
    let mut idle_emitted = false;
    let mut startup_pending = true;
    let mut consecutive_failures: u32 = 0;
    let mut retry_at: Option<Instant> = None;
    let mut baseline = library_fingerprint(loc);
    let mut change_window_start: Option<Instant> = None;
    let mut last_sync_end: Option<Instant> = None;
    let mut followup_pending = false;
    loop {
        if stop.load(Ordering::SeqCst) {
            return Ok(());
        }
        if !sync_configured(loc) {
            if !idle_emitted {
                emit(&json!({"event": "idle", "reason": "notConfigured"}));
                idle_emitted = true;
            }
            std::thread::sleep(timing.poll);
            continue;
        }
        idle_emitted = false;
        let fingerprint = library_fingerprint(loc);
        if fingerprint != baseline && change_window_start.is_none() {
            change_window_start = Some(Instant::now());
        }
        let change_due =
            change_window_start.is_some_and(|start| start.elapsed() >= timing.debounce);
        let interval_minutes = crate::library_sync::sync_interval_minutes(loc);
        let schedule_due = interval_minutes > 0
            && last_sync_end
                .is_some_and(|end| end.elapsed() >= timing.minute.saturating_mul(interval_minutes));
        let trigger = if startup_pending {
            Some("startup")
        } else if retry_at.is_some_and(|at| Instant::now() >= at) {
            Some("retry")
        } else if change_due {
            Some("change")
        } else if schedule_due {
            Some("schedule")
        } else if followup_pending {
            Some("followUp")
        } else {
            None
        };
        if let Some(trigger) = trigger {
            startup_pending = false;
            retry_at = None;
            followup_pending = false;
            emit(&json!({"event": "syncStarted", "trigger": trigger}));
            match crate::library_sync::run_library_sync(loc) {
                Ok(report) => {
                    consecutive_failures = 0;
                    baseline = library_fingerprint(loc);
                    change_window_start = None;
                    last_sync_end = Some(Instant::now());
                    let pending_uploads = crate::library_sync::persisted_pending_upload_count(loc);
                    followup_pending = pending_uploads > 0 && trigger != "followUp";
                    emit(&json!({
                        "event": "syncFinished",
                        "trigger": trigger,
                        "status": report.status,
                        "uploaded": report.uploaded.len(),
                        "downloaded": report.downloaded.len(),
                        "pendingUploads": pending_uploads,
                    }));
                }
                Err(error) => {
                    consecutive_failures += 1;
                    baseline = library_fingerprint(loc);
                    change_window_start = None;
                    last_sync_end = Some(Instant::now());
                    let backoff = timing
                        .retry_base
                        .saturating_mul(2u32.saturating_pow(consecutive_failures - 1))
                        .min(timing.retry_cap);
                    retry_at = Some(Instant::now() + backoff);
                    let pending_uploads = crate::library_sync::persisted_pending_upload_count(loc);
                    emit(&json!({
                        "event": "syncFailed",
                        "trigger": trigger,
                        "error": error.to_string(),
                        "pendingUploads": pending_uploads,
                        "retryInMs": backoff.as_millis() as u64,
                    }));
                }
            }
        }
        std::thread::sleep(timing.poll);
    }
}

/// 桌面正常模式的后台宿主：随应用进程存活，错误只记录日志，永不 panic。
#[cfg_attr(test, allow(dead_code))]
pub fn spawn_background(loc: LegacyLocations) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let stop = AtomicBool::new(false);
        let timing = timing();
        if let Err(error) = run_loop(&loc, &timing, &stop, |event| {
            eprintln!("[skills-manager] {}", describe_event(event));
        }) {
            eprintln!("[skills-manager] 自动同步运行时退出：{error}");
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_ignores_test_env_when_isolation_inactive() {
        let timing = timing_from(false, |_| Some("1".to_string()));
        assert_eq!(timing.poll, Duration::from_millis(1_000));
        assert_eq!(timing.debounce, Duration::from_millis(5_000));
        assert_eq!(timing.minute, Duration::from_millis(60_000));
        assert_eq!(timing.retry_base, Duration::from_millis(30_000));
        assert_eq!(timing.retry_cap, Duration::from_millis(900_000));
    }

    #[test]
    fn timing_applies_test_env_when_isolation_active() {
        let timing = timing_from(true, |key| match key {
            "SKILLS_MANAGER_TEST_SYNC_POLL_MS" => Some("50".to_string()),
            "SKILLS_MANAGER_TEST_SYNC_DEBOUNCE_MS" => Some("400".to_string()),
            "SKILLS_MANAGER_TEST_SYNC_MINUTE_MS" => Some("500".to_string()),
            "SKILLS_MANAGER_TEST_SYNC_RETRY_MS" => Some("250".to_string()),
            _ => None,
        });
        assert_eq!(timing.poll, Duration::from_millis(50));
        assert_eq!(timing.debounce, Duration::from_millis(400));
        assert_eq!(timing.minute, Duration::from_millis(500));
        assert_eq!(timing.retry_base, Duration::from_millis(250));
        assert_eq!(timing.retry_cap, Duration::from_millis(7_500));
    }

    #[test]
    fn timing_ignores_invalid_values_when_active() {
        let timing = timing_from(true, |key| {
            if key == "SKILLS_MANAGER_TEST_SYNC_POLL_MS" {
                Some("0".to_string())
            } else {
                Some("not-a-number".to_string())
            }
        });
        assert_eq!(timing.poll, Duration::from_millis(1_000));
        assert_eq!(timing.retry_base, Duration::from_millis(30_000));
    }
}
