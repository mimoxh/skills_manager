//! 工单 28 S1：断网后重启实例甲，恢复联网自动补传到实例乙；只通过真实程序子进程验收。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM25TEST";
const SECRET_KEY: &str = "fake-secret-sm25-do-not-use";
/// 停掉本地 S3 后等待同步失败的时间。Windows 回环连接在并行跑整个测试二进制时，
/// 失败可能要等 TCP 重试/重置（实测 3.5s 到约 25.6s；单独跑通常不到 1s），
/// 不是文件锁或 watcher 启动慢，因此留足余量，避免 20s 误报超时。
const STOPPED_S3_WAIT: Duration = Duration::from_secs(60);

fn isolation_scaffold(iso: &Path) {
    for dir in [
        "home",
        "data",
        "hub",
        "tmp",
        "secrets",
        "home/.config",
        "home/.local/share",
        "home/.cache",
        "data/webview",
    ] {
        fs::create_dir_all(iso.join(dir)).unwrap();
    }
    if cfg!(windows) {
        fs::create_dir_all(iso.join("home/AppData/Roaming")).unwrap();
        fs::create_dir_all(iso.join("home/AppData/Local")).unwrap();
    }
}

fn isolated_instance(root: &Path, name: &str) -> PathBuf {
    let iso = root.join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    iso
}

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SM25_AK")
        .env_remove("SM25_SK");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

fn configure(
    iso: &Path,
    endpoint: &str,
    bucket: &str,
    extra_args: &[&str],
    extra_envs: &[(&str, &str)],
) -> Output {
    let mut args = vec![
        "library-sync-config",
        "--endpoint",
        endpoint,
        "--bucket",
        bucket,
        "--access-key-id-env",
        "SM25_AK",
        "--secret-access-key-env",
        "SM25_SK",
    ];
    args.extend_from_slice(extra_args);
    args.push("--json");
    let mut envs = vec![("SM25_AK", ACCESS_KEY), ("SM25_SK", SECRET_KEY)];
    envs.extend_from_slice(extra_envs);
    run_with_env(&args, iso, &envs)
}

fn configure_ok(
    iso: &Path,
    endpoint: &str,
    bucket: &str,
    extra_args: &[&str],
    extra_envs: &[(&str, &str)],
) {
    let output = confirm::write(|| configure(iso, endpoint, bucket, extra_args, extra_envs));
    json_stdout(&output, "library-sync-config");
}

fn add_skill(iso: &Path, directory: &str, skill: &str, version: &str, marker: &str) -> String {
    let source = iso.join("inbox").join(directory);
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("SKILL.md"),
        format!(
            "---\nname: {skill}\ndescription: {skill} description\nversion: \"{version}\"\n---\n\nBody {marker}\n"
        ),
    )
    .unwrap();
    fs::write(source.join("reference.md"), format!("reference {marker}\n")).unwrap();
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], iso));
    let added = json_stdout(&output, "library-add");
    added["revision"]
        .as_str()
        .expect("修订应为字符串")
        .to_string()
}

fn placement_matches(
    item: &Value,
    skill: &str,
    variant: &str,
    version: &str,
    revision: &str,
) -> bool {
    item["skill"] == skill
        && item["variant"] == variant
        && item["version"] == version
        && item["revision"] == revision
}

fn revision_entry<'a>(skill_entry: &'a Value, revision: &str) -> &'a Value {
    let variant = skill_entry["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("应有 general 变体");
    let version = variant["versions"]
        .as_array()
        .expect("versions 应为数组")
        .iter()
        .find(|version| version["version"] == "1.2.0")
        .expect("应有 1.2.0 版本");
    version["revisions"]
        .as_array()
        .expect("revisions 应为数组")
        .iter()
        .find(|entry| entry["revision"] == revision)
        .expect("应有目标修订")
}

struct Watcher {
    child: Child,
    rx: mpsc::Receiver<Value>,
    stderr: Arc<Mutex<String>>,
    seen: Vec<Value>,
}

impl Watcher {
    fn spawn(iso: &Path) -> Watcher {
        Self::spawn_with(iso, &[])
    }

