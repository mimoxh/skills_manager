//! 工单 #30 验收：回收站、使用记录保护与到期清理。
//! 只通过真实程序子进程与进程内回环 S3（127.0.0.1）验收。

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM27TEST";
const SECRET_KEY: &str = "fake-secret-sm27-do-not-use";
const BUCKET: &str = "nas-skills";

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
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
        .env_remove("SM27_AK")
        .env_remove("SM27_SK");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

fn run_owned(args: &[String], iso: &Path) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&refs, iso)
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

fn write_skill(dir: &Path, name: &str, version: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {name} 描述\nversion: \"{version}\"\n---\n\n{body}\n"
        ),
    )
    .unwrap();
}

fn write_harness_state(iso: &Path, targets: &[&str]) {
    let agents: Vec<Value> = targets
        .iter()
        .map(|target| {
            let leaf = match *target {
                "cursor" => ".cursor/skills",
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = iso.join("home").join(leaf);
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": "Cursor",
                "type": target,
                "skillsPath": skills.to_string_lossy(),
            })
        })
        .collect();
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&json!({ "agents": agents })).unwrap(),
    )
    .unwrap();
}

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
}

fn add_pdf_at(iso: &Path, version: &str, marker: &str, skill_arg: bool) -> String {
    let source = iso.join("inbox").join(format!("pdf-tools-{marker}"));
    write_skill(&source, "pdf-tools", version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let mut args = vec!["library-add".to_string(), source_arg];
    if skill_arg {
        args.push("--skill".to_string());
        args.push("pdf-tools".to_string());
    }
    args.push("--json".to_string());
    let output = run_owned(&args, iso);
    let added = json_stdout(&output, "library-add pdf-tools");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"].as_str().expect("修订").to_string()
}

fn verify_revision(iso: &Path, revision: &str, target: &str) {
    let output = run(
        &[
            "library-verify",
            revision,
            "--target",
            target,
            "--manual",
            "passed",
            "--json",
        ],
        iso,
    );
    assert_eq!(json_stdout(&output, "library-verify")["status"], "passed");
}

fn configure_sync(iso: &Path, endpoint: &str) {
    let output = run_with_env(
        &[
            "library-sync-config",
            "--endpoint",
            endpoint,
            "--bucket",
            BUCKET,
            "--access-key-id-env",
            "SM27_AK",
            "--secret-access-key-env",
            "SM27_SK",
            "--encrypt",
            "off",
            "--json",
        ],
        iso,
        &[("SM27_AK", ACCESS_KEY), ("SM27_SK", SECRET_KEY)],
    );
    json_stdout(&output, "library-sync-config");
}

fn sync_ok(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync", "--json"], iso);
    let report = json_stdout(&output, label);
    assert_eq!(report["status"], "ok", "{label} 报告：{report}");
    report
}

fn item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少项 {id}：{preview}"))
}

fn confirm_args(mut args: Vec<String>, preview_id: &str) -> Vec<String> {
    let json_position = args.len() - 1;
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    args
}

fn confirmed(args: Vec<String>, iso: &Path, label: &str) -> Value {
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, &format!("{label} preview"));
    let preview_id = preview["previewId"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} 预览应含 previewId"))
        .to_string();
    let confirm_output = run_owned(&confirm_args(args, &preview_id), iso);
    json_stdout(&confirm_output, &format!("{label} confirm"))
}

fn trash_item<'a>(trash: &'a Value, id: &str) -> &'a Value {
    trash["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("回收站缺少 {id}：{trash}"))
}

fn purge_item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["trash"]
        .as_array()
        .expect("trash 应为数组")
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("清理预览缺少 {id}：{preview}"))
}

