//! 工单 15/17：接管待确认副本出现在分发预览中，默认不勾选，勾选确认后才登记。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

use native_path::native;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const CACHE_EXCLUDES: [&str; 3] = [
    "data/catalog-index.sqlite",
    "data/catalog-index.sqlite-wal",
    "data/catalog-index.sqlite-shm",
];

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

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
}

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
        .envs(envs.iter().copied())
        .entry_output()
        .expect("启动程序失败")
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

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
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
                "qoder" => ".qoder",
                "trae" => ".trae",
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = iso.join("home").join(directory).join("skills");
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "qoder" => "Qoder",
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
    let confirm = json_stdout(&output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn show(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn recommended_revision(show: &Value, variant_name: &str) -> String {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == variant_name)
        .unwrap_or_else(|| panic!("缺少变体 {variant_name}"))["recommended"]["revision"]
        .as_str()
        .expect("推荐修订")
        .to_string()
}

fn verify_library_manual(iso: &Path, revision: &str, target: &str) {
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
    let outcome = json_stdout(&output, "library-verify manual");
    assert_eq!(outcome["status"], "passed");
}

fn harness_scan(iso: &Path) -> Value {
    let output = run(&["harness-scan", "--json"], iso);
    json_stdout(&output, "harness-scan")
}

fn scan_copy<'a>(scan: &'a Value, path: &Path) -> Option<&'a Value> {
    scan["skills"]
        .as_array()
        .expect("scan skills 应为数组")
        .iter()
        .flat_map(|skill| skill["copies"].as_array().expect("copies 应为数组").iter())
        .find(|copy| copy["path"].as_str() == Some(path.to_string_lossy().as_ref()))
}

fn harness_entry<'a>(scan: &'a Value, harness_type: &str) -> &'a Value {
    scan["harnesses"]
        .as_array()
        .expect("scan harnesses 应为数组")
        .iter()
        .find(|harness| harness["type"] == harness_type)
        .unwrap_or_else(|| panic!("扫描缺少 Harness {harness_type}：{scan}"))
}

fn item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少项 {id}：{preview}"))
}

fn find_item<'a>(preview: &'a Value, id: &str) -> Option<&'a Value> {
    preview["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["id"] == id)
}

fn distribute_args(targets: &[&str]) -> Vec<String> {
    let mut args = vec!["library-distribute".to_string(), "pdf-tools".to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    args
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

/// 放好手写副本并接管为 history；返回（副本目录, 接管结果, 登记前快照）。
fn seed_pending_takeover(fix: &Fixture) -> (PathBuf, Value, BTreeMap<String, SnapEntry>) {
    write_pdf_hub(&fix.iso, "pdf-tools", "通用正文。");
    write_harness_state(&fix.iso, &["qoder", "trae"]);
    migrate(&fix.iso);
    let initial = show(&fix.iso, "pdf-tools");
    let general = recommended_revision(&initial, "general");
    verify_library_manual(&fix.iso, &general, "qoder");

    let pending_dir = native(fix.iso.join("home/.qoder/skills/pdf-tools"));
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
            &fix.iso,
        )
    });
    let takeover = json_stdout(&output, "harness-takeover pending seed");
    assert_eq!(takeover["imported"][0]["status"], "added");
    assert_eq!(
        takeover["imported"][0]["copies"][0]["status"],
        "pendingConfirmation"
    );
    (pending_dir, takeover, directory_before)
}

fn verify_recommended_after_takeover(fix: &Fixture, targets: &[&str]) {
    let detail = show(&fix.iso, "pdf-tools");
    let recommended = recommended_revision(&detail, "general");
    for target in targets {
        verify_library_manual(&fix.iso, &recommended, target);
    }
}

