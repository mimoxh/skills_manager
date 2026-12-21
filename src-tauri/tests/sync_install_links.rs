//! 集成 09 语义衔接验收：资源库删除后的卸载建议（#29→#17）、同步不携带本机安装/关联/接管数据、
//! 推荐同步冲突暂停更新建议。
//!
//! 只通过真实程序子进程与进程内回环 S3（127.0.0.1）验收；子进程 PATH 不含任何真实 Harness CLI，凭据均为假值。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/native_path.rs"]
mod native_path;

use local_s3::{LocalS3, Policy};
use native_path::native;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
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

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Symlink(String),
}

fn full_snapshot(root: &Path, exclude: &[&str]) -> BTreeMap<String, SnapEntry> {
    fn walk(dir: &Path, root: &Path, exclude: &[&str], out: &mut BTreeMap<String, SnapEntry>) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            if confirm::is_registry(&path) {
                continue;
            }
            if exclude
                .iter()
                .any(|excluded| rel == *excluded || rel.starts_with(&format!("{excluded}/")))
            {
                continue;
            }
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if metadata.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, exclude, out);
            } else if metadata.is_file() {
                out.insert(rel, SnapEntry::File(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    if root.exists() {
        walk(root, root, exclude, &mut out);
    }
    out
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
        .env_remove("SM23_AK")
        .env_remove("SM23_SK")
        .env_remove("SM23_PW");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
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
                "trae" => ".trae/skills",
                "codex" => ".codex/skills",
                "claudeCode" => ".claude/skills",
                "opencode" => ".config/opencode/skills",
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = native(iso.join("home").join(leaf));
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "claudeCode" => "Claude Code",
                    "cursor" => "Cursor",
                    "codex" => "Codex",
                    "trae" => "Trae",
                    "opencode" => "OpenCode",
                    other => other,
                },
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

fn migrate(iso: &Path) {
    let output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
}

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
}

fn add_pdf(iso: &Path, version: &str, marker: &str) -> String {
    let source = iso.join("inbox").join(format!("pdf-tools-{marker}"));
    write_skill(&source, "pdf-tools", version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], iso));
    let added = json_stdout(&output, "library-add pdf-tools");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"]
        .as_str()
        .expect("修订应为字符串")
        .to_string()
}

fn verify_revision(iso: &Path, revision: &str, target: &str) {
    let output = confirm::write(|| {
        run(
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
        )
    });
    assert_eq!(json_stdout(&output, "library-verify")["status"], "passed");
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

fn confirm_args(mut args: Vec<String>, preview_id: &str, extra: &[&str]) -> Vec<String> {
    let json_position = args.len() - 1;
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    for value in extra {
        args.insert(args.len() - 1, (*value).to_string());
    }
    args
}

/// 预览加编号确认执行：返回确认结果。
fn confirmed(args: Vec<String>, iso: &Path, label: &str) -> Value {
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, &format!("{label} preview"));
    let preview_id = preview["previewId"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} 预览应含 previewId"))
        .to_string();
    let confirm_output = confirm::write(|| run_owned(&confirm_args(args, &preview_id, &[]), iso));
    json_stdout(&confirm_output, &format!("{label} confirm"))
}

fn install_confirmed(iso: &Path, skill: &str, target: &str) -> Value {
    confirmed(
        vec![
            "library-install".to_string(),
            skill.to_string(),
            "--target".to_string(),
            target.to_string(),
            "--json".to_string(),
        ],
        iso,
        "library-install",
    )
}

