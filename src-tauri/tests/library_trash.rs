//! 工单 #30 验收：回收站、使用记录保护与到期清理。
//! 只通过真实程序子进程与进程内回环 S3（127.0.0.1）验收。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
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
    let output = confirm::write(|| run_owned(&args, iso));
    let added = json_stdout(&output, "library-add pdf-tools");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"].as_str().expect("修订").to_string()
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

fn configure_sync(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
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
    let confirm_output = confirm::write(|| run_owned(&confirm_args(args, &preview_id), iso));
    json_stdout(&confirm_output, &format!("{label} confirm"))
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

fn add_skill_named(iso: &Path, skill: &str, version: &str, marker: &str) -> String {
    let source = iso.join("inbox").join(format!("{skill}-{marker}"));
    write_skill(&source, skill, version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], iso));
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"].as_str().expect("修订").to_string()
}

fn draft_verify_manual(iso: &Path, draft_id: &str, target: &str) {
    let output = run(
        &[
            "draft-verify",
            draft_id,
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

fn create_dedicated_variant(
    iso: &Path,
    base_revision: &str,
    variant_name: &str,
    target: &str,
    marker: &str,
) -> String {
    let output = run(&["draft-create", "--from", base_revision, "--json"], iso);
    let draft = json_stdout(&output, "draft-create");
    let draft_id = draft["id"].as_str().expect("草稿 id").to_string();
    let draft_path = PathBuf::from(draft["path"].as_str().expect("草稿路径"));
    let mut skill_md = fs::read_to_string(draft_path.join("SKILL.md")).unwrap();
    skill_md.push_str(marker);
    skill_md.push('\n');
    fs::write(draft_path.join("SKILL.md"), skill_md).unwrap();
    draft_verify_manual(iso, &draft_id, target);
    let output = confirm::write(|| {
        run(
            &[
                "draft-promote",
                &draft_id,
                "--variant",
                variant_name,
                "--target",
                target,
                "--json",
            ],
            iso,
        )
    });
    let promoted = json_stdout(&output, "draft-promote 专用变体");
    promoted["revision"]
        .as_str()
        .expect("专用变体修订")
        .to_string()
}

fn add_library_mcp(iso: &Path, config: &Value) {
    let text = config.to_string();
    let output = confirm::write(|| run(&["add-library-mcp", "--config", &text, "--json"], iso));
    json_stdout(&output, "add-library-mcp");
}

fn list_library_mcp(iso: &Path, label: &str) -> Vec<Value> {
    let output = run(&["list-library-mcp", "--json"], iso);
    json_stdout(&output, label)
        .as_array()
        .unwrap_or_else(|| panic!("{label} 应为数组"))
        .clone()
}

fn show_json(iso: &Path, skill: &str, label: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, label)
}

fn variant<'a>(show: &'a Value, name: &str) -> Option<&'a Value> {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
}

fn expect_failure(output: &Output, label: &str, needle: &str) {
    assert!(
        !output.status.success(),
        "{label} 应失败：stdout={}",
        String::from_utf8_lossy(&output.stdout)
    );
    let message = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        message.contains(needle),
        "{label} 报错应含「{needle}」：{message}"
    );
}

fn parse_time(text: &str) -> chrono::DateTime<chrono::Utc> {
    chrono::DateTime::parse_from_rfc3339(text)
        .expect("RFC3339 时间")
        .with_timezone(&chrono::Utc)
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
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                r2_prefix,
                "--json",
            ],
            &iso_a,
        )
    });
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

    let output = confirm::write(|| {
        run(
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
        )
    });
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
    assert_eq!(
        preview["usage"]["readable"], true,
        "使用记录应可读：{preview}"
    );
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
        protected["reasons"]
            .as_array()
            .expect("reasons")
            .iter()
            .any(|reason| {
                reason
                    .as_str()
                    .is_some_and(|text| text.contains("设备") && text.contains(device_prefix))
            }),
        "保护原因应含匿名设备标识：{protected}"
    );
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", preview_id, "--json"],
            &iso_a,
            &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
        )
    });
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

/// S2a：单实例 Skill/变体/版本/MCP 进回收站并在 30 天内恢复。
#[test]
fn deleted_skill_variant_version_and_mcp_enter_trash_and_restore_within_thirty_days() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    initialize_library(&iso);

    // pdf-tools：1.0.0(r1)、1.1.0(r2)，推荐指向 r2。
    let r1 = add_pdf_at(&iso, "1.0.0", "s2a-v1 正文", false);
    let r2 = add_pdf_at(&iso, "1.1.0", "s2a-v2 正文", true);
    let r2_prefix = &r2[..20];
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                r2_prefix,
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "library-recommend r2");

    // doc-tools：general + cursor-only 专用变体。
    let doc_base = add_skill_named(&iso, "doc-tools", "1.0.0", "s2a-doc-base");
    create_dedicated_variant(&iso, &doc_base, "cursor-only", "cursor", "s2a-doc-cursor");

    // old-tools：一个版本。MCP：sm30-mcp。
    add_skill_named(&iso, "old-tools", "1.0.0", "s2a-old-base");
    add_library_mcp(
        &iso,
        &json!({
            "mcpServers": {
                "sm30-mcp": {
                    "command": "npx",
                    "args": ["-y", "sm30-server"],
                }
            }
        }),
    );
    let mcp_before = list_library_mcp(&iso, "删除前 list-library-mcp")
        .into_iter()
        .find(|server| server["name"] == "sm30-mcp")
        .expect("删除前应有 sm30-mcp");

    let home_before = full_snapshot(&iso.join("home"), &[]);

    // 四个删除。
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "删除 pdf-tools 1.0.0");
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "doc-tools",
                "--variant",
                "cursor-only",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "删除 doc-tools cursor-only");
    let output = confirm::write(|| run(&["library-delete", "old-tools", "--json"], &iso));
    json_stdout(&output, "删除 old-tools");
    let output = confirm::write(|| run(&["remove-library-mcp", "sm30-mcp", "--json"], &iso));
    json_stdout(&output, "删除 sm30-mcp");

    assert_eq!(
        full_snapshot(&iso.join("home"), &[]),
        home_before,
        "删除不得改动 home"
    );

    // 回收站恰好 4 项。
    let output = run(&["library-trash", "--json"], &iso);
    let trash = json_stdout(&output, "library-trash");
    let items = trash["items"].as_array().expect("items 应为数组");
    assert_eq!(items.len(), 4, "回收站应恰好 4 项：{trash}");
    let expected = [
        ("version:pdf-tools/general/1.0.0", "version"),
        ("variant:doc-tools/cursor-only", "variant"),
        ("skill:old-tools", "skill"),
        ("mcp:sm30-mcp", "mcpServer"),
    ];
    for (id, kind) in expected {
        let entry = trash_item(&trash, id);
        assert_eq!(entry["kind"], kind, "{id} kind");
        assert_eq!(entry["source"], "local", "{id} source");
        let deleted_at = parse_time(entry["deletedAt"].as_str().expect("deletedAt"));
        let expires_at = parse_time(entry["expiresAt"].as_str().expect("expiresAt"));
        assert_eq!(
            expires_at - deleted_at,
            chrono::Duration::days(30),
            "{id} 保留期应恰为 30 天"
        );
    }

    // 资源库与 MCP 列表看不到被删内容。
    let shown = show_json(&iso, "pdf-tools", "library-show pdf-tools");
    let general = variant(&shown, "general").expect("general 变体仍在");
    let versions: Vec<&str> = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .filter_map(|version| version["version"].as_str())
        .collect();
    assert_eq!(versions, vec!["1.1.0"], "pdf-tools 应只剩 1.1.0：{shown}");
    let shown_doc = show_json(&iso, "doc-tools", "library-show doc-tools");
    assert!(
        variant(&shown_doc, "cursor-only").is_none(),
        "cursor-only 应不可见：{shown_doc}"
    );
    let output = run(&["library-list", "--json"], &iso);
    let list = json_stdout(&output, "library-list");
    assert!(
        !list["skills"]
            .as_array()
            .expect("skills")
            .iter()
            .any(|skill| skill["name"] == "old-tools"),
        "old-tools 应不可见：{list}"
    );
    assert!(
        list_library_mcp(&iso, "删除后 list-library-mcp")
            .iter()
            .all(|server| server["name"] != "sm30-mcp"),
        "sm30-mcp 应不可见"
    );

    // 拒绝路径：data 目录快照前后一致。
    let data_before = full_snapshot(&iso.join("data"), &[]);
    let output = run(
        &[
            "library-delete",
            "pdf-tools",
            "--variant",
            "general",
            "--version",
            "1.1.0",
            "--json",
        ],
        &iso,
    );
    expect_failure(&output, "删除推荐所在版本", "推荐");
    let output = run(
        &[
            "library-delete",
            "doc-tools",
            "--variant",
            "general",
            "--json",
        ],
        &iso,
    );
    expect_failure(&output, "删除最后一个变体", "删除整个 Skill");
    let output = run(&["library-trash-restore", "no-such-id", "--json"], &iso);
    expect_failure(&output, "恢复不存在的 id", "回收站中没有");
    assert_eq!(
        full_snapshot(&iso.join("data"), &[]),
        data_before,
        "拒绝路径应零写入"
    );

    // 29 天后逐项恢复。
    let future = (chrono::Utc::now() + chrono::Duration::days(29)).to_rfc3339();
    for id in [
        "version:pdf-tools/general/1.0.0",
        "variant:doc-tools/cursor-only",
        "skill:old-tools",
        "mcp:sm30-mcp",
    ] {
        let output = confirm::write(|| {
            run_with_env(
                &["library-trash-restore", id, "--json"],
                &iso,
                &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
            )
        });
        let restored = json_stdout(&output, "library-trash-restore");
        assert_eq!(restored["id"], id);
        assert_eq!(restored["restored"], true, "恢复结果：{restored}");
    }

    // 全部内容回来。
    let shown = show_json(&iso, "pdf-tools", "恢复后 library-show pdf-tools");
    let general = variant(&shown, "general").expect("general 变体");
    let revisions: Vec<&str> = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .filter(|version| version["version"] == "1.0.0")
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .filter_map(|revision| revision["revision"].as_str())
        .collect();
    assert!(revisions.contains(&r1.as_str()), "r1 应回到 1.0.0：{shown}");
    let shown_doc = show_json(&iso, "doc-tools", "恢复后 library-show doc-tools");
    assert_eq!(
        variant(&shown_doc, "cursor-only").expect("cursor-only 应恢复")["targets"],
        json!(["cursor"]),
        "cursor-only targets 应保留：{shown_doc}"
    );
    let output = run(&["library-list", "--json"], &iso);
    let list = json_stdout(&output, "恢复后 library-list");
    assert!(
        list["skills"]
            .as_array()
            .expect("skills")
            .iter()
            .any(|skill| skill["name"] == "old-tools"),
        "old-tools 应恢复：{list}"
    );
    let mcp_after = list_library_mcp(&iso, "恢复后 list-library-mcp")
        .into_iter()
        .find(|server| server["name"] == "sm30-mcp")
        .expect("sm30-mcp 应恢复");
    for key in ["command", "args", "env", "transport"] {
        assert_eq!(
            mcp_after[key], mcp_before[key],
            "sm30-mcp {key} 应与删除前一致"
        );
    }

    let output = run(&["library-trash", "--json"], &iso);
    let trash = json_stdout(&output, "恢复后 library-trash");
    assert_eq!(
        trash["items"].as_array().expect("items").len(),
        0,
        "恢复后回收站应为空：{trash}"
    );
    assert_eq!(
        full_snapshot(&iso.join("home"), &[]),
        home_before,
        "全程不得改动 home"
    );
}