#[test]
fn peer_pinned_old_revision_survives_purge_after_thirty_days_and_shows_protection() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint);
    }
    write_harness_state(&iso_b, &["cursor"]);

    let r1 = add_pdf_at(&iso_a, "1.0.0", "v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "v2 正文", true);
    let r2_prefix = &r2[..20];
    let output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--revision",
            r2_prefix,
            "--json",
        ],
        &iso_a,
    );
    json_stdout(&output, "library-recommend r2");
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    let output = run(&["library-show", "pdf-tools", "--json"], &iso_b);
    let shown = json_stdout(&output, "B library-show");
    let revisions: Vec<&str> = shown["variants"][0]["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .filter_map(|revision| revision["revision"].as_str())
        .collect();
    assert!(revisions.contains(&r1.as_str()), "B 应看到 r1：{shown}");
    assert!(revisions.contains(&r2.as_str()), "B 应看到 r2：{shown}");

    verify_revision(&iso_b, &r1, "cursor");
    verify_revision(&iso_b, &r2, "cursor");
    let installed = confirmed(
        vec![
            "library-install".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "cursor".to_string(),
            "--json".to_string(),
        ],
        &iso_b,
        "library-install",
    );
    assert_eq!(item(&installed, "pdf-tools@cursor")["result"], "succeeded");
    let pinned = confirmed(
        vec![
            "library-pin".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "cursor".to_string(),
            "--version".to_string(),
            "1.0.0".to_string(),
            "--json".to_string(),
        ],
        &iso_b,
        "library-pin",
    );
    assert_eq!(item(&pinned, "pdf-tools@cursor")["result"], "succeeded");
    let output = run(&["library-installs", "--json"], &iso_b);
    let installs = json_stdout(&output, "B library-installs");
    let record = installs["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "pdf-tools" && record["target"] == "cursor")
        .unwrap_or_else(|| panic!("缺少 cursor 安装记录：{installs}"));
    assert_eq!(record["revision"], json!(r1));
    assert_eq!(record["mode"], "pinned");
    sync_ok(&iso_b, "B 发布使用记录");

    let output = run(
        &[
            "library-delete",
            "pdf-tools",
            "--variant",
            "general",
            "--version",
            "1.0.0",
            "--json",
        ],
        &iso_a,
    );
    let deleted = json_stdout(&output, "A library-delete version");
    assert_eq!(deleted["kind"], "version");
    assert_eq!(deleted["trashId"], "version:pdf-tools/general/1.0.0");
    assert!(
        deleted["revisions"]
            .as_array()
            .expect("revisions")
            .contains(&json!(r1)),
        "删除输出应含 r1：{deleted}"
    );
    let output = run(&["library-trash", "--json"], &iso_a);
    let trash = json_stdout(&output, "A library-trash");
    trash_item(&trash, "version:pdf-tools/general/1.0.0");
    sync_ok(&iso_a, "A 删除后同步");

    let output = run(&["library-sync-status", "--json"], &iso_b);
    let status = json_stdout(&output, "B library-sync-status");
    let device_id = status["deviceId"].as_str().expect("deviceId");
    let device_prefix = &device_id[..8];
    let future = (chrono::Utc::now() + chrono::Duration::days(31)).to_rfc3339();
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "library-purge preview");
    assert_eq!(preview["usage"]["readable"], true, "使用记录应可读：{preview}");
    let purge_item = purge_item(&preview, "version:pdf-tools/general/1.0.0");
    assert_eq!(purge_item["expired"], true, "31 天后应到期：{purge_item}");
    assert_eq!(purge_item["action"], "keep", "受保护项应保留：{purge_item}");
    let protected = purge_item["protectedRevisions"]
        .as_array()
        .expect("protectedRevisions")
        .iter()
        .find(|entry| entry["revision"] == r1)
        .unwrap_or_else(|| panic!("protectedRevisions 应含 r1：{purge_item}"));
    assert!(
        protected["reasons"].as_array().expect("reasons").iter().any(|reason| {
            reason
                .as_str()
                .is_some_and(|text| text.contains("设备") && text.contains(device_prefix))
        }),
        "保护原因应含匿名设备标识：{protected}"
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = run_with_env(
        &["library-purge", "--preview-id", preview_id, "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let confirmed = json_stdout(&output, "library-purge confirm");
    assert!(
        !confirmed["purged"]
            .as_array()
            .expect("purged")
            .iter()
            .any(|id| id == "version:pdf-tools/general/1.0.0"),
        "受保护项不得被清理：{confirmed}"
    );

    let hex = r1.strip_prefix("sha256:").expect("sha256 修订");
    assert!(
        iso_a.join("data/library/revisions").join(hex).is_dir(),
        "本机 r1 修订目录应保留"
    );
    assert!(
        s3.bucket_dir(BUCKET)
            .join("skills-manager-v2/revisions")
            .join(format!("{hex}.zip"))
            .is_file(),
        "桶内 r1 修订对象应保留"
    );
    let output = run(&["library-trash", "--json"], &iso_a);
    let trash_after = json_stdout(&output, "A library-trash after purge");
    let item_after = trash_item(&trash_after, "version:pdf-tools/general/1.0.0");
    assert!(
        item_after["protectedRevisions"]
            .as_array()
            .expect("protectedRevisions")
            .iter()
            .any(|entry| entry["revision"] == r1),
        "回收站项应显示 r1 受保护：{item_after}"
    );
}