fn set_categories(iso: &Path, skill: &str, categories: &[&str]) {
    let mut args = vec!["library-category-set".to_string(), skill.to_string()];
    for category in categories {
        args.push("--category".to_string());
        args.push((*category).to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    json_stdout(&output, "library-category-set");
}

fn link_target(iso: &Path, target: &str, category: &str) {
    let output =
        confirm::write(|| run(&["harness-category-link", target, category, "--json"], iso));
    json_stdout(&output, "harness-category-link");
}

fn link_install_confirmed(iso: &Path) -> Value {
    confirmed(
        vec!["library-link-distribute".to_string(), "--json".to_string()],
        iso,
        "library-link-distribute",
    )
}

fn skill_dir(iso: &Path, target: &str, skill: &str) -> PathBuf {
    let leaf = match target {
        "cursor" => ".cursor/skills",
        "trae" => ".trae/skills",
        "codex" => ".codex/skills",
        "claudeCode" => ".claude/skills",
        "opencode" => ".config/opencode/skills",
        other => panic!("未知测试 Harness：{other}"),
    };
    native(iso.join("home").join(leaf).join(skill))
}

fn linked_installs(iso: &Path, target: &str) -> Vec<String> {
    let output = run(&["harness-category-links", "--json"], iso);
    let links = json_stdout(&output, "harness-category-links");
    links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|link| link["target"] == target)
        .unwrap_or_else(|| panic!("缺少 {target} 关联：{links}"))["linkedInstalls"]
        .as_array()
        .expect("linkedInstalls 应为数组")
        .iter()
        .filter_map(|name| name.as_str().map(str::to_string))
        .collect()
}

fn distribute_preview(iso: &Path, args: &[&str], label: &str) -> Value {
    let output = run(args, iso);
    json_stdout(&output, label)
}

/// T1（集成 09 F1）：本机 library-delete 后安装不变，分发预览与关联分发预览出默认不勾选的卸载建议；
/// 逐项勾选确认后才移除。
#[test]
fn library_delete_keeps_installs_and_suggests_uninstall_unchecked() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    write_harness_state(&iso, &["cursor", "opencode"]);
    migrate(&iso);

    let r1 = add_pdf(&iso, "1.0.0", "T1 正文。");
    verify_revision(&iso, &r1, "cursor");
    verify_revision(&iso, &r1, "opencode");

    let manual = install_confirmed(&iso, "pdf-tools", "cursor");
    assert_eq!(item(&manual, "pdf-tools@cursor")["result"], "succeeded");

    set_categories(&iso, "pdf-tools", &["开发"]);
    link_target(&iso, "opencode", "开发");
    let linked = link_install_confirmed(&iso);
    assert_eq!(item(&linked, "pdf-tools@opencode")["result"], "succeeded");
    assert!(linked_installs(&iso, "opencode").contains(&"pdf-tools".to_string()));

    let cursor_dir = skill_dir(&iso, "cursor", "pdf-tools");
    let opencode_dir = skill_dir(&iso, "opencode", "pdf-tools");
    assert!(cursor_dir.exists());
    assert!(opencode_dir.exists());
    let home_before = full_snapshot(&iso.join("home"), &[]);
    let installs_before = fs::read(iso.join("data/library-installs.json")).unwrap();

    let output = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &iso));
    json_stdout(&output, "library-delete");

    assert_eq!(
        full_snapshot(&iso.join("home"), &[]),
        home_before,
        "删除不得改动任何 Harness 安装"
    );
    assert_eq!(
        fs::read(iso.join("data/library-installs.json")).unwrap(),
        installs_before,
        "删除不得改动安装记录"
    );

    let preview = distribute_preview(
        &iso,
        &["library-distribute", "pdf-tools", "--json"],
        "删除后分发预览",
    );
    for target in ["cursor", "opencode"] {
        let entry = item(&preview, &format!("pdf-tools@{target}"));
        assert_eq!(entry["action"], "remove", "{target} 应为移除项：{entry}");
        assert_eq!(
            entry["defaultSelected"], false,
            "{target} 卸载建议应默认不勾选：{entry}"
        );
        assert_eq!(entry["selectable"], true, "{target} 应可勾选：{entry}");
        assert!(
            entry["cause"]
                .as_str()
                .expect("cause")
                .contains("已从资源库删除"),
            "{target} cause 应说明已删除：{entry}"
        );
    }
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();

    let link_preview = distribute_preview(
        &iso,
        &["library-link-distribute", "--json"],
        "删除后关联分发预览",
    );
    let link_entry = item(&link_preview, "pdf-tools@opencode");
    assert_eq!(link_entry["action"], "remove");
    assert_eq!(link_entry["defaultSelected"], false);
    assert!(
        link_entry["cause"]
            .as_str()
            .expect("cause")
            .contains("已从资源库删除"),
        "关联卸载建议应保留删除原因：{link_entry}"
    );

    let data_before = full_snapshot(&iso.join("data"), &[]);
    let output = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &iso,
    );
    assert!(
        !output.status.success(),
        "对已删除 Skill 指定 --target 应失败：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        message.contains("已从资源库删除"),
        "报错应说明已删除：{message}"
    );
    assert_eq!(
        full_snapshot(&iso.join("data"), &[]),
        data_before,
        "报错应零写入"
    );

    // 用编号确认但不 --select：默认不勾选，不移除。
    let noop = confirm::write(|| {
        run_owned(
            &confirm_args(
                vec![
                    "library-distribute".to_string(),
                    "pdf-tools".to_string(),
                    "--json".to_string(),
                ],
                &preview_id,
                &[],
            ),
            &iso,
        )
    });
    json_stdout(&noop, "不带勾选的确认");
    assert!(cursor_dir.exists(), "未勾选不得移除 cursor 安装");
    assert!(opencode_dir.exists());

    // 勾选 cursor 项确认：只移除 cursor。
    let preview = distribute_preview(
        &iso,
        &["library-distribute", "pdf-tools", "--json"],
        "第二次删除后分发预览",
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirmed = confirm::write(|| {
        run_owned(
            &confirm_args(
                vec![
                    "library-distribute".to_string(),
                    "pdf-tools".to_string(),
                    "--json".to_string(),
                ],
                &preview_id,
                &["--select", "pdf-tools@cursor"],
            ),
            &iso,
        )
    });
    let confirmed = json_stdout(&confirmed, "勾选 cursor 的确认");
    assert_eq!(item(&confirmed, "pdf-tools@cursor")["result"], "succeeded");
    assert!(!cursor_dir.exists(), "勾选确认后 cursor 安装应被移除");
    assert!(opencode_dir.exists(), "opencode 安装应保持不变");
    let installs: Value =
        serde_json::from_str(&fs::read_to_string(iso.join("data/library-installs.json")).unwrap())
            .unwrap();
    let records = installs["installs"].as_array().expect("installs");
    assert!(
        !records
            .iter()
            .any(|record| record["target"] == "cursor" && record["skill"] == "pdf-tools"),
        "cursor 安装记录应被移除：{installs}"
    );
    assert!(
        records
            .iter()
            .any(|record| record["target"] == "opencode" && record["skill"] == "pdf-tools"),
        "opencode 安装记录应保留：{installs}"
    );

    // 经关联分发勾选 opencode 项确认：移除 opencode，linkedInstalls 清理。
    let link_preview = distribute_preview(
        &iso,
        &["library-link-distribute", "--json"],
        "第二次关联分发预览",
    );
    let link_preview_id = link_preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirmed = confirm::write(|| {
        run_owned(
            &confirm_args(
                vec!["library-link-distribute".to_string(), "--json".to_string()],
                &link_preview_id,
                &["--select", "pdf-tools@opencode"],
            ),
            &iso,
        )
    });
    let confirmed = json_stdout(&confirmed, "关联勾选 opencode 的确认");
    assert_eq!(
        item(&confirmed, "pdf-tools@opencode")["result"],
        "succeeded"
    );
    assert!(!opencode_dir.exists(), "勾选确认后 opencode 安装应被移除");
    assert!(
        !linked_installs(&iso, "opencode").contains(&"pdf-tools".to_string()),
        "linkedInstalls 不应再含 pdf-tools"
    );
}