fn assert_content_absent(iso: &Path, label: &str) {
    let shown = show_json(iso, "pdf-tools", label);
    let general = variant(&shown, "general").expect("general 变体仍在");
    let versions: Vec<&str> = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .filter_map(|version| version["version"].as_str())
        .collect();
    assert_eq!(
        versions,
        vec!["1.1.0"],
        "{label} pdf-tools 应只剩 1.1.0：{shown}"
    );
    let shown_doc = show_json(iso, "doc-tools", label);
    assert!(
        variant(&shown_doc, "cursor-only").is_none(),
        "{label} cursor-only 应不可见：{shown_doc}"
    );
    let output = run(&["library-list", "--json"], iso);
    let list = json_stdout(&output, label);
    assert!(
        !list["skills"]
            .as_array()
            .expect("skills")
            .iter()
            .any(|skill| skill["name"] == "old-tools"),
        "{label} old-tools 应不可见：{list}"
    );
    assert!(
        list_library_mcp(iso, label)
            .iter()
            .all(|server| server["name"] != "sm30-mcp"),
        "{label} sm30-mcp 应不可见"
    );
}

fn assert_content_present(iso: &Path, label: &str, r1: &str, mcp_before: &Value) {
    let shown = show_json(iso, "pdf-tools", label);
    let general = variant(&shown, "general").expect("general 变体");
    let revisions: Vec<&str> = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .filter(|version| version["version"] == "1.0.0")
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .filter_map(|revision| revision["revision"].as_str())
        .collect();
    assert!(revisions.contains(&r1), "{label} r1 应在 1.0.0：{shown}");
    let shown_doc = show_json(iso, "doc-tools", label);
    assert_eq!(
        variant(&shown_doc, "cursor-only")
            .unwrap_or_else(|| panic!("{label} cursor-only 应存在：{shown_doc}"))["targets"],
        json!(["cursor"]),
        "{label} cursor-only targets"
    );
    let output = run(&["library-list", "--json"], iso);
    let list = json_stdout(&output, label);
    assert!(
        list["skills"]
            .as_array()
            .expect("skills")
            .iter()
            .any(|skill| skill["name"] == "old-tools"),
        "{label} old-tools 应存在：{list}"
    );
    let server = list_library_mcp(iso, label)
        .into_iter()
        .find(|server| server["name"] == "sm30-mcp")
        .unwrap_or_else(|| panic!("{label} sm30-mcp 应存在"));
    for key in ["command", "args", "env", "transport"] {
        assert_eq!(
            server[key], mcp_before[key],
            "{label} sm30-mcp {key} 应一致"
        );
    }
}

fn trash_ids(iso: &Path, label: &str) -> Vec<(String, String)> {
    let output = run(&["library-trash", "--json"], iso);
    json_stdout(&output, label)["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .map(|item| {
            (
                item["id"].as_str().expect("id").to_string(),
                item["source"].as_str().expect("source").to_string(),
            )
        })
        .collect()
}

fn prepare_four_resources(iso: &Path) -> (String, Value) {
    let r1 = add_pdf_at(iso, "1.0.0", "s2b-v1 正文", false);
    let r2 = add_pdf_at(iso, "1.1.0", "s2b-v2 正文", true);
    let r2_prefix = &r2[..20];
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                r2_prefix,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-recommend r2");
    let doc_base = add_skill_named(iso, "doc-tools", "1.0.0", "s2b-doc-base");
    create_dedicated_variant(iso, &doc_base, "cursor-only", "cursor", "s2b-doc-cursor");
    add_skill_named(iso, "old-tools", "1.0.0", "s2b-old-base");
    add_library_mcp(
        iso,
        &json!({
            "mcpServers": {
                "sm30-mcp": {
                    "command": "npx",
                    "args": ["-y", "sm30-server"],
                }
            }
        }),
    );
    let mcp = list_library_mcp(iso, "准备后 list-library-mcp")
        .into_iter()
        .find(|server| server["name"] == "sm30-mcp")
        .expect("应有 sm30-mcp");
    (r1, mcp)
}

fn delete_four_resources(iso: &Path) {
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "删除 pdf-tools 1.0.0");
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "doc-tools",
                "--variant",
                "cursor-only",
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "删除 doc-tools cursor-only");
    let output = confirm::write(|| run(&["library-delete", "old-tools", "--json"], iso));
    json_stdout(&output, "删除 old-tools");
    let output = confirm::write(|| run(&["remove-library-mcp", "sm30-mcp", "--json"], iso));
    json_stdout(&output, "删除 sm30-mcp");
}

fn restore_ids(iso: &Path, ids: &[&str], label: &str) {
    for id in ids {
        let output = confirm::write(|| run(&["library-trash-restore", id, "--json"], iso));
        let restored = json_stdout(&output, label);
        assert_eq!(restored["restored"], true, "{label} 恢复 {id}：{restored}");
    }
}

/// S2b：删除与恢复经同步在对端生效，离线设备的旧数据不回灌。
#[test]
fn trash_deletions_and_restores_sync_between_instances_without_stale_reflow() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    let iso_c = isolated_instance(temp.path(), "iso-c");
    for iso in [&iso_a, &iso_b, &iso_c] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint);
    }

    let (r1, mcp_before) = prepare_four_resources(&iso_a);
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
    sync_ok(&iso_c, "C 初始同步");
    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        assert_content_present(iso, &format!("{name} 初始"), &r1, &mcp_before);
    }

    delete_four_resources(&iso_a);
    sync_ok(&iso_a, "A 删除后同步");
    sync_ok(&iso_b, "B 删除后同步");
    assert_content_absent(&iso_b, "B 删除后");
    let ids_b = trash_ids(&iso_b, "B library-trash");
    assert_eq!(ids_b.len(), 4, "B 回收站应恰好 4 项：{ids_b:?}");
    for (id, source) in &ids_b {
        assert_eq!(source, "sync", "B 的 {id} 应来自同步");
    }
    for expected in [
        "version:pdf-tools/general/1.0.0",
        "variant:doc-tools/cursor-only",
        "skill:old-tools",
        "mcp:sm30-mcp",
    ] {
        assert!(
            ids_b.iter().any(|(id, _)| id == expected),
            "B 回收站缺少 {expected}：{ids_b:?}"
        );
    }

    // 防回灌：C 带旧清单与旧 meta 同步一次；A、B 再同步；C 再同步。
    sync_ok(&iso_c, "C 首次追同步");
    sync_ok(&iso_a, "A 防回灌同步");
    sync_ok(&iso_b, "B 防回灌同步");
    assert_content_absent(&iso_a, "A 防回灌后");
    assert_content_absent(&iso_b, "B 防回灌后");
    sync_ok(&iso_c, "C 第二次同步");
    assert_content_absent(&iso_c, "C 第二次同步后");
    let ids_c = trash_ids(&iso_c, "C library-trash");
    assert_eq!(ids_c.len(), 4, "C 回收站应恰好 4 项：{ids_c:?}");

    // 恢复双向同步：B 恢复 version+mcp，A 恢复 variant+skill。
    restore_ids(
        &iso_b,
        &["version:pdf-tools/general/1.0.0", "mcp:sm30-mcp"],
        "B 恢复",
    );
    restore_ids(
        &iso_a,
        &["variant:doc-tools/cursor-only", "skill:old-tools"],
        "A 恢复",
    );
    sync_ok(&iso_b, "B 恢复后同步");
    sync_ok(&iso_a, "A 恢复后同步");
    sync_ok(&iso_b, "B 收敛同步");
    sync_ok(&iso_c, "C 恢复后同步");
    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        assert_content_present(iso, &format!("{name} 恢复后"), &r1, &mcp_before);
        let ids = trash_ids(iso, &format!("{name} 恢复后 library-trash"));
        assert!(ids.is_empty(), "{name} 恢复后回收站应为空：{ids:?}");
    }
    // 最后让所有端再收敛一次并检查无元数据冲突。
    sync_ok(&iso_a, "A 最终收敛");
    sync_ok(&iso_b, "B 最终收敛");
    sync_ok(&iso_c, "C 最终收敛");
    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        let output = run(&["library-sync-status", "--json"], iso);
        let status = json_stdout(&output, "library-sync-status");
        assert!(
            status["metadataConflicts"]
                .as_array()
                .expect("metadataConflicts")
                .is_empty(),
            "{name} 不应有元数据冲突：{status}"
        );
    }
}

#[test]
fn recommending_a_version_in_trash_is_refused_until_restored() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso-a");
    initialize_library(&iso);

    let r1 = add_pdf_at(&iso, "1.0.0", "v1 正文", false);
    let r2 = add_pdf_at(&iso, "1.1.0", "v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "library-recommend r2");

    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "删除 1.0.0");

    let data_before = full_snapshot(&iso.join("data"), &[]);

    let output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--version",
            "1.0.0",
            "--json",
        ],
        &iso,
    );
    assert!(
        !output.status.success(),
        "回收站版本按版本号推荐应失败：{output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("该版本已进入回收站，不能设为推荐"),
        "stderr 应含回收站提示：{stderr}"
    );

    let output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--revision",
            &r1[..12],
            "--json",
        ],
        &iso,
    );
    assert!(
        !output.status.success(),
        "回收站版本按修订推荐应失败：{output:?}"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("该版本已进入回收站，不能设为推荐"),
        "stderr 应含回收站提示：{stderr}"
    );

    assert_eq!(
        full_snapshot(&iso.join("data"), &[]),
        data_before,
        "拒绝后 data 目录不应变化"
    );

    let output = confirm::write(|| {
        run(
            &[
                "library-trash-restore",
                "version:pdf-tools/general/1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "恢复 1.0.0");

    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    let value = json_stdout(&output, "恢复后推荐 1.0.0");
    assert_eq!(value["status"], "changed", "恢复后推荐应成功：{value}");
}

fn at_days(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).to_rfc3339()
}

fn run_at(args: &[&str], iso: &Path, days: i64) -> Output {
    let now = at_days(days);
    run_with_env(args, iso, &[("SKILLS_MANAGER_TEST_NOW", now.as_str())])
}

fn history_entry_at<'a>(
    entries: &'a [Value],
    predicate: impl Fn(&Value) -> bool,
    label: &str,
) -> &'a Value {
    entries
        .iter()
        .find(|entry| predicate(*entry))
        .unwrap_or_else(|| panic!("缺少状态 {label}：{entries:?}"))
}

