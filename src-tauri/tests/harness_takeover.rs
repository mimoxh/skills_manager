//! 工单 #15「发现并接管已有技能」验收测试：只通过真实程序的 CLI/MCP 与公开 Rust 接缝观察。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

use native_path::native;
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

/// 预先创建隔离入场每次启动都会创建的空目录，使快照只反映被测行为本身。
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

/// 不跟随符号链接的完整快照：文件 → 字节，符号链接 → 链接目标，目录 → 标记。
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
                .any(|ex| rel == *ex || rel.starts_with(&format!("{ex}/")))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                let target = fs::read_link(&path).unwrap().to_string_lossy().to_string();
                out.insert(rel, SnapEntry::Symlink(target));
            } else if meta.is_dir() {
                out.insert(rel.clone(), SnapEntry::Dir);
                walk(&path, root, exclude, out);
            } else if meta.is_file() {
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
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT");
    command.entry_output().expect("启动程序失败")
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

fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    let initialized = run(&["library-list", "--json"], &iso);
    json_stdout(&initialized, "初始化空资源库");
    (temp, iso)
}

fn write_skill(dir: &Path, name: &str, description: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n"),
    )
    .unwrap();
}

fn write_codex_skill(
    iso: &Path,
    dir_name: &str,
    name: &str,
    description: &str,
    body: &str,
) -> PathBuf {
    let dir = native(iso.join("home/.codex/skills").join(dir_name));
    write_skill(&dir, name, description, body);
    dir
}

fn scan_json(iso: &Path) -> Value {
    let output = run(&["harness-scan", "--json"], iso);
    json_stdout(&output, "harness-scan")
}

fn scanned_skill<'a>(scan: &'a Value, name: &str) -> &'a Value {
    scan["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .find(|skill| skill["name"] == name)
        .unwrap_or_else(|| panic!("扫描结果缺少 {name}：{scan}"))
}

#[test]
fn takeover_one_of_two_codex_skills_adds_exactly_one_library_skill_and_leaves_codex_untouched() {
    let (_temp, iso) = fixture();
    let alpha_dir = write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    write_codex_skill(&iso, "beta", "beta", "Beta 技能", "Beta 正文。");
    let before = full_snapshot(&iso.join("home/.codex"), &[]);

    let scan = scan_json(&iso);
    let alpha_id = scanned_skill(&scan, "alpha")["id"]
        .as_str()
        .expect("alpha id 应为字符串")
        .to_string();

    let output =
        confirm::write(|| run(&["harness-takeover", "--select", &alpha_id, "--json"], &iso));
    let outcome = json_stdout(&output, "harness-takeover alpha");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    assert_eq!(imported.len(), 1, "应恰好接管一项：{outcome}");
    assert_eq!(imported[0]["id"], alpha_id);
    assert_eq!(imported[0]["status"], "added");
    assert!(outcome["pending"]
        .as_array()
        .expect("pending 应为数组")
        .is_empty());

    let output = run(&["library-list", "--json"], &iso);
    let list = json_stdout(&output, "接管后 library-list");
    let skills = list["skills"].as_array().expect("skills 应为数组");
    assert_eq!(skills.len(), 1, "资源库应恰好多一个 Skill：{list}");
    assert_eq!(skills[0]["name"], "alpha");
    assert_ne!(skills[0]["name"], "beta");

    let output = run(&["library-show", "alpha", "--json"], &iso);
    let show = json_stdout(&output, "library-show alpha");
    let revision = show["variants"][0]["versions"][0]["revisions"][0].clone();
    let alpha_source = alpha_dir.to_string_lossy().to_string();
    assert_eq!(
        revision["origins"][0]["folder"].as_str(),
        Some(alpha_source.as_str()),
        "接管修订来源应指向 Codex 原件：{show}"
    );
    assert_eq!(
        before,
        full_snapshot(&iso.join("home/.codex"), &[]),
        "接管后 Codex 目录必须逐字节不变"
    );
}

fn write_harness_skill(
    iso: &Path,
    harness_dir: &str,
    dir_name: &str,
    name: &str,
    description: &str,
    body: &str,
) -> PathBuf {
    let dir = native(iso.join(harness_dir).join(dir_name));
    write_skill(&dir, name, description, body);
    dir
}

fn add_custom_harness(iso: &Path, name: &str, skills_dir: &Path) -> String {
    let path = skills_dir.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["add-agent", "custom", "--name", name, "--path", &path],
            iso,
        )
    });
    assert!(
        output.status.success(),
        "add-agent custom 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = run(&["list-agents", "--json"], iso);
    let agents = json_stdout(&output, "list-agents");
    agents
        .as_array()
        .expect("list-agents 应为数组")
        .iter()
        .find(|agent| agent["name"] == name)
        .unwrap_or_else(|| panic!("list-agents 缺少 {name}：{agents}"))["id"]
        .as_str()
        .expect("自定义 Harness id 应为字符串")
        .to_string()
}

fn scan_harness_entry<'a>(scan: &'a Value, name: &str) -> &'a Value {
    scan["harnesses"]
        .as_array()
        .expect("harnesses 应为数组")
        .iter()
        .find(|harness| harness["name"] == name)
        .unwrap_or_else(|| panic!("扫描结果缺少 Harness {name}：{scan}"))
}