fn install_record(iso: &Path, target: &str) -> Option<Value> {
    let output = run(&["library-installs", "--json"], iso);
    json_stdout(&output, "library-installs")["installs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["skill"] == "pdf-tools" && record["target"] == target)
        .cloned()
}

fn takeover_status(iso: &Path) -> String {
    let registry: Value = serde_json::from_slice(
        &fs::read(native(iso.join("data/harness-takeovers.json"))).expect("接管登记表"),
    )
    .unwrap();
    registry["copies"][0]["status"]
        .as_str()
        .unwrap()
        .to_string()
}

/// 预览后勾选指定项确认，返回结果。
fn apply(iso: &Path, args: Vec<String>, select: &[&str], envs: &[(&str, &str)]) -> Value {
    let preview = json_stdout(&run_owned(&args, iso), "预览");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let mut extra = Vec::new();
    for id in select {
        extra.extend(["--select", *id]);
    }
    let args = confirm_args(args, preview_id, &extra);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    json_stdout(
        &confirm::write(|| run_with_env(&args, iso, envs)),
        "确认执行",
    )
}

fn args_of(values: &[&str]) -> Vec<String> {
    values.iter().map(|value| value.to_string()).collect()
}

fn register_copy(fix: &Fixture) -> PathBuf {
    let (pending_dir, _takeover, _before) = seed_pending_takeover(fix);
    verify_recommended_after_takeover(fix, &["qoder", "trae"]);
    let done = apply(
        &fix.iso,
        distribute_args(&["trae"]),
        &["pdf-tools@qoder#pdf-tools"],
        &[],
    );
    assert_eq!(
        item(&done, "pdf-tools@qoder#pdf-tools")["result"],
        "succeeded"
    );
    pending_dir
}

#[test]
fn registered_copy_gets_the_update_suggestion_and_can_be_updated() {
    let fix = fixture();
    let copy = register_copy(&fix);
    let listing = json_stdout(&run(&["library-installs", "--json"], &fix.iso), "installs");
    assert!(
        listing["updateSuggestions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["skill"] == "pdf-tools" && entry["target"] == "qoder"),
        "登记的副本与推荐不同，应有更新建议：{listing}"
    );
    let done = apply(
        &fix.iso,
        args_of(&[
            "library-update",
            "--skill",
            "pdf-tools",
            "--target",
            "qoder",
            "--json",
        ]),
        &[],
        &[],
    );
    assert_eq!(done["summary"]["succeeded"], 1, "应更新成功：{done}");
    assert!(fs::read_to_string(copy.join("SKILL.md"))
        .unwrap()
        .contains("通用正文。"));
    let recommended = recommended_revision(&show(&fix.iso, "pdf-tools"), "general");
    assert_eq!(
        install_record(&fix.iso, "qoder").unwrap()["revision"],
        json!(recommended)
    );
}

#[test]
fn registered_copy_can_be_removed_and_a_later_hand_copy_is_unmanaged_again() {
    let fix = fixture();
    let copy = register_copy(&fix);
    let text = fs::read(copy.join("SKILL.md")).unwrap();
    let script = fs::read(copy.join("scripts/run.txt")).unwrap();
    let done = apply(
        &fix.iso,
        args_of(&[
            "library-distribute",
            "pdf-tools",
            "--remove",
            "qoder",
            "--json",
        ]),
        &["pdf-tools@qoder"],
        &[],
    );
    assert_eq!(done["summary"]["succeeded"], 1, "应卸载成功：{done}");
    assert!(!copy.exists(), "卸载后副本应已移除");
    assert!(install_record(&fix.iso, "qoder").is_none());

    fs::create_dir_all(copy.join("scripts")).unwrap();
    fs::write(copy.join("SKILL.md"), text).unwrap();
    fs::write(copy.join("scripts/run.txt"), script).unwrap();
    let scan = harness_scan(&fix.iso);
    assert_eq!(
        scan_copy(&scan, &copy).expect("手工放回的副本没有安装记录，应重新列为未管理")["status"],
        "unmanaged"
    );
}

#[test]
fn copy_changed_after_the_preview_is_neither_registered_nor_recorded() {
    let fix = fixture();
    let (copy, _takeover, _before) = seed_pending_takeover(&fix);
    verify_recommended_after_takeover(&fix, &["trae"]);
    let args = distribute_args(&["trae"]);
    let preview = json_stdout(&run_owned(&args, &fix.iso), "预览");
    let args = confirm_args(
        args,
        preview["previewId"].as_str().unwrap(),
        &["--select", "pdf-tools@qoder#pdf-tools"],
    );
    fs::write(copy.join("scripts/run.txt"), "预览后改动\n").unwrap();
    let changed = full_snapshot(&copy, &[]);
    let output = run_owned(&args, &fix.iso);
    assert!(!output.status.success(), "内容已变化，应拒绝执行");
    assert!(install_record(&fix.iso, "qoder").is_none());
    assert_eq!(takeover_status(&fix.iso), "pending");
    assert_eq!(full_snapshot(&copy, &[]), changed, "不得改动本机内容");
}

#[test]
fn a_failed_install_record_leaves_the_copy_waiting_for_confirmation() {
    let fix = fixture();
    let (copy, _takeover, before) = seed_pending_takeover(&fix);
    verify_recommended_after_takeover(&fix, &["trae"]);
    let id = "pdf-tools@qoder#pdf-tools";
    let done = apply(
        &fix.iso,
        distribute_args(&["trae"]),
        &[id],
        &[("SKILLS_MANAGER_TEST_FAIL_POINT", "library-installs:write")],
    );
    let entry = item(&done, id);
    assert_eq!(
        entry["result"], "failed",
        "记录写不进去就不能算登记：{entry}"
    );
    assert_eq!(takeover_status(&fix.iso), "pending", "不得半登记");
    assert!(install_record(&fix.iso, "qoder").is_none());
    assert_eq!(full_snapshot(&copy, &[]), before);

    let done = apply(&fix.iso, distribute_args(&["trae"]), &[id], &[]);
    assert_eq!(item(&done, id)["result"], "succeeded", "可以重试：{done}");
    assert!(install_record(&fix.iso, "qoder").is_some());
}

/// 接管 Harness 目录里的这一项，返回分发预览。
fn preview_after_taking_over(fix: &Fixture, copy: &Path) -> Value {
    let scan = harness_scan(&fix.iso);
    let id = scan["skills"][0]["id"]
        .as_str()
        .expect("扫描 id")
        .to_string();
    assert!(scan_copy(&scan, copy).is_some(), "应扫描到：{scan}");
    json_stdout(
        &confirm::write(|| run(&["harness-takeover", "--select", &id, "--json"], &fix.iso)),
        "接管",
    );
    json_stdout(
        &run_owned(&distribute_args(&["trae"]), &fix.iso),
        "分发预览",
    )
}

#[test]
fn linked_or_differently_named_copies_say_they_are_not_taken_over() {
    for linked in [true, false] {
        let fix = fixture();
        write_harness_state(&fix.iso, &["qoder", "trae"]);
        migrate(&fix.iso);
        let skills = native(fix.iso.join("home/.qoder/skills"));
        fs::create_dir_all(&skills).unwrap();
        let (copy, original) = if linked {
            let original = native(fix.iso.join("elsewhere/pdf-tools"));
            write_skill(&original, "pdf-tools", "1.0.0", "手动装的", &[]);
            let copy = skills.join("pdf-tools");
            symlink_dir(&original, &copy);
            (copy, original)
        } else {
            let copy = skills.join("my-pdf");
            write_skill(&copy, "pdf-tools", "1.0.0", "手动装的", &[]);
            (copy.clone(), copy)
        };
        let before = full_snapshot(&original, &[]);
        let preview = preview_after_taking_over(&fix, &copy);
        let id = format!(
            "pdf-tools@qoder#{}",
            copy.file_name().unwrap().to_string_lossy()
        );
        if linked {
            // 链接只读显示，不再列成等人登记的一项。
            assert!(find_item(&preview, &id).is_none(), "{preview}");
            let listing = json_stdout(&run(&["library-installs", "--json"], &fix.iso), "列表");
            let shown = listing["localCopies"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["path"] == copy.to_string_lossy().as_ref())
                .unwrap_or_else(|| panic!("链接仍应如实列出：{listing}"));
            assert_eq!(shown["state"], "linked");
            let reason = shown["reason"].as_str().unwrap();
            assert!(reason.contains("外部链接，只读显示"), "{reason}");
        } else {
            let entry = item(&preview, &id);
            assert_eq!(entry["status"], "blocked", "{entry}");
            assert_eq!(entry["selectable"], false);
            let reason = entry["reason"].as_str().unwrap();
            assert!(
                reason.contains("未接管") && reason.contains("目录名"),
                "应写明没有接管及原因：{reason}"
            );
        }
        assert!(install_record(&fix.iso, "qoder").is_none());
        let status = if linked { "linked" } else { "pending" };
        assert_eq!(takeover_status(&fix.iso), status);
        assert_eq!(full_snapshot(&original, &[]), before, "原件不变");
        assert!(fs::symlink_metadata(&copy).is_ok(), "链接或目录仍在");
    }
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// 当前账户没有符号链接权限时改建目录联接：同样是指向别处的目录链接。
#[cfg(windows)]
fn symlink_dir(target: &Path, link: &Path) {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return;
    }
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(native(link))
        .arg(native(target))
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "建立目录联接失败：{}", link.display());
}

#[test]
fn pending_takeover_copy_is_listed_unselected_and_stays_pending_unless_selected() {
    let fix = fixture();
    let (pending_dir, takeover, directory_before) = seed_pending_takeover(&fix);
    verify_recommended_after_takeover(&fix, &["trae"]);
    let imported = &takeover["imported"][0];
    let register_id = "pdf-tools@qoder#pdf-tools";
    let registry_path = native(fix.iso.join("data/harness-takeovers.json"));
    let qoder_agent_id = format!(
        "qoder:{}",
        native(fix.iso.join("home/.qoder/skills")).display()
    );

    let before_preview = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let args = distribute_args(&["trae"]);
    let preview_output = run_owned(&args, &fix.iso);
    let preview = json_stdout(&preview_output, "分发预览");
    let entry = item(&preview, register_id);
    assert_eq!(entry["action"], "register", "应为接管登记项：{entry}");
    assert_eq!(entry["status"], "ready", "登记项应 ready：{entry}");
    assert_eq!(entry["selectable"], true, "登记项应可选择：{entry}");
    assert_eq!(
        entry["defaultSelected"], false,
        "登记项默认不应勾选：{entry}"
    );
    assert_eq!(
        entry["path"].as_str().expect("登记项 path"),
        pending_dir.to_string_lossy(),
        "登记项 path 应为待确认副本"
    );
    assert_eq!(
        entry["agentId"].as_str().expect("登记项 agentId"),
        qoder_agent_id,
        "登记项 agentId 应为 qoder Harness id"
    );
    assert_eq!(entry["variant"], imported["variant"], "variant 应一致");
    assert_eq!(entry["version"], imported["version"], "version 应一致");
    assert_eq!(entry["revision"], imported["revision"], "revision 应一致");
    let qoder_group = preview["groups"]
        .as_array()
        .expect("groups 应为数组")
        .iter()
        .find(|group| group["target"] == "qoder")
        .unwrap_or_else(|| panic!("预览应有 qoder 分组：{preview}"));
    assert!(
        qoder_group["items"]
            .as_array()
            .expect("分组 items 应为数组")
            .iter()
            .any(|id| id == register_id),
        "qoder 分组应含登记项：{qoder_group}"
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before_preview,
        "预览不得写入隔离根"
    );

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let registry_before = fs::read(&registry_path).expect("接管登记表");
    let confirm = json_stdout(
        &confirm::write(|| run_owned(&confirm_args(args.clone(), preview_id, &[]), &fix.iso)),
        "未勾选确认",
    );
    let entry = item(&confirm, register_id);
    assert_eq!(entry["result"], "skipped", "未勾选应跳过：{entry}");
    assert!(
        entry["reason"]
            .as_str()
            .expect("未勾选 reason")
            .contains("未勾选"),
        "reason 应说明未勾选：{entry}"
    );
    assert_eq!(
        fs::read(&registry_path).expect("接管登记表"),
        registry_before,
        "未勾选确认不得改接管登记表"
    );
    let scan = harness_scan(&fix.iso);
    assert_eq!(
        scan_copy(&scan, &pending_dir).expect("接管副本仍应被扫描到")["status"],
        "pendingConfirmation",
        "未勾选确认后副本仍应待确认"
    );

    let preview_output = run_owned(&args.clone(), &fix.iso);
    let preview = json_stdout(&preview_output, "再次分发预览");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm = json_stdout(
        &confirm::write(|| {
            run_owned(
                &confirm_args(args, preview_id, &["--select", register_id]),
                &fix.iso,
            )
        }),
        "勾选登记确认",
    );
    let entry = item(&confirm, register_id);
    assert_eq!(entry["result"], "succeeded", "勾选后应登记成功：{entry}");
    assert_eq!(entry["status"], "registered", "登记项状态：{entry}");

    let registry: Value = serde_json::from_slice(&fs::read(&registry_path).expect("接管登记表"))
        .expect("接管登记表应为 JSON");
    let record = registry["copies"]
        .as_array()
        .expect("copies 应为数组")
        .iter()
        .find(|record| record["path"].as_str() == Some(pending_dir.to_string_lossy().as_ref()))
        .expect("登记后应有该副本记录");
    assert_eq!(record["status"], "registered", "登记记录状态：{record}");
    assert!(
        record["registeredAt"].as_str().is_some(),
        "登记记录应有 registeredAt：{record}"
    );

    let installed =
        install_record(&fix.iso, "qoder").expect("登记后应有安装记录，才算由本程序管理");
    assert_eq!(
        installed["path"], entry["path"],
        "记录指向原副本：{installed}"
    );
    assert_eq!(installed["variant"], imported["variant"]);
    assert_eq!(installed["version"], imported["version"]);
    assert_eq!(installed["revision"], imported["revision"]);
    assert_eq!(installed["fingerprint"], record["fingerprint"]);
    assert_eq!(installed["method"], "copy", "副本原样保留：{installed}");
    assert_eq!(installed["mode"], "follow", "默认跟随推荐：{installed}");
    let scan = harness_scan(&fix.iso);
    assert!(
        scan_copy(&scan, &pending_dir).is_none(),
        "登记后副本不应再列为未管理副本：{scan}"
    );
    assert!(
        harness_entry(&scan, "qoder")["managed"]
            .as_u64()
            .expect("managed 应为数字")
            >= 1,
        "登记后 qoder managed 计数应包含该副本：{scan}"
    );
    assert_eq!(
        full_snapshot(&pending_dir, &[]),
        directory_before,
        "登记不得改动副本内容"
    );
}

#[test]
fn changed_takeover_copy_is_blocked_and_cannot_be_selected() {
    let fix = fixture();
    let (pending_dir, _takeover, _directory_before) = seed_pending_takeover(&fix);
    verify_recommended_after_takeover(&fix, &["trae"]);
    let register_id = "pdf-tools@qoder#pdf-tools";
    let registry_path = native(fix.iso.join("data/harness-takeovers.json"));

    let script = native(pending_dir.join("scripts/run.txt"));
    let mut text = fs::read_to_string(&script).unwrap();
    text.push_str("接管后改动\n");
    fs::write(&script, text).unwrap();

    let args = distribute_args(&["trae"]);
    let preview_output = run_owned(&args.clone(), &fix.iso);
    let preview = json_stdout(&preview_output, "分发预览");
    let entry = item(&preview, register_id);
    assert_eq!(entry["status"], "blocked", "已变化副本应阻断：{entry}");
    assert_eq!(entry["selectable"], false, "已变化副本不可选择：{entry}");
    assert_eq!(
        entry["defaultSelected"], false,
        "已变化副本默认不选：{entry}"
    );
    assert!(
        entry["reason"]
            .as_str()
            .expect("blocked reason")
            .contains("已变化"),
        "reason 应说明内容已变化：{entry}"
    );

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let registry_before = fs::read(&registry_path).expect("接管登记表");
    let output = run_owned(
        &confirm_args(args, preview_id, &["--select", register_id]),
        &fix.iso,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "选择不可执行项应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.is_empty(), "拒绝 --select 时 stdout 应为空");
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "拒绝 --select 不得写入隔离根"
    );
    assert_eq!(
        fs::read(&registry_path).expect("接管登记表"),
        registry_before,
        "拒绝 --select 不得改接管登记表"
    );
}

#[test]
fn install_preview_on_pending_copy_path_shows_skip_and_register_items() {
    let fix = fixture();
    let (_pending_dir, _takeover, _directory_before) = seed_pending_takeover(&fix);
    verify_recommended_after_takeover(&fix, &["qoder"]);
    let register_id = "pdf-tools@qoder#pdf-tools";

    let output = run(
        &[
            "library-install",
            "pdf-tools",
            "--target",
            "qoder",
            "--json",
        ],
        &fix.iso,
    );
    let preview = json_stdout(&output, "library-install 预览");
    let install = item(&preview, "pdf-tools@qoder");
    assert_eq!(
        install["status"], "skipped",
        "占用路径安装项应跳过：{install}"
    );
    assert_eq!(install["selectable"], false, "跳过项不可选择：{install}");
    assert!(
        install["reason"]
            .as_str()
            .expect("skipped reason")
            .contains("已存在"),
        "reason 应说明目录已存在：{install}"
    );
    let register = find_item(&preview, register_id)
        .unwrap_or_else(|| panic!("安装预览应含登记项 {register_id}：{preview}"));
    assert_eq!(register["action"], "register", "应为接管登记项：{register}");
    assert_eq!(register["selectable"], true, "登记项应可选择：{register}");
    assert_eq!(
        register["defaultSelected"], false,
        "登记项默认不选：{register}"
    );
}