    fn spawn_with(iso: &Path, envs: &[(&str, &str)]) -> Watcher {
        let mut command = Command::new(BIN);
        command
            .args(["library-sync-watch", "--json"])
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env("SKILLS_MANAGER_TEST_SYNC_POLL_MS", "50")
            .env("SKILLS_MANAGER_TEST_SYNC_DEBOUNCE_MS", "400")
            .env("SKILLS_MANAGER_TEST_SYNC_RETRY_MS", "250")
            .env_remove("SKILLS_MANAGER_TEST_SYNC_MINUTE_MS")
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in envs {
            command.env(key, value);
        }
        let mut child = command.spawn().expect("启动 library-sync-watch 失败");
        let stdout = child.stdout.take().expect("watcher stdout 应已接管");
        let stderr_pipe = child.stderr.take().expect("watcher stderr 应已接管");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<Value>(&line) {
                    Ok(value) => {
                        if tx.send(value).is_err() {
                            break;
                        }
                    }
                    Err(error) => panic!("watcher 输出行不是 JSON：{error}\n{line}"),
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let stderr_writer = Arc::clone(&stderr);
        std::thread::spawn(move || {
            for line in BufReader::new(stderr_pipe).lines() {
                let Ok(line) = line else { break };
                let mut buffer = stderr_writer.lock().expect("stderr 缓冲锁中毒");
                buffer.push_str(&line);
                buffer.push('\n');
            }
        });
        Watcher {
            child,
            rx,
            stderr,
            seen: Vec::new(),
        }
    }

    fn seen(&self) -> Vec<Value> {
        self.seen.clone()
    }

    fn count_seen(&self, pred: impl Fn(&Value) -> bool) -> usize {
        self.seen.iter().filter(|event| pred(event)).count()
    }

    /// 在给定时长内收集事件（存入 seen），返回这段时间新到的事件。
    fn collect_for(&mut self, duration: Duration) -> Vec<Value> {
        let deadline = Instant::now() + duration;
        let mut collected = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                // 收尾：把已到达的事件尽量收进来
                while let Ok(value) = self.rx.try_recv() {
                    self.seen.push(value.clone());
                    collected.push(value);
                }
                return collected;
            }
            match self.rx.recv_timeout(remaining) {
                Ok(value) => {
                    self.seen.push(value.clone());
                    collected.push(value);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "watcher 输出结束（进程已退出）；stderr={}",
                        self.stderr.lock().expect("stderr 缓冲锁中毒")
                    );
                }
            }
        }
    }

    fn wait_event(&mut self, pred: impl Fn(&Value) -> bool, timeout: Duration) -> Value {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "watcher 等待事件超时；stderr={}",
                self.stderr.lock().expect("stderr 缓冲锁中毒")
            );
            match self
                .rx
                .recv_timeout(remaining.min(Duration::from_millis(200)))
            {
                Ok(value) => {
                    self.seen.push(value.clone());
                    if pred(&value) {
                        return value;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(Some(status)) = self.child.try_wait() {
                        panic!(
                            "watcher 进程已退出（{status}）；stderr={}",
                            self.stderr.lock().expect("stderr 缓冲锁中毒")
                        );
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "watcher 输出结束（进程已退出）；stderr={}",
                        self.stderr.lock().expect("stderr 缓冲锁中毒")
                    );
                }
            }
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn device_id(iso: &Path) -> String {
    let output = run(&["library-sync-status", "--json"], iso);
    let status = json_stdout(&output, "library-sync-status");
    status["deviceId"]
        .as_str()
        .expect("deviceId 应为字符串")
        .to_string()
}

fn device_puts(s3: &LocalS3, device_id: &str) -> usize {
    let json_key = format!("skills-manager-v2/devices/{device_id}.json");
    let bin_key = format!("skills-manager-v2/devices/{device_id}.bin");
    s3.requests()
        .iter()
        .filter(|request| {
            request.op == "PutObject"
                && request
                    .key
                    .as_deref()
                    .is_some_and(|key| key == json_key || key == bin_key)
        })
        .count()
}

/// 交叉检查：format.json 的 GetObject 开启一次同步会话，devices/ 的 PutObject 关闭它；
/// 会话未关闭时再开新会话即两次同步交错。
fn assert_no_interleaving(requests: &[local_s3::RecordedRequest]) {
    let mut open = false;
    for request in requests {
        let key = request.key.as_deref().unwrap_or("");
        if request.op == "GetObject" && key == "skills-manager-v2/format.json" {
            assert!(!open, "两次同步的请求序列交错：{requests:?}");
            open = true;
        }
        if request.op == "PutObject" && key.starts_with("skills-manager-v2/devices/") {
            open = false;
        }
    }
}

#[test]
fn offline_revision_is_uploaded_after_restart_once_bucket_service_returns() {
    let temp = tempfile::tempdir().unwrap();
    let mut s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let mut watcher = Watcher::spawn(&iso_a);
    let started = watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["status"] == "ok",
        Duration::from_secs(20),
    );
    assert_eq!(
        started["trigger"], "startup",
        "首次同步应由 startup 触发：{started}"
    );

    s3.stop();

    let revision = add_skill(
        &iso_a,
        "offline-skill",
        "offline-skill",
        "1.2.0",
        "sm25-offline",
    );
    assert!(revision.starts_with("sha256:"));

    drop(watcher);
    let mut watcher = Watcher::spawn(&iso_a);
    let failed = watcher.wait_event(|event| event["event"] == "syncFailed", STOPPED_S3_WAIT);
    assert!(
        failed["error"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "syncFailed 应带已脱敏错误：{failed}"
    );

    s3.resume();

    let finished = watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["uploaded"].as_u64().unwrap_or(0) >= 1,
        Duration::from_secs(30),
    );
    assert_eq!(finished["status"], "ok", "补传同步应成功：{finished}");
    drop(watcher);

    let output = run(&["library-sync", "--json"], &iso_b);
    let report_b = json_stdout(&output, "B library-sync");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "offline-skill", "general", "1.2.0", &revision)),
        "B downloaded 应包含修订 {revision}：{report_b}"
    );

    let output = run(&["library-list", "--json"], &iso_b);
    let list_b = json_stdout(&output, "B library-list");
    let skill_b = list_b["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .find(|skill| skill["name"] == "offline-skill")
        .expect("B 应看到 offline-skill");
    let listed_revision = revision_entry(skill_b, &revision);
    assert_eq!(listed_revision["integrity"], "ok");
    assert_eq!(listed_revision["distributable"], true);
}