#[test]
fn scan_lists_unmanaged_skills_per_harness_with_name_description_and_harness() {
    let (_temp, iso) = fixture();
    let alpha_dir = write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    let beta_dir = write_harness_skill(
        &iso,
        "home/.claude/skills",
        "beta",
        "beta",
        "Beta 技能",
        "Beta 正文。",
    );
    let acme_skills = native(iso.join("home/tools/acme/skills"));
    let gamma_dir = acme_skills.join("gamma");
    write_skill(&gamma_dir, "gamma", "Gamma 技能", "Gamma 正文。");
    add_custom_harness(&iso, "Acme", &acme_skills);

    let hidden = native(iso.join("home/.codex/skills/.hidden-skill"));
    write_skill(&hidden, "hidden", "隐藏技能", "不应列出。");
    fs::create_dir_all(iso.join("home/.codex/skills/notes")).unwrap();
    fs::write(iso.join("home/.codex/skills/notes/readme.txt"), "不是技能").unwrap();

    // 受管副本：接管入库，再在分发预览里勾选登记。
    let codex_skills = native(iso.join("home/.codex/skills"));
    let managed = write_codex_skill(
        &iso,
        "managed-skill",
        "managed-skill",
        "受管技能",
        "受管正文。",
    );
    let id = scanned_skill(&scan_json(&iso), "managed-skill")["id"]
        .as_str()
        .unwrap()
        .to_string();
    confirm::write(|| run(&["harness-takeover", "--select", &id, "--json"], &iso));
    let register = [
        "library-distribute",
        "managed-skill",
        "--target",
        "codex",
        "--json",
    ];
    let preview = json_stdout(&run(&register, &iso), "登记预览");
    let register = [
        &register[..],
        &[
            "--preview-id",
            preview["previewId"].as_str().unwrap(),
            "--select",
            "managed-skill@codex#managed-skill",
        ],
    ]
    .concat();
    confirm::write(|| run(&register, &iso));
    assert!(managed.join("SKILL.md").is_file());

    let before = full_snapshot(&iso.join("home"), &[]);
    let scan = scan_json(&iso);
    for (name, path, harness_type) in [
        ("Codex", codex_skills.to_string_lossy().to_string(), "codex"),
        (
            "Claude Code",
            native(iso.join("home/.claude/skills"))
                .to_string_lossy()
                .to_string(),
            "claudeCode",
        ),
        ("Acme", acme_skills.to_string_lossy().to_string(), "custom"),
    ] {
        let harness = scan_harness_entry(&scan, name);
        assert_eq!(harness["skillsPath"], path);
        assert_eq!(harness["type"], harness_type);
        assert_eq!(harness["status"], "ok");
    }
    assert_eq!(scan_harness_entry(&scan, "Codex")["managed"], 1);

    let skills = scan["skills"].as_array().expect("skills 应为数组");
    assert_eq!(skills.len(), 3, "隐藏/无清单/受管副本不应列出：{scan}");
    for (name, description, harness_name, path) in [
        (
            "alpha",
            "Alpha 技能",
            "Codex",
            alpha_dir.to_string_lossy().to_string(),
        ),
        (
            "beta",
            "Beta 技能",
            "Claude Code",
            beta_dir.to_string_lossy().to_string(),
        ),
        (
            "gamma",
            "Gamma 技能",
            "Acme",
            gamma_dir.to_string_lossy().to_string(),
        ),
    ] {
        let skill = scanned_skill(&scan, name);
        assert_eq!(skill["description"], description);
        assert_eq!(skill["harnesses"][0]["name"], harness_name);
        assert_eq!(skill["copies"][0]["path"], path);
        assert_eq!(skill["copies"][0]["status"], "unmanaged");
        assert_eq!(skill["selected"], false);
        assert!(
            skill["existingSkill"].is_null(),
            "{name} 不应有同名：{scan}"
        );
        assert!(skill["inLibrary"].is_null(), "{name} 不应已在库：{scan}");
    }

    let output = run(&["harness-scan"], &iso);
    assert!(
        output.status.success(),
        "harness-scan 人类输出应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let human = String::from_utf8_lossy(&output.stdout);
    for text in [
        "alpha",
        "Alpha 技能",
        "Codex",
        "beta",
        "Beta 技能",
        "Claude Code",
        "gamma",
        "Gamma 技能",
        "Acme",
    ] {
        assert!(human.contains(text), "人类输出缺少 {text}：\n{human}");
    }
    assert!(
        !human.contains("hidden-skill"),
        "隐藏目录不应出现在人类输出：\n{human}"
    );
    assert_eq!(
        before,
        full_snapshot(&iso.join("home"), &[]),
        "扫描后 home 必须逐字节不变"
    );
}

fn mcp_tools_and_scan(iso: &Path) -> (Value, Value) {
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
    let mut request = |value: Value| -> Value {
        writeln!(stdin, "{value}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}\n{line}"))
    };
    request(serde_json::json!({
        "jsonrpc":"2.0","id":0,"method":"initialize",
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"harness-takeover-test","version":"0"}}
    }));
    let tools = request(serde_json::json!({
        "jsonrpc":"2.0","id":1,"method":"tools/list","params":{}
    }));
    let scan = request(serde_json::json!({
        "jsonrpc":"2.0","id":2,"method":"tools/call",
        "params":{"name":"scan_harness_skills","arguments":{}}
    }));
    drop(request);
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
        std::thread::sleep(Duration::from_millis(50));
    }
    (tools["result"].clone(), scan["result"].clone())
}

