//! 工单 28 S1：断网后重启实例甲，恢复联网自动补传到实例乙；只通过真实程序子进程验收。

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
    command.output().expect("启动程序失败")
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
    let output = configure(iso, endpoint, bucket, extra_args, extra_envs);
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
    let output = run(&["library-add", &source_arg, "--json"], iso);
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
}

impl Watcher {
    fn spawn(iso: &Path) -> Watcher {
        let mut child = Command::new(BIN)
            .args(["library-sync-watch", "--json"])
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env("SKILLS_MANAGER_TEST_SYNC_POLL_MS", "50")
            .env("SKILLS_MANAGER_TEST_SYNC_DEBOUNCE_MS", "400")
            .env("SKILLS_MANAGER_TEST_SYNC_MINUTE_MS", "500")
            .env("SKILLS_MANAGER_TEST_SYNC_RETRY_MS", "250")
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("启动 library-sync-watch 失败");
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
        Watcher { child, rx, stderr }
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
    let failed = watcher.wait_event(
        |event| event["event"] == "syncFailed",
        Duration::from_secs(20),
    );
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
