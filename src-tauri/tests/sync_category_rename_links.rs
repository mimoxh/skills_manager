//! #27/#22 附带修补：同步来的分类改名应带着本机 Harness 分类关联。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM23TEST";
const SECRET_KEY: &str = "fake-secret-sm23-do-not-use";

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
        .env_remove("SM23_AK")
        .env_remove("SM23_SK");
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

fn configure_sync(iso: &Path, endpoint: &str, bucket: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                bucket,
                "--access-key-id-env",
                "SM23_AK",
                "--secret-access-key-env",
                "SM23_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("SM23_AK", ACCESS_KEY), ("SM23_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn prepare_synced_instances(root: &Path) -> (LocalS3, PathBuf, PathBuf) {
    let s3 = LocalS3::start(
        &root.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(root, "iso-a");
    let iso_b = isolated_instance(root, "iso-b");
    for iso in [&iso_a, &iso_b] {
        let output = run(&["library-list", "--json"], iso);
        json_stdout(&output, "library-list 初始化");
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b)
}

fn sync_json(iso: &Path, label: &str) {
    let output = run(&["library-sync", "--json"], iso);
    assert_eq!(json_stdout(&output, label)["status"], "ok");
}

fn rename_category(iso: &Path, from: &str, to: &str) {
    let output = confirm::write(|| run(&["library-category-rename", from, to, "--json"], iso));
    assert_eq!(
        json_stdout(&output, "library-category-rename")["status"],
        "renamed"
    );
}

fn link_category(iso: &Path, category: &str) {
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", category, "--json"],
            iso,
        )
    });
    json_stdout(&output, "harness-category-link");
}

fn linked_categories(iso: &Path) -> Vec<(String, bool)> {
    let output = run(&["harness-category-links", "--json"], iso);
    let links = json_stdout(&output, "harness-category-links");
    let entry = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|entry| entry["target"] == "opencode")
        .unwrap_or_else(|| panic!("应存在 opencode 关联：{links}"));
    entry["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|category| {
            (
                category["name"].as_str().expect("name").to_string(),
                category["exists"].as_bool().expect("exists"),
            )
        })
        .collect()
}

#[test]
fn synced_category_rename_updates_local_harness_link() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());
    link_category(&iso_b, "开发");

    rename_category(&iso_a, "开发", "开发工具");
    sync_json(&iso_a, "A 同步改名");
    sync_json(&iso_b, "B 接收改名");

    let categories = linked_categories(&iso_b);
    assert!(
        categories
            .iter()
            .any(|(name, exists)| name == "开发工具" && *exists),
        "B 关联应跟随为开发工具 exists:true：{categories:?}"
    );
    assert!(
        !categories.iter().any(|(name, _)| name == "开发"),
        "B 关联不得保留旧名开发：{categories:?}"
    );
}

#[test]
fn chained_synced_category_renames_converge_local_harness_link_to_final_name() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());
    let output = confirm::write(|| run(&["library-category-add", "甲类", "--json"], &iso_a));
    json_stdout(&output, "A 新增甲类");
    sync_json(&iso_a, "A 同步甲类");
    sync_json(&iso_b, "B 接收甲类");
    link_category(&iso_b, "甲类");

    rename_category(&iso_a, "甲类", "乙类");
    rename_category(&iso_a, "乙类", "丙类");
    sync_json(&iso_a, "A 同步链式改名");
    sync_json(&iso_b, "B 接收链式改名");

    let categories = linked_categories(&iso_b);
    assert_eq!(
        categories,
        vec![("丙类".to_string(), true)],
        "链式改名后 B 关联应直接收敛到丙类：{categories:?}"
    );
}

#[test]
fn synced_category_rename_does_not_create_or_change_harness_tags_without_local_link() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());
    let tags = iso_b.join("data/harness-tags.json");
    let before = fs::read(&tags).ok();

    rename_category(&iso_a, "开发", "开发工具");
    sync_json(&iso_a, "A 同步改名");
    sync_json(&iso_b, "B 接收改名");

    assert_eq!(
        fs::read(&tags).ok(),
        before,
        "B 没有本机关联时 harness-tags.json 不得创建或改变"
    );
}