#[test]
fn mcp_scan_harness_skills_matches_cli_and_offers_no_takeover_tool() {
    let (_temp, iso) = fixture();
    write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    write_harness_skill(
        &iso,
        "home/.claude/skills",
        "beta",
        "beta",
        "Beta 技能",
        "Beta 正文。",
    );

    let (tools, result) = mcp_tools_and_scan(&iso);
    let tool_names: Vec<&str> = tools["tools"]
        .as_array()
        .expect("tools/list 应含 tools 数组")
        .iter()
        .map(|tool| tool["name"].as_str().unwrap_or_default())
        .collect();
    assert!(
        tool_names.contains(&"scan_harness_skills"),
        "tools/list 缺少 scan_harness_skills：{tool_names:?}"
    );
    assert!(
        !tool_names
            .iter()
            .any(|name| name.contains("takeover") || name.contains("take_over")),
        "MCP 不应提供接管工具：{tool_names:?}"
    );
    assert_ne!(
        result["isError"], true,
        "scan_harness_skills 不应报错：{result}"
    );
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("MCP 结果缺少文本：{result}"));
    let mcp_scan: Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("MCP 文本不是 JSON：{error}\n{text}"));
    assert_eq!(
        mcp_scan,
        scan_json(&iso),
        "MCP 文本 JSON 应与 CLI JSON 相同"
    );
}

fn scanned_skill_with_copy<'a>(scan: &'a Value, path: &Path) -> &'a Value {
    let path = path.to_string_lossy().to_string();
    scan["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .find(|skill| {
            skill["copies"]
                .as_array()
                .is_some_and(|copies| copies.iter().any(|copy| copy["path"] == path))
        })
        .unwrap_or_else(|| panic!("扫描结果缺少副本 {path}：{scan}"))
}

#[test]
fn same_skill_in_several_harnesses_is_merged_by_fingerprint() {
    let (_temp, iso) = fixture();
    let codex_shared = write_codex_skill(&iso, "shared", "shared", "共享技能", "共享正文。");
    let cursor_shared = write_harness_skill(
        &iso,
        "home/.cursor/skills",
        "shared-copy",
        "shared",
        "共享技能",
        "共享正文。",
    );
    let codex_dup = write_codex_skill(&iso, "dup", "dup", "同名甲", "甲正文。");
    let trae_dup = write_harness_skill(
        &iso,
        "home/.trae/skills",
        "dup",
        "dup",
        "同名甲",
        "乙正文。",
    );

    let scan = scan_json(&iso);
    assert_eq!(
        scan["skills"].as_array().expect("skills 应为数组").len(),
        3,
        "相同内容应合并、同名不同内容应分开：{scan}"
    );
    let shared = scanned_skill_with_copy(&scan, &codex_shared);
    let harness_names: Vec<&str> = shared["harnesses"]
        .as_array()
        .expect("harnesses 应为数组")
        .iter()
        .map(|harness| harness["name"].as_str().unwrap())
        .collect();
    assert_eq!(harness_names, vec!["Codex", "Cursor"]);
    assert_eq!(
        shared["copies"].as_array().expect("copies 应为数组").len(),
        2,
        "合并项应有两个副本：{shared}"
    );
    assert_eq!(
        shared["copies"][1]["path"],
        cursor_shared.to_string_lossy().to_string()
    );

    let codex_dup_skill = scanned_skill_with_copy(&scan, &codex_dup);
    let trae_dup_skill = scanned_skill_with_copy(&scan, &trae_dup);
    assert_eq!(codex_dup_skill["name"], "dup");
    assert_eq!(trae_dup_skill["name"], "dup");
    assert_ne!(codex_dup_skill["id"], trae_dup_skill["id"]);
    assert_ne!(codex_dup_skill["revision"], trae_dup_skill["revision"]);

    let shared_id = shared["id"].as_str().unwrap().to_string();
    let output = confirm::write(|| {
        run(
            &["harness-takeover", "--select", &shared_id, "--json"],
            &iso,
        )
    });
    let outcome = json_stdout(&output, "接管合并项");
    assert_eq!(outcome["imported"].as_array().unwrap().len(), 1);
    let output = run(&["library-show", "shared", "--json"], &iso);
    let show = json_stdout(&output, "library-show shared");
    assert_eq!(show["variants"].as_array().unwrap().len(), 1);
    assert_eq!(
        show["variants"][0]["versions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|version| version["revisions"].as_array().unwrap().len())
            .sum::<usize>(),
        1,
        "合并项入库应只有一个修订：{show}"
    );

    let scan = scan_json(&iso);
    let shared = scanned_skill_with_copy(&scan, &codex_shared);
    let statuses: Vec<&str> = shared["copies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|copy| copy["status"].as_str().unwrap())
        .collect();
    assert_eq!(statuses, vec!["pendingConfirmation", "pendingConfirmation"]);
}

#[test]
fn selected_items_enter_library_and_unselected_stay_unmanaged() {
    let (_temp, iso) = fixture();
    write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    write_codex_skill(&iso, "beta", "beta", "Beta 技能", "Beta 正文。");
    write_harness_skill(
        &iso,
        "home/.claude/skills",
        "gamma",
        "gamma",
        "Gamma 技能",
        "Gamma 正文。",
    );
    let scan = scan_json(&iso);
    let alpha_id = scanned_skill(&scan, "alpha")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let gamma_id = scanned_skill(&scan, "gamma")["id"]
        .as_str()
        .unwrap()
        .to_string();

    let output = confirm::write(|| {
        run(
            &[
                "harness-takeover",
                "--select",
                &alpha_id,
                "--select",
                &gamma_id,
                "--json",
            ],
            &iso,
        )
    });
    let outcome = json_stdout(&output, "接管 alpha 与 gamma");
    assert_eq!(outcome["imported"].as_array().unwrap().len(), 2);
    assert!(outcome["pending"].as_array().unwrap().is_empty());

    let output = run(&["library-list", "--json"], &iso);
    let list = json_stdout(&output, "接管后 library-list");
    let names: Vec<&str> = list["skills"]
        .as_array()
        .unwrap()
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "gamma"], "beta 不应入库：{list}");

    let scan = scan_json(&iso);
    let beta = scanned_skill(&scan, "beta");
    assert_eq!(beta["copies"][0]["status"], "unmanaged");
    assert!(beta["inLibrary"].is_null(), "beta 不应已在库：{scan}");
    for name in ["alpha", "gamma"] {
        let skill = scanned_skill(&scan, name);
        assert_eq!(skill["copies"][0]["status"], "pendingConfirmation");
        assert_eq!(skill["inLibrary"]["skill"], name);
        assert_eq!(skill["inLibrary"]["variant"], "general");
        assert_eq!(skill["inLibrary"]["version"], "1.0.0");
    }
}