#[test]
fn watcher_syncs_once_on_startup() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let revision = add_skill(
        &iso_a,
        "startup-skill",
        "startup-skill",
        "1.2.0",
        "sm25-startup",
    );

    let mut watcher = Watcher::spawn(&iso_a);
    let finished = watcher.wait_event(
        |event| {
            event["event"] == "syncFinished"
                && event["trigger"] == "startup"
                && event["uploaded"].as_u64().unwrap_or(0) >= 1
        },
        Duration::from_secs(20),
    );
    assert_eq!(finished["status"], "ok", "启动同步应成功：{finished}");
    watcher.collect_for(Duration::from_secs(2));

    let started_count = watcher.count_seen(|event| event["event"] == "syncStarted");
    assert_eq!(
        started_count,
        1,
        "启动后应只有一次 syncStarted：{:?}",
        watcher.seen()
    );
    let device = device_id(&iso_a);
    assert_eq!(device_puts(&s3, &device), 1, "一次同步应只写一次设备清单");

    // 一次性操作名转储：确认本地 S3 记录的操作名（供交错检查与设备清单统计使用）。
    let mut ops: Vec<String> = s3
        .requests()
        .iter()
        .map(|request| {
            format!(
                "{}{}{}",
                request.op,
                request.key.as_deref().unwrap_or("-"),
                if request.query.is_empty() {
                    String::new()
                } else {
                    format!("?{}", request.query)
                }
            )
        })
        .collect();
    ops.dedup();
    println!("S2 op dump: {ops:?}");
    assert!(
        s3.requests().iter().any(|request| request.op == "GetObject"
            && request.key.as_deref() == Some("skills-manager-v2/format.json")),
        "应记录到 format.json 的 GetObject"
    );
    assert!(
        s3.requests().iter().any(|request| request.op == "PutObject"
            && request
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("skills-manager-v2/devices/"))),
        "应记录到设备清单的 PutObject"
    );
    drop(watcher);

    let output = run(&["library-sync", "--json"], &iso_b);
    let report_b = json_stdout(&output, "B library-sync");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "startup-skill", "general", "1.2.0", &revision)),
        "B downloaded 应包含修订 {revision}：{report_b}"
    );
}

#[test]
fn library_change_triggers_one_sync_within_coalescing_window() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let mut watcher =
        Watcher::spawn_with(&iso_a, &[("SKILLS_MANAGER_TEST_SYNC_DEBOUNCE_MS", "3000")]);
    watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["trigger"] == "startup",
        Duration::from_secs(20),
    );

    let device = device_id(&iso_a);
    let baseline_puts = device_puts(&s3, &device);
    let t0 = Instant::now();

    let mut revisions = Vec::new();
    for index in 1..=3 {
        revisions.push(add_skill(
            &iso_a,
            &format!("change-skill-{index}"),
            &format!("change-skill-{index}"),
            "1.2.0",
            &format!("sm25-change-{index}"),
        ));
    }

    let started = watcher.wait_event(
        |event| event["event"] == "syncStarted" && event["trigger"] == "change",
        Duration::from_secs(13),
    );
    let started_at = Instant::now();
    assert!(
        started_at.duration_since(t0) <= Duration::from_millis(3000 + 5000),
        "change 同步应在合并窗口到期后很快开始：{started}"
    );
    let finished = watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["trigger"] == "change",
        Duration::from_secs(10),
    );
    assert_eq!(
        finished["uploaded"].as_u64(),
        Some(3),
        "合并窗口内 3 个修订应一次上传：{finished}"
    );

    watcher.collect_for(Duration::from_millis(9000));
    let change_starts =
        watcher.count_seen(|event| event["event"] == "syncStarted" && event["trigger"] == "change");
    assert_eq!(
        change_starts,
        1,
        "合并窗口内多次变更应只触发一次 change 同步：{:?}",
        watcher.seen()
    );
    assert_eq!(
        device_puts(&s3, &device),
        baseline_puts + 1,
        "change 同步应只再写一次设备清单"
    );
    drop(watcher);

    let output = run(&["library-sync", "--json"], &iso_b);
    let report_b = json_stdout(&output, "B library-sync");
    let downloaded = report_b["downloaded"]
        .as_array()
        .expect("downloaded 应为数组");
    for (index, revision) in revisions.iter().enumerate() {
        let skill = format!("change-skill-{}", index + 1);
        assert!(
            downloaded
                .iter()
                .any(|item| placement_matches(item, &skill, "general", "1.2.0", revision)),
            "B downloaded 应包含 {skill} 修订 {revision}：{report_b}"
        );
    }
}

