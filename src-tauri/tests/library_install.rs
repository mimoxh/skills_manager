//! 工单 16：变体匹配与本机独立安装。
//!
//! 只通过真实程序调用；真实 Harness 只经产品的隔离命令启动。

#[path = "support/harness_program.rs"]
mod harness_program;
use harness_program::{find_on_path, on_path};

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/revision_guard.rs"]
mod revision_guard;

use revision_guard::allow_tampering;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

fn token(prefix: &str) -> String {
    format!(
        "{}-{}",
        prefix,
        &uuid::Uuid::new_v4().simple().to_string()[..12]
    )
}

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

/// 远端对象与其 ZIP 内容的明文视图，用于确认本机记录绝不随同步传播。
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

fn copy_dir_recursive(source: &Path, destination: &Path) {
    fs::create_dir_all(destination).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let path = entry.unwrap().path();
        let target = destination.join(path.file_name().unwrap());
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.file_type().is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(&path).unwrap(), &target).unwrap();
        } else if meta.is_dir() {
            copy_dir_recursive(&path, &target);
        } else {
            fs::copy(&path, &target).unwrap();
        }
    }
}

fn empty_isolation() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    (temp, iso)
}

fn write_hub_skill(iso: &Path, dir_name: &str, skill_md: &str, extra: &[(&str, &str)]) {
    let dir = iso.join("hub").join(dir_name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("SKILL.md"), skill_md).unwrap();
    for (rel, content) in extra {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn run(args: &[&str], iso: &Path) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.entry_output().expect("启动程序失败")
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
        .unwrap_or_else(|e| panic!("{label} stdout 应为 JSON：{e}"))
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
    // codex 0.180 起要求 CODEX_HOME 目录已存在，否则直接报错退出。
    fs::create_dir_all(iso.join("home/.codex")).unwrap();

    write_hub_skill(
        &iso,
        "pdf-tools",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n",
        &[("scripts/run.txt", "run-script-bytes\n")],
    );

    let codex_skills = iso.join("home/.codex/skills");
    let claude_skills = iso.join("home/.claude/skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let claude_id = format!("claudeCode:{}", claude_skills.display());
    let state = json!({
        "agents": [
            {
                "id": codex_id,
                "name": "Codex",
                "type": "codex",
                "skillsPath": codex_skills.to_string_lossy(),
            },
            {
                "id": claude_id,
                "name": "Claude Code",
                "type": "claudeCode",
                "skillsPath": claude_skills.to_string_lossy(),
            }
        ],
        "skillTags": { "pdf-tools": ["文档"] },
        "syncConfig": {
            "enabled": true,
            "endpoint": format!("local://{}", iso.join("remote").display()),
            "bucket": "",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 5,
            "encrypt": false,
        },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    Fixture { iso, _temp: temp }
}

fn migrate(iso: &Path) {
    let preview_output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let confirm_output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            iso,
        )
    });
    let confirm = json_stdout(&confirm_output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn general_revision(iso: &Path, skill: &str) -> String {
    let output = run(&["library-show", skill, "--json"], iso);
    let show = json_stdout(&output, "library-show");
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .next()
        .expect("general 修订")["revision"]
        .as_str()
        .expect("revision")
        .to_string()
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

/// 只检查 PATH 项中是否存在这个文件，绝不执行它。
struct Captured {
    stdout: String,
    stderr: String,
    timed_out: bool,
}

fn capture(mut command: Command, timeout: Duration) -> Captured {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().expect("启动隔离 Harness 失败");
    let mut stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let stdout_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        bytes
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let mut timed_out = false;
    loop {
        if child.try_wait().expect("检查 Harness 进程失败").is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let stdout = stdout_reader.join().unwrap_or_default();
    let stderr = stderr_reader.join().unwrap_or_default();
    Captured {
        stdout: String::from_utf8_lossy(&stdout).to_string(),
        stderr: String::from_utf8_lossy(&stderr).to_string(),
        timed_out,
    }
}

fn assert_codex_output_references_install(stdout: &str, skills_root: &Path) {
    assert!(
        stdout.contains("<skills_instructions>"),
        "Codex stdout 应含 <skills_instructions>：{stdout}"
    );
    let items: Value = serde_json::from_str(stdout).expect("Codex stdout 应为 JSON 数组");
    let text = items
        .as_array()
        .expect("Codex stdout 应为数组")
        .iter()
        .find_map(|item| {
            item.get("content")?.as_array()?.iter().find_map(|content| {
                let text = content.get("text")?.as_str()?;
                text.contains("<skills_instructions>").then_some(text)
            })
        })
        .expect("Codex 输出应含 skills_instructions 文本");
    let mut roots = BTreeMap::new();
    let mut referenced = false;
    let expected_root = fs::canonicalize(skills_root).expect("canonical skills root");
    for line in text.lines().map(str::trim) {
        if line.starts_with("- `r") && line.contains("` = `") {
            let root = line
                .strip_prefix("- `")
                .and_then(|rest| rest.split('`').next())
                .expect("root id");
            let path = line.rsplit('`').nth(1).expect("root path");
            roots.insert(root.to_string(), path.to_string());
            continue;
        }
        let Some((_, file_part)) = line
            .strip_prefix("- ")
            .and_then(|rest| rest.split_once(": (file: "))
        else {
            continue;
        };
        let Some(file) = file_part.strip_suffix(')') else {
            continue;
        };
        let Some((root, relative)) = file.split_once('/') else {
            continue;
        };
        let same_root = roots
            .get(root)
            .and_then(|path| fs::canonicalize(path).ok())
            .is_some_and(|actual| actual == expected_root);
        if same_root && relative == "pdf-tools/SKILL.md" {
            referenced = true;
        }
    }
    #[cfg(windows)]
    {
        // Codex 0.180 在 Windows 上把共享 ~/.agents/skills 解析成当前 Windows 用户的真实目录
        // （不认 HOME/USERPROFILE，也没有可覆写该根的环境变量或配置）；CODEX_HOME 仍可隔离。
        // 因此在 Windows 上保留隔离安装、CODEX_HOME 隔离与 prompt-input 正常返回的断言，
        // 仅当共享根落到隔离目录之外时跳过该根引用断言并明确标注，绝不碰真实用户目录。
        let installed = skills_root.join("pdf-tools");
        let metadata =
            fs::symlink_metadata(&installed).expect("隔离 home/.agents/skills/pdf-tools 应存在");
        assert!(
            metadata.file_type().is_symlink(),
            "隔离 home/.agents/skills/pdf-tools 应为链接安装：{installed:?}"
        );
        let skill_md = installed.join("SKILL.md");
        assert!(
            skill_md.is_file(),
            "隔离 home/.agents/skills/pdf-tools/SKILL.md 应真实存在：{skill_md:?}"
        );
        let iso_home = expected_root
            .parent()
            .and_then(Path::parent)
            .expect("隔离用户目录");
        let codex_home = fs::canonicalize(iso_home.join(".codex")).expect("隔离 .codex 目录");
        let codex_home_isolated = roots.values().any(|path| {
            fs::canonicalize(path)
                .ok()
                .is_some_and(|actual| actual.starts_with(&codex_home))
        });
        assert!(
            codex_home_isolated,
            "Codex 的 CODEX_HOME 应指向隔离目录 {}：{roots:?}",
            codex_home.display()
        );
        if !referenced {
            let escaped: Vec<&str> = roots
                .values()
                .map(String::as_str)
                .filter(|path| {
                    !fs::canonicalize(path)
                        .ok()
                        .is_some_and(|actual| actual.starts_with(iso_home))
                })
                .collect();
            assert!(
                !escaped.is_empty(),
                "Codex 输出应引用隔离 .codex/skills 下的 pdf-tools/SKILL.md：{text}"
            );
            eprintln!(
                "跳过 Codex 共享技能根引用断言：Windows 上 Codex 0.180 把 ~/.agents/skills 解析到隔离目录之外 {escaped:?}（HOME/USERPROFILE 无法覆写）；已断言隔离安装链接、SKILL.md 真实存在且 CODEX_HOME 已隔离"
            );
            return;
        }
    }
    assert!(
        referenced,
        "Codex 输出应引用隔离 .codex/skills 下的 pdf-tools/SKILL.md：{text}"
    );
}

fn claude_init_line(line: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(line).ok()?;
    (value.get("type").and_then(Value::as_str) == Some("system")
        && value.get("subtype").and_then(Value::as_str) == Some("init"))
    .then_some(value)
}

fn capture_claude_init(mut command: Command, timeout: Duration) -> (Option<Value>, bool, String) {
    command.stdin(Stdio::null());
    command.stdout(Stdio::piped());
    command.stderr(Stdio::piped());
    let mut child = command.spawn().expect("启动隔离 Claude Code 失败");
    let stdout = child.stdout.take().expect("stdout pipe");
    let mut stderr = child.stderr.take().expect("stderr pipe");
    let (sender, receiver) = mpsc::channel();
    let stdout_reader = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        bytes
    });
    let started = Instant::now();
    let mut init = None;
    let mut timed_out = false;
    loop {
        while let Ok(line) = receiver.try_recv() {
            if let Some(value) = claude_init_line(&line) {
                init = Some(value);
                break;
            }
        }
        if init.is_some() {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        if child.try_wait().expect("检查 Claude 进程失败").is_some() {
            break;
        }
        if started.elapsed() >= timeout {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let _ = stdout_reader.join();
    while init.is_none() {
        match receiver.try_recv() {
            Ok(line) => init = claude_init_line(&line),
            Err(_) => break,
        }
    }
    let stderr = stderr_reader.join().unwrap_or_default();
    (
        init,
        timed_out,
        String::from_utf8_lossy(&stderr).to_string(),
    )
}

#[test]
fn codex_gets_general_and_claude_code_gets_dedicated_variant() {
    let fix = fixture();
    migrate(&fix.iso);
    if !on_path("codex") || !on_path("claude") {
        eprintln!("T4 未验证：本机没有 codex/claude");
        return;
    }

    let general = general_revision(&fix.iso, "pdf-tools");
    let verify_output = confirm::write(|| {
        run(
            &["library-verify", &general, "--target", "codex", "--json"],
            &fix.iso,
        )
    });
    let verified = json_stdout(&verify_output, "library-verify codex");
    assert_eq!(verified["status"], "passed");

    let create_output =
        confirm::write(|| run(&["draft-create", "--from", &general, "--json"], &fix.iso));
    let created = json_stdout(&create_output, "draft-create");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let marker = token("CC-VARIANT");
    let skill_md_path = draft_path.join("SKILL.md");
    let mut skill_md = fs::read_to_string(&skill_md_path).unwrap();
    skill_md.push_str(&format!("\n{marker}\n"));
    fs::write(&skill_md_path, skill_md).unwrap();

    let draft_verify_output = confirm::write(|| {
        run(
            &[
                "draft-verify",
                &draft_id,
                "--target",
                "claudeCode",
                "--json",
            ],
            &fix.iso,
        )
    });
    let draft_verified = json_stdout(&draft_verify_output, "draft-verify claudeCode");
    assert_eq!(draft_verified["status"], "passed");

    let promote_args = vec![
        "draft-promote".to_string(),
        draft_id,
        "--variant".to_string(),
        "claude-code".to_string(),
        "--target".to_string(),
        "claudeCode".to_string(),
        "--json".to_string(),
    ];
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote claude-code");
    assert_eq!(promoted["status"], "added");
    let dedicated_revision = promoted["revision"]
        .as_str()
        .expect("dedicated revision")
        .to_string();
    assert_ne!(dedicated_revision, general);

    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let plan_args = vec![
        "library-install".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "codex".to_string(),
        "--target".to_string(),
        "claudeCode".to_string(),
        "--json".to_string(),
    ];
    let plan_output = run_owned(&plan_args, &fix.iso);
    let plan = json_stdout(&plan_output, "library-install plan");
    assert_eq!(plan["skill"], "pdf-tools");
    assert_eq!(plan["executed"], false);
    let items = plan["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    let codex_item = items
        .iter()
        .find(|item| item["target"] == "codex")
        .expect("codex item");
    assert_eq!(codex_item["status"], "ready");
    assert_eq!(codex_item["variant"], "general");
    assert_eq!(codex_item["selection"], "auto");
    assert_eq!(codex_item["mode"], "follow");
    assert_eq!(codex_item["revision"], json!(general));
    let claude_item = items
        .iter()
        .find(|item| item["target"] == "claudeCode")
        .expect("claudeCode item");
    assert_eq!(claude_item["status"], "ready");
    assert_eq!(claude_item["variant"], "claude-code");
    assert_eq!(claude_item["selection"], "auto");
    assert_eq!(claude_item["mode"], "follow");
    assert_eq!(claude_item["revision"], json!(dedicated_revision));

    assert!(
        !fix.iso.join("data/library-installs.json").exists(),
        "计划不得写安装记录"
    );
    assert!(
        !fix.iso.join("home/.agents/skills/pdf-tools").exists(),
        "计划不得写 Codex 技能目录"
    );
    assert!(
        !fix.iso.join("home/.claude/skills/pdf-tools").exists(),
        "计划不得写 Claude Code 技能目录"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "计划不得改资源库"
    );

    let execute_output = run_install_confirmed(&plan_args, &fix.iso);
    let executed = json_stdout(&execute_output, "library-install execute");
    assert_eq!(executed["executed"], true);
    let items = executed["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    assert!(
        items.iter().all(|item| item["status"] == "installed"),
        "两个目标都应安装：{executed}"
    );

    let general_hex = revision_hex(&general);
    let dedicated_hex = revision_hex(&dedicated_revision);
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.agents/skills/pdf-tools"), &[]),
        full_snapshot(
            &fix.iso
                .join("data/library/revisions")
                .join(general_hex)
                .join("content"),
            &[]
        ),
        "Codex 应安装通用修订的逐字节副本"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.claude/skills/pdf-tools"), &[]),
        full_snapshot(
            &fix.iso
                .join("data/library/revisions")
                .join(dedicated_hex)
                .join("content"),
            &[]
        ),
        "Claude Code 应安装专用修订的逐字节副本"
    );
    let claude_skill = fs::read_to_string(fix.iso.join("home/.claude/skills/pdf-tools/SKILL.md"))
        .expect("Claude 已安装 SKILL.md");
    assert!(claude_skill.contains(&marker), "专用副本应含 marker");
    let codex_skill = fs::read_to_string(fix.iso.join("home/.agents/skills/pdf-tools/SKILL.md"))
        .expect("Codex 已安装 SKILL.md");
    assert!(!codex_skill.contains(&marker), "通用副本不应含 marker");

    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&list_output, "library-installs");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 2);
    for record in installs {
        let target = record["target"].as_str().expect("target");
        let expected_revision = if target == "shared" {
            &general
        } else {
            &dedicated_revision
        };
        assert_eq!(record["skill"], "pdf-tools");
        assert_eq!(record["revision"], json!(expected_revision));
        assert_eq!(record["fingerprint"], json!(expected_revision));
        assert_eq!(record["mode"], "follow");
        let method = record["method"].as_str().expect("method");
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        assert_eq!(method, "link", "macOS/Linux 必须优先链接分发");
        #[cfg(windows)]
        assert!(
            matches!(method, "link" | "junction" | "copy"),
            "Windows 只允许 link/junction/copy：{method}"
        );
        let path = PathBuf::from(record["path"].as_str().expect("path"));
        let revision_content = fix
            .iso
            .join("data/library/revisions")
            .join(revision_hex(expected_revision))
            .join("content");
        let path_metadata = fs::symlink_metadata(&path).expect("安装路径 metadata");
        match method {
            "link" => {
                assert!(
                    path_metadata.file_type().is_symlink(),
                    "link 记录的安装路径应是符号链接"
                );
                assert_eq!(
                    fs::canonicalize(&path).expect("canonical 安装路径"),
                    fs::canonicalize(&revision_content).expect("canonical 修订内容"),
                    "link 应指向该修订 content 目录"
                );
            }
            "junction" => {
                assert!(
                    path_metadata.file_type().is_symlink(),
                    "junction 记录在 Windows 上应表现为链接"
                );
                let link_target = fs::read_link(&path).expect("junction read_link");
                assert_eq!(
                    fs::canonicalize(path.parent().expect("安装路径父目录").join(link_target))
                        .expect("canonical junction 目标"),
                    fs::canonicalize(&revision_content).expect("canonical 修订内容"),
                    "junction 应指向该修订 content 目录"
                );
            }
            "copy" => {
                assert!(
                    !path_metadata.file_type().is_symlink() && path_metadata.is_dir(),
                    "copy 记录的安装路径应是普通目录"
                );
            }
            other => panic!("未知分发方式：{other}"),
        }
        let expected_path = if target == "shared" {
            fix.iso.join("home/.agents/skills/pdf-tools")
        } else {
            fix.iso.join("home/.claude/skills/pdf-tools")
        };
        assert_eq!(path, expected_path);
        let expected_variant = if target == "shared" {
            "general"
        } else {
            "claude-code"
        };
        assert_eq!(record["variant"], expected_variant);
    }

    fs::create_dir_all(fix.iso.join("work")).unwrap();

    let codex_binary = find_on_path("codex").expect("codex binary");
    let codex_command = skill_sync_manager_lib::variant_verification::isolated_command(
        &codex_binary,
        &["debug", "prompt-input"],
        &fix.iso,
    )
    .expect("构造 Codex 隔离命令");
    let codex_capture = capture(codex_command, Duration::from_secs(90));
    assert!(
        !codex_capture.timed_out,
        "Codex 加载超时：{}",
        codex_capture.stderr
    );
    assert_codex_output_references_install(
        &codex_capture.stdout,
        &fix.iso.join("home/.agents/skills"),
    );

    let claude_binary = find_on_path("claude").expect("claude binary");
    let claude_args = [
        "-p",
        "--output-format",
        "stream-json",
        "--verbose",
        "--tools",
        "",
        "--strict-mcp-config",
        "--no-session-persistence",
        "noop",
    ];
    let claude_command = skill_sync_manager_lib::variant_verification::isolated_command(
        &claude_binary,
        &claude_args,
        &fix.iso,
    )
    .expect("构造 Claude Code 隔离命令");
    let (init, timed_out, stderr) = capture_claude_init(claude_command, Duration::from_secs(90));
    assert!(!timed_out, "Claude Code 加载超时：{stderr}");
    let init = init.expect("Claude Code 应输出 system init");
    let skills = init["skills"].as_array().expect("init.skills");
    assert!(
        skills
            .iter()
            .any(|skill| skill.as_str() == Some("pdf-tools")),
        "Claude Code init.skills 应含 pdf-tools：{init}"
    );
}

fn write_skill(root: &Path, skill_md: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("SKILL.md"), skill_md).unwrap();
}

fn qoder_trae_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    write_hub_skill(
        &iso,
        "pdf-tools",
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n",
        &[("scripts/run.txt", "run-script-bytes\n")],
    );

    let qoder_skills = iso.join("home/.qoder/skills");
    let trae_skills = iso.join("home/.trae/skills");
    let qoder_id = format!("qoder:{}", qoder_skills.display());
    let trae_id = format!("trae:{}", trae_skills.display());
    let state = json!({
        "agents": [
            {
                "id": qoder_id,
                "name": "Qoder",
                "type": "qoder",
                "skillsPath": qoder_skills.to_string_lossy(),
            },
            {
                "id": trae_id,
                "name": "Trae",
                "type": "trae",
                "skillsPath": trae_skills.to_string_lossy(),
            }
        ],
        "skillTags": { "pdf-tools": ["文档"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    Fixture { iso, _temp: temp }
}

fn promote_edited_draft(
    iso: &Path,
    from_revision: &str,
    variant: &str,
    target: &str,
    marker_prefix: &str,
) -> (String, String) {
    let create_output = run(&["draft-create", "--from", from_revision, "--json"], iso);
    let created = json_stdout(&create_output, "draft-create variant");
    let draft_id = created["id"].as_str().expect("draft id").to_string();
    let draft_path = PathBuf::from(created["path"].as_str().expect("draft path"));
    let marker = token(marker_prefix);
    let skill_md_path = draft_path.join("SKILL.md");
    let mut skill_md = fs::read_to_string(&skill_md_path).unwrap();
    skill_md.push_str(&format!("\n{marker}\n"));
    fs::write(&skill_md_path, skill_md).unwrap();

    let verify_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        target.to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = run_owned(&verify_args, iso);
    let verified = json_stdout(&verify_output, "draft-verify manual passed");
    assert_eq!(verified["status"], "passed");

    let promote_args = vec![
        "draft-promote".to_string(),
        draft_id,
        "--variant".to_string(),
        variant.to_string(),
        "--target".to_string(),
        target.to_string(),
        "--json".to_string(),
    ];
    let promote_output = confirm::write(|| run_owned(&promote_args, iso));
    let promoted = json_stdout(&promote_output, "draft-promote variant");
    assert_eq!(promoted["status"], "added");
    let revision = promoted["revision"]
        .as_str()
        .expect("promoted revision")
        .to_string();
    (revision, marker)
}

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 MCP 失败");
        let stdin = child.stdin.take().expect("MCP stdin");
        let stdout = BufReader::new(child.stdout.take().expect("MCP stdout"));
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        session.call(json!({
            "jsonrpc":"2.0",
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-install-test","version":"0"}}
        }));
        session
    }

    fn call(&mut self, mut request: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        request["jsonrpc"] = json!("2.0");
        request["id"] = json!(id);
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.call(json!({
            "method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }))
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn mcp_result_json(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 文本结果");
    serde_json::from_str(text).expect("MCP 文本应为 JSON")
}

fn revision_content_snapshot(iso: &Path, revision: &str) -> BTreeMap<String, SnapEntry> {
    full_snapshot(
        &iso.join("data/library/revisions")
            .join(revision_hex(revision))
            .join("content"),
        &[],
    )
}

fn install_args(skill: &str, targets: &[&str], _yes: bool) -> Vec<String> {
    let mut args = vec!["library-install".to_string(), skill.to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    args
}

/// 执行意图统一走预览加编号确认：先取 previewId，再用同一组参数确认。
fn run_install_confirmed(args: &[String], iso: &Path) -> Output {
    let preview_output = run_owned(args, iso);
    let preview = json_stdout(&preview_output, "library-install preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install 预览应含 previewId")
        .to_string();
    let mut confirmed = args.to_vec();
    let json_position = confirmed
        .iter()
        .position(|arg| arg == "--json")
        .expect("安装参数应含 --json");
    confirmed.insert(json_position, "--preview-id".to_string());
    confirmed.insert(json_position + 1, preview_id);
    confirm::write(|| run_owned(&confirmed, iso))
}

#[test]
fn multiple_dedicated_variants_for_one_harness_require_a_choice() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);
    let general = general_revision(&fix.iso, "pdf-tools");
    let (_qoder_a_revision, _qoder_a_marker) =
        promote_edited_draft(&fix.iso, &general, "qoder-a", "qoder", "CURSOR-A");
    let (qoder_b_revision, qoder_b_marker) =
        promote_edited_draft(&fix.iso, &general, "qoder-b", "qoder", "CURSOR-B");

    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let output = run_install_confirmed(&install_args("pdf-tools", &["qoder"], true), &fix.iso);
    let plan = json_stdout(&output, "library-install needsChoice");
    let items = plan["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    let item = &items[0];
    assert_eq!(item["status"], "needsChoice");
    assert_eq!(item["candidates"], json!(["qoder-a", "qoder-b"]));
    let reason = item["reason"].as_str().expect("needsChoice reason");
    assert!(
        reason.contains("--variant qoder="),
        "reason 应提示选择变体：{reason}"
    );
    assert!(
        !fix.iso.join("data/library-installs.json").exists(),
        "needsChoice 不得写安装记录"
    );
    assert!(
        !fix.iso.join("home/.qoder/skills/pdf-tools").exists(),
        "needsChoice 不得写 Qoder 技能目录"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "needsChoice 不得改资源库"
    );

    let mut args = install_args("pdf-tools", &["qoder"], true);
    args.insert(args.len() - 1, "--variant".to_string());
    args.insert(args.len() - 1, "qoder=qoder-b".to_string());
    let output = run_install_confirmed(&args, &fix.iso);
    let installed = json_stdout(&output, "library-install chosen qoder-b");
    let item = &installed["items"][0];
    assert_eq!(item["status"], "installed");
    assert_eq!(item["variant"], "qoder-b");
    assert_eq!(item["selection"], "chosen");
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.qoder/skills/pdf-tools"), &[]),
        revision_content_snapshot(&fix.iso, &qoder_b_revision),
        "安装内容应等于 qoder-b 修订"
    );
    let skill_md = fs::read_to_string(fix.iso.join("home/.qoder/skills/pdf-tools/SKILL.md"))
        .expect("installed SKILL.md");
    assert!(skill_md.contains(&qoder_b_marker));
}

#[test]
fn harness_without_matching_variant_is_skipped_with_reason() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);

    let external = fix.iso.join("inbox/ext-tool");
    write_skill(
        &external,
        "---\nname: ext-tool\ndescription: 外部工具\nversion: \"0.1.0\"\n---\n\n外部正文。\n",
    );
    let source = external.to_string_lossy().to_string();
    let import_output = run(&["draft-import", &source, "--json"], &fix.iso);
    let imported = json_stdout(&import_output, "draft-import ext-tool");
    let draft_id = imported["id"].as_str().expect("draft id").to_string();

    let verify_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        "trae".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = run_owned(&verify_args, &fix.iso);
    let verified = json_stdout(&verify_output, "draft-verify trae manual passed");
    assert_eq!(verified["status"], "passed");

    let promote_args = vec![
        "draft-promote".to_string(),
        draft_id,
        "--variant".to_string(),
        "trae-only".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let promote_output = confirm::write(|| run_owned(&promote_args, &fix.iso));
    let promoted = json_stdout(&promote_output, "draft-promote trae-only");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["variant"], "trae-only");
    let skill = promoted["skill"].as_str().expect("skill").to_string();
    assert_eq!(skill, "ext-tool");

    let output = run_install_confirmed(&install_args(&skill, &["qoder", "trae"], true), &fix.iso);
    let result = json_stdout(&output, "library-install noMatch plus install");
    let items = result["items"].as_array().expect("items");
    assert_eq!(items.len(), 2);
    let qoder = items
        .iter()
        .find(|item| item["target"] == "qoder")
        .expect("qoder item");
    assert_eq!(qoder["status"], "noMatch");
    let reason = qoder["reason"].as_str().expect("noMatch reason");
    assert!(
        reason.contains("没有面向 Qoder 的专用变体，也没有通用变体"),
        "noMatch reason 不符合：{reason}"
    );
    let trae = items
        .iter()
        .find(|item| item["target"] == "trae")
        .expect("trae item");
    assert_eq!(trae["status"], "installed");
    assert_eq!(trae["variant"], "trae-only");

    assert!(
        !fix.iso.join("home/.qoder/skills").exists(),
        "无匹配目标不得创建 Qoder skills 目录"
    );
    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&list_output, "library-installs noMatch");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0]["target"], "trae");
    assert_eq!(installs[0]["variant"], "trae-only");
}

fn import_trae_only_skill(iso: &Path) -> (String, String) {
    let external = iso.join("inbox/ext-tool");
    write_skill(
        &external,
        "---\nname: ext-tool\ndescription: 外部工具\nversion: \"0.1.0\"\n---\n\n外部正文。\n",
    );
    let source = external.to_string_lossy().to_string();
    let import_output = run(&["draft-import", &source, "--json"], iso);
    let imported = json_stdout(&import_output, "draft-import ext-tool");
    let draft_id = imported["id"].as_str().expect("draft id").to_string();
    let verify_args = vec![
        "draft-verify".to_string(),
        draft_id.clone(),
        "--target".to_string(),
        "trae".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = run_owned(&verify_args, iso);
    assert_eq!(
        json_stdout(&verify_output, "draft-verify trae")["status"],
        "passed"
    );
    let promote_args = vec![
        "draft-promote".to_string(),
        draft_id,
        "--variant".to_string(),
        "trae-only".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--json".to_string(),
    ];
    let promote_output = confirm::write(|| run_owned(&promote_args, iso));
    let promoted = json_stdout(&promote_output, "draft-promote trae-only");
    assert_eq!(promoted["status"], "added");
    (
        promoted["skill"].as_str().expect("skill").to_string(),
        promoted["revision"].as_str().expect("revision").to_string(),
    )
}

#[test]
fn trial_variant_for_unmatched_harness_requires_verification_first() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);
    let (skill, revision) = import_trae_only_skill(&fix.iso);

    let mut args = install_args(&skill, &["qoder"], true);
    args.insert(args.len() - 1, "--variant".to_string());
    args.insert(args.len() - 1, "qoder=trae-only".to_string());
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let output = run_install_confirmed(&args, &fix.iso);
    let blocked = json_stdout(&output, "library-install trial blocked");
    let item = &blocked["items"][0];
    assert_eq!(item["status"], "blocked");
    assert_eq!(item["selection"], "trial");
    let reason = item["reason"].as_str().expect("trial blocked reason");
    assert!(
        reason.contains("试用前必须先对 Qoder 验证通过"),
        "trial reason 不符合：{reason}"
    );
    assert!(
        reason.contains("library-verify"),
        "reason 应含命令：{reason}"
    );
    assert!(
        !fix.iso.join("data/library-installs.json").exists(),
        "blocked 不得写安装记录"
    );
    assert!(
        !fix.iso.join("home/.qoder/skills/ext-tool").exists(),
        "blocked 不得写 Qoder 技能目录"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "blocked 不得改资源库"
    );

    let verify_output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                "qoder",
                "--manual",
                "passed",
                "--json",
            ],
            &fix.iso,
        )
    });
    let verified = json_stdout(&verify_output, "library-verify qoder manual passed");
    assert_eq!(verified["status"], "passed");

    let output = run_install_confirmed(&args, &fix.iso);
    let installed = json_stdout(&output, "library-install trial installed");
    let item = &installed["items"][0];
    assert_eq!(item["status"], "installed");
    assert_eq!(item["selection"], "trial");
    assert_eq!(item["mode"], "follow");
    assert_eq!(
        full_snapshot(&fix.iso.join("home/.qoder/skills/ext-tool"), &[]),
        revision_content_snapshot(&fix.iso, &revision),
        "试用安装内容应等于已验证修订"
    );

    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&list_output, "library-installs trial");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0]["selection"], "trial");
    assert_eq!(installs[0]["variant"], "trae-only");
}