fn entry_revision(entry: &Value) -> &str {
    entry["value"]["variants"]["general"]["recommended"]["revision"]
        .as_str()
        .expect("recommended revision")
}

fn entry_categories(entry: &Value) -> Vec<&str> {
    entry["value"]["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect()
}

/// S3：状态历史记录每次改动并可恢复到任一早期状态。
#[test]
fn state_history_keeps_every_change_and_restores_any_earlier_state() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    initialize_library(&iso);

    let home_before = full_snapshot(&iso.join("home"), &[]);

    // +0/+1：两个版本（首个版本自动推荐 r1）。
    let source = iso.join("inbox").join("pdf-tools-v1");
    write_skill(&source, "pdf-tools", "1.0.0", "s3-v1 正文");
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run_at(&["library-add", &source_arg, "--json"], &iso, 0));
    let added = json_stdout(&output, "library-add 1.0.0");
    let r1 = added["revision"].as_str().expect("r1").to_string();
    let source = iso.join("inbox").join("pdf-tools-v2");
    write_skill(&source, "pdf-tools", "1.1.0", "s3-v2 正文");
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run_at(
            &["library-add", &source_arg, "--skill", "pdf-tools", "--json"],
            &iso,
            1,
        )
    });
    let added = json_stdout(&output, "library-add 1.1.0");
    let r2 = added["revision"].as_str().expect("r2").to_string();

    // +2：分类 开发；+3：推荐 r2；+4：分类 文档。
    let output = confirm::write(|| {
        run_at(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "开发",
                "--json",
            ],
            &iso,
            2,
        )
    });
    json_stdout(&output, "category-set 开发");
    let output = confirm::write(|| {
        run_at(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso,
            3,
        )
    });
    json_stdout(&output, "recommend r2");
    let output = confirm::write(|| {
        run_at(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "文档",
                "--json",
            ],
            &iso,
            4,
        )
    });
    json_stdout(&output, "category-set 文档");

    // 历史：新到旧、最新 current、四种状态各一条、at 递减。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso,
    );
    let history = json_stdout(&output, "state-history pdf-tools");
    assert_eq!(history["kind"], "skill");
    let entries = history["entries"].as_array().expect("entries");
    assert!(entries.len() >= 4, "应至少 4 条历史：{history}");
    assert_eq!(entries[0]["current"], true, "最新一条应 current=true");
    assert_eq!(
        entry_categories(&entries[0]),
        vec!["文档"],
        "最新应为文档分类"
    );
    assert_eq!(entry_revision(&entries[0]), r2, "最新应推荐 r2");
    let dev_r1 = history_entry_at(
        entries,
        |entry| entry_categories(entry) == vec!["开发"] && entry_revision(entry) == r1,
        "开发+r1",
    );
    history_entry_at(
        entries,
        |entry| entry_categories(entry) == vec!["开发"] && entry_revision(entry) == r2,
        "开发+r2",
    );
    let plain_r1 = history_entry_at(
        entries,
        |entry| entry_categories(entry).is_empty() && entry_revision(entry) == r1,
        "无分类+r1",
    );
    let times: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry["at"].as_str())
        .collect();
    let mut sorted = times.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(times, sorted, "entries 应按时间递减：{times:?}");
    let dev_r1_id = dev_r1["id"].as_str().expect("entry id").to_string();
    let plain_r1_id = plain_r1["id"].as_str().expect("entry id").to_string();

    // +29：恢复「开发+r1」。
    let output =
        confirm::write(|| run_at(&["library-state-restore", &dev_r1_id, "--json"], &iso, 29));
    let restored = json_stdout(&output, "恢复 开发+r1");
    assert_eq!(restored["kind"], "skill");
    let shown = show_json(&iso, "pdf-tools", "恢复后 library-show");
    let categories: Vec<&str> = shown["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(categories, vec!["开发"], "恢复后分类应为开发：{shown}");
    let general = variant(&shown, "general").expect("general");
    assert_eq!(general["recommended"]["revision"], r1, "推荐应回到 r1");
    assert_eq!(
        general["recommended"]["mode"], "manual",
        "恢复后推荐 mode 应为 manual"
    );
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso,
    );
    let history = json_stdout(&output, "恢复后 state-history");
    let newest = &history["entries"][0];
    assert_eq!(newest["current"], true, "恢复后最新一条应 current=true");
    assert_eq!(entry_categories(newest), vec!["开发"]);
    assert_eq!(entry_revision(newest), r1);

    // 再恢复「无分类+r1」。
    let output =
        confirm::write(|| run_at(&["library-state-restore", &plain_r1_id, "--json"], &iso, 29));
    json_stdout(&output, "恢复 无分类+r1");
    let shown = show_json(&iso, "pdf-tools", "再次恢复后 library-show");
    let categories: Vec<&str> = shown["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert!(categories.is_empty(), "恢复后应无分类：{shown}");

    // MCP：add(--a) → remove → add(--b)。
    let output = confirm::write(|| {
        run_at(
            &[
                "add-library-mcp",
                "--config",
                "{\"mcpServers\":{\"sm30-mcp\":{\"command\":\"npx\",\"args\":[\"--a\"]}}}",
                "--json",
            ],
            &iso,
            10,
        )
    });
    json_stdout(&output, "add sm30-mcp --a");
    let output = confirm::write(|| run_at(&["remove-library-mcp", "sm30-mcp", "--json"], &iso, 11));
    json_stdout(&output, "remove sm30-mcp");
    let output = confirm::write(|| {
        run_at(
            &[
                "add-library-mcp",
                "--config",
                "{\"mcpServers\":{\"sm30-mcp\":{\"command\":\"npx\",\"args\":[\"--b\"]}}}",
                "--json",
            ],
            &iso,
            12,
        )
    });
    json_stdout(&output, "add sm30-mcp --b");

    let output = run(
        &["library-state-history", "--mcp", "sm30-mcp", "--json"],
        &iso,
    );
    let mcp_history = json_stdout(&output, "state-history sm30-mcp");
    assert_eq!(mcp_history["kind"], "mcpServer");
    let mcp_entries = mcp_history["entries"].as_array().expect("entries");
    let args_a = mcp_entries
        .iter()
        .find(|entry| entry["value"]["args"] == json!(["--a"]))
        .unwrap_or_else(|| panic!("应有 args --a 状态：{mcp_history}"));
    assert!(
        mcp_entries.iter().any(|entry| entry["value"].is_null()),
        "应有 null 状态：{mcp_history}"
    );
    assert_eq!(
        mcp_entries[0]["value"]["args"],
        json!(["--b"]),
        "最新应为 --b"
    );
    assert_eq!(mcp_entries[0]["current"], true);
    let args_a_id = args_a["id"].as_str().expect("id").to_string();
    let null_id = mcp_entries
        .iter()
        .find(|entry| entry["value"].is_null())
        .expect("null entry")["id"]
        .as_str()
        .expect("id")
        .to_string();

    // 恢复 args --a。
    let output =
        confirm::write(|| run_at(&["library-state-restore", &args_a_id, "--json"], &iso, 29));
    json_stdout(&output, "恢复 mcp --a");
    let servers = list_library_mcp(&iso, "恢复后 list-library-mcp");
    let server = servers
        .iter()
        .find(|server| server["name"] == "sm30-mcp")
        .expect("sm30-mcp 应在");
    assert_eq!(
        server["args"],
        json!(["--a"]),
        "恢复后 args 应为 --a：{server}"
    );

    // 拒绝：value 为 null 的条目。
    let data_before = full_snapshot(&iso.join("data"), &[]);
    let output = run_at(&["library-state-restore", &null_id, "--json"], &iso, 29);
    assert!(!output.status.success(), "恢复 null 条目应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("回收站"),
        "null 条目提示应含回收站：{stderr}"
    );
    assert_eq!(
        full_snapshot(&iso.join("data"), &[]),
        data_before,
        "null 条目拒绝不得改动 data"
    );

    // 拒绝：未知 entryId。
    let output = run_at(
        &["library-state-restore", "h-000000000000", "--json"],
        &iso,
        29,
    );
    assert!(!output.status.success(), "未知 entryId 应失败");
    assert_eq!(
        full_snapshot(&iso.join("data"), &[]),
        data_before,
        "未知条目拒绝不得改动 data"
    );

    // 拒绝：推荐修订在回收站。先删 1.1.0（推荐已是 r1）。
    let output = confirm::write(|| {
        run_at(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.1.0",
                "--json",
            ],
            &iso,
            13,
        )
    });
    json_stdout(&output, "删除 1.1.0");
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso,
    );
    let history = json_stdout(&output, "删除后 state-history");
    let entries = history["entries"].as_array().expect("entries");
    let dev_r2 = history_entry_at(
        entries,
        |entry| entry_categories(entry) == vec!["开发"] && entry_revision(entry) == r2,
        "开发+r2",
    );
    let dev_r2_id = dev_r2["id"].as_str().expect("id").to_string();
    let data_before = full_snapshot(&iso.join("data"), &[]);
    let output = run_at(&["library-state-restore", &dev_r2_id, "--json"], &iso, 29);
    assert!(!output.status.success(), "推荐修订在回收站应拒绝");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("回收站"), "提示应含回收站：{stderr}");
    assert_eq!(
        full_snapshot(&iso.join("data"), &[]),
        data_before,
        "回收站推荐拒绝不得改动 data"
    );
    assert_eq!(
        full_snapshot(&iso.join("home"), &[]),
        home_before,
        "全程不得改动 home"
    );
}

fn revision_dir_exists(iso: &Path, revision: &str) -> bool {
    let hex = revision.strip_prefix("sha256:").expect("sha256 前缀");
    iso.join("data/library/revisions").join(hex).is_dir()
}

fn bucket_object_exists(s3: &LocalS3, revision: &str) -> bool {
    let hex = revision.strip_prefix("sha256:").expect("sha256 前缀");
    s3.bucket_dir(BUCKET)
        .join("skills-manager-v2/revisions")
        .join(format!("{hex}.zip"))
        .is_file()
}