fn list_contains_revision(iso: &Path, skill: &str, revision: &str) -> bool {
    let output = run(&["library-list", "--json"], iso);
    let list = json_stdout(&output, "library-list");
    list["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .filter(|entry| entry["name"] == skill)
        .any(|entry| {
            entry["variants"]
                .as_array()
                .expect("variants 应为数组")
                .iter()
                .flat_map(|variant| variant["versions"].as_array().expect("versions 应为数组"))
                .flat_map(|version| version["revisions"].as_array().expect("revisions 应为数组"))
                .any(|entry| entry["revision"] == revision)
        })
}

#[test]
fn scheduled_sync_runs_at_configured_interval_and_can_be_turned_off() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let output = confirm::write(|| run(
        &["library-sync-config", "--interval", "1", "--json"],
        &iso_a,
    ));
    let config = json_stdout(&output, "library-sync-config --interval 1");
    assert_eq!(
        config["intervalMinutes"], 1,
        "配置输出应含 intervalMinutes 1：{config}"
    );
    let output = run(&["library-sync-status", "--json"], &iso_a);
    let status = json_stdout(&output, "library-sync-status");
    assert_eq!(
        status["intervalMinutes"], 1,
        "状态输出应含 intervalMinutes 1：{status}"
    );

    let mut watcher = Watcher::spawn_with(&iso_a, &[("SKILLS_MANAGER_TEST_SYNC_MINUTE_MS", "500")]);
    let started_event =
        watcher.wait_event(|event| event["event"] == "started", Duration::from_secs(10));
    assert_eq!(
        started_event["intervalMinutes"], 1,
        "started 事件应报告实际间隔：{started_event}"
    );
    watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["trigger"] == "startup",
        Duration::from_secs(20),
    );

    let revision_r1 = add_skill(
        &iso_b,
        "schedule-skill-r1",
        "schedule-skill-r1",
        "1.2.0",
        "sm25-sched-r1",
    );
    let output = run(&["library-sync", "--json"], &iso_b);
    json_stdout(&output, "B library-sync R1");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "5 秒内 A 应通过定时同步看到 R1");
        watcher.wait_event(
            |event| event["event"] == "syncFinished" && event["trigger"] == "schedule",
            remaining,
        );
        if list_contains_revision(&iso_a, "schedule-skill-r1", &revision_r1) {
            break;
        }
    }
    assert!(
        watcher
            .count_seen(|event| event["event"] == "syncStarted" && event["trigger"] == "schedule")
            >= 1,
        "应观察到 schedule 触发的 syncStarted"
    );

    let output = confirm::write(|| run(
        &["library-sync-config", "--interval", "off", "--json"],
        &iso_a,
    ));
    let config = json_stdout(&output, "library-sync-config --interval off");
    assert_eq!(
        config["intervalMinutes"], 0,
        "关闭后配置输出 intervalMinutes 应为 0：{config}"
    );

    watcher.collect_for(Duration::from_millis(1500));
    let schedule_starts_at_off = watcher
        .count_seen(|event| event["event"] == "syncStarted" && event["trigger"] == "schedule");

    let revision_r2 = add_skill(
        &iso_b,
        "schedule-skill-r2",
        "schedule-skill-r2",
        "1.2.0",
        "sm25-sched-r2",
    );
    let output = run(&["library-sync", "--json"], &iso_b);
    json_stdout(&output, "B library-sync R2");

    watcher.collect_for(Duration::from_secs(4));
    let schedule_starts_after = watcher
        .count_seen(|event| event["event"] == "syncStarted" && event["trigger"] == "schedule");
    assert_eq!(
        schedule_starts_after,
        schedule_starts_at_off,
        "关闭定时后不应再有 schedule 触发：{:?}",
        watcher.seen()
    );
    assert!(
        !list_contains_revision(&iso_a, "schedule-skill-r2", &revision_r2),
        "定时关闭后 A 不应看到 R2"
    );
    drop(watcher);

    for value in ["0", "abc", "1441"] {
        let state_path = iso_a.join("data/library-sync.json");
        let before = std::fs::read(&state_path).expect("library-sync.json 应存在");
        let output = run(
            &["library-sync-config", "--interval", value, "--json"],
            &iso_a,
        );
        assert_eq!(
            output.status.code(),
            Some(1),
            "--interval {value} 应退出 1：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let after = std::fs::read(&state_path).expect("library-sync.json 应存在");
        assert_eq!(
            before, after,
            "--interval {value} 不得改动 library-sync.json"
        );
    }
}