#[test]
fn takeover_is_not_registered_until_distribution_preview_confirms() {
    let (_temp, iso) = fixture();
    let alpha_dir = write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    let beta_dir = write_codex_skill(&iso, "beta", "beta", "Beta 技能", "Beta 正文。");
    let scan = scan_json(&iso);
    let alpha_id = scanned_skill(&scan, "alpha")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let beta_id = scanned_skill(&scan, "beta")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let output = confirm::write(|| {
        run(
            &[
                "harness-takeover",
                "--select",
                &alpha_id,
                "--select",
                &beta_id,
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "接管 alpha 与 beta");

    let locations = skill_sync_manager_lib::legacy_migration::LegacyLocations {
        data_dir: iso.join("data"),
        hub_dir: iso.join("hub"),
    };
    let records = skill_sync_manager_lib::harness_takeover::list_takeovers(&locations)
        .expect("list_takeovers 应成功");
    assert_eq!(records.len(), 2, "两个副本都应有接管记录：{records:?}");
    assert!(
        records.iter().all(|record| record.status == "pending"),
        "接管本身只能写 pending：{records:?}"
    );
    assert!(
        records.iter().all(|record| record.registered_at.is_none()),
        "未确认前 registeredAt 应为空：{records:?}"
    );
    let scan = scan_json(&iso);
    assert_eq!(
        scanned_skill(&scan, "alpha")["copies"][0]["status"],
        "pendingConfirmation",
        "确认登记前扫描仍应列出 alpha"
    );

    fs::write(
        beta_dir.join("SKILL.md"),
        "---\nname: beta\ndescription: Beta 技能\n---\n\nBeta 正文。\n接管后改动。\n",
    )
    .unwrap();
    let beta_path = beta_dir.to_string_lossy().to_string();
    let codex_id = scanned_skill(&scan, "beta")["copies"][0]["harness"]
        .as_str()
        .unwrap()
        .to_string();
    let error = skill_sync_manager_lib::harness_takeover::confirm_registration(
        &locations, &codex_id, &beta_path,
    )
    .expect_err("内容变化后 confirm_registration 应拒绝");
    assert!(
        error.to_string().contains("内容在接管后已变化"),
        "错误应说明内容变化：{error}"
    );
    let records = skill_sync_manager_lib::harness_takeover::list_takeovers(&locations).unwrap();
    let beta_record = records
        .iter()
        .find(|record| record.path == beta_path)
        .expect("beta 记录应仍在");
    assert_eq!(beta_record.status, "pending", "失败路径不得改登记表");
    assert!(beta_record.registered_at.is_none());

    let alpha_path = alpha_dir.to_string_lossy().to_string();
    let confirmed = skill_sync_manager_lib::harness_takeover::confirm_registration(
        &locations,
        &codex_id,
        &alpha_path,
    )
    .expect("未变化的 alpha 应确认成功");
    assert_eq!(confirmed.status, "registered");
    assert!(confirmed.registered_at.is_some());

    let scan = scan_json(&iso);
    assert!(
        !scan["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|skill| skill["name"] == "alpha"),
        "确认登记后 alpha 不应再列出：{scan}"
    );
    assert_eq!(scan_harness_entry(&scan, "Codex")["managed"], 1);
    assert_eq!(
        scanned_skill(&scan, "beta")["copies"][0]["status"],
        "unmanaged",
        "副本内容变化后指纹不再匹配 pending 登记，扫描应按规则回到 unmanaged"
    );
}

fn revision_count(show: &Value) -> usize {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .flat_map(|variant| variant["versions"].as_array().unwrap().iter())
        .map(|version| version["revisions"].as_array().unwrap().len())
        .sum()
}

#[test]
fn same_name_takeover_goes_through_compare_and_decide() {
    let (_temp, iso) = fixture();
    let library_alpha = native(iso.join("inbox/alpha"));
    write_skill(&library_alpha, "alpha", "资源库甲", "甲正文。");
    let library_alpha_text = library_alpha.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &library_alpha_text,
                "--select",
                ".",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "预先入库 alpha 甲");

    let codex_alpha = write_codex_skill(&iso, "alpha", "alpha", "Codex 乙", "乙正文。");
    let claude_same = native(iso.join("home/.claude/skills/alpha-same"));
    write_skill(&claude_same, "alpha", "资源库甲", "甲正文。");

    let scan = scan_json(&iso);
    let different = scanned_skill_with_copy(&scan, &codex_alpha);
    assert_eq!(different["existingSkill"], "alpha");
    assert!(
        different["inLibrary"].is_null(),
        "内容乙不应匹配已有修订：{scan}"
    );
    let same = scanned_skill_with_copy(&scan, &claude_same);
    assert_eq!(same["inLibrary"]["skill"], "alpha");
    let different_id = different["id"].as_str().unwrap().to_string();
    let same_id = same["id"].as_str().unwrap().to_string();
    let library_before = full_snapshot(&iso.join("data/library"), &[]);

    let output = run(
        &["harness-takeover", "--select", &different_id, "--json"],
        &iso,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "同名未确认应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for text in ["同名", "不会自动合并", "library-compare", "--decide"] {
        assert!(stderr.contains(text), "stderr 缺少 {text}：{stderr}");
    }
    let outcome: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .expect("失败路径也应先输出 JSON");
    assert_eq!(outcome["imported"].as_array().unwrap().len(), 0);
    assert_eq!(outcome["pending"].as_array().unwrap().len(), 1);
    assert_eq!(
        outcome["pending"][0]["compareSource"],
        codex_alpha.to_string_lossy().to_string()
    );
    assert_eq!(
        library_before,
        full_snapshot(&iso.join("data/library"), &[]),
        "同名未确认不得写资源库"
    );

    let compare_source = codex_alpha.to_string_lossy().to_string();
    let output = run(&["library-compare", &compare_source, "--json"], &iso);
    let compare = json_stdout(&output, "library-compare 同名项");
    assert_eq!(compare["items"][0]["existingSkill"], "alpha");

    let decision = format!("{different_id}=variant");
    let output = confirm::write(|| {
        run(
            &[
                "harness-takeover",
                "--select",
                &different_id,
                "--decide",
                &decision,
                "--json",
            ],
            &iso,
        )
    });
    let outcome = json_stdout(&output, "decide variant 接管");
    assert_eq!(outcome["imported"][0]["decision"], "variant");
    let output = run(&["library-show", "alpha", "--json"], &iso);
    let show = json_stdout(&output, "variant 后 library-show alpha");
    assert_eq!(
        show["variants"].as_array().unwrap().len(),
        2,
        "variant 决定应产生新变体：{show}"
    );
    let revisions_before_duplicate = revision_count(&show);

    let output =
        confirm::write(|| run(&["harness-takeover", "--select", &same_id, "--json"], &iso));
    let outcome = json_stdout(&output, "接管相同内容副本");
    assert_eq!(outcome["imported"].as_array().unwrap().len(), 1);
    assert_eq!(outcome["imported"][0]["status"], "duplicate");
    assert_eq!(
        outcome["imported"][0]["copies"][0]["status"],
        "pendingConfirmation"
    );
    let output = run(&["library-show", "alpha", "--json"], &iso);
    let show = json_stdout(&output, "duplicate 后 library-show alpha");
    assert_eq!(
        revision_count(&show),
        revisions_before_duplicate,
        "duplicate 不得新增修订：{show}"
    );
    let scan = scan_json(&iso);
    assert_eq!(
        scanned_skill_with_copy(&scan, &claude_same)["copies"][0]["status"],
        "pendingConfirmation"
    );
}

#[test]
fn scan_and_takeover_never_delete_move_or_rewrite_harness_files() {
    let (_temp, iso) = fixture();
    write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    write_harness_skill(
        &iso,
        "home/.claude/skills",
        "beta",
        "beta",
        "Beta 技能",
        "Beta 正文。",
    );
    let existing_source = native(iso.join("inbox/conflict"));
    write_skill(&existing_source, "conflict", "既有冲突", "既有正文。");
    let existing_source_text = existing_source.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &existing_source_text,
                "--select",
                ".",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "预先入库 conflict");
    write_codex_skill(&iso, "conflict", "conflict", "冲突副本", "不同正文。");

    let home_before = full_snapshot(&iso.join("home"), &[]);
    let mut library_before = full_snapshot(&iso.join("data/library"), &[]);
    for args in [
        ["harness-scan"].as_slice(),
        ["harness-scan", "--json"].as_slice(),
    ] {
        let output = run(args, &iso);
        assert!(
            output.status.success(),
            "{args:?} 应成功：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        library_before,
        full_snapshot(&iso.join("data/library"), &[]),
        "扫描不得写资源库"
    );

    let scan = scan_json(&iso);
    let alpha_id = scanned_skill(&scan, "alpha")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let beta_id = scanned_skill(&scan, "beta")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let conflict_id = scanned_skill(&scan, "conflict")["id"]
        .as_str()
        .unwrap()
        .to_string();
    let bad_decision = format!("{alpha_id}=variant");
    let conflict_decisionless = [
        "harness-takeover",
        "--select",
        conflict_id.as_str(),
        "--json",
    ];
    let failures: Vec<Vec<&str>> = vec![
        vec!["harness-takeover", "--select", "ffffffffffff", "--json"],
        vec![
            "harness-takeover",
            "--select",
            alpha_id.as_str(),
            "--decide",
            bad_decision.as_str(),
            "--json",
        ],
        vec!["harness-takeover", "--json"],
        conflict_decisionless.to_vec(),
    ];
    for args in failures {
        let output = run(&args, &iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?} 应退出 1：stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            library_before,
            full_snapshot(&iso.join("data/library"), &[]),
            "{args:?} 失败路径不得写资源库"
        );
    }

    let output = confirm::write(|| {
        run(
            &[
                "harness-takeover",
                "--select",
                &alpha_id,
                "--select",
                &beta_id,
                "--json",
            ],
            &iso,
        )
    });
    let outcome = json_stdout(&output, "成功接管 alpha beta");
    assert_eq!(outcome["imported"].as_array().unwrap().len(), 2);
    library_before = full_snapshot(&iso.join("data/library"), &[]);
    assert_eq!(
        library_before,
        full_snapshot(&iso.join("data/library"), &[]),
        "成功接管后的资源库快照读取自身应稳定"
    );
    assert_eq!(
        home_before,
        full_snapshot(&iso.join("home"), &[]),
        "扫描、全部失败路径与成功接管后 home 必须完全相等"
    );
}

#[cfg(unix)]
fn symlink_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// 当前账户没有符号链接权限时改建目录联接：同样是指向别处的目录链接，产品按同一规则处理。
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

#[cfg(unix)]
fn symlink_file(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// 当前账户没有符号链接权限时改用硬链接：两个名字共用同一份内容，经它写入仍会改到原文件。
#[cfg(windows)]
fn symlink_file(target: &Path, link: &Path) {
    if std::os::windows::fs::symlink_file(target, link).is_err() {
        fs::hard_link(target, link).unwrap();
    }
}

#[test]
fn links_outside_library_are_read_but_never_written_through() {
    let (temp, iso) = fixture();
    let elsewhere = native(iso.join("home/elsewhere"));
    let ext_target = elsewhere.join("ext-skill");
    write_skill(&ext_target, "ext-skill", "外部技能", "外部正文。");
    fs::write(ext_target.join("notes.md"), "外部笔记\n").unwrap();
    fs::write(elsewhere.join("shared.md"), "共享文件\n").unwrap();

    let codex_skills = native(iso.join("home/.codex/skills"));
    fs::create_dir_all(&codex_skills).unwrap();
    let ext_link = codex_skills.join("ext");
    symlink_dir(&ext_target, &ext_link);
    let inner = codex_skills.join("inner");
    write_skill(&inner, "inner", "内部技能", "内部正文。");
    symlink_file(&elsewhere.join("shared.md"), &inner.join("ref.md"));

    let hub_skill = native(iso.join("hub/x"));
    write_skill(&hub_skill, "hub-skill", "中枢技能", "中枢正文。");
    let cursor_skills = native(iso.join("home/.cursor/skills"));
    fs::create_dir_all(&cursor_skills).unwrap();
    let hub_link = cursor_skills.join("hub-link");
    symlink_dir(&hub_skill, &hub_link);

    let outside_target = temp.path().join("outside-skill");
    write_skill(
        &outside_target,
        "outside-skill",
        "隔离外技能",
        "隔离外正文。",
    );
    let trae_skills = native(iso.join("home/.trae/skills"));
    fs::create_dir_all(&trae_skills).unwrap();
    let outside_link = trae_skills.join("outside");
    symlink_dir(&outside_target, &outside_link);

    let ext_mtime = fs::metadata(ext_target.join("SKILL.md"))
        .unwrap()
        .modified()
        .unwrap();
    let notes_mtime = fs::metadata(ext_target.join("notes.md"))
        .unwrap()
        .modified()
        .unwrap();
    let shared_mtime = fs::metadata(elsewhere.join("shared.md"))
        .unwrap()
        .modified()
        .unwrap();
    let home_before = full_snapshot(&iso.join("home"), &[]);

    let scan = scan_json(&iso);
    let ext = scanned_skill_with_copy(&scan, &ext_link);
    assert_eq!(
        ext["copies"][0]["link"],
        ext_target.to_string_lossy().to_string(),
        "ext 应列出链接原文：{scan}"
    );
    scanned_skill_with_copy(&scan, &inner);
    assert!(
        !scan["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(
                |skill| skill["copies"].as_array().unwrap().iter().any(|copy| {
                    copy["path"] == hub_link.to_string_lossy().to_string()
                        || copy["path"] == outside_link.to_string_lossy().to_string()
                })
            ),
        "hub-link 与隔离外 outside 都不应列出：{scan}"
    );
    assert!(
        scan_harness_entry(&scan, "Cursor")["managed"]
            .as_u64()
            .unwrap()
            >= 1,
        "hub-link 应计入 Cursor managed：{scan}"
    );
    let warnings = scan["warnings"].as_array().expect("warnings 应为数组");
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .is_some_and(|text| text.contains(&outside_link.to_string_lossy().to_string()))),
        "warnings 应含 outside 路径：{scan}"
    );

    let ext_id = ext["id"].as_str().unwrap().to_string();
    let inner_id = scanned_skill_with_copy(&scan, &inner)["id"]
        .as_str()
        .unwrap()
        .to_string();
    let output = confirm::write(|| {
        run(
            &[
                "harness-takeover",
                "--select",
                &ext_id,
                "--select",
                &inner_id,
                "--json",
            ],
            &iso,
        )
    });
    let outcome = json_stdout(&output, "接管 ext 与 inner");
    assert_eq!(outcome["imported"].as_array().unwrap().len(), 2);
    let ext_imported = outcome["imported"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["id"] == ext_id)
        .expect("应有 ext 接管结果");
    let hex = ext_imported["revision"]
        .as_str()
        .unwrap()
        .strip_prefix("sha256:")
        .expect("revision 应有 sha256 前缀");
    let stored_skill = iso
        .join("data/library/revisions")
        .join(hex)
        .join("content/SKILL.md");
    let stored_meta = fs::symlink_metadata(&stored_skill).expect("入库后的 ext SKILL.md 应存在");
    assert!(
        stored_meta.is_file() && !stored_meta.file_type().is_symlink(),
        "资源库中 ext 的 SKILL.md 必须是普通文件"
    );

    assert_eq!(
        home_before,
        full_snapshot(&iso.join("home"), &[]),
        "扫描与接管后 home（含链接目标原文）必须完全相等"
    );
    assert_eq!(
        fs::metadata(ext_target.join("SKILL.md"))
            .unwrap()
            .modified()
            .unwrap(),
        ext_mtime
    );
    assert_eq!(
        fs::metadata(ext_target.join("notes.md"))
            .unwrap()
            .modified()
            .unwrap(),
        notes_mtime
    );
    assert_eq!(
        fs::metadata(elsewhere.join("shared.md"))
            .unwrap()
            .modified()
            .unwrap(),
        shared_mtime
    );

    let lib_link = cursor_skills.join("lib-link");
    symlink_dir(
        &iso.join("data/library/revisions").join(hex).join("content"),
        &lib_link,
    );
    let scan = scan_json(&iso);
    assert!(
        !scan["skills"]
            .as_array()
            .unwrap()
            .iter()
            .any(|skill| skill["copies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|copy| { copy["path"] == lib_link.to_string_lossy().to_string() })),
        "指向资源库修订内容的 lib-link 不应列出：{scan}"
    );
}

#[test]
fn decide_given_twice_for_one_item_via_short_and_full_id_is_rejected() {
    let (_temp, iso) = fixture();
    let library_alpha = native(iso.join("inbox/alpha"));
    write_skill(&library_alpha, "alpha", "资源库甲", "甲正文。");
    let library_alpha_text = library_alpha.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &library_alpha_text,
                "--select",
                ".",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "预先入库 alpha 甲");

    write_codex_skill(&iso, "alpha", "alpha", "Codex 乙", "乙正文。");
    let scan = scan_json(&iso);
    let skill = scanned_skill(&scan, "alpha");
    let id = skill["id"].as_str().expect("id 应为字符串").to_string();
    let revision = skill["revision"]
        .as_str()
        .expect("revision 应为字符串")
        .to_string();
    let library_before = full_snapshot(&iso.join("data/library"), &[]);
    let output = run(&["library-show", "alpha", "--json"], &iso);
    let show_before = String::from_utf8_lossy(&output.stdout).to_string();

    let decide_short = format!("{id}=variant");
    let decide_full = format!("{revision}=separate");
    let output = run(
        &[
            "harness-takeover",
            "--select",
            &id,
            "--decide",
            &decide_short,
            "--decide",
            &decide_full,
            "--json",
        ],
        &iso,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "同一项用短 id 与 revision 各指定一次应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("重复指定处理方式"),
        "stderr 应含 重复指定处理方式：{stderr}"
    );
    assert_eq!(
        library_before,
        full_snapshot(&iso.join("data/library"), &[]),
        "重复 decide 被拒绝前不得写资源库"
    );
    let output = run(&["library-show", "alpha", "--json"], &iso);
    assert_eq!(
        show_before,
        String::from_utf8_lossy(&output.stdout),
        "library-show alpha 不应变化"
    );
}

#[test]
fn pending_record_matches_only_the_exact_copy_path_not_another_link_to_the_same_target() {
    let (_temp, iso) = fixture();
    let ext_target = native(iso.join("home/elsewhere/ext-skill"));
    write_skill(&ext_target, "ext-skill", "外部技能", "外部正文。");
    let codex_skills = native(iso.join("home/.codex/skills"));
    fs::create_dir_all(&codex_skills).unwrap();
    let link_a = codex_skills.join("link-a");
    symlink_dir(&ext_target, &link_a);

    let scan = scan_json(&iso);
    let id = scanned_skill_with_copy(&scan, &link_a)["id"]
        .as_str()
        .expect("id 应为字符串")
        .to_string();
    let output = confirm::write(|| run(&["harness-takeover", "--select", &id, "--json"], &iso));
    json_stdout(&output, "接管 link-a");

    let link_b = codex_skills.join("link-b");
    symlink_dir(&ext_target, &link_b);

    let scan = scan_json(&iso);
    let skill = scanned_skill_with_copy(&scan, &link_a);
    let copies = skill["copies"].as_array().expect("copies 应为数组");
    let path_a = link_a.to_string_lossy().to_string();
    let path_b = link_b.to_string_lossy().to_string();
    let copy_a = copies
        .iter()
        .find(|copy| copy["path"] == path_a)
        .unwrap_or_else(|| panic!("应列出 link-a 副本：{scan}"));
    let copy_b = copies
        .iter()
        .find(|copy| copy["path"] == path_b)
        .unwrap_or_else(|| panic!("应列出 link-b 副本：{scan}"));
    assert_eq!(
        copy_a["status"], "externalLink",
        "link-a 是接管登记表中的原路径，内容已入库，只读显示：{scan}"
    );
    assert_eq!(
        copy_b["status"], "unmanaged",
        "link-b 只是指向同一目标的另一个链接，不得继承 link-a 的登记：{scan}"
    );
}

#[cfg(unix)]
#[test]
fn links_outside_isolation_root_are_reported_before_any_other_check() {
    let (temp, iso) = fixture();
    let no_manifest = temp.path().join("outside-no-manifest");
    fs::create_dir_all(&no_manifest).unwrap();
    fs::write(no_manifest.join("notes.md"), "没有清单的目录\n").unwrap();
    let plain_file = temp.path().join("outside-file.md");
    fs::write(&plain_file, "纯文件\n").unwrap();

    let trae_skills = native(iso.join("home/.trae/skills"));
    fs::create_dir_all(&trae_skills).unwrap();
    let dir_link = trae_skills.join("dir-link");
    symlink_dir(&no_manifest, &dir_link);
    let file_link = trae_skills.join("file-link");
    symlink_file(&plain_file, &file_link);

    let scan = scan_json(&iso);
    let warnings = scan["warnings"].as_array().expect("warnings 应为数组");
    for (link, label) in [(&dir_link, "dir-link"), (&file_link, "file-link")] {
        let path = link.to_string_lossy().to_string();
        assert!(
            warnings.iter().any(|warning| warning
                .as_str()
                .is_some_and(|text| text.contains(&path) && text.contains("指向隔离根目录之外"))),
            "warnings 应含 {label} 路径与 指向隔离根目录之外：{scan}"
        );
    }
}

#[cfg(unix)]
#[test]
fn one_unreadable_copy_is_skipped_with_a_warning_and_the_harness_stays_readable() {
    let (_temp, iso) = fixture();
    write_codex_skill(&iso, "alpha", "alpha", "Alpha 技能", "Alpha 正文。");
    let broken = write_codex_skill(&iso, "broken", "broken", "破碎技能", "破碎正文。");
    let secret = broken.join("secret.md");
    fs::write(&secret, "机密\n").unwrap();

    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();
    struct PermGuard(PathBuf);
    impl Drop for PermGuard {
        fn drop(&mut self) {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o644));
        }
    }
    let _guard = PermGuard(secret);

    let scan = scan_json(&iso);
    assert_eq!(
        scan_harness_entry(&scan, "Codex")["status"],
        "ok",
        "单个副本不可读不得让整个 Harness 变 unreadable：{scan}"
    );
    scanned_skill(&scan, "alpha");
    let warnings = scan["warnings"].as_array().expect("warnings 应为数组");
    let broken_path = broken.to_string_lossy().to_string();
    assert!(
        warnings.iter().any(|warning| warning
            .as_str()
            .is_some_and(|text| text.contains(&broken_path) && text.contains("无法读取，已跳过"))),
        "warnings 应含 broken 路径与 无法读取，已跳过：{scan}"
    );
}