/// S4：清理移除到期回收站项与历史，保留未到期项。
#[test]
fn purge_removes_expired_trash_items_and_history_but_keeps_recent_ones() {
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

    // A 准备四类资源并产生一条历史。
    let r1 = add_pdf_at(&iso_a, "1.0.0", "s4-v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "s4-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "recommend r2");
    let r3 = add_skill_named(&iso_a, "old-tools", "1.0.0", "s4-old");
    let doc_base = add_skill_named(&iso_a, "doc-tools", "1.0.0", "s4-doc-base");
    let r4 = create_dedicated_variant(&iso_a, &doc_base, "cursor-only", "cursor", "s4-doc-cursor");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {"sm30-mcp": {"command": "npx", "args": ["-y", "sm30-server"]}}}),
    );
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "开发",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "category-set 开发");

    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    // A 删除四项，按 A、B、A 同步让两端都应用墓碑。
    let output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&output, "删除 1.0.0");
    let output = confirm::write(|| run(&["library-delete", "old-tools", "--json"], &iso_a));
    json_stdout(&output, "删除 old-tools");
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "doc-tools",
                "--variant",
                "cursor-only",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "删除 cursor-only");
    let output = confirm::write(|| run(&["remove-library-mcp", "sm30-mcp", "--json"], &iso_a));
    json_stdout(&output, "删除 sm30-mcp");
    sync_ok(&iso_a, "A 删除后同步");
    sync_ok(&iso_b, "B 应用墓碑");
    sync_ok(&iso_a, "A 再同步");

    let expected_ids = [
        "version:pdf-tools/general/1.0.0",
        "variant:doc-tools/cursor-only",
        "skill:old-tools",
        "mcp:sm30-mcp",
    ];

    // +29 天：全部未到期。
    let future29 = at_days(29);
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future29.as_str())],
    );
    let preview = json_stdout(&output, "+29 清理预览");
    assert_eq!(
        preview["usage"]["readable"], true,
        "使用记录可读：{preview}"
    );
    assert_eq!(
        preview["history"]["expiredEntries"], 0,
        "+29 历史应无到期：{preview}"
    );
    for id in &expected_ids {
        let item = purge_item(&preview, id);
        assert_eq!(item["action"], "keep", "+29 {id} 应保留");
        assert_eq!(item["reason"], "未到期", "+29 {id} 原因");
    }
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_a,
            &[("SKILLS_MANAGER_TEST_NOW", future29.as_str())],
        )
    });
    let confirmed = json_stdout(&output, "+29 清理确认");
    assert_eq!(
        confirmed["purged"],
        json!([]),
        "+29 不应清理任何项：{confirmed}"
    );
    let output = run(&["library-trash", "--json"], &iso_a);
    let trash = json_stdout(&output, "+29 library-trash");
    for id in &expected_ids {
        trash_item(&trash, id);
    }
    for revision in [&r1, &r2, &r3, &r4] {
        assert!(
            revision_dir_exists(&iso_a, revision),
            "+29 {revision} 目录应在"
        );
    }

    // +31 天：全部到期清理。
    let future31 = at_days(31);
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future31.as_str())],
    );
    let preview = json_stdout(&output, "+31 清理预览");
    for id in &expected_ids {
        let item = purge_item(&preview, id);
        assert_eq!(item["action"], "purge", "+31 {id} 应清理：{item}");
    }
    assert!(
        preview["history"]["expiredEntries"]
            .as_u64()
            .expect("expiredEntries")
            > 0,
        "+31 历史应有到期条目：{preview}"
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_a,
            &[("SKILLS_MANAGER_TEST_NOW", future31.as_str())],
        )
    });
    let confirmed = json_stdout(&output, "+31 清理确认");
    let purged: Vec<&str> = confirmed["purged"]
        .as_array()
        .expect("purged")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for id in &expected_ids {
        assert!(purged.contains(id), "purged 应含 {id}：{confirmed}");
    }
    assert!(
        confirmed["removedRemoteObjects"]
            .as_u64()
            .expect("removedRemoteObjects")
            >= 3,
        "应至少删除 3 个桶内对象：{confirmed}"
    );
    assert!(
        confirmed["removedHistoryEntries"]
            .as_u64()
            .expect("removedHistoryEntries")
            > 0,
        "应删除历史条目：{confirmed}"
    );

    let output = run(&["library-trash", "--json"], &iso_a);
    let trash = json_stdout(&output, "+31 后 library-trash");
    assert_eq!(trash["items"], json!([]), "回收站应为空：{trash}");

    for revision in [&r1, &r3, &r4] {
        assert!(
            !revision_dir_exists(&iso_a, revision),
            "{revision} 本机目录应删除"
        );
        assert!(
            !bucket_object_exists(&s3, revision),
            "{revision} 桶内对象应删除"
        );
    }
    assert!(revision_dir_exists(&iso_a, &r2), "r2 本机目录应保留");
    assert!(bucket_object_exists(&s3, &r2), "r2 桶内对象应保留");

    // 历史：没有早于 cutoff 的条目，current 仍是现状。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let history = json_stdout(&output, "清理后 state-history");
    let cutoff =
        chrono::DateTime::parse_from_rfc3339(&future31).expect("now") - chrono::Duration::days(30);
    for entry in history["entries"].as_array().expect("entries") {
        let at =
            chrono::DateTime::parse_from_rfc3339(entry["at"].as_str().expect("at")).expect("at");
        assert!(at >= cutoff, "历史条目不应早于 cutoff：{entry}");
    }
    assert!(
        !history["current"].is_null(),
        "current 应仍是现状：{history}"
    );

    // 清理后恢复失败；墓碑永久挡住旧数据。
    let output = run(
        &[
            "library-trash-restore",
            "version:pdf-tools/general/1.0.0",
            "--json",
        ],
        &iso_a,
    );
    assert!(!output.status.success(), "已清理项恢复应失败");
    sync_ok(&iso_b, "B 再同步");
    sync_ok(&iso_a, "A 再同步");
    let shown = show_json(&iso_a, "pdf-tools", "最终 library-show");
    let general = variant(&shown, "general").expect("general");
    let versions: Vec<&str> = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .filter_map(|version| version["version"].as_str())
        .collect();
    assert_eq!(versions, vec!["1.1.0"], "A 仍不应有 1.0.0：{shown}");
}

fn write_harness_state_with_extras(iso: &Path, targets: &[&str], extras: Value) {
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
    let mut state = json!({ "agents": agents });
    if let (Some(obj), Some(extra)) = (state.as_object_mut(), extras.as_object()) {
        for (key, value) in extra {
            obj.insert(key.clone(), value.clone());
        }
    }
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
}

fn bucket_files(s3: &LocalS3) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![s3.bucket_dir(BUCKET)];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push(path);
            }
        }
    }
    out
}