fn wait_for_request(
    s3: &LocalS3,
    pred: impl Fn(&local_s3::RecordedRequest) -> bool,
    timeout: Duration,
) {
    let deadline = Instant::now() + timeout;
    loop {
        if s3.requests().iter().any(|request| pred(request)) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "等待 S3 请求超时：{:?}",
            s3.requests()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn manual_sync_during_auto_sync_waits_and_does_not_interleave() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    configure_ok(
        &iso_a,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );
    add_skill(
        &iso_a,
        "serial-skill",
        "serial-skill",
        "1.2.0",
        "sm25-serial",
    );
    s3.set_delay_ms(150);

    let mut watcher = Watcher::spawn(&iso_a);
    wait_for_request(
        &s3,
        |request| {
            request.op == "GetObject"
                && request.key.as_deref() == Some("skills-manager-v2/format.json")
        },
        Duration::from_secs(10),
    );

    let output = run(&["library-sync", "--json"], &iso_a);
    let manual = json_stdout(&output, "手动 library-sync");
    assert_eq!(manual["status"], "ok", "手动同步应成功：{manual}");

    watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["trigger"] == "startup",
        Duration::from_secs(20),
    );
    drop(watcher);

    assert_no_interleaving(&s3.requests());
}

fn status_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-status", "--json"], iso);
    json_stdout(&output, label)
}

#[test]
fn offline_change_is_queued_persistently_across_restart() {
    let temp = tempfile::tempdir().unwrap();
    let mut s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    configure_ok(
        &iso_a,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );

    s3.stop();
    let mut watcher = Watcher::spawn(&iso_a);
    watcher.wait_event(|event| event["event"] == "syncFailed", STOPPED_S3_WAIT);

    let revision = add_skill(
        &iso_a,
        "queued-skill",
        "queued-skill",
        "1.2.0",
        "sm25-queued",
    );
    watcher.wait_event(
        |event| event["event"] == "syncFailed" && event["pendingUploads"].as_u64() == Some(1),
        STOPPED_S3_WAIT,
    );
    drop(watcher);

    let status = status_json(&iso_a, "离线状态（首次）");
    assert_eq!(
        status["pendingUploadCount"].as_u64(),
        Some(1),
        "待补传应为 1：{status}"
    );
    let items = status["pendingUploads"]
        .as_array()
        .expect("pendingUploads 应为数组");
    assert_eq!(items.len(), 1, "待补传数组应有 1 项：{status}");
    let item = &items[0];
    assert_eq!(item["revision"], revision, "队列项修订：{item}");
    assert_eq!(item["skill"], "queued-skill", "队列项技能：{item}");
    assert_eq!(item["variant"], "general", "队列项变体：{item}");
    assert_eq!(item["version"], "1.2.0", "队列项版本：{item}");
    let attempts_n1 = item["attempts"].as_u64().expect("attempts 应为数字");
    assert!(attempts_n1 >= 1, "attempts 应至少 1：{item}");
    let enqueued_e1 = item["enqueuedAt"]
        .as_str()
        .expect("enqueuedAt 应非空")
        .to_string();
    assert!(
        item["lastError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "lastError 应非空：{item}"
    );
    assert!(
        item["lastAttemptAt"].as_str().is_some(),
        "lastAttemptAt 应非空：{item}"
    );

    let mut watcher = Watcher::spawn(&iso_a);
    watcher.wait_event(|event| event["event"] == "syncFailed", STOPPED_S3_WAIT);
    drop(watcher);

    let status = status_json(&iso_a, "离线状态（重启后）");
    let items = status["pendingUploads"]
        .as_array()
        .expect("pendingUploads 应为数组");
    assert_eq!(items.len(), 1, "重启后队列仍应只有 1 项：{status}");
    let item = &items[0];
    assert!(
        item["attempts"].as_u64().expect("attempts 应为数字") > attempts_n1,
        "重启重试后 attempts 应递增（此前 {attempts_n1}）：{item}"
    );
    assert_eq!(
        item["enqueuedAt"].as_str(),
        Some(enqueued_e1.as_str()),
        "enqueuedAt 应跨重启保留：{item}"
    );
}

#[test]
fn queue_is_drained_after_connectivity_returns() {
    let temp = tempfile::tempdir().unwrap();
    let mut s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    s3.stop();
    let mut watcher = Watcher::spawn(&iso_a);
    watcher.wait_event(|event| event["event"] == "syncFailed", STOPPED_S3_WAIT);
    let revision = add_skill(&iso_a, "drain-skill", "drain-skill", "1.2.0", "sm25-drain");
    watcher.wait_event(
        |event| event["event"] == "syncFailed" && event["pendingUploads"].as_u64() == Some(1),
        STOPPED_S3_WAIT,
    );
    let status = status_json(&iso_a, "补传前状态");
    assert!(
        status["pendingUploads"][0]["attempts"]
            .as_u64()
            .expect("attempts 应为数字")
            >= 1,
        "补传前 attempts 应至少 1：{status}"
    );

    s3.resume();
    let finished = watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["pendingUploads"].as_u64() == Some(0),
        Duration::from_secs(30),
    );
    assert_eq!(finished["status"], "ok", "恢复后同步应成功：{finished}");
    drop(watcher);

    let status = status_json(&iso_a, "补传后状态");
    assert_eq!(
        status["pendingUploadCount"].as_u64(),
        Some(0),
        "补传后待补传应为 0：{status}"
    );
    assert!(
        status["pendingUploads"]
            .as_array()
            .expect("pendingUploads 应为数组")
            .is_empty(),
        "补传后队列应为空：{status}"
    );

    let output = run(&["library-sync", "--json"], &iso_b);
    let report_b = json_stdout(&output, "B library-sync");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "drain-skill", "general", "1.2.0", &revision)),
        "B downloaded 应包含修订 {revision}：{report_b}"
    );
}

