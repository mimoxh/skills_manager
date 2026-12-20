//! #29 双端冲突处理验收：两端离线各改同一项后都保留双方、只暂停该项、两端都列出冲突。
//!
//! 只通过真实程序子进程与进程内回环 S3（127.0.0.1）验收；子进程 PATH 不含任何真实 Harness CLI，凭据均为假值。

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
const ACCESS_KEY: &str = "FAKEAKIDSM23TEST";
const SECRET_KEY: &str = "fake-secret-sm23-do-not-use";

fn token(prefix: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", prefix, &id[..12])
}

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
        .env_remove("SM23_AK")
        .env_remove("SM23_SK")
        .env_remove("SM23_PW");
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
        "{label} 退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

fn configure_ok(iso: &Path, endpoint: &str, bucket: &str) {
    let output = run_with_env(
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
    );
    json_stdout(&output, "library-sync-config");
}

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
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

fn add_skill_with_override(
    iso: &Path,
    directory: &str,
    skill: &str,
    version: &str,
    marker: &str,
    target_skill: Option<&str>,
) -> String {
    let source = iso.join("inbox").join(directory);
    write_skill(&source, skill, version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let mut args = vec!["library-add".to_string(), source_arg];
    if let Some(target_skill) = target_skill {
        args.push("--skill".to_string());
        args.push(target_skill.to_string());
    }
    args.push("--json".to_string());
    let output = run_owned(&args, iso);
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"]
        .as_str()
        .expect("修订应为字符串")
        .to_string()
}

fn add_skill(iso: &Path, directory: &str, skill: &str, version: &str, marker: &str) -> String {
    add_skill_with_override(iso, directory, skill, version, marker, None)
}

fn sync_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync", "--json"], iso);
    json_stdout(&output, label)
}

fn show_json(iso: &Path, skill: &str, label: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, label)
}

fn revision_entry<'a>(value: &'a Value, revision: &str) -> &'a Value {
    value["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .flat_map(|variant| {
            variant["versions"]
                .as_array()
                .expect("versions 应为数组")
                .iter()
        })
        .flat_map(|version| {
            version["revisions"]
                .as_array()
                .expect("revisions 应为数组")
                .iter()
        })
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("应包含修订 {revision}：{value}"))
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

fn prepare_synced_instances(temp: &Path) -> (LocalS3, PathBuf, PathBuf) {
    let s3 = LocalS3::start(
        &temp.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp, "iso-a");
    let iso_b = isolated_instance(temp, "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_ok(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b)
}

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("应有变体 {name}：{show}"))
}

fn recommend(iso: &Path, skill: &str, variant_name: &str, revision: &str) -> Value {
    let prefix = &revision_hex(revision)[..12];
    let output = run(
        &[
            "library-recommend",
            skill,
            "--variant",
            variant_name,
            "--revision",
            prefix,
            "--json",
        ],
        iso,
    );
    let outcome = json_stdout(&output, "library-recommend");
    assert_eq!(outcome["recommended"]["mode"], "manual", "{outcome}");
    outcome
}

fn add_category_locked(iso: &Path, skill: &str, category: &str) {
    let output = run(&["library-category-add", category, "--json"], iso);
    json_stdout(&output, "library-category-add");
    let output = run(
        &[
            "library-category-set",
            skill,
            "--category",
            category,
            "--json",
        ],
        iso,
    );
    let set = json_stdout(&output, "library-category-set");
    assert_eq!(set["locked"], true, "手动设置分类即锁定：{set}");
}

fn sync_status(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-status", "--json"], iso);
    json_stdout(&output, label)
}