/// S5：使用记录只以匿名 id 标识设备。
#[test]
fn usage_records_identify_devices_only_by_anonymous_id() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    let extras = json!({"deviceName": "sm30-laptop-of-alice", "deviceId": "legacy-device-sm30"});
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint);
    }
    write_harness_state_with_extras(&iso_a, &[], extras.clone());
    write_harness_state_with_extras(&iso_b, &["cursor"], extras.clone());

    let r1 = add_pdf_at(&iso_a, "1.0.0", "s5-v1 正文", false);
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
    verify_revision(&iso_b, &r1, "cursor");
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
    sync_ok(&iso_b, "B 发布使用记录");
    sync_ok(&iso_a, "A 再同步");

    let output = run(&["library-sync-status", "--json"], &iso_a);
    let status_a = json_stdout(&output, "A sync-status");
    let device_a = status_a["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();
    let output = run(&["library-sync-status", "--json"], &iso_b);
    let status_b = json_stdout(&output, "B sync-status");
    let device_b = status_b["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();

    // 桶内 usage/ 恰有 2 个对象，文件名即 deviceId，顶层键恰为设计的 5 个。
    let usage_dir = s3.bucket_dir(BUCKET).join("skills-manager-v2/usage");
    let mut usage_files: Vec<PathBuf> = fs::read_dir(&usage_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    usage_files.sort();
    assert_eq!(
        usage_files.len(),
        2,
        "usage 应恰有 2 个对象：{usage_files:?}"
    );
    let names: Vec<String> = usage_files
        .iter()
        .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    assert!(
        names.contains(&format!("{device_a}.json")) && names.contains(&format!("{device_b}.json")),
        "usage 文件名应为两个 deviceId：{names:?}"
    );
    for path in &usage_files {
        let text = fs::read_to_string(path).unwrap();
        let value: Value = serde_json::from_str(&text).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("顶层对象")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "deviceId",
                "formatVersion",
                "retiredDevices",
                "revisions",
                "updatedAt"
            ],
            "顶层键应恰为设计的 5 个：{text}"
        );
    }
    let b_text = fs::read_to_string(usage_dir.join(format!("{device_b}.json"))).unwrap();
    let b_usage: Value = serde_json::from_str(&b_text).unwrap();
    assert!(
        b_usage["revisions"]
            .as_array()
            .expect("revisions")
            .iter()
            .any(|revision| revision.as_str() == Some(r1.as_str())),
        "B 的 revisions 应含已安装修订：{b_usage}"
    );

    // 桶内任何对象都不含设备名、旧 id、home 路径；验收记录中的 targetName 是
    // 预设 Harness 常量（#27 起同步），不是设备信息，故只对 usage/ 对象检查 Harness 名称。
    let home_b = iso_b.join("home").to_string_lossy().to_string();
    for path in bucket_files(&s3) {
        let bytes = fs::read(&path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        if path.starts_with(s3.bucket_dir(BUCKET).join("skills-manager-v2/usage")) {
            assert!(
                !text.contains("Cursor"),
                "使用记录 {} 不应含 Harness 显示名",
                path.display()
            );
        }
        for forbidden in ["sm30-laptop-of-alice", "legacy-device-sm30"] {
            assert!(
                !text.contains(forbidden),
                "{} 不应含 {forbidden}",
                path.display()
            );
        }
        assert!(
            !text.contains(&home_b),
            "{} 不应含 B 的 home 路径",
            path.display()
        );
    }

    // library-devices：两项、匿名 label、thisDevice 正确。
    let output = run(&["library-devices", "--json"], &iso_a);
    let devices = json_stdout(&output, "library-devices");
    let list = devices["devices"].as_array().expect("devices");
    assert_eq!(list.len(), 2, "devices 应恰 2 项：{devices}");
    for entry in list {
        let id = entry["deviceId"].as_str().expect("deviceId");
        assert!(
            id == device_a || id == device_b,
            "deviceId 应为同步 id：{entry}"
        );
        assert_eq!(
            entry["label"],
            json!(format!("设备 {}", &id[..8])),
            "label 应为匿名形式：{entry}"
        );
        assert_eq!(entry["thisDevice"], json!(id == device_a));
    }
    let b_entry = list
        .iter()
        .find(|entry| entry["deviceId"] == device_b)
        .expect("B 项");
    assert!(
        b_entry["revisions"]
            .as_array()
            .expect("revisions")
            .iter()
            .any(|revision| revision.as_str() == Some(r1.as_str())),
        "B 项 revisions 应含该修订：{b_entry}"
    );
    let text = serde_json::to_string(&devices).unwrap();
    assert!(!text.contains("sm30-laptop-of-alice"), "输出不应含设备名");
    assert!(!text.contains("legacy-device-sm30"), "输出不应含旧 id");
}

fn distribute_preview(iso: &Path, args: &[&str], label: &str) -> Value {
    let output = run(args, iso);
    let preview = json_stdout(&output, label);
    assert!(
        preview["previewId"].as_str().is_some(),
        "{label} 应含 previewId：{preview}"
    );
    preview
}

/// S6：本机链接安装保护其修订不被清理。
#[test]
fn local_link_install_protects_its_revision_from_purge() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    initialize_library(&iso);
    write_harness_state(&iso, &["cursor"]);

    let r1 = add_pdf_at(&iso, "1.0.0", "s6-v1 正文", false);
    let r2 = add_pdf_at(&iso, "1.1.0", "s6-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "recommend r2");
    verify_revision(&iso, &r1, "cursor");
    verify_revision(&iso, &r2, "cursor");
    let installed = confirmed(
        vec![
            "library-install".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "cursor".to_string(),
            "--json".to_string(),
        ],
        &iso,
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
        &iso,
        "library-pin",
    );
    assert_eq!(item(&pinned, "pdf-tools@cursor")["result"], "succeeded");

    let installs: Value =
        serde_json::from_str(&fs::read_to_string(iso.join("data/library-installs.json")).unwrap())
            .unwrap();
    let record = installs["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "pdf-tools" && record["target"] == "cursor")
        .expect("cursor 安装记录");
    assert_eq!(record["revision"], json!(r1));
    let method = record["method"].as_str().expect("method").to_string();
    let expected_reason = match method.as_str() {
        "copy" => "复制",
        _ => "链接",
    };

    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "删除 1.0.0");

    // +31 天：受本机链接安装保护。
    let future = at_days(31);
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "+31 清理预览");
    assert_eq!(
        preview["usage"]["source"], "local",
        "未配置同步应为本机来源"
    );
    assert_eq!(preview["usage"]["readable"], true);
    let planned = purge_item(&preview, "version:pdf-tools/general/1.0.0");
    assert_eq!(planned["action"], "keep", "受保护应保留：{planned}");
    assert_eq!(planned["reason"], "受保护");
    let reasons: Vec<&str> = planned["protectedRevisions"]
        .as_array()
        .expect("protectedRevisions")
        .iter()
        .find(|entry| entry["revision"] == r1)
        .expect("r1 保护")["reasons"]
        .as_array()
        .expect("reasons")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains("本机") && reason.contains(expected_reason)),
        "原因应含本机与{expected_reason}：{reasons:?}（method={method}）"
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso,
            &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
        )
    });
    let confirmed = json_stdout(&output, "+31 确认");
    assert_eq!(
        confirmed["purged"],
        json!([]),
        "受保护不应清理：{confirmed}"
    );
    assert!(revision_dir_exists(&iso, &r1), "r1 目录应在");
    let skill_link = iso.join("home/.cursor/skills/pdf-tools/SKILL.md");
    assert!(
        fs::read_to_string(&skill_link)
            .unwrap()
            .contains("s6-v1 正文"),
        "Harness 链接应仍读到 r1 内容"
    );

    // 卸载后不再保护。
    let preview = distribute_preview(
        &iso,
        &[
            "library-distribute",
            "pdf-tools",
            "--remove",
            "cursor",
            "--json",
        ],
        "卸载预览",
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_owned(
            &vec![
                "library-distribute".to_string(),
                "pdf-tools".to_string(),
                "--remove".to_string(),
                "cursor".to_string(),
                "--preview-id".to_string(),
                preview_id.clone(),
                "--select".to_string(),
                "pdf-tools@cursor".to_string(),
                "--json".to_string(),
            ],
            &iso,
        )
    });
    let removed = json_stdout(&output, "卸载确认");
    assert_eq!(item(&removed, "pdf-tools@cursor")["result"], "succeeded");

    let output = run_with_env(
        &["library-purge", "--json"],
        &iso,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "卸载后 +31 预览");
    let planned = purge_item(&preview, "version:pdf-tools/general/1.0.0");
    assert_eq!(planned["action"], "purge", "卸载后应可清理：{planned}");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso,
            &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
        )
    });
    let confirmed = json_stdout(&output, "卸载后确认");
    let purged: Vec<&str> = confirmed["purged"]
        .as_array()
        .expect("purged")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        purged.contains(&"version:pdf-tools/general/1.0.0"),
        "purged 应含该项：{confirmed}"
    );
    assert!(!revision_dir_exists(&iso, &r1), "r1 目录应删除");
}

/// S7：设备退役后不再保护旧修订。
#[test]
fn retired_device_no_longer_protects_old_revisions() {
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

    let r1 = add_pdf_at(&iso_a, "1.0.0", "s7-v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "s7-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "recommend r2");
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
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
    sync_ok(&iso_b, "B 发布使用记录");

    let output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&output, "删除 1.0.0");
    sync_ok(&iso_a, "A 删除后同步");
    sync_ok(&iso_b, "B 应用墓碑并不再引用 r1");
    sync_ok(&iso_a, "A 再同步");

    let output = run(&["library-sync-status", "--json"], &iso_b);
    let device_b = json_stdout(&output, "B sync-status")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let output = run(&["library-sync-status", "--json"], &iso_a);
    let device_a = json_stdout(&output, "A sync-status")["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();

    // 退役前：r1 受 B 保护。
    let future = at_days(31);
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "退役前预览");
    let planned = purge_item(&preview, "version:pdf-tools/general/1.0.0");
    let reasons = serde_json::to_string(&planned["protectedRevisions"]).unwrap();
    assert!(
        reasons.contains("设备") && reasons.contains(&device_b[..8]),
        "r1 应受 B 保护：{planned}"
    );

    // 拒绝：未知 id 与本机 id。
    let sync_state_path = iso_a.join("data/library-sync.json");
    let state_before = fs::read_to_string(&sync_state_path).unwrap();
    let output = run(
        &[
            "library-device-retire",
            "00000000-0000-0000-0000-000000000000",
            "--json",
        ],
        &iso_a,
    );
    assert!(!output.status.success(), "未知 id 应失败");
    assert_eq!(
        fs::read_to_string(&sync_state_path).unwrap(),
        state_before,
        "拒绝后 library-sync.json 不应变化"
    );
    let output = run(&["library-device-retire", &device_a, "--json"], &iso_a);
    assert!(!output.status.success(), "本机 id 应失败");
    assert_eq!(
        fs::read_to_string(&sync_state_path).unwrap(),
        state_before,
        "拒绝后 library-sync.json 不应变化"
    );

    // 用前 8 位退役 B。
    let output =
        confirm::write(|| run(&["library-device-retire", &device_b[..8], "--json"], &iso_a));
    let retired = json_stdout(&output, "退役 B");
    assert_eq!(retired["deviceId"], json!(device_b));
    assert!(
        retired["retiredAt"].as_str().is_some(),
        "应有 retiredAt：{retired}"
    );

    let output = run(&["library-devices", "--json"], &iso_a);
    let devices = json_stdout(&output, "library-devices");
    let b_entry = devices["devices"]
        .as_array()
        .expect("devices")
        .iter()
        .find(|entry| entry["deviceId"] == device_b)
        .expect("B 项");
    assert_eq!(b_entry["retired"], json!(true), "B 应显示退役：{b_entry}");

    // +31 天：不再保护，清理成功。
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "退役后预览");
    let planned = purge_item(&preview, "version:pdf-tools/general/1.0.0");
    assert_eq!(planned["action"], "purge", "退役后应可清理：{planned}");
    assert_eq!(
        planned["protectedRevisions"],
        json!([]),
        "退役后无保护：{planned}"
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_a,
            &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
        )
    });
    let confirmed = json_stdout(&output, "清理确认");
    let purged: Vec<&str> = confirmed["purged"]
        .as_array()
        .expect("purged")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        purged.contains(&"version:pdf-tools/general/1.0.0"),
        "purged 应含该项：{confirmed}"
    );
    assert!(!revision_dir_exists(&iso_a, &r1), "A 本机 r1 目录应删除");
    assert!(!bucket_object_exists(&s3, &r1), "桶内 r1 对象应删除");

    // A 同步后其使用记录携带退役列表。
    sync_ok(&iso_a, "A 退役后同步");
    let usage_text = fs::read_to_string(
        s3.bucket_dir(BUCKET)
            .join("skills-manager-v2/usage")
            .join(format!("{device_a}.json")),
    )
    .unwrap();
    let usage: Value = serde_json::from_str(&usage_text).unwrap();
    assert!(
        usage["retiredDevices"]
            .as_array()
            .expect("retiredDevices")
            .iter()
            .any(|entry| entry["deviceId"] == device_b),
        "A 的使用记录应含 B 退役：{usage}"
    );
}