#[test]
fn failed_upload_stays_queued_and_is_retried_until_it_succeeds() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let mut watcher = Watcher::spawn(&iso_a);
    watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["trigger"] == "startup",
        Duration::from_secs(20),
    );

    s3.set_read_only("nas-skills", true);
    let revision = add_skill(
        &iso_a,
        "readonly-skill",
        "readonly-skill",
        "1.2.0",
        "sm25-readonly",
    );

    for _ in 1..=2 {
        watcher.wait_event(
            |event| event["event"] == "syncFailed" && event["pendingUploads"].as_u64() == Some(1),
            Duration::from_secs(20),
        );
    }

    let status = status_json(&iso_a, "只读期间状态");
    let items = status["pendingUploads"]
        .as_array()
        .expect("pendingUploads 应为数组");
    assert_eq!(items.len(), 1, "只读期间队列应保留 1 项：{status}");
    let item = &items[0];
    assert_eq!(item["revision"], revision, "队列项应为新修订：{item}");
    assert!(
        item["attempts"].as_u64().expect("attempts 应为数字") >= 2,
        "两次失败后 attempts 应至少 2：{item}"
    );
    assert!(
        item["lastError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "lastError 应非空：{item}"
    );

    s3.set_read_only("nas-skills", false);
    let finished = watcher.wait_event(
        |event| {
            event["event"] == "syncFinished"
                && event["pendingUploads"].as_u64() == Some(0)
                && event["uploaded"].as_u64().unwrap_or(0) >= 1
        },
        Duration::from_secs(30),
    );
    assert_eq!(finished["status"], "ok", "解除只读后同步应成功：{finished}");
    drop(watcher);

    let status = status_json(&iso_a, "解除只读后状态");
    assert_eq!(
        status["pendingUploadCount"].as_u64(),
        Some(0),
        "成功后待补传应为 0：{status}"
    );

    let output = run(&["library-sync", "--json"], &iso_b);
    let report_b = json_stdout(&output, "B library-sync");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "readonly-skill", "general", "1.2.0", &revision)),
        "B downloaded 应包含修订 {revision}：{report_b}"
    );
}

fn spawn_sync(iso: &Path) -> Child {
    Command::new(BIN)
        .args(["library-sync", "--json"])
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("启动 library-sync 子进程失败")
}