#[test]
fn pending_error_lists_every_waiting_same_name_item() {
    let (_temp, iso) = fixture();
    for (name, description) in [("alpha", "资源库甲"), ("beta", "资源库乙")] {
        let dir = iso.join("inbox").join(name);
        write_skill(&dir, name, description, "资源库正文。");
        let dir_text = dir.to_string_lossy().to_string();
        let output = confirm::write(|| {
            run(
                &["library-import", &dir_text, "--select", ".", "--json"],
                &iso,
            )
        });
        json_stdout(&output, "预先入库");
    }

    let codex_alpha = write_codex_skill(&iso, "alpha", "alpha", "Codex 甲'", "甲另一正文。");
    let codex_beta = write_codex_skill(&iso, "beta", "beta", "Codex 乙'", "乙另一正文。");

    let scan = scan_json(&iso);
    let alpha_id = scanned_skill_with_copy(&scan, &codex_alpha)["id"]
        .as_str()
        .expect("alpha id 应为字符串")
        .to_string();
    let beta_id = scanned_skill_with_copy(&scan, &codex_beta)["id"]
        .as_str()
        .expect("beta id 应为字符串")
        .to_string();

    let output = run(
        &[
            "harness-takeover",
            "--select",
            &alpha_id,
            "--select",
            &beta_id,
        ],
        &iso,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "两个同名项都未确认应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for text in [
        alpha_id.as_str(),
        beta_id.as_str(),
        &format!("library-compare {}", codex_alpha.to_string_lossy()),
        &format!("library-compare {}", codex_beta.to_string_lossy()),
        "同名",
        "不会自动合并",
        "--decide",
    ] {
        assert!(stderr.contains(text), "stderr 缺少 {text}：{stderr}");
    }
}

