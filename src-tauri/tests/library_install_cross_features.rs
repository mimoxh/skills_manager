//! int07 跨功能验收：通用变体口径、安装记录、同步边界与符号链接。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录与伪造的本地 S3 凭据。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;
#[path = "support/local_s3.rs"]
mod local_s3;

use native_path::{COPY_ONLY, native};
use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Read,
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
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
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

/// 安装意图统一走预览加编号确认：先取 previewId，再用同一组参数确认。
fn run_install_confirmed(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let preview_output = run_with_env(args, iso, envs);
    let preview = json_stdout(&preview_output, "library-install preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    let mut confirmed: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    let json_position = confirmed
        .iter()
        .position(|arg| arg == "--json")
        .expect("安装参数应含 --json");
    confirmed.insert(json_position, "--preview-id".to_string());
    confirmed.insert(json_position + 1, preview_id);
    let refs: Vec<&str> = confirmed.iter().map(String::as_str).collect();
    confirm::write(|| run_with_env(&refs, iso, envs))
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    Fixture { iso, _temp: temp }
}

fn write_skill(dir: &Path, name: &str, version: &str, body: &str, extra: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {name} 描述\nversion: \"{version}\"\n---\n\n{body}\n"
        ),
    )
    .unwrap();
    for (relative, content) in extra {
        let path = dir.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn write_pdf_hub(iso: &Path, dir_name: &str, body: &str) {
    write_skill(
        &iso.join("hub").join(dir_name),
        "pdf-tools",
        "1.2.0",
        body,
        &[("scripts/run.txt", "run-script-bytes\n")],
    );
}

fn write_harness_state(iso: &Path, targets: &[&str]) {
    let agents: Vec<Value> = targets
        .iter()
        .map(|target| {
            let directory = match *target {
                "cursor" => ".cursor",
                "trae" => ".trae",
                "codex" => ".codex",
                "claudeCode" => ".claude",
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = iso.join("home").join(directory).join("skills");
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "claudeCode" => "Claude Code",
                    "cursor" => "Cursor",
                    "codex" => "Codex",
                    "trae" => "Trae",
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

fn migrate(iso: &Path, decisions: &[&str]) {
    let output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let mut args = vec!["migration-confirm", "--preview-id", preview_id];
    for decision in decisions {
        args.push("--decide");
        args.push(decision);
    }
    args.push("--json");
    let output = confirm::write(|| run(&args, iso));
    let confirm = json_stdout(&output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("缺少变体 {name}：{show}"))
}

fn recommended_revision(show: &Value, variant_name: &str) -> String {
    variant(show, variant_name)["recommended"]["revision"]
        .as_str()
        .expect("推荐修订")
        .to_string()
}

fn revision_content_dir(iso: &Path, revision: &str) -> PathBuf {
    iso.join("data/library/revisions")
        .join(revision.strip_prefix("sha256:").expect("sha256 修订"))
        .join("content")
}

fn install_item<'a>(plan: &'a Value, target: &str) -> &'a Value {
    plan["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["target"] == target)
        .unwrap_or_else(|| panic!("安装计划缺少 {target}：{plan}"))
}

fn import_alt_variant(iso: &Path) -> String {
    let source = native(iso.join("inbox/pdf-tools-alt-source"));
    write_skill(
        &source,
        "pdf-tools",
        "1.2.0",
        "alt 变体正文。",
        &[("notes.txt", "alt notes\n")],
    );
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(
        &[
            "library-import",
            &source_arg,
            "--select",
            ".",
            "--decide",
            ".=variant:alt",
            "--json",
        ],
        iso,
    ));
    let outcome = json_stdout(&output, "导入 alt 变体");
    assert_eq!(outcome["imported"][0]["status"], "added");
    assert_eq!(outcome["imported"][0]["variant"], "alt");
    outcome["imported"][0]["revision"]
        .as_str()
        .expect("alt 修订")
        .to_string()
}

fn cursor_trae_pdf_fixture() -> (Fixture, String) {
    let fix = fixture();
    write_pdf_hub(&fix.iso, "pdf-tools", "通用正文。");
    write_harness_state(&fix.iso, &["cursor", "trae"]);
    migrate(&fix.iso, &[]);
    let initial = show(&fix.iso, "pdf-tools");
    let general = recommended_revision(&initial, "general");
    (fix, general)
}

fn verify_library_manual(iso: &Path, revision: &str, target: &str) {
    let output = confirm::write(|| run(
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
    ));
    let outcome = json_stdout(&output, "library-verify manual");
    assert_eq!(outcome["status"], "passed");
}

fn verify_draft_manual(iso: &Path, draft_id: &str, target: &str) {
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
    let outcome = json_stdout(&output, "draft-verify manual");
    assert_eq!(outcome["status"], "passed");
}

fn create_edited_draft(iso: &Path, revision: &str, marker: &str) -> (String, PathBuf) {
    let output = run(&["draft-create", "--from", revision, "--json"], iso);
    let created = json_stdout(&output, "draft-create");
    let id = created["id"].as_str().expect("draft id").to_string();
    let path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let skill_md = path.join("SKILL.md");
    let mut text = fs::read_to_string(&skill_md).unwrap();
    text.push_str(&format!("\n{marker}\n"));
    fs::write(skill_md, text).unwrap();
    (id, path)
}

fn promote_draft_owned(iso: &Path, args: &[String], label: &str) -> Value {
    let output = confirm::write(|| run_owned(args, iso));
    json_stdout(&output, label)
}

fn add_dedicated_variant(
    iso: &Path,
    source_revision: &str,
    variant_name: &str,
    target: &str,
    marker: &str,
) -> String {
    let (draft_id, _) = create_edited_draft(iso, source_revision, marker);
    verify_draft_manual(iso, &draft_id, target);
    let args = vec![
        "draft-promote".to_string(),
        draft_id,
        "--variant".to_string(),
        variant_name.to_string(),
        "--target".to_string(),
        target.to_string(),
        "--json".to_string(),
    ];
    let outcome = promote_draft_owned(iso, &args, "draft-promote dedicated");
    assert_eq!(outcome["status"], "added");
    outcome["revision"].as_str().expect("专用修订").to_string()
}

fn configure_sync(iso: &Path, endpoint: &str, bucket: &str) {
    let output = confirm::write(|| run_with_env(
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
    ));
    json_stdout(&output, "library-sync-config");
}

fn sync_ok(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync", "--json"], iso);
    let report = json_stdout(&output, label);
    assert_eq!(report["status"], "ok", "{label} 报告：{report}");
    report
}

#[test]
fn decide_variant_without_targets_counts_as_general() {
    let (fix, general) = cursor_trae_pdf_fixture();
    let alt = import_alt_variant(&fix.iso);
    assert_ne!(alt, general);

    let data_before = full_snapshot(&fix.iso.join("data"), &[]);
    let home_before = full_snapshot(&fix.iso.join("home"), &[]);
    let output = run(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    let plan = json_stdout(&output, "无目标变体安装计划");
    let item = install_item(&plan, "cursor");
    assert_eq!(item["status"], "needsChoice");
    assert_eq!(item["candidates"], json!(["alt", "general"]));
    assert!(
        item["reason"]
            .as_str()
            .expect("needsChoice reason")
            .contains("--variant cursor="),
        "reason 应指出选择语法：{item}"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data"), &[]),
        data_before,
        "安装计划不得写 data/"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home"), &[]),
        home_before,
        "安装计划不得写 Harness 目录"
    );

    verify_library_manual(&fix.iso, &alt, "cursor");
    let output = run_install_confirmed(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--variant",
            "cursor=alt",
            "--json",
        ],
        &fix.iso,
        &[],
    );
    let executed = json_stdout(&output, "显式选择 alt 安装");
    let item = install_item(&executed, "cursor");
    assert_eq!(item["status"], "installed");
    assert_eq!(item["selection"], "chosen");
    assert_eq!(item["revision"], json!(alt));
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.cursor/skills/pdf-tools"), &[]),
        full_snapshot(&revision_content_dir(&fix.iso, &alt), &[]),
        "安装目录应与 alt 推荐修订逐字节一致"
    );

    let dedicated =
        add_dedicated_variant(&fix.iso, &general, "trae-only", "trae", "TRAE-ONLY-MARKER");
    let output = run(
        &["library-install", "pdf-tools", "--target", "trae", "--json"],
        &fix.iso,
    );
    let plan = json_stdout(&output, "trae 专用变体计划");
    let item = install_item(&plan, "trae");
    assert_eq!(item["status"], "ready");
    assert_eq!(item["selection"], "auto");
    assert_eq!(item["variant"], "trae-only");
    assert_eq!(item["revision"], json!(dedicated));
}

#[test]
fn migration_variant_choice_without_targets_counts_as_general() {
    let fix = fixture();
    write_pdf_hub(&fix.iso, "pdf-tools", "第一份正文。");
    write_pdf_hub(&fix.iso, "pdf-tools-alt", "第二份正文。");
    write_harness_state(&fix.iso, &["cursor"]);
    migrate(&fix.iso, &["pdf-tools-alt=variant"]);

    let show = show(&fix.iso, "pdf-tools");
    assert_eq!(variant(&show, "pdf-tools-alt")["targets"], json!([]));
    let output = run(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
    );
    let plan = json_stdout(&output, "迁移无目标变体安装计划");
    let item = install_item(&plan, "cursor");
    assert_eq!(item["status"], "needsChoice");
    assert_eq!(item["candidates"], json!(["general", "pdf-tools-alt"]));
}

#[test]
fn draft_promote_into_targetless_variant_is_treated_as_general() {
    let (fix, general) = cursor_trae_pdf_fixture();
    let alt = import_alt_variant(&fix.iso);
    verify_library_manual(&fix.iso, &general, "cursor");

    let (draft_id, _) = create_edited_draft(&fix.iso, &alt, "ALT-DRAFT-MARKER");
    verify_draft_manual(&fix.iso, &draft_id, "cursor");
    let output = confirm::write(|| run(&["draft-promote", &draft_id, "--json"], &fix.iso));
    let promoted = json_stdout(&output, "草稿归入无目标变体");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["variant"], "alt");
    let promoted_revision = promoted["revision"]
        .as_str()
        .expect("promoted revision")
        .to_string();

    let show = show(&fix.iso, "pdf-tools");
    assert_eq!(variant(&show, "alt")["targets"], json!([]));
    fn pending_set(show: &Value, revision: &str) -> BTreeSet<String> {
        show["variants"]
            .as_array()
            .expect("variants")
            .iter()
            .flat_map(|variant| variant["versions"].as_array().unwrap().iter())
            .flat_map(|version| version["revisions"].as_array().unwrap().iter())
            .find(|entry| entry["revision"] == revision)
            .unwrap_or_else(|| panic!("show 缺少修订 {revision}：{show}"))["pendingTargets"]
            .as_array()
            .expect("pendingTargets")
            .iter()
            .map(|target| target["target"].as_str().unwrap().to_string())
            .collect()
    }
    let general_pending = pending_set(&show, &general);
    let alt_pending = pending_set(&show, &promoted_revision);
    assert!(
        !alt_pending.is_empty(),
        "无目标变体修订的 pendingTargets 不应为空：{show}"
    );
    assert_eq!(
        alt_pending, general_pending,
        "无目标变体与 general 修订的待补验口径应一致：{show}"
    );
}

fn add_pdf_general(iso: &Path) -> String {
    let source = native(iso.join("inbox/pdf-tools"));
    write_skill(
        &source,
        "pdf-tools",
        "1.2.0",
        "同步通用正文。",
        &[("reference.md", "reference\n")],
    );
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], iso));
    let added = json_stdout(&output, "library-add pdf-tools");
    added["revision"]
        .as_str()
        .expect("general 修订")
        .to_string()
}