#[test]
fn two_sync_processes_never_overlap() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    configure_ok(
        &iso_a,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );
    add_skill(
        &iso_a,
        "concurrent-skill",
        "concurrent-skill",
        "1.2.0",
        "sm25-concurrent",
    );
    s3.set_delay_ms(150);

    let p1 = spawn_sync(&iso_a);
    wait_for_request(
        &s3,
        |request| {
            request.op == "GetObject"
                && request.key.as_deref() == Some("skills-manager-v2/format.json")
        },
        Duration::from_secs(10),
    );
    let p2 = spawn_sync(&iso_a);

    let output1 = p1.wait_with_output().expect("等待 P1 失败");
    let output2 = p2.wait_with_output().expect("等待 P2 失败");
    for (label, output) in [("P1", &output1), ("P2", &output2)] {
        let report = json_stdout(output, label);
        assert_eq!(report["status"], "ok", "{label} 同步应成功：{report}");
    }

    assert_no_interleaving(&s3.requests());
}

fn mcp_roundtrip(
    stdin: &mut impl std::io::Write,
    stdout: &mut BufReader<std::process::ChildStdout>,
    request: Value,
) -> Value {
    writeln!(stdin, "{request}").unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    let read = stdout.read_line(&mut line).unwrap();
    assert!(read > 0, "MCP 响应意外结束");
    serde_json::from_str(&line).unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}\n{line}"))
}