#[test]
fn better_dedicated_variant_after_install_only_hints() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);
    let general = general_revision(&fix.iso, "pdf-tools");
    let verify_output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &general,
                "--target",
                "qoder",
                "--manual",
                "passed",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(
        json_stdout(&verify_output, "library-verify general qoder")["status"],
        "passed"
    );

    let output = run_install_confirmed(&install_args("pdf-tools", &["qoder"], true), &fix.iso);
    let installed = json_stdout(&output, "library-install initial general");
    assert_eq!(installed["items"][0]["status"], "installed");
    assert_eq!(installed["items"][0]["variant"], "general");
    let install_dir = fix.iso.join("home/.qoder/skills/pdf-tools");
    let installed_snapshot = full_snapshot(&install_dir, &[]);
    let installs_path = fix.iso.join("data/library-installs.json");
    let installs_bytes = fs::read(&installs_path).expect("installs record bytes");

    let (_qoder_revision, _qoder_marker) =
        promote_edited_draft(&fix.iso, &general, "qoder-only", "qoder", "CURSOR-ONLY");

    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&list_output, "library-installs better variant");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1);
    let record = &installs[0];
    assert_eq!(record["variant"], "general");
    let hints = record["hints"].as_array().expect("hints");
    assert_eq!(hints.len(), 1);
    assert_eq!(hints[0]["kind"], "betterVariant");
    assert_eq!(hints[0]["variants"], json!(["qoder-only"]));
    let message = hints[0]["message"].as_str().expect("hint message");
    assert!(
        message.contains("现有安装未改动"),
        "hint message 不符合：{message}"
    );

    let output = run_install_confirmed(&install_args("pdf-tools", &["qoder"], true), &fix.iso);
    let again = json_stdout(&output, "library-install alreadyInstalled");
    let item = &again["items"][0];
    assert_eq!(item["status"], "alreadyInstalled");
    assert_eq!(item["variant"], "general");
    let hints = item["hints"].as_array().expect("item hints");
    assert_eq!(hints.len(), 1);
    assert_eq!(hints[0]["variants"], json!(["qoder-only"]));
    assert_eq!(
        full_snapshot(&install_dir, &[]),
        installed_snapshot,
        "再次出现安装命令不得改已安装目录"
    );
    assert_eq!(
        fs::read(&installs_path).expect("installs record bytes after"),
        installs_bytes,
        "再次出现安装命令不得改安装记录"
    );

    let human_output = run(&["library-installs"], &fix.iso);
    assert!(
        human_output.status.success(),
        "library-installs 人类输出应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let stdout = String::from_utf8_lossy(&human_output.stdout);
    assert!(stdout.contains("提示："), "人类输出应含提示：{stdout}");
    assert!(
        stdout.contains("qoder-only"),
        "人类输出应含 qoder-only：{stdout}"
    );
}