#[test]
fn synced_variants_without_targets_count_as_general_on_peer() {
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
        let output = run(&["library-list", "--json"], iso);
        json_stdout(&output, "初始化空资源库");
    }
    write_harness_state(&iso_a, &["cursor"]);
    write_harness_state(&iso_b, &["cursor"]);
    configure_sync(&iso_a, &s3.endpoint, "nas-skills");
    configure_sync(&iso_b, &s3.endpoint, "nas-skills");

    let general = add_pdf_general(&iso_a);
    let dedicated = add_dedicated_variant(
        &iso_a,
        &general,
        "cursor-only",
        "cursor",
        "CURSOR-ONLY-MARKER",
    );
    assert_ne!(dedicated, general);
    sync_ok(&iso_a, "A library-sync");
    sync_ok(&iso_b, "B library-sync");

    let show_b = show(&iso_b, "pdf-tools");
    assert_eq!(variant(&show_b, "cursor-only")["targets"], json!(["cursor"]));
    let output = run(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &iso_b,
    );
    let plan = json_stdout(&output, "B 安装计划");
    let item = install_item(&plan, "cursor");
    assert_eq!(item["status"], "ready");
    assert_eq!(item["variant"], "cursor-only");
    assert_eq!(item["selection"], "auto");
}

fn harness_scan(iso: &Path) -> Value {
    let output = run(&["harness-scan", "--json"], iso);
    json_stdout(&output, "harness-scan")
}