/// T2（集成 09 F1）：同步来的删除记录同样保留对端安装并出卸载建议。
#[test]
fn synced_deletion_keeps_peer_installs_and_suggests_uninstall() {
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
        initialize_library(iso);
        write_harness_state(iso, &["cursor", "opencode"]);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }

    let r1 = add_pdf(&iso_a, "1.0.0", "T2 正文。");
    verify_revision(&iso_a, &r1, "cursor");
    verify_revision(&iso_a, &r1, "opencode");
    set_categories(&iso_a, "pdf-tools", &["开发"]);
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    let manual = install_confirmed(&iso_b, "pdf-tools", "cursor");
    assert_eq!(item(&manual, "pdf-tools@cursor")["result"], "succeeded");
    link_target(&iso_b, "opencode", "开发");
    let linked = link_install_confirmed(&iso_b);
    assert_eq!(item(&linked, "pdf-tools@opencode")["result"], "succeeded");

    let cursor_dir = skill_dir(&iso_b, "cursor", "pdf-tools");
    let opencode_dir = skill_dir(&iso_b, "opencode", "pdf-tools");
    let home_before = full_snapshot(&iso_b.join("home"), &[]);
    let installs_before = fs::read(iso_b.join("data/library-installs.json")).unwrap();

    let output = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &iso_a));
    json_stdout(&output, "A library-delete");
    sync_ok(&iso_a, "A 删除后同步");
    sync_ok(&iso_b, "B 删除后同步");

    assert_eq!(
        full_snapshot(&iso_b.join("home"), &[]),
        home_before,
        "同步删除不得改动对端 Harness 安装"
    );
    assert_eq!(
        fs::read(iso_b.join("data/library-installs.json")).unwrap(),
        installs_before,
        "同步删除不得改动对端安装记录"
    );
    assert!(cursor_dir.exists());
    assert!(opencode_dir.exists());

    let output = run(&["library-sync-status", "--json"], &iso_b);
    let status = json_stdout(&output, "B library-sync-status");
    let deletions = status["libraryDeletions"]
        .as_array()
        .expect("libraryDeletions 应为数组");
    assert!(
        deletions
            .iter()
            .any(|deletion| deletion["skill"] == "pdf-tools"),
        "libraryDeletions 应含 pdf-tools：{status}"
    );

    let preview = distribute_preview(
        &iso_b,
        &["library-distribute", "pdf-tools", "--json"],
        "B 删除后分发预览",
    );
    for target in ["cursor", "opencode"] {
        let entry = item(&preview, &format!("pdf-tools@{target}"));
        assert_eq!(entry["action"], "remove", "{target} 应为移除项：{entry}");
        assert_eq!(
            entry["defaultSelected"], false,
            "{target} 卸载建议应默认不勾选：{entry}"
        );
        assert_eq!(entry["selectable"], true, "{target} 应可勾选：{entry}");
        assert!(
            entry["cause"]
                .as_str()
                .expect("cause")
                .contains("已从资源库删除"),
            "{target} cause 应说明已删除：{entry}"
        );
    }

    let link_preview = distribute_preview(
        &iso_b,
        &["library-link-distribute", "--json"],
        "B 删除后关联分发预览",
    );
    let link_entry = item(&link_preview, "pdf-tools@opencode");
    assert_eq!(link_entry["action"], "remove");
    assert_eq!(link_entry["defaultSelected"], false);
}