/// 接管前说明有多少依赖文件；第一份副本是链接时，数的是链接指向的内容。
#[test]
fn scan_reports_large_dependency_folders_and_takeover_keeps_them() {
    let (_temp, iso) = fixture();
    let shared = native(iso.join("home/.agents/skills/kit"));
    write_skill(&shared, "kit", "工具包", "正文。");
    let modules = shared.join("node_modules");
    fs::create_dir_all(&modules).unwrap();
    for index in 0..200 {
        fs::write(
            modules.join(format!("{index}.js")),
            format!("module.exports = {index};\n"),
        )
        .unwrap();
    }
    let link = native(iso.join("home/.claude/skills/kit"));
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    symlink_dir(&shared, &link);
    write_codex_skill(&iso, "plain", "plain", "没有依赖", "正文。");
    let before = full_snapshot(&iso.join("home/.agents"), &[]);

    let scan = scan_json(&iso);
    let kit = scanned_skill(&scan, "kit");
    assert_eq!(kit["copies"].as_array().unwrap().len(), 2, "{kit}");
    assert_eq!(
        kit["dependencies"],
        serde_json::json!([{"path": "node_modules", "files": 200}])
    );
    assert!(
        scanned_skill(&scan, "plain").get("dependencies").is_none(),
        "{scan}"
    );
    let text = String::from_utf8_lossy(&run(&["harness-scan"], &iso).stdout).to_string();
    assert!(text.contains("含 200 个依赖文件（node_modules）"), "{text}");

    let id = kit["id"].as_str().unwrap().to_string();
    let output = confirm::write(|| run(&["harness-takeover", "--select", &id, "--json"], &iso));
    json_stdout(&output, "harness-takeover");
    let show = json_stdout(
        &run(&["library-show", "kit", "--json"], &iso),
        "library-show",
    );
    let files = show["variants"][0]["versions"][0]["revisions"][0]["files"]
        .as_array()
        .unwrap();
    assert_eq!(files.len(), 1 + 200, "接管收进整份内容");
    assert_eq!(
        full_snapshot(&iso.join("home/.agents"), &[]),
        before,
        "原件不动"
    );
}