fn scan_copy<'a>(scan: &'a Value, path: &Path) -> Option<&'a Value> {
    let wanted = path.to_string_lossy();
    scan["skills"]
        .as_array()
        .expect("scan skills 应为数组")
        .iter()
        .flat_map(|skill| skill["copies"].as_array().expect("copies 应为数组").iter())
        .find(|copy| copy["path"].as_str() == Some(wanted.as_ref()))
}

fn harness_entry<'a>(scan: &'a Value, harness_type: &str) -> &'a Value {
    scan["harnesses"]
        .as_array()
        .expect("scan harnesses 应为数组")
        .iter()
        .find(|harness| harness["type"] == harness_type)
        .unwrap_or_else(|| panic!("扫描缺少 Harness {harness_type}：{scan}"))
}

#[test]
fn registered_install_is_not_listed_as_unmanaged() {
    let (fix, general) = cursor_trae_pdf_fixture();
    verify_library_manual(&fix.iso, &general, "cursor");
    let output = run_install_confirmed(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
        &[("SKILLS_MANAGER_TEST_FAIL_POINT", COPY_ONLY)],
    );
    let installed = json_stdout(&output, "library-install registered-scan seed");
    assert_eq!(install_item(&installed, "cursor")["status"], "installed");
    let install_path = native(fix.iso.join("home/.cursor/skills/pdf-tools"));

    let scan = harness_scan(&fix.iso);
    assert!(
        scan_copy(&scan, &install_path).is_none(),
        "已登记安装不应出现在未管理副本中：{scan}"
    );
    assert_eq!(
        harness_entry(&scan, "cursor")["managed"],
        json!(1),
        "Cursor managed 计数应包含已登记安装：{scan}"
    );

    let changed = native(install_path.join("scripts/run.txt"));
    let mut text = fs::read_to_string(&changed).unwrap();
    text.push_str("local edit\n");
    fs::write(&changed, text).unwrap();
    let scan = harness_scan(&fix.iso);
    let copy = scan_copy(&scan, &install_path)
        .unwrap_or_else(|| panic!("内容变化后的安装目录应作为未管理副本出现：{scan}"));
    assert_eq!(copy["status"], "unmanaged");
}

