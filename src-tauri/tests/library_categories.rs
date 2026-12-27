//! 工单 #20：技能分类体系与手动锁定。只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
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
            .map(|e| e.unwrap().path())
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

fn write_skill(root: &Path, name: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: 测试技能 {name}\n---\n\n正文。\n"),
    )
    .unwrap();
}

fn write_hub_skill(iso: &Path, name: &str) {
    write_skill(&iso.join("hub").join(name), name);
}

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .entry_output()
        .expect("启动程序失败")
}

fn json_stdout(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|e| panic!("{label} stdout 应为 JSON：{e}"))
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

/// 全新安装：运行一次 library-list 触发空资源库自动初始化。
fn fresh_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    let output = run(&["library-list", "--json"], &iso);
    let listing = json_stdout(&output, "library-list 初始化");
    assert_eq!(listing["initialized"], true);
    assert_eq!(listing["skills"], json!([]));
    Fixture { iso, _temp: temp }
}

/// 把 iso 内 inbox 文件夹作为新 Skill 入库。
fn add_skill(iso: &Path, name: &str) {
    let folder = iso.join("inbox").join(name);
    write_skill(&folder, name);
    let arg = folder.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &arg, "--json"], iso));
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added");
}

#[test]
fn s1_set_two_categories_locks_skill() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    add_skill(&fix.iso, "beta-skill");

    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--category",
                "效率",
                "--json",
            ],
            &fix.iso,
        )
    });
    let set = json_stdout(&output, "library-category-set");
    assert_eq!(set["status"], "updated");
    assert_eq!(set["skill"], "alpha-skill");
    assert_eq!(set["categories"], json!(["开发", "效率"]));
    assert_eq!(set["locked"], true);

    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show alpha-skill");
    let names: Vec<&str> = show["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["开发", "效率"]);
    for entry in show["categories"].as_array().unwrap() {
        assert_eq!(entry["locked"], true, "手动设置后每个条目都应锁定");
    }
    assert_eq!(show["categoriesLocked"], true);

    let output = run(&["library-show", "beta-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show beta-skill");
    assert_eq!(show["categories"], json!([]));
    assert_eq!(show["categoriesLocked"], false);
}

fn skill_names(listing: &Value) -> Vec<&str> {
    listing["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect()
}

fn category_count<'a>(listing: &'a Value, name: &str) -> &'a Value {
    listing["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .find(|category| category["name"] == name)
        .unwrap_or_else(|| panic!("应有分类 {name}"))
}

#[test]
fn s2_multi_membership_counts_under_both_categories() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    add_skill(&fix.iso, "beta-skill");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--category",
                "效率",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set");

    for category in ["开发", "效率"] {
        let output = run(
            &["library-list", "--category", category, "--json"],
            &fix.iso,
        );
        let listing = json_stdout(&output, "library-list --category");
        assert_eq!(
            skill_names(&listing),
            ["alpha-skill"],
            "分类 {category} 应只含 alpha-skill"
        );
    }
    let output = run(&["library-list", "--category", "文档", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-list --category 文档");
    assert_eq!(skill_names(&listing), Vec::<&str>::new());

    let output = run(&["library-categories", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-categories");
    for category in ["开发", "效率"] {
        let count = category_count(&listing, category);
        assert_eq!(count["skillCount"], 1, "{category} skillCount");
        assert_eq!(count["lockedSkillCount"], 1, "{category} lockedSkillCount");
    }
    for category in ["文档", "数据", "设计"] {
        assert_eq!(category_count(&listing, category)["skillCount"], 0);
    }
    assert_eq!(listing["uncategorizedCount"], 1);
    assert_eq!(listing["skillCount"], 2);
}

fn library_bytes(iso: &Path) -> Vec<u8> {
    fs::read(iso.join("data/library/library.json")).expect("library.json")
}

#[test]
fn s3_presets_are_editable_and_rejections_write_nothing() {
    let fix = fresh_fixture();

    // 全新资源库的分类清单恰好是 5 个预设。
    let output = run(&["library-categories", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-categories 初始");
    let mut names: Vec<&str> = listing["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|category| category["name"].as_str().unwrap())
        .collect();
    names.sort();
    let mut expected = vec!["开发", "文档", "数据", "设计", "效率"];
    expected.sort();
    assert_eq!(names, expected);
    assert_eq!(listing["skillCount"], 0);
    assert_eq!(listing["uncategorizedCount"], 0);

    add_skill(&fix.iso, "alpha-skill");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--category",
                "效率",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set");

    // 新增分类；重名拒绝且零写入。
    let output = confirm::write(|| run(&["library-category-add", "写作", "--json"], &fix.iso));
    let added = json_stdout(&output, "library-category-add");
    assert_eq!(added["status"], "added");
    assert_eq!(added["category"], "写作");

    let before = library_bytes(&fix.iso);
    for args in [
        vec!["library-category-add", "写作"],
        vec!["library-category-add", "开发"],
        vec!["library-category-rename", "写作", "开发"],
    ] {
        let output = run(&args, &fix.iso);
        assert!(
            !output.status.success(),
            "{args:?} 应被拒绝：{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(library_bytes(&fix.iso), before, "{args:?} 拒绝后不得写入");
    }

    // 重命名被 Skill 使用的预设：条目同步改名且仍锁定。
    let output = confirm::write(|| {
        run(
            &["library-category-rename", "效率", "生产力", "--json"],
            &fix.iso,
        )
    });
    let renamed = json_stdout(&output, "library-category-rename");
    assert_eq!(renamed["status"], "renamed");
    assert_eq!(renamed["from"], "效率");
    assert_eq!(renamed["to"], "生产力");
    assert_eq!(renamed["skills"], json!(["alpha-skill"]));
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show");
    let entry = show["categories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "生产力")
        .expect("条目应改名为生产力");
    assert_eq!(entry["locked"], true);
    assert_eq!(show["categoriesLocked"], true);

    // 未使用的预设直接删除（无需 --yes）。
    let output = confirm::write(|| run(&["library-category-delete", "设计", "--json"], &fix.iso));
    let deleted = json_stdout(&output, "library-category-delete 设计");
    assert_eq!(deleted["status"], "deleted");
    let output = run(&["library-categories", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-categories 删后");
    assert!(
        !listing["categories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|category| category["name"] == "设计"),
        "设计应已从清单移除"
    );

    // 删除使用中的分类（--yes）：Skill 仍在资源库，只是少了该分类。
    let output = confirm::write(|| {
        run(
            &["library-category-delete", "开发", "--yes", "--json"],
            &fix.iso,
        )
    });
    let deleted = json_stdout(&output, "library-category-delete 开发");
    assert_eq!(deleted["status"], "deleted");
    let output = run(&["library-list", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-list");
    assert_eq!(skill_names(&listing), ["alpha-skill"]);
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show 删后");
    let names: Vec<&str> = show["categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["生产力"]);
}

/// 迁移夹具：旧版 state.json 的 skillTags 把 pdf-tools 归入「文档」。
fn migration_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools");
    write_skill(&iso.join("home/.codex/skills/pdf-tools"), "pdf-tools");
    let codex_skills = iso.join("home/.codex/skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": codex_id,
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": { "pdf-tools": ["文档"] },
        "agentTags": { codex_id.clone(): ["工作"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    Fixture { iso, _temp: temp }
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

#[test]
fn s4_unlock_relock_and_none_cycle_plus_migrated_categories_locked() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set");

    // 解锁：分类保留，条目全部 locked:false。
    let output = confirm::write(|| {
        run(
            &["library-category-unlock", "alpha-skill", "--json"],
            &fix.iso,
        )
    });
    let unlocked = json_stdout(&output, "library-category-unlock");
    assert_eq!(unlocked["status"], "unlocked");
    assert_eq!(unlocked["categories"], json!(["开发"]));
    assert_eq!(unlocked["locked"], false);
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show 解锁后");
    assert_eq!(show["categoriesLocked"], false);
    assert_eq!(show["categories"][0]["name"], "开发");
    assert_eq!(show["categories"][0]["locked"], false);

    // 再次解锁：unchanged 且零写入。
    let before = library_bytes(&fix.iso);
    let output = run(
        &["library-category-unlock", "alpha-skill", "--json"],
        &fix.iso,
    );
    let again = json_stdout(&output, "library-category-unlock 二次");
    assert_eq!(again["status"], "unchanged");
    assert_eq!(library_bytes(&fix.iso), before, "unchanged 不得写入");

    // 重新设置：再次锁定。
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--json",
            ],
            &fix.iso,
        )
    });
    let set = json_stdout(&output, "library-category-set 重设");
    assert_eq!(set["status"], "updated");
    assert_eq!(set["locked"], true);
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    assert_eq!(json_stdout(&output, "show")["categoriesLocked"], true);

    // --none：清空为待分类且不锁定。
    let output = confirm::write(|| {
        run(
            &["library-category-set", "alpha-skill", "--none", "--json"],
            &fix.iso,
        )
    });
    let cleared = json_stdout(&output, "library-category-set --none");
    assert_eq!(cleared["status"], "updated");
    assert_eq!(cleared["categories"], json!([]));
    assert_eq!(cleared["locked"], false);
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "show --none 后");
    assert_eq!(show["categories"], json!([]));
    assert_eq!(show["categoriesLocked"], false);

    // 迁移产物：旧版 skillTags 分类带锁定。
    let mig = migration_fixture();
    migrate(&mig.iso);
    let output = run(&["library-show", "pdf-tools", "--json"], &mig.iso);
    let show = json_stdout(&output, "library-show pdf-tools");
    assert_eq!(show["categories"][0]["name"], "文档");
    assert_eq!(show["categories"][0]["locked"], true);
    assert_eq!(show["categoriesLocked"], true);
}

#[test]
fn s5_filters_and_error_cases() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    add_skill(&fix.iso, "beta-skill");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set");

    // --uncategorized 只列出无分类的 Skill。
    let output = run(&["library-list", "--uncategorized", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-list --uncategorized");
    assert_eq!(skill_names(&listing), ["beta-skill"]);
    let output = run(&["library-list", "--json"], &fix.iso);
    assert_eq!(
        skill_names(&json_stdout(&output, "library-list")),
        ["alpha-skill", "beta-skill"]
    );

    // 未知 --category：退出 1，错误列出可用分类。
    let output = run(
        &["library-list", "--category", "不存在", "--json"],
        &fix.iso,
    );
    assert!(!output.status.success(), "未知分类应退出 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("可用分类"), "应列出可用分类：{stderr}");
    assert!(stderr.contains("开发"), "可用分类应含开发：{stderr}");

    // 两个筛选同时使用：退出 1。
    let output = run(
        &[
            "library-list",
            "--category",
            "开发",
            "--uncategorized",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "两个筛选并用应退出 1");

    // set 未知分类 / 未知 Skill：退出 1 且零写入。
    let before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let output = run(
        &[
            "library-category-set",
            "alpha-skill",
            "--category",
            "不存在",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "未知分类 set 应退出 1");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("library-category-add"),
        "应提示先新增分类：{stderr}"
    );
    let output = run(
        &[
            "library-category-set",
            "ghost-skill",
            "--category",
            "开发",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "未知 Skill set 应退出 1");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        before,
        "拒绝后 data/library 不得有任何变化"
    );

    // 迁移前：新命令一律被拒绝并提示先完成迁移。
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools");
    let codex_skills = iso.join("home/.codex/skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": codex_id,
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    for args in [
        vec!["library-categories"],
        vec!["library-category-add", "新分类"],
        vec!["library-category-set", "pdf-tools", "--category", "开发"],
        vec!["library-category-unlock", "pdf-tools"],
        vec!["library-category-delete", "开发", "--yes"],
        vec!["library-category-rename", "开发", "新名"],
        vec!["library-list", "--category", "开发"],
    ] {
        let output = run(&args, &iso);
        assert!(!output.status.success(), "迁移前 {args:?} 应退出 1");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("请先完成迁移"),
            "迁移前 {args:?} 应提示先完成迁移：{stderr}"
        );
    }
}

/// 以真实程序启动 stdio MCP，依次调用并返回响应；关闭 stdin 后进程必须正常退出。
fn mcp_responses(iso: &Path, calls: &[(&str, Value)]) -> Vec<Value> {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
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
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-categories-test","version":"0"}}}),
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
        std::thread::sleep(Duration::from_millis(50));
    }
    responses
}

fn tool_text_json(response: &Value) -> Value {
    assert!(
        response["error"].is_null(),
        "MCP 不应返回 JSON-RPC 错误：{response}"
    );
    let result = &response["result"];
    assert_ne!(result["isError"], json!(true), "工具返回错误：{result}");
    serde_json::from_str(result["content"][0]["text"].as_str().expect("text"))
        .expect("工具 text 应为 JSON")
}

fn cli_json_value(iso: &Path, args: &[&str]) -> Value {
    json_stdout(&run(args, iso), "cli")
}

#[test]
fn s6_mcp_read_only_category_access() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    add_skill(&fix.iso, "beta-skill");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set");

    let responses = mcp_responses(
        &fix.iso,
        &[
            ("list_library_categories", json!({})),
            ("list_library_skills", json!({"category": "开发"})),
            ("list_library_skills", json!({"uncategorized": true})),
            ("get_library_skill", json!({"name": "alpha-skill"})),
            (
                "list_library_skills",
                json!({"category": "开发", "uncategorized": true}),
            ),
        ],
    );

    // tools/list 不含任何分类变更工具。
    let tools = responses[0]["result"]["tools"].as_array().expect("tools");
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"list_library_categories"),
        "应有只读分类工具"
    );
    for name in &names {
        assert!(
            !name.contains("category") || *name == "list_library_categories",
            "不得有分类变更工具：{name}"
        );
    }

    // list_library_categories 的 text 与 CLI --json 一致。
    let mcp_categories = tool_text_json(&responses[1]);
    let cli_categories = cli_json_value(&fix.iso, &["library-categories", "--json"]);
    assert_eq!(mcp_categories, cli_categories);

    // 筛选结果与 CLI 一致。
    let mcp_filtered = tool_text_json(&responses[2]);
    let cli_filtered = cli_json_value(&fix.iso, &["library-list", "--category", "开发", "--json"]);
    assert_eq!(mcp_filtered, cli_filtered);
    assert_eq!(skill_names(&mcp_filtered), ["alpha-skill"]);

    let mcp_uncat = tool_text_json(&responses[3]);
    let cli_uncat = cli_json_value(&fix.iso, &["library-list", "--uncategorized", "--json"]);
    assert_eq!(mcp_uncat, cli_uncat);
    assert_eq!(skill_names(&mcp_uncat), ["beta-skill"]);

    // get_library_skill 展示 categoriesLocked。
    let detail = tool_text_json(&responses[4]);
    assert_eq!(detail["categoriesLocked"], true);
    assert_eq!(detail["categories"][0]["name"], "开发");
    assert_eq!(detail["categories"][0]["locked"], true);

    // category 与 uncategorized 同传：-32602。
    let conflict = &responses[5];
    assert_eq!(
        conflict["error"]["code"], -32602,
        "同传应为参数错误：{conflict}"
    );
}

#[test]
fn s7_apply_category_suggestions_respects_locks() {
    let fix = fresh_fixture();
    for skill in ["skill-a", "skill-b", "skill-c"] {
        add_skill(&fix.iso, skill);
    }
    // A 手动锁定。
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "skill-a",
                "--category",
                "开发",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set skill-a");

    let locations = skill_sync_manager_lib::legacy_migration::LegacyLocations {
        data_dir: fix.iso.join("data"),
        hub_dir: fix.iso.join("hub"),
    };
    let suggestions = vec![
        skill_sync_manager_lib::library_categories::CategorySuggestion {
            skill: "skill-a".to_string(),
            categories: vec!["效率".to_string()],
        },
        skill_sync_manager_lib::library_categories::CategorySuggestion {
            skill: "skill-b".to_string(),
            categories: vec!["开发".to_string()],
        },
        skill_sync_manager_lib::library_categories::CategorySuggestion {
            skill: "skill-c".to_string(),
            categories: vec!["AI新分类".to_string()],
        },
    ];
    let outcome = skill_sync_manager_lib::library_categories::apply_category_suggestions(
        &locations,
        &suggestions,
    )
    .expect("apply_category_suggestions 应成功");
    assert_eq!(outcome.applied, ["skill-b"]);
    assert_eq!(outcome.skipped_locked, ["skill-a"]);
    assert_eq!(outcome.rejected.len(), 1);
    assert_eq!(outcome.rejected[0].skill, "skill-c");

    // CLI 复核：A 不变且仍锁定；B 带分类且 locked:false；C 不变；顶层清单无 AI新分类。
    let output = run(&["library-show", "skill-a", "--json"], &fix.iso);
    let show = json_stdout(&output, "show skill-a");
    assert_eq!(show["categories"][0]["name"], "开发");
    assert_eq!(show["categories"][0]["locked"], true);
    assert_eq!(show["categoriesLocked"], true);

    let output = run(&["library-show", "skill-b", "--json"], &fix.iso);
    let show = json_stdout(&output, "show skill-b");
    assert_eq!(show["categories"][0]["name"], "开发");
    assert_eq!(show["categories"][0]["locked"], false);
    assert_eq!(show["categoriesLocked"], false);

    let output = run(&["library-show", "skill-c", "--json"], &fix.iso);
    let show = json_stdout(&output, "show skill-c");
    assert_eq!(show["categories"], json!([]));

    let output = run(&["library-categories", "--json"], &fix.iso);
    let listing = json_stdout(&output, "library-categories");
    assert!(
        !listing["categories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|category| category["name"] == "AI新分类"),
        "AI 不得创建分类"
    );
    let library: Value = serde_json::from_str(
        &fs::read_to_string(fix.iso.join("data/library/library.json")).unwrap(),
    )
    .unwrap();
    assert!(
        !library["categories"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "AI新分类"),
        "顶层清单不得含 AI新分类"
    );

    // 全部跳过的调用零写入。
    let before = library_bytes(&fix.iso);
    let skipped = skill_sync_manager_lib::library_categories::apply_category_suggestions(
        &locations,
        &[
            skill_sync_manager_lib::library_categories::CategorySuggestion {
                skill: "skill-a".to_string(),
                categories: vec!["效率".to_string()],
            },
        ],
    )
    .expect("第二次调用应成功");
    assert_eq!(skipped.skipped_locked, ["skill-a"]);
    assert!(skipped.applied.is_empty());
    assert_eq!(library_bytes(&fix.iso), before, "全部跳过时不得写入");
}

/// AI 分类联网回来才写，这时不占维护锁；别处正在写（例如同步写回）时要等，不能互相覆盖。
#[test]
fn s7_suggestions_wait_for_another_writer() {
    use skill_sync_manager_lib::{
        change_gate,
        library_categories::{apply_category_suggestions, CategorySuggestion},
    };
    let fix = fresh_fixture();
    add_skill(&fix.iso, "skill-a");
    let locations = skill_sync_manager_lib::legacy_migration::LegacyLocations {
        data_dir: fix.iso.join("data"),
        hub_dir: fix.iso.join("hub"),
    };
    let (done, applied) = std::sync::mpsc::channel();
    change_gate::exclusive(&locations, || {
        let locations = locations.clone();
        std::thread::spawn(move || {
            let suggestion = CategorySuggestion {
                skill: "skill-a".to_string(),
                categories: vec!["开发".to_string()],
            };
            let outcome = apply_category_suggestions(&locations, &[suggestion]);
            done.send(outcome.unwrap().applied).unwrap();
        });
        let early = applied.recv_timeout(std::time::Duration::from_millis(300));
        assert!(early.is_err(), "别处占着维护锁时写入了分类");
        Ok(())
    })
    .unwrap();
    assert_eq!(applied.recv().unwrap(), ["skill-a"]);
}

#[test]
fn s8_delete_in_use_category_requires_confirmation_and_linked_harness_blocks() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    add_skill(&fix.iso, "beta-skill");
    for (skill, categories) in [
        ("alpha-skill", vec!["开发"]),
        ("beta-skill", vec!["开发", "效率"]),
    ] {
        let mut args = vec!["library-category-set", skill];
        for category in &categories {
            args.push("--category");
            args.push(category);
        }
        args.push("--json");
        json_stdout(
            &confirm::write(|| run(&args, &fix.iso)),
            "library-category-set",
        );
    }

    // 不带 --yes：confirmationRequired、退出 0、零写入，影响列明锁定与待分类去向。
    let before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let output = run(&["library-category-delete", "开发", "--json"], &fix.iso);
    assert!(
        output.status.success(),
        "confirmationRequired 应退出 0：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let outcome: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).unwrap();
    assert_eq!(outcome["status"], "confirmationRequired");
    assert_eq!(outcome["category"], "开发");
    let skills = outcome["impact"]["skills"]
        .as_array()
        .expect("impact.skills");
    let names: Vec<&str> = skills.iter().map(|s| s["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["alpha-skill", "beta-skill"]);
    for skill in skills {
        assert_eq!(skill["locked"], true);
    }
    assert_eq!(
        outcome["impact"]["becomesUncategorized"],
        json!(["alpha-skill"]),
        "beta 仍有效率，只有 alpha 变为待分类"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        before,
        "confirmationRequired 不得写入"
    );

    // 带 --yes：删除成功；Skill 保留，分类按预期移除。
    let output = confirm::write(|| {
        run(
            &["library-category-delete", "开发", "--yes", "--json"],
            &fix.iso,
        )
    });
    let outcome = json_stdout(&output, "library-category-delete --yes");
    assert_eq!(outcome["status"], "deleted");
    let output = run(&["library-list", "--json"], &fix.iso);
    assert_eq!(
        skill_names(&json_stdout(&output, "library-list")),
        ["alpha-skill", "beta-skill"],
        "删除分类不得删除 Skill"
    );
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    assert_eq!(json_stdout(&output, "show alpha")["categories"], json!([]));
    let output = run(&["library-show", "beta-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "show beta");
    assert_eq!(show["categories"][0]["name"], "效率");
    assert_eq!(show["categories"][0]["locked"], true);

    // Harness 关联：未被 Skill 使用但有关联分类的删除同样需要确认。
    let harness_tags = json!({
        "formatVersion": 1,
        "harnessTags": [{
            "harness": "codex",
            "tags": [],
            "localOnly": true,
            "linkedCategories": ["设计"],
        }],
    });
    fs::write(
        fix.iso.join("data/harness-tags.json"),
        serde_json::to_vec_pretty(&harness_tags).unwrap(),
    )
    .unwrap();
    let harness_before = fs::read(fix.iso.join("data/harness-tags.json")).unwrap();
    let before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let output = run(&["library-category-delete", "设计", "--json"], &fix.iso);
    assert!(output.status.success(), "关联确认场景应退出 0");
    let outcome: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).unwrap();
    assert_eq!(outcome["status"], "confirmationRequired");
    assert_eq!(
        outcome["impact"]["linkedHarnesses"],
        json!(["codex"]),
        "影响应列出关联 Harness"
    );
    assert_eq!(outcome["impact"]["skills"], json!([]));
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        before,
        "关联确认场景不得写入"
    );

    // --yes 删除后 harness-tags.json 保持原样（关联语义归 #22）。
    let output = confirm::write(|| {
        run(
            &["library-category-delete", "设计", "--yes", "--json"],
            &fix.iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "delete 设计 --yes")["status"],
        "deleted"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/harness-tags.json")).unwrap(),
        harness_before,
        "删除分类不得改动 harness-tags.json"
    );
}

fn sorted_category_names(listing: &Value) -> Vec<&str> {
    listing["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|category| category["name"].as_str().unwrap())
        .collect()
}

#[test]
fn s9_rename_and_delete_apply_to_unmaterialized_presets() {
    // 夹具 A：从未写过分类（预设未物化），重命名预设必须生效。
    let fix_a = fresh_fixture();
    let output = confirm::write(|| {
        run(
            &["library-category-rename", "效率", "生产力", "--json"],
            &fix_a.iso,
        )
    });
    let renamed = json_stdout(&output, "library-category-rename 未物化");
    assert_eq!(renamed["status"], "renamed");
    let output = run(&["library-categories", "--json"], &fix_a.iso);
    let listing = json_stdout(&output, "library-categories A");
    // Rust String 排序按 UTF-8 字节：开(5F00) < 数(6570) < 文(6587) < 生(751F) < 设(8BBE)。
    assert_eq!(
        sorted_category_names(&listing),
        ["开发", "数据", "文档", "生产力", "设计"],
        "重命名后「效率」不得复活、「生产力」必须在清单中"
    );

    // 夹具 B：从未写过分类，删除未使用的预设必须生效。
    let fix_b = fresh_fixture();
    let output = confirm::write(|| run(&["library-category-delete", "设计", "--json"], &fix_b.iso));
    let deleted = json_stdout(&output, "library-category-delete 未物化");
    assert_eq!(deleted["status"], "deleted");
    let output = run(&["library-categories", "--json"], &fix_b.iso);
    let listing = json_stdout(&output, "library-categories B");
    assert_eq!(
        sorted_category_names(&listing),
        ["开发", "效率", "数据", "文档"],
        "删除后「设计」不得复活"
    );
}

#[test]
fn s10_empty_suggestion_categories_rejected_and_noop_rename_unchanged() {
    let fix = fresh_fixture();
    add_skill(&fix.iso, "alpha-skill");
    // 手动设置后解锁：Skill 带分类但未锁定。
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "alpha-skill",
                "--category",
                "开发",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-set");
    let output = confirm::write(|| {
        run(
            &["library-category-unlock", "alpha-skill", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-category-unlock");

    let locations = skill_sync_manager_lib::legacy_migration::LegacyLocations {
        data_dir: fix.iso.join("data"),
        hub_dir: fix.iso.join("hub"),
    };
    let outcome = skill_sync_manager_lib::library_categories::apply_category_suggestions(
        &locations,
        &[
            skill_sync_manager_lib::library_categories::CategorySuggestion {
                skill: "alpha-skill".to_string(),
                categories: vec![],
            },
        ],
    )
    .expect("调用应成功");
    assert!(outcome.applied.is_empty(), "空分类建议不得应用");
    assert!(outcome.skipped_locked.is_empty());
    assert_eq!(outcome.rejected.len(), 1);
    assert_eq!(outcome.rejected[0].skill, "alpha-skill");
    assert!(
        outcome.rejected[0].reason.contains("建议的分类为空"),
        "拒绝原因应说明建议的分类为空：{}",
        outcome.rejected[0].reason
    );
    let output = run(&["library-show", "alpha-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show");
    assert_eq!(show["categories"][0]["name"], "开发", "分类不得被清空");

    // 重命名为相同写法：no-op 应报告 unchanged 且零写入。
    let before = library_bytes(&fix.iso);
    let output = run(
        &["library-category-rename", "开发", "开发", "--json"],
        &fix.iso,
    );
    let noop = json_stdout(&output, "library-category-rename no-op");
    assert_eq!(noop["status"], "unchanged");
    assert_eq!(library_bytes(&fix.iso), before, "no-op 重命名不得写入");
}