/// S8：使用记录不可读时清理被完全阻止，不落任何写入。
#[test]
fn unreadable_usage_records_block_purge_with_zero_writes() {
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
    write_harness_state(&iso_a, &["cursor"]);

    let r1 = add_pdf_at(&iso_a, "1.0.0", "s8-v1 正文", false);
    let _r2 = add_pdf_at(&iso_a, "1.1.0", "s8-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &_r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "recommend r2");
    // 让 A 的安装记录文件存在：验收并安装跟随修订。
    write_harness_state(&iso_b, &["cursor"]);
    verify_revision(&iso_a, &r1, "cursor");
    verify_revision(&iso_a, &_r2, "cursor");
    let installed = confirmed(
        vec![
            "library-install".to_string(),
            "pdf-tools".to_string(),
            "--target".to_string(),
            "cursor".to_string(),
            "--json".to_string(),
        ],
        &iso_a,
        "library-install",
    );
    assert_eq!(item(&installed, "pdf-tools@cursor")["result"], "succeeded");
    // 卸载，使 r1 在删除后无人保护。
    let preview = distribute_preview(
        &iso_a,
        &[
            "library-distribute",
            "pdf-tools",
            "--remove",
            "cursor",
            "--json",
        ],
        "卸载预览",
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_owned(
            &vec![
                "library-distribute".to_string(),
                "pdf-tools".to_string(),
                "--remove".to_string(),
                "cursor".to_string(),
                "--preview-id".to_string(),
                preview_id,
                "--select".to_string(),
                "pdf-tools@cursor".to_string(),
                "--json".to_string(),
            ],
            &iso_a,
        )
    });
    let removed = json_stdout(&output, "卸载确认");
    assert_eq!(item(&removed, "pdf-tools@cursor")["result"], "succeeded");

    let output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&output, "删除 1.0.0");
    sync_ok(&iso_a, "A 删除后同步");
    sync_ok(&iso_b, "B 同步");
    sync_ok(&iso_a, "A 再同步");

    let output = run(&["library-sync-status", "--json"], &iso_b);
    let device_b = json_stdout(&output, "B sync-status")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let usage_b_path = s3
        .bucket_dir(BUCKET)
        .join("skills-manager-v2/usage")
        .join(format!("{device_b}.json"));
    assert!(usage_b_path.exists(), "B 使用记录应已上传");
    let future = at_days(31);

    // 破坏 B 的使用记录：确认被拒绝且零写入。
    fs::write(&usage_b_path, "not json").unwrap();
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "远端不可读预览");
    assert_eq!(
        preview["usage"]["readable"],
        json!(false),
        "远端损坏应不可读：{preview}"
    );
    let data_before = full_snapshot(&iso_a.join("data"), &[]);
    let bucket_before = full_snapshot(&s3.bucket_dir(BUCKET), &[]);
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = run_with_env(
        &["library-purge", "--preview-id", &preview_id, "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    assert!(!output.status.success(), "远端不可读时确认应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("使用记录不可读，未清理任何内容"),
        "stderr 应含拒绝原因：{stderr}"
    );
    assert_eq!(
        full_snapshot(&iso_a.join("data"), &[]),
        data_before,
        "data 目录不应变化"
    );
    assert_eq!(
        full_snapshot(&s3.bucket_dir(BUCKET), &[]),
        bucket_before,
        "桶目录不应变化"
    );

    // B 再同步恢复使用记录；破坏 A 本机安装记录。
    sync_ok(&iso_b, "B 恢复使用记录");
    let installs_path = iso_a.join("data/library-installs.json");
    assert!(installs_path.exists(), "A 安装记录文件应存在");
    let installs_backup = fs::read_to_string(&installs_path).unwrap();
    fs::write(&installs_path, "not json").unwrap();
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "本机不可读预览");
    assert_eq!(
        preview["usage"]["readable"],
        json!(false),
        "本机损坏应不可读：{preview}"
    );
    let data_before = full_snapshot(&iso_a.join("data"), &[]);
    let bucket_before = full_snapshot(&s3.bucket_dir(BUCKET), &[]);
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = run_with_env(
        &["library-purge", "--preview-id", &preview_id, "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    assert!(!output.status.success(), "本机不可读时确认应失败");
    assert_eq!(
        full_snapshot(&iso_a.join("data"), &[]),
        data_before,
        "data 目录不应变化"
    );
    assert_eq!(
        full_snapshot(&s3.bucket_dir(BUCKET), &[]),
        bucket_before,
        "桶目录不应变化"
    );

    // 恢复后正向对照：可清理。
    fs::write(&installs_path, installs_backup).unwrap();
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "恢复后预览");
    assert_eq!(
        preview["usage"]["readable"],
        json!(true),
        "恢复后应可读：{preview}"
    );
    let planned = purge_item(&preview, "version:pdf-tools/general/1.0.0");
    assert_eq!(planned["action"], "purge", "恢复后应可清理：{planned}");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_a,
            &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
        )
    });
    let confirmed = json_stdout(&output, "正向清理确认");
    let purged: Vec<&str> = confirmed["purged"]
        .as_array()
        .expect("purged")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        purged.contains(&"version:pdf-tools/general/1.0.0"),
        "purged 应含该项：{confirmed}"
    );
}

/// S9：历史与回收站恢复只经分发预览/确认后才影响 Harness。
#[test]
fn restores_change_harness_only_after_distribution_preview() {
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

    let r1 = add_pdf_at(&iso_a, "1.0.0", "s9-v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "s9-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "recommend r2");
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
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
    sync_ok(&iso_b, "B 安装后同步");
    let home_baseline = full_snapshot(&iso_b.join("home"), &[]);

    // —— 历史恢复（对端发起）：A 恢复推荐 r1 的状态。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let history = json_stdout(&output, "A state-history");
    let entries = history["entries"].as_array().expect("entries");
    let r1_entry = entries
        .iter()
        .find(|entry| entry_revision(entry) == r1)
        .unwrap_or_else(|| panic!("应有推荐 r1 的历史状态：{history}"));
    let r1_entry_id = r1_entry["id"].as_str().expect("entry id").to_string();
    let output = confirm::write(|| run(&["library-state-restore", &r1_entry_id, "--json"], &iso_a));
    let restored = json_stdout(&output, "A 恢复 r1 状态");
    assert_eq!(
        restored["harnessImpact"],
        json!([]),
        "A 无本机安装，harnessImpact 应为空：{restored}"
    );
    sync_ok(&iso_a, "A 恢复后同步");
    sync_ok(&iso_b, "B 拉取降级推荐");
    assert_eq!(
        full_snapshot(&iso_b.join("home"), &[]),
        home_baseline,
        "同步本身不得改动 B 的 Harness"
    );

    let output = run(&["library-installs", "--json"], &iso_b);
    let listing = json_stdout(&output, "B library-installs");
    let suggestions = listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions");
    let suggestion = suggestions
        .iter()
        .find(|entry| entry["skill"] == "pdf-tools" && entry["target"] == "cursor")
        .unwrap_or_else(|| panic!("应有 pdf-tools@cursor 更新建议：{listing}"));
    assert_eq!(
        suggestion["revision"],
        json!(r1),
        "建议目标应为 r1：{suggestion}"
    );

    let output = run(&["library-update", "--json"], &iso_b);
    let update = json_stdout(&output, "B library-update 预览");
    let preview_id = update["previewId"].as_str().expect("previewId").to_string();
    assert_eq!(
        full_snapshot(&iso_b.join("home"), &[]),
        home_baseline,
        "预览不得改动 Harness"
    );
    let output = confirm::write(|| {
        run(
            &["library-update", "--preview-id", &preview_id, "--json"],
            &iso_b,
        )
    });
    json_stdout(&output, "B library-update 确认");
    let output = run(&["library-installs", "--json"], &iso_b);
    let listing = json_stdout(&output, "B 更新后 library-installs");
    let record = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "pdf-tools" && record["target"] == "cursor")
        .expect("cursor 安装记录");
    assert_eq!(record["revision"], json!(r1), "确认后应到 r1：{record}");

    // —— 历史恢复（本机）：B 恢复推荐 r2 的状态。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_b,
    );
    let history = json_stdout(&output, "B state-history");
    let entries = history["entries"].as_array().expect("entries");
    let r2_entry = entries
        .iter()
        .find(|entry| entry_revision(entry) == r2)
        .unwrap_or_else(|| panic!("应有推荐 r2 的历史状态：{history}"));
    let r2_entry_id = r2_entry["id"].as_str().expect("entry id").to_string();
    let output = confirm::write(|| run(&["library-state-restore", &r2_entry_id, "--json"], &iso_b));
    let restored = json_stdout(&output, "B 恢复 r2 状态");
    let impacts = restored["harnessImpact"].as_array().expect("harnessImpact");
    let impact = impacts
        .iter()
        .find(|entry| entry["skill"] == "pdf-tools" && entry["target"] == "cursor")
        .unwrap_or_else(|| panic!("harnessImpact 应含 pdf-tools@cursor：{restored}"));
    assert_eq!(impact["fromRevision"], json!(r1), "{impact}");
    assert_eq!(impact["toRevision"], json!(r2), "{impact}");
    assert!(
        impact["next"]
            .as_str()
            .expect("next")
            .contains("library-update"),
        "next 应含 library-update：{impact}"
    );
    let output = run(&["library-installs", "--json"], &iso_b);
    let listing = json_stdout(&output, "B 恢复后 library-installs");
    let record = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "pdf-tools" && record["target"] == "cursor")
        .expect("cursor 安装记录");
    assert_eq!(
        record["revision"],
        json!(r1),
        "恢复本身不得改 Harness：{record}"
    );
    let output = run(&["library-update", "--json"], &iso_b);
    let update = json_stdout(&output, "B library-update 预览 2");
    let preview_id = update["previewId"].as_str().expect("previewId").to_string();
    let output = confirm::write(|| {
        run(
            &["library-update", "--preview-id", &preview_id, "--json"],
            &iso_b,
        )
    });
    json_stdout(&output, "B library-update 确认 2");
    let output = run(&["library-installs", "--json"], &iso_b);
    let listing = json_stdout(&output, "B 更新后 library-installs 2");
    let record = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "pdf-tools" && record["target"] == "cursor")
        .expect("cursor 安装记录");
    assert_eq!(record["revision"], json!(r2), "确认后应回 r2：{record}");
    sync_ok(&iso_b, "B 发布本机 r2 恢复");
    sync_ok(&iso_a, "A 拉取 B 的推荐");

    // —— 回收站恢复：删除整个 Skill 再恢复，Harness 只在分发预览确认后才受影响。
    let output = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &iso_a));
    json_stdout(&output, "A 删除整个 pdf-tools");
    sync_ok(&iso_a, "A 删除后同步");
    sync_ok(&iso_b, "B 应用删除");
    let home_after_delete = full_snapshot(&iso_b.join("home"), &[]);
    let output = run(&["library-distribute", "pdf-tools", "--json"], &iso_b);
    let distribute = json_stdout(&output, "B 删除后 distribute 预览");
    let uninstall = item(&distribute, "pdf-tools@cursor");
    assert_eq!(
        uninstall["action"], "remove",
        "删除后应有卸载建议项：{distribute}"
    );
    assert_eq!(
        full_snapshot(&iso_b.join("home"), &[]),
        home_after_delete,
        "预览不得改动 Harness"
    );

    let output = confirm::write(|| {
        run(
            &["library-trash-restore", "skill:pdf-tools", "--json"],
            &iso_a,
        )
    });
    json_stdout(&output, "A 恢复 pdf-tools");
    sync_ok(&iso_a, "A 恢复后同步");
    sync_ok(&iso_b, "B 应用恢复");
    assert_eq!(
        full_snapshot(&iso_b.join("home"), &[]),
        home_after_delete,
        "回收站恢复同步不得改动 Harness"
    );
    let output = run(
        &[
            "library-distribute",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &iso_b,
    );
    let distribute = json_stdout(&output, "B 恢复后 distribute 预览");
    assert!(
        !distribute["items"]
            .as_array()
            .expect("items")
            .iter()
            .any(|entry| entry["action"] == "remove"),
        "恢复后不应再有卸载建议：{distribute}"
    );
}