/// T3（集成 09 F2）：新版同步不上传本机安装、关联与接管数据。
#[test]
fn library_sync_uploads_no_local_install_link_or_takeover_data() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    initialize_library(&iso_a);
    initialize_library(&iso_b);
    write_harness_state(&iso_a, &["cursor", "opencode", "trae"]);
    write_harness_state(&iso_b, &["cursor", "opencode", "trae"]);

    let r1 = add_pdf(&iso_a, "1.0.0", "T3 正文。");
    for target in ["cursor", "opencode", "trae"] {
        verify_revision(&iso_a, &r1, target);
    }
    set_categories(&iso_a, "pdf-tools", &["开发"]);

    // 接管登记：手放副本到 cursor 并接管为 history（pendingConfirmation）。
    let pending_dir = native(iso_a.join("home/.cursor/skills/pdf-tools"));
    write_skill(
        &pending_dir,
        "pdf-tools",
        "1.0.0",
        "T3 接管待确认的不同正文。",
    );
    let output = run(&["harness-scan", "--json"], &iso_a);
    let scan = json_stdout(&output, "harness-scan");
    let pending_path = pending_dir.to_string_lossy().to_string();
    let skill_id = scan["skills"]
        .as_array()
        .expect("scan skills")
        .iter()
        .find(|skill| {
            skill["copies"]
                .as_array()
                .expect("copies")
                .iter()
                .any(|copy| copy["path"].as_str() == Some(pending_path.as_str()))
        })
        .unwrap_or_else(|| panic!("手放副本应被扫描到：{scan}"))["id"]
        .as_str()
        .expect("扫描 id")
        .to_string();
    let decision = format!("{skill_id}=history");
    let output = confirm::write(|| {
        run(
            &[
                "harness-takeover",
                "--select",
                &skill_id,
                "--decide",
                &decision,
                "--json",
            ],
            &iso_a,
        )
    });
    let takeover = json_stdout(&output, "harness-takeover");
    assert_eq!(takeover["imported"][0]["status"], "added");
    assert!(
        iso_a.join("data/harness-takeovers.json").exists(),
        "接管登记应存在"
    );

    // 关联安装（follow）到 opencode。
    link_target(&iso_a, "opencode", "开发");
    let linked = link_install_confirmed(&iso_a);
    assert_eq!(item(&linked, "pdf-tools@opencode")["result"], "succeeded");

    // 手动安装到 trae 并固定为 pinned。
    let manual = install_confirmed(&iso_a, "pdf-tools", "trae");
    assert_eq!(item(&manual, "pdf-tools@trae")["result"], "succeeded");
    let pinned = confirmed(
        vec![
            "library-pin".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "trae".to_string(),
            "--json".to_string(),
        ],
        &iso_a,
        "library-pin",
    );
    assert_eq!(item(&pinned, "pdf-tools@trae")["result"], "succeeded");

    // 手动保留（keptInstalls）。
    let output = confirm::write(|| {
        run(
            &[
                "library-install-keep",
                "pdf-tools",
                "--target",
                "trae",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "library-install-keep");
    let tags = fs::read_to_string(iso_a.join("data/harness-tags.json")).unwrap();
    assert!(tags.contains("linkedCategories"), "前置：{tags}");
    assert!(tags.contains("linkedInstalls"), "前置：{tags}");
    assert!(tags.contains("keptInstalls"), "前置：{tags}");

    configure_sync(&iso_a, &s3.endpoint, "nas-skills");
    configure_sync(&iso_b, &s3.endpoint, "nas-skills");
    sync_ok(&iso_a, "A 同步");

    // 遍历本地 S3 磁盘上的全部对象文件：不得含本机安装/关联/接管数据。
    let agent_id_a = format!("cursor:{}", iso_a.join("home/.cursor/skills").display());
    let skills_path_a = iso_a
        .join("home/.cursor/skills")
        .to_string_lossy()
        .to_string();
    let forbidden = [
        "linkedInstalls".to_string(),
        "keptInstalls".to_string(),
        "linkedCategories".to_string(),
        "\"pinned\"".to_string(),
        skills_path_a.clone(),
        agent_id_a.clone(),
        "harness-takeovers".to_string(),
        pending_path.clone(),
    ];
    let mut object_count = 0;
    let mut pdf_mentions = 0;
    let bucket = s3.bucket_dir("nas-skills");
    let mut stack = vec![bucket.clone()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("遍历 S3 桶目录") {
            let path = entry.expect("目录项").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let bytes = fs::read(&path).expect("读取 S3 对象");
            let text = String::from_utf8_lossy(&bytes);
            object_count += 1;
            if text.contains("pdf-tools") {
                pdf_mentions += 1;
            }
            for needle in &forbidden {
                assert!(
                    !text.contains(needle.as_str()),
                    "对象 {} 不得包含 {needle}",
                    path.display()
                );
            }
        }
    }
    assert!(object_count > 0, "同步后应有对象");
    assert!(pdf_mentions > 0, "正向对照：至少一个对象应含 pdf-tools");

    // 对端同步后：没有任何本机安装、关联或接管数据。
    sync_ok(&iso_b, "B 同步");
    let installs_b = native(iso_b.join("data/library-installs.json"));
    if installs_b.exists() {
        let text = fs::read_to_string(&installs_b).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        assert!(
            value["installs"]
                .as_array()
                .map(Vec::is_empty)
                .unwrap_or(true),
            "B 不应有任何安装记录：{text}"
        );
    }
    let tags_b = native(iso_b.join("data/harness-tags.json"));
    if tags_b.exists() {
        let text = fs::read_to_string(&tags_b).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        for entry in value["harnessTags"].as_array().into_iter().flatten() {
            for key in ["linkedCategories", "linkedInstalls", "keptInstalls"] {
                assert!(
                    entry[key].as_array().map(Vec::is_empty).unwrap_or(true),
                    "B 的 harness-tags 不应有 {key}：{text}"
                );
            }
        }
    }
    assert!(
        !iso_b.join("data/harness-takeovers.json").exists(),
        "B 不应有接管登记"
    );
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

/// 从既有修订建草稿、升版本并提升为同变体新修订；对给定目标做人工验证。
fn promote_higher_revision(
    iso: &Path,
    base_revision: &str,
    from_version: &str,
    to_version: &str,
    verify_targets: &[&str],
) -> String {
    let output = run(&["draft-create", "--from", base_revision, "--json"], iso);
    let created = json_stdout(&output, "draft-create");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = draft_path.join("SKILL.md");
    let text = fs::read_to_string(&skill_md).unwrap().replace(
        &format!("version: \"{from_version}\""),
        &format!("version: \"{to_version}\""),
    ) + "\nR2-MARKER\n";
    fs::write(&skill_md, text).unwrap();
    for target in verify_targets {
        let output = run(
            &[
                "draft-verify",
                &draft_id,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ],
            iso,
        );
        assert_eq!(json_stdout(&output, "draft-verify")["status"], "passed");
    }
    let output = confirm::write(|| {
        run(
            &["draft-promote", &draft_id, "--variant", "general", "--json"],
            iso,
        )
    });
    let promoted = json_stdout(&output, "draft-promote");
    assert_eq!(promoted["status"], "added");
    promoted["revision"].as_str().expect("新修订").to_string()
}

fn recommend(iso: &Path, skill: &str, variant: &str, revision: &str) {
    let prefix = &revision_hex(revision)[..12];
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                skill,
                "--variant",
                variant,
                "--revision",
                prefix,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-recommend");
}

fn list_installs_json(iso: &Path) -> Value {
    let output = run(&["library-installs", "--json"], iso);
    json_stdout(&output, "library-installs")
}

/// T4（集成 09 F3）：对端推荐前进后，跟随安装出更新建议、固定安装不出。
#[test]
fn peer_recommendation_advance_suggests_update_for_follow_not_pinned() {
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
        initialize_library(iso);
        write_harness_state(iso, &["cursor", "opencode"]);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }

    let r1 = add_pdf(&iso_a, "1.0.0", "T4 正文。");
    verify_revision(&iso_a, &r1, "cursor");
    verify_revision(&iso_a, &r1, "opencode");
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    for target in ["cursor", "opencode"] {
        let installed = install_confirmed(&iso_b, "pdf-tools", target);
        assert_eq!(
            item(&installed, &format!("pdf-tools@{target}"))["result"],
            "succeeded"
        );
    }
    let pinned = confirmed(
        vec![
            "library-pin".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "cursor".to_string(),
            "--json".to_string(),
        ],
        &iso_b,
        "library-pin",
    );
    assert_eq!(item(&pinned, "pdf-tools@cursor")["result"], "succeeded");

    let r2 = promote_higher_revision(&iso_a, &r1, "1.0.0", "1.1.0", &["cursor", "opencode"]);
    assert_ne!(r1, r2);
    recommend(&iso_a, "pdf-tools", "general", &r2);
    sync_ok(&iso_a, "A 推荐后同步");
    sync_ok(&iso_b, "B 推荐后同步");

    let listing = list_installs_json(&iso_b);
    let suggestions = listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions 应为数组");
    let follow = suggestions
        .iter()
        .find(|suggestion| suggestion["target"] == "opencode")
        .unwrap_or_else(|| panic!("跟随目标应有更新建议：{listing}"));
    assert_eq!(follow["status"], "ready", "跟随项应可更新：{follow}");
    assert_eq!(follow["revision"], json!(r2), "跟随项建议应为 r2：{follow}");
    assert!(
        !suggestions
            .iter()
            .any(|suggestion| suggestion["target"] == "cursor"),
        "固定目标不应有更新建议：{listing}"
    );

    let output = run(&["library-update", "--json"], &iso_b);
    let update = json_stdout(&output, "library-update preview");
    let follow_item = item(&update, "pdf-tools@opencode");
    assert_eq!(follow_item["action"], "update", "{follow_item}");
    assert_eq!(follow_item["selectable"], true, "{follow_item}");
    let pinned_item = item(&update, "pdf-tools@cursor");
    assert_eq!(pinned_item["action"], "keep", "{pinned_item}");
    assert!(
        pinned_item["reason"]
            .as_str()
            .expect("固定项 reason")
            .contains("固定"),
        "固定项 reason 应含「固定」：{pinned_item}"
    );
}

/// T5（集成 09 F3）：推荐版本存在同步冲突时暂停更新建议，解决后恢复。
#[test]
fn recommendation_conflict_pauses_update_suggestions() {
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
        initialize_library(iso);
        write_harness_state(iso, &["opencode"]);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }

    let r1 = add_pdf(&iso_a, "1.0.0", "T5 r1 正文。");
    let r2 = promote_higher_revision(&iso_a, &r1, "1.0.0", "1.1.0", &["opencode"]);
    let r3 = promote_higher_revision(&iso_a, &r2, "1.1.0", "1.2.0", &["opencode"]);
    verify_revision(&iso_a, &r1, "opencode");
    recommend(&iso_a, "pdf-tools", "general", &r1);
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    for iso in [&iso_a, &iso_b] {
        let installed = install_confirmed(iso, "pdf-tools", "opencode");
        assert_eq!(
            item(&installed, "pdf-tools@opencode")["result"],
            "succeeded"
        );
    }

    recommend(&iso_a, "pdf-tools", "general", &r2);
    recommend(&iso_b, "pdf-tools", "general", &r3);
    sync_ok(&iso_a, "A 第一次同步");
    sync_ok(&iso_b, "B 第一次同步");
    sync_ok(&iso_a, "A 第二次同步");
    sync_ok(&iso_b, "B 第二次同步");

    let conflict_key = "variant/pdf-tools/general/recommended";
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let output = run(&["library-sync-conflicts", "--json"], iso);
        let list = json_stdout(&output, format!("{label} 冲突列表").as_str());
        let conflicts = list["conflicts"].as_array().expect("conflicts 数组");
        assert!(
            conflicts
                .iter()
                .any(|entry| entry["key"] == json!(conflict_key)),
            "{label} 应列出推荐冲突 {conflict_key}：{list}"
        );
    }

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let listing = list_installs_json(iso);
        let suggestions = listing["updateSuggestions"]
            .as_array()
            .expect("updateSuggestions 应为数组");
        assert!(
            !suggestions
                .iter()
                .any(|suggestion| suggestion["skill"] == "pdf-tools"),
            "{label} 冲突暂停时不应有 pdf-tools 更新建议：{listing}"
        );

        let output = run(&["library-update", "--json"], iso);
        let update = json_stdout(&output, format!("{label} library-update").as_str());
        let update_item = item(&update, "pdf-tools@opencode");
        assert_eq!(
            update_item["selectable"], false,
            "{label} 冲突暂停时更新项不可勾选：{update_item}"
        );
        assert_eq!(
            update_item["defaultSelected"], false,
            "{label} 冲突暂停时更新项默认不勾选：{update_item}"
        );
        assert!(
            update_item["reason"]
                .as_str()
                .expect("暂停 reason")
                .contains("同步冲突"),
            "{label} reason 应含「同步冲突」：{update_item}"
        );

        let output = run(
            &[
                "library-distribute",
                "pdf-tools",
                "--target",
                "opencode",
                "--json",
            ],
            iso,
        );
        let distribute = json_stdout(&output, format!("{label} library-distribute").as_str());
        let distribute_item = item(&distribute, "pdf-tools@opencode");
        assert_eq!(
            distribute_item["selectable"], false,
            "{label} 冲突暂停时分发项不可勾选：{distribute_item}"
        );
        assert_eq!(
            distribute_item["defaultSelected"], false,
            "{label} 冲突暂停时分发项默认不勾选：{distribute_item}"
        );
    }

    let output = confirm::write(|| {
        run_owned(
            &[
                "library-sync-resolve".to_string(),
                conflict_key.to_string(),
                "--remote".to_string(),
                "--json".to_string(),
            ],
            &iso_b,
        )
    });
    json_stdout(&output, "B 解决推荐冲突");
    sync_ok(&iso_b, "B 解决后同步");
    sync_ok(&iso_a, "A 解决后同步");

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let output = run(&["library-sync-conflicts", "--json"], iso);
        let list = json_stdout(&output, format!("{label} 解决后冲突列表").as_str());
        assert_eq!(list["conflictCount"], 0, "{label} 解决后冲突应清零：{list}");
        let listing = list_installs_json(iso);
        let suggestions = listing["updateSuggestions"]
            .as_array()
            .expect("updateSuggestions 应为数组");
        let suggestion = suggestions
            .iter()
            .find(|suggestion| suggestion["skill"] == "pdf-tools")
            .unwrap_or_else(|| panic!("{label} 解决后应恢复 pdf-tools 更新建议：{listing}"));
        assert_eq!(
            suggestion["status"], "ready",
            "{label} 恢复的建议应为 ready：{suggestion}"
        );
    }
}