/// TDD 入口（#29）：两端离线各改同一推荐版本，恢复后双方都保留各自的改选，
/// 只有该项暂停同步，其他条目照常同步，且两端都在状态中列出同一冲突。
#[test]
fn offline_concurrent_recommendation_edits_keep_both_and_pause_only_that_item() {
    let temp = tempfile::tempdir().unwrap();
    let (mut s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm26-rec";
    let other = "sm26-other";
    add_skill(&iso_a, "sm26-rec-r1", skill, "1.0.0", &token("sm26-rec-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-rec-r2",
        skill,
        "1.1.0",
        &token("sm26-rec-r2"),
        Some(skill),
    );
    add_skill(
        &iso_a,
        "sm26-other-r1",
        other,
        "1.0.0",
        &token("sm26-other-r1"),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    s3.stop();
    recommend(&iso_a, skill, "general", &r2);
    let r3 = add_skill_with_override(
        &iso_b,
        "sm26-rec-r3",
        skill,
        "1.2.0",
        &token("sm26-rec-r3"),
        Some(skill),
    );
    recommend(&iso_b, skill, "general", &r3);
    let cat_a = token("sm26cata");
    let cat_b = token("sm26catb");
    add_category_locked(&iso_a, other, &cat_a);
    add_category_locked(&iso_b, skill, &cat_b);

    let offline_a = run(&["library-sync", "--json"], &iso_a);
    assert!(
        !offline_a.status.success(),
        "离线时 A 的同步应失败：{}",
        String::from_utf8_lossy(&offline_a.stdout)
    );
    let offline_b = run(&["library-sync", "--json"], &iso_b);
    assert!(
        !offline_b.status.success(),
        "离线时 B 的同步应失败：{}",
        String::from_utf8_lossy(&offline_b.stdout)
    );

    s3.resume();
    sync_json(&iso_a, "A 恢复后第一次同步");
    sync_json(&iso_b, "B 恢复后第一次同步");
    sync_json(&iso_a, "A 恢复后第二次同步");
    sync_json(&iso_b, "B 恢复后第二次同步");

    let show_a = show_json(&iso_a, skill, "A library-show sm26-rec");
    assert_eq!(
        variant(&show_a, "general")["recommended"]["revision"],
        r2,
        "A 应保留本机的改选：{show_a}"
    );
    let show_b = show_json(&iso_b, skill, "B library-show sm26-rec");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r3,
        "B 应保留本机的改选：{show_b}"
    );

    let show_other_b = show_json(&iso_b, other, "B library-show sm26-other");
    assert_eq!(
        show_other_b["categories"],
        json!([{"name": cat_a, "locked": true}]),
        "其他 Skill 的分类照常同步到 B：{show_other_b}"
    );
    assert_eq!(
        show_a["categories"],
        json!([{"name": cat_b, "locked": true}]),
        "sm26-rec 的分类照常同步到 A：{show_a}"
    );
    revision_entry(&show_a, &r3);

    let key = format!("variant/{}/general/recommended", skill);
    let status_a = sync_status(&iso_a, "A 状态");
    assert_eq!(
        status_a["metadataConflictCount"], 1,
        "只暂停冲突项，A 应恰好列出一条冲突：{status_a}"
    );
    let conflict_a = &status_a["metadataConflicts"][0];
    assert_eq!(conflict_a["key"], json!(key), "{status_a}");
    assert_eq!(conflict_a["kind"], "recommended", "{status_a}");
    assert_eq!(conflict_a["localValue"]["revision"], r2, "{status_a}");
    assert_eq!(conflict_a["remoteValue"]["revision"], r3, "{status_a}");

    let status_b = sync_status(&iso_b, "B 状态");
    assert_eq!(
        status_b["metadataConflictCount"], 1,
        "只暂停冲突项，B 应恰好列出一条冲突：{status_b}"
    );
    let conflict_b = &status_b["metadataConflicts"][0];
    assert_eq!(conflict_b["key"], json!(key), "{status_b}");
    assert_eq!(conflict_b["kind"], "recommended", "{status_b}");
    assert_eq!(conflict_b["localValue"]["revision"], r3, "{status_b}");
    assert_eq!(conflict_b["remoteValue"]["revision"], r2, "{status_b}");
}

fn conflicts_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-conflicts", "--json"], iso);
    json_stdout(&output, label)
}

fn resolve_args(id: &str, option: &str, device: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "library-sync-resolve".to_string(),
        id.to_string(),
        option.to_string(),
    ];
    if let Some(device) = device {
        args.push(device.to_string());
    }
    args.push("--json".to_string());
    args
}