/// S5b：#30 的新状态全部落在 data/library 或 library-sync.json 内，不产生新的顶层条目。
#[test]
fn trash_history_and_usage_state_stay_inside_backup_excluded_paths() {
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

    let _r1 = add_pdf_at(&iso_a, "1.0.0", "s5b-v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "s5b-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "recommend r2");
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
    sync_ok(&iso_a, "A 拉取 B 的使用记录");

    fn top_level(data: &Path) -> BTreeSet<String> {
        fs::read_dir(data)
            .expect("data 目录")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .to_string()
            })
            .collect()
    }
    let top_a_before = top_level(&iso_a.join("data"));
    let top_b_before = top_level(&iso_b.join("data"));

    // 在 A 上跑遍 #30 的命令。
    for args in [
        vec![
            "library-delete",
            "pdf-tools",
            "--variant",
            "general",
            "--version",
            "1.0.0",
            "--json",
        ],
        vec!["library-trash", "--json"],
        vec![
            "library-trash-restore",
            "version:pdf-tools/general/1.0.0",
            "--json",
        ],
        vec!["library-state-history", "--skill", "pdf-tools", "--json"],
    ] {
        let output = match args[0] {
            "library-delete" | "library-trash-restore" => confirm::write(|| run(&args, &iso_a)),
            _ => run(&args, &iso_a),
        };
        assert!(output.status.success(), "{args:?} 应成功");
    }
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let history = json_stdout(&output, "state-history");
    if let Some(entry) = history["entries"].as_array().and_then(|list| list.first()) {
        let entry_id = entry["id"].as_str().expect("entry id");
        let output = run(&["library-state-restore", entry_id, "--json"], &iso_a);
        assert!(output.status.success(), "state-restore 应成功");
    }
    let output = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &iso_a));
    json_stdout(&output, "删除整个 pdf-tools");
    let output = confirm::write(|| {
        run(
            &["library-trash-restore", "skill:pdf-tools", "--json"],
            &iso_a,
        )
    });
    json_stdout(&output, "restore skill");
    let output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&output, "再次删除 1.0.0");
    let future = at_days(31);
    let output = run_with_env(
        &["library-purge", "--json"],
        &iso_a,
        &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
    );
    let preview = json_stdout(&output, "purge 预览");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_a,
            &[("SKILLS_MANAGER_TEST_NOW", future.as_str())],
        )
    });
    let _ = output;
    let output = run(&["library-devices", "--json"], &iso_a);
    json_stdout(&output, "library-devices");
    let output = run(&["library-sync-status", "--json"], &iso_b);
    let device_b = json_stdout(&output, "B sync-status")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let output =
        confirm::write(|| run(&["library-device-retire", &device_b[..8], "--json"], &iso_a));
    json_stdout(&output, "device-retire");
    sync_ok(&iso_a, "A 收尾同步");
    sync_ok(&iso_b, "B 收尾同步");

    assert_eq!(
        top_level(&iso_a.join("data")),
        top_a_before,
        "A 的 data 顶层条目不应增加"
    );
    assert_eq!(
        top_level(&iso_b.join("data")),
        top_b_before,
        "B 的 data 顶层条目不应增加"
    );
    assert!(
        iso_a.join("data/library/trash.json").exists(),
        "trash.json 应在 data/library 内"
    );
    assert!(
        iso_a.join("data/library/history.json").exists(),
        "history.json 应在 data/library 内"
    );
}

/// —— MCP stdio 会话辅助（照 library_categories.rs 的 mcp_responses）——
fn mcp_responses(iso: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    use std::io::{BufRead, BufReader, Write};
    use std::time::{Duration, Instant};
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut exchange = |request: Value| -> Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("MCP 响应不是 JSON：{e}\n{line}"))
    };
    exchange(
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-trash-test","version":"0"}}}),
    );
    let tools_response = exchange(json!({"jsonrpc":"2.0","id":900,"method":"tools/list"}));
    let mut responses = vec![tools_response];
    for (index, (name, arguments)) in calls.iter().enumerate() {
        responses.push(exchange(
            json!({"jsonrpc":"2.0","id":index + 1,"method":"tools/call","params":{"name":name,"arguments":arguments}}),
        ));
    }
    drop(exchange);
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "MCP 进程退出状态失败：{status}");
            break;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("stdin 关闭后 MCP 进程未退出");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    responses
}

fn tool_text_json(response: &Value) -> Value {
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("工具结果 text");
    serde_json::from_str(text).unwrap_or_else(|e| panic!("工具结果不是 JSON：{e}\n{text}"))
}

/// S11：MCP 只读暴露回收站、历史与设备，与 CLI 完全一致。
#[test]
fn mcp_exposes_read_only_trash_history_and_devices_matching_cli() {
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

    let r1 = add_pdf_at(&iso_a, "1.0.0", "s11-v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "s11-v2 正文", true);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "recommend r2");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {"sm30-mcp": {"command": "npx", "args": ["--a"]}}}),
    );
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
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
    sync_ok(&iso_b, "B 发布使用记录");
    let output = confirm::write(|| {
        run(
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
        )
    });
    json_stdout(&output, "删除 1.0.0");
    sync_ok(&iso_a, "A 删除后同步");

    // 前置：A 的 library-devices 有 B 且有受保护修订。
    let output = run(&["library-devices", "--json"], &iso_a);
    let devices = json_stdout(&output, "library-devices");
    assert_eq!(
        devices["devices"].as_array().expect("devices").len(),
        2,
        "应有 2 台设备：{devices}"
    );
    assert!(
        !devices["protectedRevisions"]
            .as_array()
            .expect("protectedRevisions")
            .is_empty(),
        "应有受保护修订：{devices}"
    );
    // pdf-tools 至少两条历史。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let history = json_stdout(&output, "state-history");
    assert!(
        history["entries"].as_array().expect("entries").len() >= 2,
        "pdf-tools 应至少 2 条历史：{history}"
    );

    let data_before = full_snapshot(&iso_a.join("data"), &[]);
    let responses = mcp_responses(
        &iso_a,
        &[
            ("list_library_trash", json!({})),
            ("get_library_state_history", json!({"skill": "pdf-tools"})),
            ("get_library_state_history", json!({"mcp": "sm30-mcp"})),
            ("list_library_devices", json!({})),
        ],
    );

    // tools/list：恰这 3 个只读工具，无任何变更类工具。
    let tools = responses[0]["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    for required in [
        "list_library_trash",
        "get_library_state_history",
        "list_library_devices",
    ] {
        assert!(names.contains(&required), "tools/list 缺少 {required}");
    }
    for name in &names {
        for forbidden in ["purge", "retire", "trash_restore", "state_restore"] {
            assert!(
                !name.contains(forbidden),
                "不得有变更类工具 {name}（含 {forbidden}）"
            );
        }
    }
    let matching: Vec<&&str> = names
        .iter()
        .filter(|name| {
            name.contains("trash") || name.contains("state_history") || name.contains("devices")
        })
        .collect();
    assert_eq!(
        matching.len(),
        3,
        "含 trash/state_history/devices 的工具应恰为 3 个：{matching:?}"
    );

    // 结果与 CLI 完全一致。
    let output = run(&["library-trash", "--json"], &iso_a);
    let cli_trash = json_stdout(&output, "CLI library-trash");
    assert_eq!(
        tool_text_json(&responses[1]),
        cli_trash,
        "list_library_trash 应与 CLI 一致"
    );

    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let cli_history = json_stdout(&output, "CLI state-history skill");
    assert_eq!(
        tool_text_json(&responses[2]),
        cli_history,
        "get_library_state_history skill 应与 CLI 一致"
    );

    let output = run(
        &["library-state-history", "--mcp", "sm30-mcp", "--json"],
        &iso_a,
    );
    let cli_mcp_history = json_stdout(&output, "CLI state-history mcp");
    assert_eq!(
        tool_text_json(&responses[3]),
        cli_mcp_history,
        "get_library_state_history mcp 应与 CLI 一致"
    );

    let output = run(&["library-devices", "--json"], &iso_a);
    let cli_devices = json_stdout(&output, "CLI library-devices");
    assert_eq!(
        tool_text_json(&responses[4]),
        cli_devices,
        "list_library_devices 应与 CLI 一致"
    );

    assert_eq!(
        full_snapshot(&iso_a.join("data"), &[]),
        data_before,
        "MCP 调用不得写入 data"
    );
}

fn configure_sync_encrypted(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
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
                "on",
                "--password-env",
                "SM27_PW",
                "--json",
            ],
            iso,
            &[
                ("SM27_AK", ACCESS_KEY),
                ("SM27_SK", SECRET_KEY),
                ("SM27_PW", "sm30-history-password"),
            ],
        )
    });
    json_stdout(&output, "library-sync-config encrypted");
}

fn sync_at(iso: &Path, days: i64, label: &str) {
    let output = run_at(&["library-sync", "--json"], iso, days);
    assert!(
        output.status.success(),
        "{label} 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn history_object_texts(s3: &LocalS3) -> Vec<(String, String)> {
    let dir = s3.bucket_dir(BUCKET).join("skills-manager-v2/history");
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).to_string();
            out.push((
                path.file_name().unwrap().to_string_lossy().to_string(),
                text,
            ));
        }
    }
    out.sort();
    out
}