#[test]
fn variant_choice_for_target_not_requested_is_rejected() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);
    let args = vec![
        "library-install".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--variant".to_string(),
        "qoder=general".to_string(),
    ];
    let output = run_owned(&args, &fix.iso);
    assert!(
        !output.status.success(),
        "未请求的 --variant 目标应拒绝，stdout：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("不在 --target 中"),
        "stderr 应说明目标不在 --target 中：{stderr}"
    );
    assert!(
        !fix.iso.join("data/library-installs.json").exists(),
        "参数拒绝不得写安装记录"
    );
    assert!(
        !fix.iso.join("home/.trae/skills/pdf-tools").exists(),
        "参数拒绝不得写 Trae 技能目录"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "参数拒绝不得改资源库"
    );
}

#[test]
fn new_install_follows_recommendation_and_record_stays_local() {
    let fix = fixture();
    let qoder_skills = fix.iso.join("home/.qoder/skills");
    fs::create_dir_all(&qoder_skills).unwrap();
    let state = json!({
        "agents": [{
            "id": format!("qoder:{}", qoder_skills.display()),
            "name": "Qoder",
            "type": "qoder",
            "skillsPath": qoder_skills.to_string_lossy(),
        }],
        "skillTags": { "pdf-tools": ["文档"] },
        "syncConfig": {
            "enabled": true,
            "endpoint": format!("local://{}", fix.iso.join("remote").display()),
            "bucket": "",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 5,
            "encrypt": false,
        },
    });
    fs::write(
        fix.iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    migrate(&fix.iso);
    let general = general_revision(&fix.iso, "pdf-tools");
    let verify_args = vec![
        "library-verify".to_string(),
        general.clone(),
        "--target".to_string(),
        "qoder".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    json_stdout(&verify_output, "library-verify qoder");

    let show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show recommended");
    let recommended = show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")["recommended"]["revision"]
        .as_str()
        .expect("recommended revision")
        .to_string();
    assert_eq!(recommended, general);
    let library_before = full_snapshot(&fix.iso.join("data/library"), &[]);

    let output = run_install_confirmed(&install_args("pdf-tools", &["qoder"], true), &fix.iso);
    let installed = json_stdout(&output, "library-install sync fixture");
    let item = &installed["items"][0];
    assert_eq!(item["status"], "installed");
    assert_eq!(item["mode"], "follow");
    assert_eq!(item["revision"], json!(recommended));

    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&list_output, "library-installs sync fixture");
    let record = listing["installs"][0].clone();
    assert_eq!(record["mode"], "follow");
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before,
        "安装不得修改可同步资源库"
    );
    let installs_path = fix.iso.join("data/library-installs.json");
    assert!(installs_path.exists(), "本机安装记录应存在");
    assert!(
        !fix.iso.join("data/library/library-installs.json").exists(),
        "安装记录不得位于 data/library 内"
    );

    let install_dir = fix.iso.join("home/.qoder/skills/pdf-tools");
    let installed_snapshot = full_snapshot(&install_dir, &[]);
    // 负责人决定：资源库初始化后旧版同步停用（#3、#26）
    let remote = fix.iso.join("remote");
    let remote_before = full_snapshot(&remote, &[]);
    let library_before_sync = full_snapshot(&fix.iso.join("data/library"), &[]);
    let sync_output = run(&["sync"], &fix.iso);
    assert!(
        !sync_output.status.success(),
        "资源库初始化后旧版 sync 应非零退出"
    );
    let stderr = String::from_utf8_lossy(&sync_output.stderr);
    assert!(
        stderr.contains("旧版同步已停用"),
        "stderr 应说明旧版同步已停用：{stderr}"
    );
    assert!(
        stderr.contains("library-sync"),
        "stderr 应指向新版 library-sync：{stderr}"
    );
    assert_eq!(
        full_snapshot(&remote, &[]),
        remote_before,
        "被拒绝的旧版 sync 不得改变远端目录"
    );
    assert!(
        !remote.exists() || plaintext_parts(&remote).is_empty(),
        "被拒绝的旧版 sync 不得写入远端同步对象"
    );
    assert_eq!(
        full_snapshot(&install_dir, &[]),
        installed_snapshot,
        "sync 不得改动已安装目录"
    );
    assert_eq!(
        full_snapshot(&fix.iso.join("data/library"), &[]),
        library_before_sync,
        "被拒绝的旧版 sync 不得改写资源库"
    );

    let record_bytes = fs::read(&installs_path).expect("install record bytes before rollback");
    let rollback_output = confirm::write(|| run(&["migration-rollback", "--yes"], &fix.iso));
    assert!(
        rollback_output.status.success(),
        "migration-rollback 应成功：{}",
        String::from_utf8_lossy(&rollback_output.stderr)
    );
    // 回退会把整个新版 data 收进 rollback 归档；这里重新放入同一份本机记录，
    // 等价于旧版数据树中又出现这个仅本机使用的新文件，用来验证迁移指纹排除规则。
    fs::write(&installs_path, record_bytes).unwrap();
    assert!(
        installs_path.exists(),
        "用于迁移指纹验证的本机安装记录应存在"
    );
    let preview_output = run(&["migration-preview", "--json"], &fix.iso);
    let preview = json_stdout(&preview_output, "migration-preview after rollback");
    assert_eq!(
        preview["backup"]["reused"],
        json!(true),
        "library-installs.json 不得改变 legacyFingerprint，备份应复用：{preview}"
    );
    let backup = PathBuf::from(preview["backup"]["path"].as_str().expect("backup path"));
    assert!(
        !backup.join("data/library-installs.json").exists(),
        "备份不得包含本机安装记录"
    );
    let manifest_text = fs::read_to_string(backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert!(
        manifest["excluded"]
            .as_array()
            .expect("excluded")
            .iter()
            .any(|entry| entry.as_str() == Some("library-installs.json")),
        "manifest excluded 应列出 library-installs.json：{manifest_text}"
    );
}

#[test]
fn revision_not_verified_for_target_is_not_installed() {
    let fix = qoder_trae_fixture();
    write_hub_skill(
        &fix.iso,
        "note-taker",
        "---\nname: note-taker\ndescription: 笔记\nversion: \"1.0.0\"\n---\n\n笔记正文。\n",
        &[],
    );
    migrate(&fix.iso);
    let pdf_revision = general_revision(&fix.iso, "pdf-tools");
    let note_revision = general_revision(&fix.iso, "note-taker");
    let verify_args = vec![
        "library-verify".to_string(),
        pdf_revision.clone(),
        "--target".to_string(),
        "trae".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    json_stdout(&verify_output, "library-verify pdf trae");

    let output = run_install_confirmed(
        &install_args("pdf-tools", &["qoder", "trae"], true),
        &fix.iso,
    );
    let installed = json_stdout(&output, "library-install unverified qoder");
    let items = installed["items"].as_array().expect("items");
    let qoder = items
        .iter()
        .find(|item| item["target"] == "qoder")
        .expect("qoder item");
    let trae = items
        .iter()
        .find(|item| item["target"] == "trae")
        .expect("trae item");
    assert_eq!(qoder["status"], "blocked");
    let reason = qoder["reason"].as_str().expect("qoder blocked reason");
    assert!(reason.contains("未通过"), "原因应说明未通过：{reason}");
    assert!(reason.contains("Qoder"), "原因应含 Qoder：{reason}");
    assert_eq!(trae["status"], "installed");
    assert!(
        !fix.iso.join("home/.qoder/skills/pdf-tools").exists(),
        "未验证目标不得写入 Qoder 技能目录"
    );
    assert!(
        fix.iso.join("home/.trae/skills/pdf-tools").exists(),
        "已验证 Trae 应在同一运行中安装"
    );
    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing = json_stdout(&list_output, "library-installs after mixed gate");
    let installs = listing["installs"].as_array().expect("installs");
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0]["target"], "trae");

    let verify_args = vec![
        "library-verify".to_string(),
        pdf_revision.clone(),
        "--target".to_string(),
        "qoder".to_string(),
        "--manual".to_string(),
        "failed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    let verified = json_stdout(&verify_output, "library-verify pdf qoder failed");
    assert_eq!(verified["status"], "failed");
    let installs_path = fix.iso.join("data/library-installs.json");
    let installs_before = fs::read(&installs_path).expect("install records before failed retry");
    let output = run_install_confirmed(&install_args("pdf-tools", &["qoder"], true), &fix.iso);
    let retry = json_stdout(&output, "library-install failed verification retry");
    assert_eq!(retry["items"][0]["status"], "blocked");
    let reason = retry["items"][0]["reason"].as_str().expect("retry reason");
    assert!(reason.contains("未通过"), "失败验证仍应阻止：{reason}");
    assert!(
        !fix.iso.join("home/.qoder/skills/pdf-tools").exists(),
        "failed 验证不得写入 Qoder 技能目录"
    );
    assert_eq!(
        fs::read(&installs_path).expect("install records after failed retry"),
        installs_before,
        "失败验证不得新增安装记录"
    );

    let verify_args = vec![
        "library-verify".to_string(),
        note_revision.clone(),
        "--target".to_string(),
        "qoder".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    json_stdout(&verify_output, "library-verify note qoder passed");
    let content_path = fix
        .iso
        .join("data/library/revisions")
        .join(revision_hex(&note_revision))
        .join("content/SKILL.md");
    let mut bytes = fs::read(&content_path).expect("revision SKILL.md bytes");
    bytes[0] ^= 1;
    allow_tampering(&fix.iso, &content_path);
    fs::write(&content_path, bytes).unwrap();
    let installs_before =
        fs::read(&installs_path).expect("install records before tampered install");
    let output = run_install_confirmed(&install_args("note-taker", &["qoder"], true), &fix.iso);
    let tampered = json_stdout(&output, "library-install tampered revision");
    assert_eq!(tampered["items"][0]["status"], "blocked");
    let reason = tampered["items"][0]["reason"]
        .as_str()
        .expect("tampered reason");
    assert!(
        reason.contains("修订不完整") || reason.contains("未通过"),
        "篡改后原因应说明不可分发：{reason}"
    );
    assert!(
        !fix.iso.join("home/.qoder/skills/note-taker").exists(),
        "篡改修订不得写入 Qoder 技能目录"
    );
    assert_eq!(
        fs::read(&installs_path).expect("install records after tampered install"),
        installs_before,
        "篡改修订不得新增安装记录"
    );
}

#[test]
fn install_choices_on_one_machine_do_not_change_another() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);
    let general = general_revision(&fix.iso, "pdf-tools");
    let verify_args = vec![
        "library-verify".to_string(),
        general.clone(),
        "--target".to_string(),
        "qoder".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    json_stdout(&verify_output, "A library-verify general qoder");
    let (_qoder_a_revision, qoder_a_marker) =
        promote_edited_draft(&fix.iso, &general, "qoder-a", "qoder", "CURSOR-A");
    let (_qoder_b_revision, qoder_b_marker) =
        promote_edited_draft(&fix.iso, &general, "qoder-b", "qoder", "CURSOR-B");

    let (_temp_b, iso_b) = empty_isolation();
    let initial_output = run(&["library-list", "--json"], &iso_b);
    assert_eq!(
        json_stdout(&initial_output, "B initial library-list")["initialized"],
        json!(true)
    );
    let qoder_skills_b = iso_b.join("home/.qoder/skills");
    fs::create_dir_all(&qoder_skills_b).unwrap();
    let state_b = json!({
        "agents": [{
            "id": format!("qoder:{}", qoder_skills_b.display()),
            "name": "Qoder",
            "type": "qoder",
            "skillsPath": qoder_skills_b.to_string_lossy(),
        }],
        "skillTags": {},
    });
    fs::write(
        iso_b.join("data/state.json"),
        serde_json::to_vec_pretty(&state_b).unwrap(),
    )
    .unwrap();
    let library_b = iso_b.join("data/library");
    fs::remove_dir_all(&library_b).unwrap();
    copy_dir_recursive(&fix.iso.join("data/library"), &library_b);

    let install_a_args = vec![
        "library-install".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "qoder".to_string(),
        "--variant".to_string(),
        "qoder=qoder-a".to_string(),
        "--json".to_string(),
    ];
    let output = run_install_confirmed(&install_a_args, &fix.iso);
    let installed_a = json_stdout(&output, "A install qoder-a");
    assert_eq!(installed_a["items"][0]["status"], "installed");
    assert_eq!(installed_a["items"][0]["variant"], "qoder-a");
    let install_dir_a = fix.iso.join("home/.qoder/skills/pdf-tools");
    let install_snapshot_a = full_snapshot(&install_dir_a, &[]);
    let skill_md_a = fs::read_to_string(install_dir_a.join("SKILL.md")).unwrap();
    assert!(
        skill_md_a.contains(&qoder_a_marker),
        "A 应安装 qoder-a 内容"
    );
    let installs_path_a = fix.iso.join("data/library-installs.json");
    let installs_bytes_a = fs::read(&installs_path_a).expect("A install record bytes");

    let list_output = run(&["library-installs", "--json"], &iso_b);
    let listing_b = json_stdout(&list_output, "B initial library-installs");
    assert_eq!(
        listing_b["installs"].as_array().expect("installs").len(),
        0,
        "A 的本机安装记录不得出现在 B"
    );
    assert!(
        !iso_b.join("home/.qoder/skills/pdf-tools").exists(),
        "A 的安装不得写入 B 的 Qoder 目录"
    );

    let install_b_args = vec![
        "library-install".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "qoder".to_string(),
        "--variant".to_string(),
        "qoder=qoder-b".to_string(),
        "--json".to_string(),
    ];
    let output = run_install_confirmed(&install_b_args, &iso_b);
    let installed_b = json_stdout(&output, "B install qoder-b");
    assert_eq!(installed_b["items"][0]["status"], "installed");
    assert_eq!(installed_b["items"][0]["variant"], "qoder-b");
    let install_dir_b = iso_b.join("home/.qoder/skills/pdf-tools");
    let install_snapshot_b = full_snapshot(&install_dir_b, &[]);
    let skill_md_b = fs::read_to_string(install_dir_b.join("SKILL.md")).unwrap();
    assert!(
        skill_md_b.contains(&qoder_b_marker),
        "B 应安装 qoder-b 内容"
    );

    let list_output = run(&["library-installs", "--json"], &fix.iso);
    let listing_a = json_stdout(&list_output, "A library-installs after B choice");
    assert_eq!(listing_a["installs"][0]["variant"], "qoder-a");
    assert_eq!(
        full_snapshot(&install_dir_a, &[]),
        install_snapshot_a,
        "B 的选择不得改动 A 的已安装目录"
    );

    allow_tampering(&iso_b, &library_b.join("revisions"));
    fs::remove_dir_all(&library_b).unwrap();
    copy_dir_recursive(&fix.iso.join("data/library"), &library_b);
    let list_output = run(&["library-installs", "--json"], &iso_b);
    let listing_b = json_stdout(
        &list_output,
        "B library-installs after simulated library sync",
    );
    assert_eq!(
        listing_b["installs"][0]["variant"], "qoder-b",
        "再次同步资源库不得覆盖 B 的本机选择"
    );
    assert_eq!(
        full_snapshot(&install_dir_b, &[]),
        install_snapshot_b,
        "再次同步资源库不得改动 B 的已安装目录"
    );
    assert_eq!(
        fs::read(&installs_path_a).expect("A install record bytes after simulated sync"),
        installs_bytes_a,
        "模拟同步不得改动 A 的本机安装记录"
    );
}

#[test]
fn mcp_reports_install_status_and_match_results_read_only() {
    let fix = qoder_trae_fixture();
    migrate(&fix.iso);
    let general = general_revision(&fix.iso, "pdf-tools");
    let verify_args = vec![
        "library-verify".to_string(),
        general,
        "--target".to_string(),
        "qoder".to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let verify_output = confirm::write(|| run_owned(&verify_args, &fix.iso));
    json_stdout(&verify_output, "library-verify qoder for MCP");
    let output = run_install_confirmed(&install_args("pdf-tools", &["qoder"], true), &fix.iso);
    let installed = json_stdout(&output, "library-install before MCP");
    assert_eq!(installed["items"][0]["status"], "installed");

    let cache_excludes = [
        "data/catalog-index.sqlite",
        "data/catalog-index.sqlite-wal",
        "data/catalog-index.sqlite-shm",
    ];
    let before = full_snapshot(&fix.iso, &cache_excludes);
    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for name in ["list_library_installs", "match_library_variants"] {
        assert!(
            tool_names.contains(&name),
            "tools/list 应包含 {name}：{tool_names:?}"
        );
    }

    let response = mcp.call_tool("list_library_installs", json!({}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_all = mcp_result_json(&response);
    let response = mcp.call_tool("list_library_installs", json!({"skill":"pdf-tools"}));
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_filtered = mcp_result_json(&response);
    let response = mcp.call_tool(
        "match_library_variants",
        json!({
            "name":"pdf-tools",
            "targets":["qoder","trae"],
            "choices":{"trae":"general"}
        }),
    );
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mcp_plan = mcp_result_json(&response);
    drop(mcp);

    let cli_output = run(&["library-installs", "--json"], &fix.iso);
    let cli_all = json_stdout(&cli_output, "CLI library-installs all");
    assert_eq!(mcp_all, cli_all, "MCP 安装列表应与 CLI 一致");
    let cli_output = run(
        &["library-installs", "--skill", "pdf-tools", "--json"],
        &fix.iso,
    );
    let cli_filtered = json_stdout(&cli_output, "CLI library-installs skill");
    assert_eq!(mcp_filtered, cli_filtered, "MCP 过滤列表应与 CLI 一致");

    let plan_args = vec![
        "library-install".to_string(),
        "pdf-tools".to_string(),
        "--target".to_string(),
        "qoder".to_string(),
        "--target".to_string(),
        "trae".to_string(),
        "--variant".to_string(),
        "trae=general".to_string(),
        "--json".to_string(),
    ];
    let cli_output = run_owned(&plan_args, &fix.iso);
    let cli_plan = json_stdout(&cli_output, "CLI match plan");
    assert_eq!(
        mcp_plan,
        confirm::plain_preview(&cli_plan),
        "MCP 匹配计划应与 CLI dry-run 一致"
    );
    assert_eq!(mcp_plan["executed"], json!(false));

    assert_eq!(
        full_snapshot(&fix.iso, &cache_excludes),
        before,
        "MCP 只读查询与 CLI dry-run 不得写入除可重建索引缓存外的任何内容"
    );
}

#[test]
fn install_commands_and_mcp_tools_refused_before_migration() {
    let fix = qoder_trae_fixture();
    let before = full_snapshot(&fix.iso, &[]);
    for args in [
        vec!["library-install", "pdf-tools", "--target", "qoder", "--yes"],
        vec!["library-installs"],
    ] {
        let output = run(&args, &fix.iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{} 应以退出码 1 拒绝：\n{}{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stdout.is_empty(),
            "{} stdout 应为空：{}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        for needle in [
            "请先完成迁移",
            "migration-preview",
            "migration-confirm",
            "桌面",
        ] {
            assert!(
                stderr.contains(needle),
                "{} stderr 应包含 {needle}：\n{stderr}",
                args.join(" ")
            );
        }
    }

    let mut mcp = McpSession::start(&fix.iso);
    for tool in ["list_library_installs", "match_library_variants"] {
        let arguments = if tool == "match_library_variants" {
            json!({"name":"pdf-tools","targets":["qoder"]})
        } else {
            json!({})
        };
        let response = mcp.call_tool(tool, arguments);
        assert_eq!(
            response["result"]["isError"],
            json!(true),
            "迁移前 {tool} 应返回错误结果：{response}"
        );
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("MCP 错误文本");
        assert!(
            text.contains("请先完成迁移"),
            "迁移前 {tool} 错误文本应含迁移提示：{text}"
        );
    }
    drop(mcp);

    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "迁移前安装命令与 MCP 工具不得写入任何内容"
    );
    assert!(
        !fix.iso.join("data/library").exists(),
        "迁移前不得创建 data/library"
    );
    assert!(
        !fix.iso.join("data/library-installs.json").exists(),
        "迁移前不得创建安装记录"
    );
    assert!(
        !fix.iso.join("home/.qoder/skills/pdf-tools").exists(),
        "迁移前不得写入 Harness 技能目录"
    );
}