/// 列出并解决元数据冲突（#29）：两端都看到相同的冲突，错误选项零写入拒绝，
/// 解决后无需同步即在本机生效，同步后两端收敛、冲突清零。
#[test]
fn resolving_metadata_conflicts_converges_both_instances() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm26-res";
    let cat_skill = "sm26-cat";
    add_skill(&iso_a, "sm26-res-r1", skill, "1.0.0", &token("sm26-res-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-res-r2",
        skill,
        "1.1.0",
        &token("sm26-res-r2"),
        Some(skill),
    );
    add_skill(
        &iso_a,
        "sm26-cat-r1",
        cat_skill,
        "1.0.0",
        &token("sm26-cat-r1"),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    recommend(&iso_a, skill, "general", &r2);
    let r3 = add_skill_with_override(
        &iso_b,
        "sm26-res-r3",
        skill,
        "1.2.0",
        &token("sm26-res-r3"),
        Some(skill),
    );
    recommend(&iso_b, skill, "general", &r3);
    let cat_a = token("sm26resa");
    let cat_b = token("sm26resb");
    add_category_locked(&iso_a, cat_skill, &cat_a);
    add_category_locked(&iso_b, cat_skill, &cat_b);

    sync_json(&iso_a, "A 改后同步");
    sync_json(&iso_b, "B 改后同步");
    sync_json(&iso_a, "A 再同步");

    let device_a = sync_status(&iso_a, "A 状态")["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();
    let device_b = sync_status(&iso_b, "B 状态")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let recommended_id = format!("variant/{}/general/recommended", skill);
    let categories_id = format!("skill/{}/categories", cat_skill);

    for (iso, device_self, device_other, local_revision, remote_revision, label) in [
        (&iso_a, &device_a, &device_b, &r2, &r3, "A 冲突列表"),
        (&iso_b, &device_b, &device_a, &r3, &r2, "B 冲突列表"),
    ] {
        let _ = device_self;
        let list = conflicts_json(iso, label);
        assert_eq!(list["conflictCount"], 2, "{label}：{list}");
        let entry = list["conflicts"]
            .as_array()
            .expect("conflicts 数组")
            .iter()
            .find(|entry| entry["id"] == recommended_id)
            .unwrap_or_else(|| panic!("{label} 应含推荐冲突：{list}"));
        assert_eq!(entry["category"], "modify", "{entry}");
        assert_eq!(entry["kind"], "recommended", "{entry}");
        assert_eq!(entry["key"], json!(recommended_id), "{entry}");
        assert_eq!(
            entry["local"]["value"]["revision"],
            json!(local_revision),
            "{entry}"
        );
        let remote = entry["remote"].as_array().expect("remote 数组");
        assert_eq!(remote.len(), 1, "{entry}");
        assert_eq!(
            remote[0]["value"]["revision"],
            json!(remote_revision),
            "{entry}"
        );
        assert_eq!(remote[0]["device"], json!(device_other), "{entry}");
        assert_eq!(entry["resolutions"], json!(["local", "remote"]), "{entry}");

        let output = run(&["library-sync-conflict", &recommended_id, "--json"], iso);
        let detail = json_stdout(&output, "library-sync-conflict");
        assert_eq!(&detail, entry, "详情应与列表条目一致");
    }

    let keep = run_owned(&resolve_args(&recommended_id, "--keep", None), &iso_b);
    assert!(
        !keep.status.success(),
        "modify 冲突用 --keep 应被拒绝：{}",
        String::from_utf8_lossy(&keep.stdout)
    );
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r3,
        "拒绝后不得有任何写入：{show_b}"
    );
    assert_eq!(conflicts_json(&iso_b, "B 冲突列表")["conflictCount"], 2);
    let missing = run(&["library-sync-conflict", "no-such-id", "--json"], &iso_b);
    assert!(
        !missing.status.success(),
        "未知冲突 id 应退出非零：{}",
        String::from_utf8_lossy(&missing.stdout)
    );

    let resolved = run_owned(&resolve_args(&recommended_id, "--remote", None), &iso_b);
    let outcome = json_stdout(&resolved, "B 解决推荐冲突");
    assert_eq!(outcome["id"], json!(recommended_id), "{outcome}");
    let show_b = show_json(&iso_b, skill, "B 解决后 library-show");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r2,
        "解决后无需同步即生效：{show_b}"
    );
    assert_eq!(
        conflicts_json(&iso_b, "B 解决后冲突列表")["conflictCount"],
        1
    );

    let resolved = run_owned(&resolve_args(&categories_id, "--local", None), &iso_a);
    json_stdout(&resolved, "A 解决分类冲突");
    let list_a = conflicts_json(&iso_a, "A 解决后冲突列表");
    assert_eq!(
        list_a["conflictCount"], 1,
        "A 只解决分类冲突，推荐冲突仍在：{list_a}"
    );
    assert_eq!(
        list_a["conflicts"][0]["id"],
        json!(recommended_id),
        "{list_a}"
    );

    sync_json(&iso_b, "B 解决后同步");
    sync_json(&iso_a, "A 解决后同步");
    sync_json(&iso_b, "B 再次同步");
    sync_json(&iso_a, "A 再次同步");

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let show = show_json(iso, skill, &format!("{label} 最终 library-show"));
        assert_eq!(
            variant(&show, "general")["recommended"]["revision"],
            r2,
            "{label} 应收敛到 r2：{show}"
        );
        let show_cat = show_json(iso, cat_skill, &format!("{label} 最终分类"));
        assert_eq!(
            show_cat["categories"],
            json!([{"name": cat_a, "locked": true}]),
            "{label} 分类应收敛：{show_cat}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突列表"))["conflictCount"],
            0
        );
        assert_eq!(
            sync_status(iso, &format!("{label} 最终状态"))["metadataConflictCount"],
            0
        );
    }
}