/// H1：历史跟随新版同步，可恢复到对端产生的状态。
#[test]
fn history_syncs_between_instances_and_restores_remote_states() {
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
        write_harness_state_with_extras(
            iso,
            &["cursor"],
            json!({"deviceName": "sm30-laptop-of-alice"}),
        );
    }

    let r1 = add_pdf_at(&iso_a, "1.0.0", "h1-v1 正文", false);
    let r2 = add_pdf_at(&iso_a, "1.1.0", "h1-v2 正文", true);
    let output = confirm::write(|| {
        run_at(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "开发",
                "--json",
            ],
            &iso_a,
            1,
        )
    });
    json_stdout(&output, "category-set 开发");
    let output = confirm::write(|| {
        run_at(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
            2,
        )
    });
    json_stdout(&output, "recommend r2");
    let output = confirm::write(|| {
        run_at(
        &[
            "add-library-mcp",
            "--config",
            "{\"mcpServers\":{\"sm30-hist\":{\"command\":\"npx\",\"args\":[],\"env\":{\"SM30_TOKEN\":\"sm30-history-secret-value\"}}}}",
            "--json",
        ],
        &iso_a,
        3,
    )
    });
    json_stdout(&output, "add sm30-hist");
    let token = format!("ghp_{}", "a1".repeat(18));
    let output = confirm::write(|| {
        run_at(
        &[
            "add-library-mcp",
            "--config",
            &format!("{{\"mcpServers\":{{\"sm30-tok\":{{\"command\":\"npx\",\"args\":[\"{token}\"]}}}}}}"),
            "--json",
        ],
        &iso_a,
        3,
    )
    });
    json_stdout(&output, "add sm30-tok");
    // sm30-tok 的 ghp_ 令牌触发软规则，同步报告为 needsReview 是设计行为（只跳过该 mcp 上传）。
    sync_at(&iso_a, 3, "A 初始同步");
    sync_at(&iso_b, 3, "B 初始同步");
    sync_at(&iso_a, 3, "A 再同步");

    let output = run(&["library-sync-status", "--json"], &iso_a);
    let device_a = json_stdout(&output, "A sync-status")["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();
    let output = run(&["library-sync-status", "--json"], &iso_b);
    let device_b = json_stdout(&output, "B sync-status")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();

    // —— 桶内对象：两端各一个；A 含改动条目、B 为空；无隐私串。
    let objects = history_object_texts(&s3);
    assert_eq!(objects.len(), 2, "history/ 应有 2 个对象：{objects:?}");
    let a_object = objects
        .iter()
        .find(|(name, _)| name == &format!("{device_a}.json"))
        .unwrap_or_else(|| panic!("应有 A 的对象：{objects:?}"));
    let b_object = objects
        .iter()
        .find(|(name, _)| name == &format!("{device_b}.json"))
        .unwrap_or_else(|| panic!("应有 B 的对象：{objects:?}"));
    let a_entries: Value = serde_json::from_str(&a_object.1).unwrap();
    let a_entries = a_entries["entries"].as_array().expect("A entries");
    let entry_has = |entries: &[Value], category: &str, revision: &str| {
        entries.iter().any(|entry| {
            entry["value"]["categories"]
                .as_array()
                .is_some_and(|cats| cats.iter().any(|c| c["name"] == category))
                && entry["value"]["variants"]["general"]["recommended"]["revision"] == revision
        })
    };
    assert!(
        entry_has(a_entries, "开发", &r1),
        "A 对象应含 开发+r1：{}",
        a_object.1
    );
    assert!(
        entry_has(a_entries, "开发", &r2),
        "A 对象应含 开发+r2：{}",
        a_object.1
    );
    assert!(
        a_entries
            .iter()
            .any(|entry| entry["kind"] == "mcpServer" && entry["name"] == "sm30-hist"),
        "A 对象应含 sm30-hist 条目：{}",
        a_object.1
    );
    let b_entries: Value = serde_json::from_str(&b_object.1).unwrap();
    assert_eq!(
        b_entries["entries"],
        json!([]),
        "B 没有本机发起的改动，entries 应为空：{}",
        b_object.1
    );
    let home_a = iso_a.join("home").to_string_lossy().to_string();
    let home_b = iso_b.join("home").to_string_lossy().to_string();
    for (name, text) in &objects {
        for forbidden in [
            "sm30-laptop-of-alice",
            "sm30-history-secret-value",
            token.as_str(),
        ] {
            assert!(!text.contains(forbidden), "{name} 不应含 {forbidden}");
        }
        assert!(!text.contains(&home_a), "{name} 不应含 A home 路径");
        assert!(!text.contains(&home_b), "{name} 不应含 B home 路径");
    }

    // —— B 的视图：看到 A 的条目，标注 remote。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_b,
    );
    let history = json_stdout(&output, "B state-history skill");
    let entries = history["entries"].as_array().expect("entries");
    let dev_r1 = entries
        .iter()
        .find(|entry| entry_categories(entry) == vec!["开发"] && entry_revision(entry) == r1)
        .unwrap_or_else(|| panic!("B 应看到 开发+r1：{history}"));
    assert_eq!(dev_r1["origin"], json!("remote"), "{dev_r1}");
    assert_eq!(dev_r1["device"], json!(device_a), "{dev_r1}");
    assert_eq!(dev_r1["thisDevice"], json!(false), "{dev_r1}");
    let dev_r2_count = entries
        .iter()
        .filter(|entry| entry_categories(entry) == vec!["开发"] && entry_revision(entry) == r2)
        .count();
    assert_eq!(dev_r2_count, 1, "开发+r2 应恰出现一次：{history}");
    let history_text = serde_json::to_string(&history).unwrap();
    assert!(
        !history_text.contains("sm30-laptop-of-alice"),
        "输出不应含设备名：{history_text}"
    );
    let output = run(
        &["library-state-history", "--mcp", "sm30-hist", "--json"],
        &iso_b,
    );
    let mcp_history = json_stdout(&output, "B state-history mcp");
    assert!(
        !mcp_history["entries"]
            .as_array()
            .expect("entries")
            .is_empty(),
        "B 应看到 sm30-hist 条目：{mcp_history}"
    );

    // —— B 恢复 A 产生的 开发+r1 条目。
    let dev_r1_id = dev_r1["id"].as_str().expect("entry id").to_string();
    let output =
        confirm::write(|| run_at(&["library-state-restore", &dev_r1_id, "--json"], &iso_b, 4));
    json_stdout(&output, "B 恢复 remote 条目");
    let output = run(&["library-show", "pdf-tools", "--json"], &iso_b);
    let shown = json_stdout(&output, "B 恢复后 show");
    let categories: Vec<&str> = shown["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(categories, vec!["开发"], "B 应为 开发：{shown}");
    let general = variant(&shown, "general").expect("general");
    assert_eq!(general["recommended"]["revision"], r1, "B 推荐应为 r1");
    assert_eq!(general["recommended"]["mode"], "manual");

    sync_at(&iso_b, 4, "B 恢复后同步");
    sync_at(&iso_a, 4, "A 拉取");
    sync_at(&iso_b, 4, "B 再同步");
    let output = run(&["library-show", "pdf-tools", "--json"], &iso_a);
    let shown_a = json_stdout(&output, "A show");
    let categories: Vec<&str> = shown_a["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .filter_map(|c| c["name"].as_str())
        .collect();
    assert_eq!(categories, vec!["开发"], "A 应收敛为 开发：{shown_a}");
    assert_eq!(
        variant(&shown_a, "general").expect("general")["recommended"]["revision"],
        json!(r1),
        "A 推荐应收敛为 r1"
    );
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let history_a = json_stdout(&output, "A state-history");
    assert!(
        history_a["entries"]
            .as_array()
            .expect("entries")
            .iter()
            .any(|entry| entry["origin"] == "remote" && entry["device"] == json!(device_b)),
        "A 应看到 B 产生的恢复条目：{history_a}"
    );
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let output = run(&["library-sync-status", "--json"], iso);
        let status = json_stdout(&output, format!("{label} sync-status").as_str());
        assert_eq!(
            status["metadataConflicts"],
            json!([]),
            "{label} 不应有 metadataConflicts：{status}"
        );
    }
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_b,
    );
    let history_b = json_stdout(&output, "B state-history 2");
    assert_eq!(
        history_a["current"], history_b["current"],
        "两端 current 应相同：A={} B={}",
        history_a["current"], history_b["current"]
    );

    // —— 清理：同步来的条目也计入；purgedBefore 挡住旧条目回灌。
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let before = json_stdout(&output, "A 清理前 history");
    let local_count = before["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter(|entry| entry["origin"] == "local")
        .count();
    let output = run_at(&["library-purge", "--json"], &iso_a, 35);
    let preview = json_stdout(&output, "A +35 清理预览");
    let expired = preview["history"]["expiredEntries"]
        .as_u64()
        .expect("expiredEntries") as usize;
    assert!(
        expired > local_count,
        "expiredEntries {expired} 应大于本机条目数 {local_count}（含同步来的条目）"
    );
    let preview_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_at(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_a,
            35,
        )
    });
    json_stdout(&output, "A +35 清理确认");
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let after = json_stdout(&output, "A 清理后 history");
    assert_eq!(
        after["entries"],
        json!([]),
        "清理后 entries 应为空：{after}"
    );
    assert!(after["current"].is_object(), "current 应仍为现状：{after}");

    sync_at(&iso_a, 35, "A 清理后同步");
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_a,
    );
    let after_sync = json_stdout(&output, "A 同步后 history");
    assert_eq!(
        after_sync["entries"],
        json!([]),
        "B 对象的旧条目不应回灌：{after_sync}"
    );

    let output = run_at(&["library-purge", "--json"], &iso_b, 35);
    let preview_b = json_stdout(&output, "B +35 清理预览");
    let preview_id = preview_b["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let output = confirm::write(|| {
        run_at(
            &["library-purge", "--preview-id", &preview_id, "--json"],
            &iso_b,
            35,
        )
    });
    json_stdout(&output, "B +35 清理确认");
    sync_at(&iso_b, 35, "B 清理后同步");
    let objects = history_object_texts(&s3);
    let b_object = objects
        .iter()
        .find(|(name, _)| name == &format!("{device_b}.json"))
        .expect("B 对象");
    let b_entries: Value = serde_json::from_str(&b_object.1).unwrap();
    assert_eq!(
        b_entries["entries"],
        json!([]),
        "B 清理后对象 entries 应为空：{}",
        b_object.1
    );
}

/// H2：加密模式下历史对象不落明文且对端可读。
#[test]
fn encrypted_history_hides_plaintext_and_peer_reads_it() {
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
        configure_sync_encrypted(iso, &s3.endpoint);
    }
    let _r1 = add_pdf_at(&iso_a, "1.0.0", "h2-v1 正文", false);
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "开发",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "category-set 开发");
    sync_ok(&iso_a, "A 同步");
    sync_ok(&iso_b, "B 同步");

    let objects = history_object_texts(&s3);
    assert!(!objects.is_empty(), "history/ 应有对象");
    for (name, text) in &objects {
        assert!(name.ends_with(".bin"), "加密模式应只有 .bin 对象：{name}");
        assert!(!text.contains("开发"), "{name} 不应含明文分类");
        assert!(!text.contains("pdf-tools"), "{name} 不应含明文 Skill 名");
    }
    let output = run(
        &["library-state-history", "--skill", "pdf-tools", "--json"],
        &iso_b,
    );
    let history = json_stdout(&output, "B state-history");
    let entry = history["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| entry_categories(entry) == vec!["开发"])
        .unwrap_or_else(|| panic!("B 应看到 A 的 开发条目：{history}"));
    assert_eq!(entry["origin"], json!("remote"), "{entry}");
}