#[test]
fn pending_takeover_directory_is_not_overwritten_by_install() {
    let (fix, general) = cursor_trae_pdf_fixture();
    verify_library_manual(&fix.iso, &general, "cursor");
    let pending_dir = native(fix.iso.join("home/.cursor/skills/pdf-tools"));
    write_skill(
        &pending_dir,
        "pdf-tools",
        "1.2.0",
        "接管待确认的不同正文。",
        &[("scripts/run.txt", "pending-copy\n")],
    );
    let directory_before = full_snapshot(&pending_dir, &[]);

    let scan = harness_scan(&fix.iso);
    let copy = scan_copy(&scan, &pending_dir).expect("手放副本应被扫描到");
    assert_eq!(copy["status"], "unmanaged");
    let skill_id = scan["skills"]
        .as_array()
        .expect("scan skills")
        .iter()
        .find(|skill| {
            skill["copies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["path"] == copy["path"])
        })
        .expect("副本所属扫描技能")["id"]
        .as_str()
        .expect("扫描 id")
        .to_string();
    let decision = format!("{skill_id}=history");
    let output = confirm::write(|| run(
        &[
            "harness-takeover",
            "--select",
            &skill_id,
            "--decide",
            &decision,
            "--json",
        ],
        &fix.iso,
    ));
    let takeover = json_stdout(&output, "harness-takeover pending seed");
    assert_eq!(takeover["imported"][0]["status"], "added");
    assert_eq!(
        takeover["imported"][0]["copies"][0]["status"],
        "pendingConfirmation"
    );
    let registry_path = native(fix.iso.join("data/harness-takeovers.json"));
    let registry_before = fs::read(&registry_path).expect("接管登记表");

    let show = show(&fix.iso, "pdf-tools");
    let recommended = recommended_revision(&show, "general");
    verify_library_manual(&fix.iso, &recommended, "cursor");
    let output = run_install_confirmed(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &fix.iso,
        &[],
    );
    let install = json_stdout(&output, "接管待确认目录上的安装");
    let item = install_item(&install, "cursor");
    assert_eq!(item["status"], "skipped");
    assert!(
        item["reason"]
            .as_str()
            .expect("skipped reason")
            .contains("已存在"),
        "skipped reason 应说明目录已存在：{item}"
    );
    assert_eq!(
        full_snapshot(&pending_dir, &[]),
        directory_before,
        "安装不得覆盖接管待确认目录"
    );
    assert_eq!(
        fs::read(&registry_path).expect("接管登记表"),
        registry_before,
        "安装不得改接管登记表"
    );
    let installs_path = native(fix.iso.join("data/library-installs.json"));
    if installs_path.exists() {
        let store: Value = serde_json::from_slice(&fs::read(&installs_path).unwrap()).unwrap();
        assert!(
            !store["installs"]
                .as_array()
                .expect("installs 应为数组")
                .iter()
                .any(|record| record["skill"] == "pdf-tools"),
            "跳过的安装不得写入记录：{store}"
        );
    }
    let scan = harness_scan(&fix.iso);
    assert_eq!(
        scan_copy(&scan, &pending_dir).expect("接管副本仍应被扫描到")["status"],
        "pendingConfirmation"
    );
}

fn bytes_contain(bytes: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && bytes.windows(needle.len()).any(|window| window == needle)
}

fn plaintext_parts(root: &Path) -> Vec<(String, Vec<u8>)> {
    let mut parts = Vec::new();
    for (path, entry) in full_snapshot(root, &[]) {
        let SnapEntry::File(bytes) = entry else {
            continue;
        };
        parts.push((format!("{path}#object"), bytes.clone()));
        if bytes.starts_with(b"PK") {
            if let Ok(mut archive) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) {
                for index in 0..archive.len() {
                    if let Ok(mut file) = archive.by_index(index) {
                        let mut decoded = Vec::new();
                        if file.read_to_end(&mut decoded).is_ok() {
                            parts.push((format!("{path}#zip:{}", file.name()), decoded));
                        }
                    }
                }
            }
        }
    }
    parts
}