/// 只手动安装过、没有任何分类关联的 Harness，删除后同样要在总的变更预览里看到卸载建议；
/// 桌面工作台用的就是这份预览，删除后的 Skill 在别处已经打不开。
#[test]
fn deleted_skill_installed_by_hand_is_suggested_for_uninstall_everywhere() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    write_harness_state(&iso, &["cursor", "opencode"]);
    migrate(&iso);
    let r1 = add_pdf(&iso, "1.0.0", "手动安装。");
    for target in ["cursor", "opencode"] {
        verify_revision(&iso, &r1, target);
        install_confirmed(&iso, "pdf-tools", target);
    }
    let output = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &iso));
    json_stdout(&output, "library-delete");
    let home_before = full_snapshot(&iso.join("home"), &[]);

    let all = ["library-link-distribute", "--json"];
    let preview = distribute_preview(&iso, &all, "删除后总预览");
    for target in ["cursor", "opencode"] {
        let entry = item(&preview, &format!("pdf-tools@{target}"));
        assert_eq!(entry["action"], "remove", "{entry}");
        assert_eq!(entry["defaultSelected"], false, "{entry}");
        assert!(entry["cause"].as_str().unwrap().contains("已从资源库删除"));
        assert!(
            preview["groups"].as_array().unwrap().iter().any(|group| {
                group["target"] == target
                    && group["items"] == serde_json::json!([format!("pdf-tools@{target}")])
            }),
            "分组里也要有这一项：{preview}"
        );
    }
    let only = ["library-link-distribute", "--target", "cursor", "--json"];
    let filtered = distribute_preview(&iso, &only, "只看 Cursor");
    let ids: Vec<&str> = filtered["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["pdf-tools@cursor"], "按目标筛选仍然有效");
    assert_eq!(full_snapshot(&iso.join("home"), &[]), home_before);

    let preview_id = preview["previewId"].as_str().unwrap();
    let select = ["--select", "pdf-tools@cursor"];
    let args = confirm_args(
        all.iter().map(|arg| arg.to_string()).collect(),
        preview_id,
        &select,
    );
    let done = json_stdout(&confirm::write(|| run_owned(&args, &iso)), "勾选确认");
    assert_eq!(item(&done, "pdf-tools@cursor")["result"], "succeeded");
    assert!(!skill_dir(&iso, "cursor", "pdf-tools").exists());
    assert!(
        skill_dir(&iso, "opencode", "pdf-tools").exists(),
        "没勾选的安装不动"
    );
}