fn mcp_sync_status(iso: &Path) -> Value {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    mcp_roundtrip(
        &mut stdin,
        &mut stdout,
        serde_json::json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sm25-library-auto-sync-test","version":"0"}}}),
    );
    let call_response = mcp_roundtrip(
        &mut stdin,
        &mut stdout,
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_library_sync_status","arguments":{}}}),
    );
    let result = call_response["result"].clone();
    drop(stdin);
    let status = child.wait().expect("等待 MCP 退出失败");
    assert!(status.success(), "MCP 进程退出状态失败：{status}");
    assert_ne!(result["isError"], true, "MCP 状态工具不应报错：{result}");
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("MCP 状态结果缺少文本：{result}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("MCP 状态文本不是 JSON：{error}\n{text}"))
}

#[test]
fn mcp_status_reports_pending_uploads_like_cli() {
    let temp = tempfile::tempdir().unwrap();
    let mut s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    configure_ok(
        &iso_a,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );

    s3.stop();
    let revision = add_skill(&iso_a, "mcp-skill", "mcp-skill", "1.2.0", "sm25-mcp");
    let output = run(&["library-sync", "--json"], &iso_a);
    assert_eq!(
        output.status.code(),
        Some(1),
        "离线手动同步应退出 1：{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let cli_status = status_json(&iso_a, "CLI 状态");
    assert_eq!(
        cli_status["pendingUploadCount"].as_u64(),
        Some(1),
        "CLI 待补传应为 1：{cli_status}"
    );
    let item = &cli_status["pendingUploads"][0];
    assert_eq!(item["revision"], revision, "CLI 队列项修订：{item}");
    assert_eq!(
        item["attempts"].as_u64(),
        Some(1),
        "一次失败后 attempts 应为 1：{item}"
    );

    let mcp_status = mcp_sync_status(&iso_a);
    assert_eq!(
        mcp_status["pendingUploadCount"], cli_status["pendingUploadCount"],
        "MCP 与 CLI 的 pendingUploadCount 应一致：mcp={mcp_status} cli={cli_status}"
    );
    assert_eq!(
        mcp_status["pendingUploads"], cli_status["pendingUploads"],
        "MCP 与 CLI 的 pendingUploads 数组应完全一致：mcp={mcp_status} cli={cli_status}"
    );
}

#[test]
fn unconfigured_instance_reports_no_pending_uploads() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso = isolated_instance(temp.path(), "iso-a");
    add_skill(
        &iso,
        "never-synced-skill",
        "never-synced-skill",
        "1.2.0",
        "sm25-never",
    );

    let status = status_json(&iso, "未配置状态");
    assert_eq!(
        status["pendingUploadCount"].as_u64(),
        Some(0),
        "未配置同步时待补传应为 0：{status}"
    );
    assert!(
        status["pendingUploads"]
            .as_array()
            .expect("pendingUploads 应为数组")
            .is_empty(),
        "未配置同步时待补传数组应为空：{status}"
    );

    configure_ok(&iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    let status = status_json(&iso, "配置后状态");
    assert_eq!(
        status["pendingUploadCount"].as_u64(),
        Some(1),
        "配置后未同步的修订应为待补传：{status}"
    );
}

/// 变更检测覆盖全部同步数据（#28）：验证结果、MCP 服务新增/删除、同步决定
/// 都能在合并窗口内触发 change 同步；同步自身写 library-sync.json 不得造成回环。
#[test]
fn watcher_triggers_change_sync_for_all_synced_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    configure_ok(&iso_a, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);

    let r1 = add_skill(&iso_a, "watch-meta", "watch-meta", "1.0.0", "sm25-watch-meta");

    let mut watcher =
        Watcher::spawn_with(&iso_a, &[("SKILLS_MANAGER_TEST_SYNC_DEBOUNCE_MS", "3000")]);
    watcher.wait_event(
        |event| event["event"] == "syncFinished" && event["trigger"] == "startup",
        Duration::from_secs(20),
    );

    let wait_change = |watcher: &mut Watcher, step: &str| {
        // 与 Watcher::wait_event 相同的轮询，但超时信息带步骤名。
        let deadline = Instant::now() + Duration::from_millis(3000 + 5000);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "{step}：等待 change 同步超时；stderr={}",
                watcher.stderr.lock().expect("stderr 缓冲锁中毒")
            );
            match watcher
                .rx
                .recv_timeout(remaining.min(Duration::from_millis(200)))
            {
                Ok(value) => {
                    let hit =
                        value["event"] == "syncStarted" && value["trigger"] == "change";
                    watcher.seen.push(value);
                    if hit {
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(Some(status)) = watcher.child.try_wait() {
                        panic!(
                            "{step}：watcher 进程已退出（{status}）；stderr={}",
                            watcher.stderr.lock().expect("stderr 缓冲锁中毒")
                        );
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!(
                        "{step}：watcher 输出结束；stderr={}",
                        watcher.stderr.lock().expect("stderr 缓冲锁中毒")
                    );
                }
            }
        }
        watcher.wait_event(
            |event| event["event"] == "syncFinished",
            Duration::from_secs(15),
        );
    };

    // (1) 只有 verifications.json 变化
    let verify_args = vec![
        "library-verify".to_string(),
        r1.clone(),
        "--target".to_string(),
        "cursor".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let refs: Vec<&str> = verify_args.iter().map(String::as_str).collect();
    let verified = confirm::write(|| run(&refs, &iso_a));
    assert!(
        verified.status.success(),
        "library-verify 应成功：{}",
        String::from_utf8_lossy(&verified.stderr)
    );
    wait_change(&mut watcher, "步骤(1) verifications.json 变化");

    // (2) 新增一个干净 MCP 服务
    let plain = serde_json::json!({"mcpServers":{"sm25-plain":{"command":"plain-mcp","args":["--port","8080"]}}});
    let add_plain = confirm::write(|| run(
        &["add-library-mcp", "--config", &plain.to_string(), "--json"],
        &iso_a,
    ));
    assert!(
        add_plain.status.success(),
        "add-library-mcp plain 应成功：{}",
        String::from_utf8_lossy(&add_plain.stderr)
    );
    wait_change(&mut watcher, "步骤(2) 新增干净 MCP 服务");

    // (3) 新增带裸令牌的服务触发一次；确认非敏感只改 library-sync.json mcpDecisions
    let leaked = format!("ghp_{}", "FAKE".repeat(9));
    let leaky = serde_json::json!({"mcpServers":{"sm25-leaky":{"command":"leaky-mcp","args":["serve",leaked]}}});
    let add_leaky = confirm::write(|| run(
        &["add-library-mcp", "--config", &leaky.to_string(), "--json"],
        &iso_a,
    ));
    assert!(
        add_leaky.status.success(),
        "add-library-mcp leaky 应成功：{}",
        String::from_utf8_lossy(&add_leaky.stderr)
    );
    wait_change(&mut watcher, "步骤(3) 新增带令牌 MCP 服务");
    let decide = confirm::write(|| run(
        &[
            "library-sync-decide",
            "--mcp",
            "sm25-leaky",
            "--not-sensitive",
            "--json",
        ],
        &iso_a,
    ));
    assert!(
        decide.status.success(),
        "decide 应成功：{}",
        String::from_utf8_lossy(&decide.stderr)
    );
    wait_change(&mut watcher, "步骤(3) mcpDecisions 变化");

    // (4) 删除干净服务
    let removed = confirm::write(|| run(&["remove-library-mcp", "sm25-plain", "--json"], &iso_a));
    assert!(
        removed.status.success(),
        "remove-library-mcp 应成功：{}",
        String::from_utf8_lossy(&removed.stderr)
    );
    wait_change(&mut watcher, "步骤(4) 删除 MCP 服务");

    // 反回环：3× 合并窗口内不得再出现 change 同步
    let tail = watcher.collect_for(Duration::from_millis(9000));
    let extra = tail
        .iter()
        .filter(|event| event["event"] == "syncStarted" && event["trigger"] == "change")
        .count();
    assert_eq!(
        extra,
        0,
        "同步写 library-sync.json 不得触发回环 change 同步：{:?}",
        watcher.seen()
    );
    drop(watcher);
}