#[test]
fn install_records_stay_out_of_new_sync() {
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
        let output = run(&["library-list", "--json"], iso);
        json_stdout(&output, "初始化空资源库");
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }
    write_harness_state(&iso_a, &["cursor"]);

    let general = add_pdf_general(&iso_a);
    verify_library_manual(&iso_a, &general, "cursor");
    let output = run_install_confirmed(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "cursor",
            "--json",
        ],
        &iso_a,
        &[],
    );
    let install = json_stdout(&output, "A library-install");
    assert_eq!(install_item(&install, "cursor")["status"], "installed");
    let install_path = native(iso_a.join("home/.cursor/skills/pdf-tools"));
    let store: Value = serde_json::from_slice(
        &fs::read(iso_a.join("data/library-installs.json")).expect("安装记录"),
    )
    .unwrap();
    assert_eq!(store["installs"].as_array().expect("installs").len(), 1);
    let installed_at = store["installs"][0]["installedAt"]
        .as_str()
        .expect("installedAt")
        .to_string();

    sync_ok(&iso_a, "A library-sync");
    let bucket = s3.bucket_dir("nas-skills");
    let objects = full_snapshot(&bucket, &[]);
    assert!(!objects.is_empty(), "同步后桶内应有对象");
    for key in objects.keys() {
        assert!(
            !key.contains("library-installs"),
            "对象键不得含 library-installs：{key}"
        );
    }
    let install_path_text = install_path.to_string_lossy().as_bytes().to_vec();
    for (label, bytes) in plaintext_parts(&bucket) {
        assert!(
            !bytes_contain(&bytes, installed_at.as_bytes()),
            "{label} 不得含 installedAt 值"
        );
        assert!(
            !bytes_contain(&bytes, &install_path_text),
            "{label} 不得含安装目录绝对路径"
        );
    }

    sync_ok(&iso_b, "B library-sync");
    assert!(
        !iso_b.join("data/library-installs.json").exists(),
        "B 不得获得安装记录文件"
    );
    let output = run(&["library-installs", "--json"], &iso_b);
    let listing = json_stdout(&output, "B library-installs");
    assert!(
        listing["installs"]
            .as_array()
            .expect("installs 应为数组")
            .is_empty(),
        "B 安装记录应为空：{listing}"
    );
}

#[cfg(unix)]
fn assert_symlink(path: &Path, expected_target: &str) {
    let metadata = fs::symlink_metadata(path).unwrap();
    assert!(
        metadata.file_type().is_symlink(),
        "{} 应为符号链接",
        path.display()
    );
    assert_eq!(
        fs::read_link(path).unwrap().to_string_lossy(),
        expected_target,
        "{} 的链接目标",
        path.display()
    );
}

#[cfg(unix)]
#[test]
fn symlinked_revision_installs_links_verbatim_and_sync_skips_it() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    write_harness_state(&iso, &["cursor"]);
    let skill = native(iso.join("hub/link-skill"));
    fs::create_dir_all(skill.join("docs")).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        "---\nname: link-skill\ndescription: 链接技能\nversion: \"1.0.0\"\n---\n\n正文。\n",
    )
    .unwrap();
    fs::write(skill.join("docs/real.md"), "real-doc\n").unwrap();
    std::os::unix::fs::symlink("real.md", skill.join("docs/alias.md")).unwrap();
    std::os::unix::fs::symlink("docs/real.md", skill.join("outside.md")).unwrap();
    migrate(&iso, &[]);

    let detail = show(&iso, "link-skill");
    let revision = recommended_revision(&detail, "general");
    verify_library_manual(&iso, &revision, "cursor");
    let output = run_install_confirmed(
        &[
            "library-install",
            "link-skill",
            "--target",
            "cursor",
            "--json",
        ],
        &iso,
        &[],
    );
    let installed = json_stdout(&output, "安装带符号链接修订");
    assert_eq!(install_item(&installed, "cursor")["status"], "installed");
    let install_dir = native(iso.join("home/.cursor/skills/link-skill"));
    assert_symlink(&install_dir.join("docs/alias.md"), "real.md");
    assert_symlink(&install_dir.join("outside.md"), "docs/real.md");
    assert_eq!(
        fs::read_to_string(install_dir.join("docs/alias.md")).unwrap(),
        "real-doc\n"
    );
    assert_eq!(
        full_snapshot(&install_dir, &[]),
        full_snapshot(&revision_content_dir(&iso, &revision), &[]),
        "安装目录应逐字节/逐链接与修订一致"
    );

    let output = run(&["library-installs", "--json"], &iso);
    let listing = json_stdout(&output, "library-installs symlink");
    let record = listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == "link-skill")
        .expect("link-skill 安装记录");
    assert_eq!(record["fingerprint"], json!(revision));

    let scan = harness_scan(&iso);
    assert!(
        scan_copy(&scan, &install_dir).is_none(),
        "已登记带链接安装不应列为未管理：{scan}"
    );
    assert_eq!(harness_entry(&scan, "cursor")["managed"], json!(1));

    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    configure_sync(&iso, &s3.endpoint, "nas-skills");
    let report = sync_ok(&iso, "带链接修订同步");
    assert!(
        report["excluded"]
            .as_array()
            .expect("excluded")
            .iter()
            .any(|item| item["revision"] == revision && item["reason"] == "symlink"),
        "带链接修订应以 symlink 排除：{report}"
    );
    let hex = revision.strip_prefix("sha256:").expect("sha256 前缀");
    assert!(
        !s3.bucket_dir("nas-skills")
            .join("skills-manager-v2/revisions")
            .join(format!("{hex}.zip"))
            .exists(),
        "桶里不得有带链接修订对象"
    );
}
