//! 集成 12：#30 回收站/历史/使用保护与 #19/#23/#25、#21 与本地数据的语义接缝。
//! 只驱动真实程序子进程；外部服务均为测试进程内 127.0.0.1 或测试临时目录里的本地 git 仓库。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_openai.rs"]
mod local_openai;
#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/native_path.rs"]
mod native_path;

use local_openai::LocalOpenAi;
use local_s3::{LocalS3, Policy};
use native_path::COPY_ONLY;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSMINT12X";
const SECRET_KEY: &str = "fake-secret-sm-int12-cross-do-not-use";
const BUCKET: &str = "nas-skills";
const AI_KEY: &str = "sk-FAKE-sm-int12-cross-ai-key";
const AI_MODEL: &str = "fake-model-sm-int12-cross";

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
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SMINT12_AK")
        .env_remove("SMINT12_SK")
        .env_remove("SMINT12_AI_KEY")
        .env_remove("SMINT12_MCP_SECRET")
        .env_remove("SMINT12_MCP_SECRET_B");
    // Windows 没有 /usr/bin，固定 PATH 会让程序找不到 git；那里沿用测试进程的 PATH。
    if cfg!(unix) {
        command.env("PATH", "/usr/bin:/bin");
    }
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

fn run_owned_with_env(args: &[String], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_with_env(&refs, iso, envs)
}

fn run_owned_failpoint(args: &[String], iso: &Path, fail_point: &str) -> Output {
    run_owned_with_env(args, iso, &[("SKILLS_MANAGER_TEST_FAIL_POINT", fail_point)])
}

fn at_days(days: i64) -> String {
    (chrono::Utc::now() + chrono::Duration::days(days)).to_rfc3339()
}

fn run_at(args: &[&str], iso: &Path, days: i64) -> Output {
    let now = at_days(days);
    run_with_env(args, iso, &[("SKILLS_MANAGER_TEST_NOW", now.as_str())])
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

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    let listing = json_stdout(&output, "library-list 初始化");
    assert_eq!(listing["initialized"], true);
}

fn add_agent(iso: &Path, target: &str) {
    let output = confirm::write(|| run(&["add-agent", target], iso));
    assert!(
        output.status.success(),
        "add-agent {target} 应成功：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn fresh_library(iso: &Path, targets: &[&str]) {
    initialize_library(iso);
    for target in targets {
        add_agent(iso, target);
    }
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

fn add_skill(iso: &Path, skill: &str, version: &str, marker: &str, existing: bool) -> String {
    let source = iso.join("inbox").join(format!("{skill}-{marker}"));
    write_skill(&source, skill, version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let mut args = vec!["library-add".to_string(), source_arg];
    if existing {
        args.push("--skill".to_string());
        args.push(skill.to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"].as_str().expect("修订").to_string()
}

fn show_json(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn general_variant(show: &Value) -> &Value {
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")
}

fn recommended_revision(show: &Value) -> String {
    general_variant(show)["recommended"]["revision"]
        .as_str()
        .expect("recommended revision")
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

fn recommend_revision(iso: &Path, skill: &str, revision: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                skill,
                "--variant",
                "general",
                "--revision",
                revision,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-recommend");
}

fn confirm_args(mut args: Vec<String>, preview_id: &str) -> Vec<String> {
    let json_position = args
        .iter()
        .position(|arg| arg == "--json")
        .expect("参数应含 --json");
    args.insert(json_position, "--preview-id".to_string());
    args.insert(json_position + 1, preview_id.to_string());
    args
}

fn confirmed(args: Vec<String>, iso: &Path, label: &str) -> Value {
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, &format!("{label} preview"));
    let preview_id = preview["previewId"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} 预览应含 previewId：{preview}"))
        .to_string();
    let confirm_output = confirm::write(|| run_owned(&confirm_args(args, &preview_id), iso));
    json_stdout(&confirm_output, &format!("{label} confirm"))
}

fn install_copy_confirmed(iso: &Path, skill: &str, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), skill.to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let preview_output = run_owned_failpoint(&args, iso, COPY_ONLY);
    let preview = json_stdout(&preview_output, "library-install copy preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("library-install previewId")
        .to_string();
    let confirm_output =
        confirm::write(|| run_owned_failpoint(&confirm_args(args, &preview_id), iso, COPY_ONLY));
    let confirmed = json_stdout(&confirm_output, "library-install copy confirm");
    assert_eq!(confirmed["executed"], true);
    confirmed
}

fn update_confirmed(iso: &Path, skill: &str) -> Value {
    confirmed(
        vec![
            "library-update".to_string(),
            "--skill".to_string(),
            skill.to_string(),
            "--json".to_string(),
        ],
        iso,
        "library-update",
    )
}

fn skill_leaf(target: &str) -> &'static str {
    match target {
        "codex" => ".codex/skills",
        "claudeCode" => ".claude/skills",
        "cursor" => ".cursor/skills",
        "trae" => ".trae/skills",
        "opencode" => ".config/opencode/skills",
        other => panic!("未知测试目标 {other}"),
    }
}

fn skill_dir(iso: &Path, target: &str, skill: &str) -> PathBuf {
    iso.join("home").join(skill_leaf(target)).join(skill)
}

fn hand_edit(dir: &Path, marker: &str) {
    let file = dir.join("SKILL.md");
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str(marker);
    text.push('\n');
    fs::write(file, text).unwrap();
}

fn install_record<'a>(listing: &'a Value, skill: &str, target: &str) -> &'a Value {
    listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|record| record["skill"] == skill && record["target"] == target)
        .unwrap_or_else(|| panic!("缺少安装记录 {skill}@{target}：{listing}"))
}

fn list_installs(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-installs", "--skill", skill, "--json"], iso);
    json_stdout(&output, "library-installs")
}

fn suggestion<'a>(listing: &'a Value, skill: &str, target: &str) -> Option<&'a Value> {
    listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions")
        .iter()
        .find(|entry| entry["skill"] == skill && entry["target"] == target)
}

fn distribution_item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少分发项 {id}：{preview}"))
}

fn local_edit_entry<'a>(listing: &'a Value, skill: &str, target: &str) -> Option<&'a Value> {
    listing["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .find(|entry| entry["skill"] == skill && entry["target"] == target)
}

fn trash_items(iso: &Path) -> Vec<Value> {
    let output = run(&["library-trash", "--json"], iso);
    json_stdout(&output, "library-trash")["items"]
        .as_array()
        .expect("trash items")
        .clone()
}

fn restore_trash(iso: &Path, id: &str) -> Value {
    let output = confirm::write(|| run(&["library-trash-restore", id, "--json"], iso));
    json_stdout(&output, "library-trash-restore")
}

fn purge_item<'a>(preview: &'a Value, id: &str) -> Option<&'a Value> {
    preview["trash"]
        .as_array()
        .expect("purge items")
        .iter()
        .find(|entry| entry["id"] == id)
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订")
}

fn skill_history(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-state-history", "--skill", skill, "--json"], iso);
    json_stdout(&output, "library-state-history")
}

fn history_recommended(entry: &Value) -> &str {
    entry["value"]["variants"]["general"]["recommended"]["version"]
        .as_str()
        .expect("history recommended version")
}

fn restore_history(iso: &Path, entry_id: &str) -> Value {
    let output = confirm::write(|| run(&["library-state-restore", entry_id, "--json"], iso));
    json_stdout(&output, "library-state-restore")
}

fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) && !text.starts_with('/') {
        format!("file:///{text}")
    } else {
        format!("file://{text}")
    }
}

fn git_ok(args: &[&str], git_home: &Path) -> String {
    fs::create_dir_all(git_home).unwrap();
    let gitconfig = git_home.join(".gitconfig");
    if !gitconfig.exists() {
        fs::write(&gitconfig, "").unwrap();
    }
    let output = Command::new("git")
        .args(args)
        .env("HOME", git_home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("启动 git 失败");
    assert!(
        output.status.success(),
        "git {args:?} 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn init_git_repo(repo: &Path, git_home: &Path) {
    fs::create_dir_all(repo).unwrap();
    git_ok(
        &[
            "-c",
            "init.defaultBranch=main",
            "init",
            &repo.to_string_lossy(),
        ],
        git_home,
    );
}

fn write_repo_file(repo: &Path, relative: &str, content: &str) {
    let path = repo.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn commit_git_repo(repo: &Path, git_home: &Path) -> String {
    let repo_arg = repo.to_string_lossy().to_string();
    git_ok(&["-C", &repo_arg, "add", "."], git_home);
    git_ok(
        &[
            "-C",
            &repo_arg,
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-m",
            "fixture",
        ],
        git_home,
    );
    git_ok(&["-C", &repo_arg, "rev-parse", "HEAD"], git_home)
}

fn upstream_skill_md(name: &str, version: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: Kit\nversion: \"{version}\"\n---\n\n{body}\n")
}

fn import_git_skill(iso: &Path, url: &str, select_path: &str) -> String {
    let output = confirm::write(|| {
        run(
            &["library-import", url, "--select", select_path, "--json"],
            iso,
        )
    });
    let outcome = json_stdout(&output, "library-import git");
    let imported = outcome["imported"].as_array().expect("imported");
    assert_eq!(imported.len(), 1, "应恰好导入一项：{outcome}");
    imported[0]["revision"]
        .as_str()
        .expect("导入修订")
        .to_string()
}

fn upstream_check(iso: &Path) -> Value {
    let output = run(&["library-upstream-check", "--json"], iso);
    json_stdout(&output, "library-upstream-check")
}

fn upstream_confirm(iso: &Path, preview_id: &str) -> Value {
    let output = confirm::write(|| {
        run(
            &[
                "library-upstream-check",
                "--preview-id",
                preview_id,
                "--json",
            ],
            iso,
        )
    });
    json_stdout(&output, "library-upstream-check confirm")
}

fn upstream_item<'a>(value: &'a Value, skill: &str) -> &'a Value {
    value["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["skill"] == skill)
        .unwrap_or_else(|| panic!("缺少上游项 {skill}：{value}"))
}

fn import_upstream_update_flow(iso: &Path, skill: &str, verify_target: &str) -> String {
    let first = upstream_check(iso);
    let first_item = upstream_item(&first, skill);
    assert_eq!(first_item["status"], "updateAvailable");
    let revision = first_item["upstream"]["revision"]
        .as_str()
        .expect("upstream revision")
        .to_string();
    let first_id = first["previewId"].as_str().expect("previewId").to_string();
    let confirmed = upstream_confirm(iso, &first_id);
    assert_eq!(
        upstream_item(&confirmed, skill)["result"]["status"],
        "imported"
    );

    verify_revision(iso, &revision, verify_target);
    let second = upstream_check(iso);
    assert_eq!(upstream_item(&second, skill)["upstream"]["inLibrary"], true);
    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let confirmed = upstream_confirm(iso, &second_id);
    assert_eq!(
        upstream_item(&confirmed, skill)["result"]["status"],
        "advanced"
    );
    revision
}

fn write_file(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn add_library_mcp(iso: &Path, name: &str, args: &[&str], secret_value: &str) {
    let args_json: Vec<Value> = args.iter().map(|arg| json!(arg)).collect();
    let config = json!({"mcpServers": {name: {
        "command": "npx",
        "args": args_json,
        "env": {"SM_MCP_API_KEY": secret_value, "LOG_LEVEL": "info"}
    }}});
    let text = config.to_string();
    let output = confirm::write(|| run(&["add-library-mcp", "--config", &text, "--json"], iso));
    json_stdout(&output, "add-library-mcp");
}

fn fill_mcp_secret(iso: &Path, server: &str, env_name: &str, secret: &str) {
    let secret_arg = format!("env.SM_MCP_API_KEY={env_name}");
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-mcp-fill",
                server,
                "--secret",
                &secret_arg,
                "--json",
            ],
            iso,
            &[(env_name, secret)],
        )
    });
    assert_eq!(json_stdout(&output, "library-mcp-fill")["writable"], true);
}

fn mcp_distribute_output(iso: &Path, args: &[&str]) -> Output {
    let mut all = vec!["library-mcp-distribute".to_string()];
    all.extend(args.iter().map(|arg| arg.to_string()));
    all.push("--json".to_string());
    run_owned(&all, iso)
}

fn mcp_preview(iso: &Path, args: &[&str]) -> Value {
    let output = mcp_distribute_output(iso, args);
    let value = json_stdout(&output, "library-mcp-distribute 预览");
    assert_eq!(value["executed"], false);
    value
}

fn mcp_confirm(iso: &Path, args: &[&str], preview: &Value) -> Value {
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let mut all: Vec<&str> = args.to_vec();
    all.push("--preview-id");
    all.push(preview_id);
    let output = confirm::write(|| mcp_distribute_output(iso, &all));
    let value = json_stdout(&output, "library-mcp-distribute 确认");
    assert_eq!(value["executed"], true);
    value
}

fn mcp_item<'a>(value: &'a Value, id: &str) -> &'a Value {
    value["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("缺少 MCP 项 {id}：{value}"))
}

fn expect_mcp_impact(
    problems: &mut Vec<String>,
    outcome: &Value,
    label: &str,
    server: &str,
    records: &[Value],
    next_prefix: &str,
) {
    let Some(impacts) = outcome["harnessImpact"].as_array() else {
        problems.push(format!(
            "{label} 缺少 harnessImpact 数组，实际输出为 {}",
            serde_json::to_string(outcome).unwrap()
        ));
        return;
    };
    if impacts.len() != records.len() {
        problems.push(format!(
            "{label} harnessImpact 条数应为 {}，实际为 {}：{}",
            records.len(),
            impacts.len(),
            serde_json::to_string(outcome).unwrap()
        ));
        return;
    }
    for record in records {
        let target = record["target"].as_str().expect("record target");
        let config_path = record["configPath"].as_str().expect("record configPath");
        let Some(entry) = impacts
            .iter()
            .find(|entry| entry["server"] == server && entry["target"] == target)
        else {
            problems.push(format!(
                "{label} harnessImpact 缺少 {server}@{target}：{}",
                serde_json::to_string(outcome).unwrap()
            ));
            continue;
        };
        if entry["configPath"] != config_path {
            problems.push(format!(
                "{label} {server}@{target} configPath 应为 {config_path}，实际为 {}",
                serde_json::to_string(&entry["configPath"]).unwrap()
            ));
        }
        let expected_next = format!("{next_prefix} {server}={target}");
        if entry["next"] != expected_next {
            problems.push(format!(
                "{label} {server}@{target} next 应为 {expected_next:?}，实际为 {}",
                serde_json::to_string(&entry["next"]).unwrap()
            ));
        }
    }
}

fn mcp_install_records(iso: &Path, server: &str) -> Vec<Value> {
    let text = fs::read_to_string(iso.join("data/library-mcp-installs.json"))
        .expect("library-mcp-installs.json");
    let value: Value = serde_json::from_str(&text).expect("安装记录 JSON");
    value["installs"]
        .as_array()
        .expect("installs")
        .iter()
        .filter(|record| record["server"] == server)
        .cloned()
        .collect()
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
                "SMINT12_AK",
                "--secret-access-key-env",
                "SMINT12_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("SMINT12_AK", ACCESS_KEY), ("SMINT12_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn sync_ok(iso: &Path, label: &str) {
    let output = run(&["library-sync", "--json"], iso);
    let report = json_stdout(&output, label);
    assert_eq!(report["status"], "ok", "{label} 报告：{report}");
}

fn configure_ai(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-ai-config",
                "--endpoint",
                endpoint,
                "--model",
                AI_MODEL,
                "--api-key-env",
                "SMINT12_AI_KEY",
                "--json",
            ],
            iso,
            &[("SMINT12_AI_KEY", AI_KEY)],
        )
    });
    let view = json_stdout(&output, "library-ai-config");
    assert_eq!(view["configured"], true);
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if !dir.exists() {
            continue;
        }
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn bucket_corpus(prefix_dir: &Path) -> Vec<u8> {
    let mut corpus = Vec::new();
    for path in files_under(prefix_dir) {
        let bytes = fs::read(&path).unwrap();
        if path.extension().is_some_and(|extension| extension == "zip") {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            for index in 0..archive.len() {
                let mut file = archive.by_index(index).unwrap();
                let mut content = Vec::new();
                file.read_to_end(&mut content).unwrap();
                corpus.extend_from_slice(&content);
                corpus.push(0);
            }
        } else {
            corpus.extend_from_slice(&bytes);
            corpus.push(0);
        }
    }
    corpus
}

fn corpus_contains(corpus: &[u8], needle: &str) -> bool {
    !needle.is_empty()
        && corpus
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
}

fn preview_json(iso: &Path) -> Value {
    let output = run(&["migration-preview", "--json"], iso);
    json_stdout(&output, "migration-preview")
}

fn backup_manifest(preview: &Value) -> Value {
    let backup = PathBuf::from(preview["backup"]["path"].as_str().expect("backup path"));
    serde_json::from_str(&fs::read_to_string(backup.join("manifest.json")).unwrap())
        .expect("manifest JSON")
}

#[test]
fn s1_deleting_and_restoring_skill_keeps_local_edit_pauses() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    fresh_library(&iso, &["cursor", "trae", "opencode"]);

    let r1 = add_skill(&iso, "notes-kit", "1.0.0", "s1-r1", false);
    for target in ["cursor", "trae", "opencode"] {
        verify_revision(&iso, &r1, target);
    }
    let installed = install_copy_confirmed(&iso, "notes-kit", &["cursor", "trae", "opencode"]);
    assert_eq!(installed["executed"], true);

    let x_dir = skill_dir(&iso, "cursor", "notes-kit");
    let y_dir = skill_dir(&iso, "trae", "notes-kit");
    let z_dir = skill_dir(&iso, "opencode", "notes-kit");
    hand_edit(&x_dir, "X 本机修改");
    hand_edit(&z_dir, "Z 本机修改后自管");
    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "notes-kit",
                "--target",
                "opencode",
                "--json",
            ],
            &iso,
        )
    });
    assert_eq!(json_stdout(&keep, "library-local-keep")["status"], "kept");

    let x_before = full_snapshot(&x_dir, &[]);
    let y_before = full_snapshot(&y_dir, &[]);
    let z_before = full_snapshot(&z_dir, &[]);
    let local_state_before = fs::read(iso.join("data/local-edits/state.json")).unwrap();
    let assert_untouched = |label: &str| {
        assert_eq!(
            full_snapshot(&x_dir, &[]),
            x_before,
            "{label}：X 必须逐字节不变"
        );
        assert_eq!(
            full_snapshot(&y_dir, &[]),
            y_before,
            "{label}：Y 必须逐字节不变"
        );
        assert_eq!(
            full_snapshot(&z_dir, &[]),
            z_before,
            "{label}：Z 必须逐字节不变"
        );
        assert_eq!(
            fs::read(iso.join("data/local-edits/state.json")).unwrap(),
            local_state_before,
            "{label}：local-edits/state.json 必须逐字节不变"
        );
    };

    let deleted = json_stdout(
        &confirm::write(|| run(&["library-delete", "notes-kit", "--json"], &iso)),
        "library-delete notes-kit",
    );
    assert_eq!(deleted["skill"], "notes-kit");
    assert_untouched("删除整个 Skill");

    let trash = trash_items(&iso);
    let trash_id = trash
        .iter()
        .find(|entry| entry["kind"] == "skill" && entry["skill"] == "notes-kit")
        .unwrap_or_else(|| panic!("回收站应有 notes-kit：{trash:?}"))["id"]
        .as_str()
        .expect("trash id")
        .to_string();
    assert_eq!(trash_id, "skill:notes-kit");
    let restored = restore_trash(&iso, &trash_id);
    assert_eq!(restored["restored"], true);
    assert_untouched("恢复整个 Skill");

    let output = run(
        &["library-local-edits", "--skill", "notes-kit", "--json"],
        &iso,
    );
    let edits = json_stdout(&output, "library-local-edits");
    let x_edit = local_edit_entry(&edits, "notes-kit", "cursor").expect("X 本机修改项");
    assert_eq!(x_edit["state"], "localModified");
    assert_eq!(x_edit["label"], "本机已修改");
    let z_edit = local_edit_entry(&edits, "notes-kit", "opencode").expect("Z 自管项");
    assert_eq!(z_edit["state"], "kept");
    assert_eq!(z_edit["label"], "本机自管");

    let distribute = json_stdout(
        &run(
            &[
                "library-distribute",
                "notes-kit",
                "--target",
                "cursor",
                "--target",
                "opencode",
                "--json",
            ],
            &iso,
        ),
        "library-distribute guarded preview",
    );
    for (target, state, label) in [
        ("cursor", "localModified", "本机已修改"),
        ("opencode", "kept", "本机自管"),
    ] {
        let entry = distribution_item(&distribute, &format!("notes-kit@{target}"));
        assert_eq!(entry["selectable"], false, "{entry}");
        assert_eq!(entry["defaultSelected"], false, "{entry}");
        assert_eq!(entry["localEdit"]["state"], state, "{entry}");
        assert!(
            entry["reason"]
                .as_str()
                .expect("guard reason")
                .contains(label),
            "{target} 应保留 #19 守护原因 {label}：{entry}"
        );
    }

    let r2 = add_skill(&iso, "notes-kit", "1.1.0", "s1-r2", true);
    recommend_revision(&iso, "notes-kit", &r2);
    for target in ["cursor", "trae", "opencode"] {
        verify_revision(&iso, &r2, target);
    }
    let listing = list_installs(&iso, "notes-kit");
    for (target, label) in [("cursor", "本机已修改"), ("opencode", "本机自管")] {
        let entry = suggestion(&listing, "notes-kit", target)
            .unwrap_or_else(|| panic!("{target} 应有带守护原因的更新建议：{listing}"));
        assert_eq!(entry["status"], "blocked");
        assert!(
            entry["reason"]
                .as_str()
                .expect("suggestion reason")
                .contains(label),
            "{target} 更新建议应说明 {label}：{entry}"
        );
    }
    assert_eq!(
        suggestion(&listing, "notes-kit", "trae").expect("Y 更新建议")["status"],
        "ready"
    );

    let updated = update_confirmed(&iso, "notes-kit");
    assert_eq!(updated["executed"], true);
    assert_eq!(
        full_snapshot(&x_dir, &[]),
        x_before,
        "library-update 不得碰 X"
    );
    assert_eq!(
        full_snapshot(&z_dir, &[]),
        z_before,
        "library-update 不得碰 Z"
    );
    let listing = list_installs(&iso, "notes-kit");
    assert_eq!(
        install_record(&listing, "notes-kit", "trae")["revision"],
        json!(r2)
    );
    assert_ne!(full_snapshot(&y_dir, &[]), y_before, "Y 应已移到新修订");

    let history = skill_history(&iso, "notes-kit");
    let entry_r1 = history["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| history_recommended(entry) == "1.0.0")
        .unwrap_or_else(|| panic!("应有推荐 1.0.0 的历史条目：{history}"));
    let restored = restore_history(&iso, entry_r1["id"].as_str().expect("entry id"));
    assert_eq!(restored["kind"], "skill");
    let again = update_confirmed(&iso, "notes-kit");
    assert_eq!(again["executed"], true);
    assert_eq!(
        full_snapshot(&x_dir, &[]),
        x_before,
        "历史恢复后的 update 不得碰 X"
    );
    assert_eq!(
        full_snapshot(&z_dir, &[]),
        z_before,
        "历史恢复后的 update 不得碰 Z"
    );

    recommend_revision(&iso, "notes-kit", &r2);
    let version_delete = confirm::write(|| {
        run(
            &[
                "library-delete",
                "notes-kit",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    let deleted_version = json_stdout(&version_delete, "library-delete notes-kit 1.0.0");
    assert_eq!(deleted_version["kind"], "version");
    assert_untouched("删除 1.0.0 版本");
    let version_trash_id = deleted_version["trashId"]
        .as_str()
        .expect("version trashId")
        .to_string();
    restore_trash(&iso, &version_trash_id);
    assert_untouched("恢复 1.0.0 版本");
    let edits = json_stdout(
        &run(
            &["library-local-edits", "--skill", "notes-kit", "--json"],
            &iso,
        ),
        "library-local-edits after version restore",
    );
    assert_eq!(
        local_edit_entry(&edits, "notes-kit", "cursor").expect("X")["state"],
        "localModified"
    );
    assert_eq!(
        local_edit_entry(&edits, "notes-kit", "opencode").expect("Z")["state"],
        "kept"
    );

    let version_delete = confirm::write(|| {
        run(
            &[
                "library-delete",
                "notes-kit",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    let deleted_version = json_stdout(&version_delete, "重新删除 1.0.0 供清理预览");
    let version_trash_id = deleted_version["trashId"]
        .as_str()
        .expect("version trashId")
        .to_string();
    let purge_preview = json_stdout(
        &run_at(&["library-purge", "--json"], &iso, 31),
        "library-purge +31 preview",
    );
    let planned = purge_item(&purge_preview, &version_trash_id)
        .unwrap_or_else(|| panic!("清理预览应含 {version_trash_id}：{purge_preview}"));
    assert_eq!(planned["action"], "keep");
    assert_eq!(planned["reason"], "受保护");
    let protected = serde_json::to_string(&planned["protectedRevisions"]).unwrap();
    assert!(
        protected.contains(&r1),
        "受保护修订应含 X/Z 使用的 r1：{planned}"
    );
    let preview_id = purge_preview["previewId"]
        .as_str()
        .expect("purge previewId");
    let purge_confirm = json_stdout(
        &confirm::write(|| {
            run_at(
                &["library-purge", "--preview-id", preview_id, "--json"],
                &iso,
                31,
            )
        }),
        "library-purge +31 confirm",
    );
    assert!(
        !purge_confirm["purged"]
            .as_array()
            .expect("purged")
            .iter()
            .any(|id| id == &version_trash_id),
        "受保护版本不得清理：{purge_confirm}"
    );
    assert!(
        iso.join("data/library/revisions")
            .join(revision_hex(&r1))
            .is_dir(),
        "受保护 r1 修订目录必须保留"
    );
}

#[test]
fn s2_upstream_imported_version_goes_through_trash_and_history() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    fresh_library(&iso, &["cursor"]);
    let git_home = iso.join("githome");
    let repo = iso.join("inbox/up-repo");
    init_git_repo(&repo, &git_home);
    write_repo_file(
        &repo,
        "skills/up-kit/SKILL.md",
        &upstream_skill_md("up-kit", "1.0.0", "V1"),
    );
    commit_git_repo(&repo, &git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&iso, &format!("{url}/tree/main/skills"), "up-kit");
    verify_revision(&iso, &r1, "cursor");

    write_repo_file(
        &repo,
        "skills/up-kit/SKILL.md",
        &upstream_skill_md("up-kit", "1.1.0", "V2"),
    );
    commit_git_repo(&repo, &git_home);
    let r2 = import_upstream_update_flow(&iso, "up-kit", "cursor");
    assert_ne!(r1, r2);

    let history = skill_history(&iso, "up-kit");
    for version in ["1.0.0", "1.1.0"] {
        assert!(
            history["entries"]
                .as_array()
                .expect("entries")
                .iter()
                .any(|entry| history_recommended(entry) == version),
            "历史应含推荐 {version} 的条目：{history}"
        );
    }

    let before_show = show_json(&iso, "up-kit");
    let before_revision = general_variant(&before_show)["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .find(|version| version["version"] == "1.1.0")
        .expect("1.1.0")["revisions"]
        .as_array()
        .expect("revisions")
        .iter()
        .find(|revision| revision["revision"] == r2)
        .expect("r2 entry")
        .clone();

    let recommend_output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "up-kit",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso,
        )
    });
    let recommended = json_stdout(&recommend_output, "library-recommend up-kit 1.0.0");
    assert_eq!(
        recommended["recommended"]["version"], "1.0.0",
        "删除前推荐应先回落到 1.0.0：{recommended}"
    );

    let delete_output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "up-kit",
                "--variant",
                "general",
                "--version",
                "1.1.0",
                "--json",
            ],
            &iso,
        )
    });
    let deleted = json_stdout(&delete_output, "library-delete up-kit 1.1.0");
    assert_eq!(deleted["kind"], "version");
    let version_trash_id = deleted["trashId"].as_str().expect("trashId").to_string();
    assert!(
        trash_items(&iso)
            .iter()
            .any(|entry| entry["id"] == version_trash_id),
        "回收站应列出 1.1.0"
    );
    let shown_deleted = show_json(&iso, "up-kit");
    assert!(
        !general_variant(&shown_deleted)["versions"]
            .as_array()
            .expect("versions")
            .iter()
            .any(|version| version["version"] == "1.1.0"),
        "删除后 1.1.0 不得在资源库：{shown_deleted}"
    );
    let check_deleted = upstream_check(&iso);
    let deleted_item = upstream_item(&check_deleted, "up-kit");
    assert_eq!(deleted_item["upstream"]["inLibrary"], false);
    assert_eq!(
        deleted_item["status"], "updateAvailable",
        "删除 1.1.0 后上游应重新显示可更新：{deleted_item}"
    );

    let restored = restore_trash(&iso, &version_trash_id);
    assert_eq!(restored["restored"], true);
    let after_show = show_json(&iso, "up-kit");
    let after_revision = general_variant(&after_show)["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .find(|version| version["version"] == "1.1.0")
        .expect("恢复后的 1.1.0")["revisions"]
        .as_array()
        .expect("revisions")
        .iter()
        .find(|revision| revision["revision"] == r2)
        .expect("恢复后的 r2 entry");
    assert_eq!(
        after_revision["origins"], before_revision["origins"],
        "origins 必须保留"
    );
    assert_eq!(
        after_revision["importedAt"], before_revision["importedAt"],
        "importedAt 必须保留"
    );
    let check_restored = upstream_check(&iso);
    assert_eq!(
        upstream_item(&check_restored, "up-kit")["upstream"]["inLibrary"],
        true
    );

    let history = skill_history(&iso, "up-kit");
    let entry_11 = history["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| history_recommended(entry) == "1.1.0")
        .expect("推荐 1.1.0 的历史条目");
    restore_history(&iso, entry_11["id"].as_str().expect("entry id"));
    let check_current = upstream_check(&iso);
    assert_eq!(
        upstream_item(&check_current, "up-kit")["status"],
        "upToDate"
    );

    json_stdout(
        &confirm::write(|| run(&["library-delete", "up-kit", "--json"], &iso)),
        "library-delete whole up-kit",
    );
    let trash = trash_items(&iso);
    let whole_id = trash
        .iter()
        .find(|entry| entry["kind"] == "skill" && entry["skill"] == "up-kit")
        .expect("up-kit 整体回收站项")["id"]
        .as_str()
        .expect("id")
        .to_string();
    restore_trash(&iso, &whole_id);
    let check_whole = upstream_check(&iso);
    let item = upstream_item(&check_whole, "up-kit");
    assert_eq!(
        item["status"], "upToDate",
        "整体恢复后来源状态应仍可用：{item}"
    );
}

#[test]
fn s3_mcp_delete_and_restore_only_suggest_uninstall_or_rewrite() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    fresh_library(&iso, &["codex", "claudeCode"]);
    let home = iso.join("home");
    let codex_config = home.join(".codex/config.toml");
    let claude_config = home.join(".claude.json");
    write_file(&codex_config, "# 用户配置\nmodel = \"o3\"\n");
    write_file(
        &claude_config,
        "{\n  \"numStartups\": 1,\n  \"mcpServers\": {}\n}\n",
    );

    let secret_a = "FAKE-sm-int12-mcp-secret-a";
    add_library_mcp(
        &iso,
        "sm-mcp",
        &["--original"],
        "initial-secret-placeholder",
    );
    fill_mcp_secret(&iso, "sm-mcp", "SMINT12_MCP_SECRET", secret_a);
    let write_args = ["--target", "sm-mcp=codex", "--target", "sm-mcp=claudeCode"];
    let planned = mcp_preview(&iso, &write_args);
    let written = mcp_confirm(&iso, &write_args, &planned);
    assert_eq!(written["summary"]["succeeded"], 2, "{written}");
    let codex_bytes = fs::read(&codex_config).unwrap();
    let claude_bytes = fs::read(&claude_config).unwrap();
    let installs_path = iso.join("data/library-mcp-installs.json");
    let installs_bytes = fs::read(&installs_path).unwrap();
    let records = mcp_install_records(&iso, "sm-mcp");
    assert_eq!(
        records.len(),
        2,
        "应有 codex 与 claudeCode 两条写入记录：{records:?}"
    );

    let mut problems = Vec::new();
    let removed_output = confirm::write(|| run(&["remove-library-mcp", "sm-mcp", "--json"], &iso));
    let removed = json_stdout(&removed_output, "remove-library-mcp");
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_bytes,
        "删除 MCP 不得改 Codex 配置"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_bytes,
        "删除 MCP 不得改 Claude 配置"
    );
    assert_eq!(
        fs::read(&installs_path).unwrap(),
        installs_bytes,
        "删除 MCP 不得改安装记录"
    );
    expect_mcp_impact(
        &mut problems,
        &removed,
        "remove-library-mcp",
        "sm-mcp",
        &records,
        "library-mcp-distribute --remove",
    );

    let remove_args = ["--remove", "sm-mcp=codex", "--remove", "sm-mcp=claudeCode"];
    let remove_preview = mcp_preview(&iso, &remove_args);
    for id in ["sm-mcp@codex", "sm-mcp@claudeCode"] {
        let entry = mcp_item(&remove_preview, id);
        assert_eq!(entry["action"], "remove", "{entry}");
        assert_eq!(entry["status"], "ready", "{entry}");
        assert_eq!(entry["defaultSelected"], false, "{entry}");
    }

    let restored = restore_trash(&iso, "mcp:sm-mcp");
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_bytes,
        "恢复 MCP 不得改 Codex 配置"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_bytes,
        "恢复 MCP 不得改 Claude 配置"
    );
    expect_mcp_impact(
        &mut problems,
        &restored,
        "library-trash-restore mcp",
        "sm-mcp",
        &records,
        "library-mcp-distribute --target",
    );
    let settled = mcp_preview(&iso, &write_args);
    for id in ["sm-mcp@codex", "sm-mcp@claudeCode"] {
        let entry = mcp_item(&settled, id);
        assert_eq!(entry["action"], "keep", "{entry}");
        assert_eq!(entry["status"], "unchanged", "{entry}");
    }

    json_stdout(
        &confirm::write(|| run(&["remove-library-mcp", "sm-mcp", "--json"], &iso)),
        "remove before changing args",
    );
    add_library_mcp(&iso, "sm-mcp", &["--changed"], "changed-secret-placeholder");
    fill_mcp_secret(&iso, "sm-mcp", "SMINT12_MCP_SECRET", secret_a);
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_bytes,
        "改定义不得改 Codex 配置"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_bytes,
        "改定义不得改 Claude 配置"
    );
    let output = run(
        &["library-state-history", "--mcp", "sm-mcp", "--json"],
        &iso,
    );
    let history = json_stdout(&output, "library-state-history mcp");
    let original = history["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| entry["value"]["args"] == json!(["--original"]))
        .unwrap_or_else(|| panic!("应有原始参数的历史条目：{history}"));
    let restored_state = restore_history(&iso, original["id"].as_str().expect("entry id"));
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_bytes,
        "历史恢复不得改 Codex 配置"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_bytes,
        "历史恢复不得改 Claude 配置"
    );
    expect_mcp_impact(
        &mut problems,
        &restored_state,
        "library-state-restore mcp",
        "sm-mcp",
        &records,
        "library-mcp-distribute --target",
    );

    json_stdout(
        &confirm::write(|| run(&["remove-library-mcp", "sm-mcp", "--json"], &iso)),
        "remove before changed re-add",
    );
    add_library_mcp(&iso, "sm-mcp", &["--changed"], "changed-secret-placeholder");
    fill_mcp_secret(&iso, "sm-mcp", "SMINT12_MCP_SECRET", secret_a);
    let rewrite = mcp_preview(&iso, &write_args);
    for id in ["sm-mcp@codex", "sm-mcp@claudeCode"] {
        let entry = mcp_item(&rewrite, id);
        assert_eq!(entry["action"], "update", "{entry}");
        assert_eq!(entry["status"], "ready", "{entry}");
    }
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_bytes,
        "重写预览不得改 Codex 配置"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_bytes,
        "重写预览不得改 Claude 配置"
    );

    json_stdout(
        &confirm::write(|| run(&["remove-library-mcp", "sm-mcp", "--json"], &iso)),
        "remove before purge",
    );
    let purge = json_stdout(
        &run_at(&["library-purge", "--json"], &iso, 31),
        "library-purge mcp preview",
    );
    let purge_id = purge["previewId"].as_str().expect("purge previewId");
    let now = at_days(31);
    let confirmed = confirm::write(|| {
        run_with_env(
            &["library-purge", "--preview-id", purge_id, "--json"],
            &iso,
            &[("SKILLS_MANAGER_TEST_NOW", now.as_str())],
        )
    });
    json_stdout(&confirmed, "library-purge mcp confirm");
    assert_eq!(
        fs::read(&codex_config).unwrap(),
        codex_bytes,
        "清理不得改 Codex 配置"
    );
    assert_eq!(
        fs::read(&claude_config).unwrap(),
        claude_bytes,
        "清理不得改 Claude 配置"
    );
    assert_eq!(
        fs::read(&installs_path).unwrap(),
        installs_bytes,
        "清理不得改安装记录"
    );
    let remove_after_purge = mcp_preview(&iso, &remove_args);
    for id in ["sm-mcp@codex", "sm-mcp@claudeCode"] {
        let entry = mcp_item(&remove_after_purge, id);
        assert_eq!(entry["action"], "remove", "{entry}");
        assert_eq!(entry["status"], "ready", "{entry}");
        assert_eq!(entry["defaultSelected"], false, "{entry}");
    }

    assert!(
        problems.is_empty(),
        "MCP 删除/恢复应只给出卸载或重写建议：{}",
        problems.join("\n")
    );
}

#[test]
fn s4_ai_classify_leaves_self_managed_installs_and_skips_locked_on_upstream() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    fresh_library(&iso, &["cursor", "opencode"]);
    let git_home = iso.join("githome");
    let repo = iso.join("inbox/ai-repo");
    init_git_repo(&repo, &git_home);
    write_repo_file(
        &repo,
        "skills/ai-kit/SKILL.md",
        &upstream_skill_md("ai-kit", "1.0.0", "V1"),
    );
    commit_git_repo(&repo, &git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&iso, &format!("{url}/tree/main/skills"), "ai-kit");
    for target in ["cursor", "opencode"] {
        verify_revision(&iso, &r1, target);
    }
    install_copy_confirmed(&iso, "ai-kit", &["cursor", "opencode"]);

    let x_dir = skill_dir(&iso, "cursor", "ai-kit");
    let z_dir = skill_dir(&iso, "opencode", "ai-kit");
    hand_edit(&x_dir, "X 本机修改");
    hand_edit(&z_dir, "Z 本机自管");
    json_stdout(
        &confirm::write(|| {
            run(
                &[
                    "library-local-keep",
                    "ai-kit",
                    "--target",
                    "opencode",
                    "--json",
                ],
                &iso,
            )
        }),
        "library-local-keep ai-kit",
    );
    for target in ["cursor", "opencode"] {
        json_stdout(
            &confirm::write(|| run(&["harness-category-link", target, "开发", "--json"], &iso)),
            "harness-category-link 开发",
        );
    }
    let x_before = full_snapshot(&x_dir, &[]);
    let z_before = full_snapshot(&z_dir, &[]);
    let edits_before = fs::read(iso.join("data/local-edits/state.json")).unwrap();
    let installs_before = fs::read(iso.join("data/library-installs.json")).unwrap();

    let server = LocalOpenAi::start();
    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    configure_ai(&iso, &server.endpoint());
    let output = confirm::write(|| run(&["library-ai-classify", "ai-kit", "--json"], &iso));
    let classified = json_stdout(&output, "library-ai-classify ai-kit");
    assert_eq!(
        classified["results"][0]["outcome"], "classified",
        "{classified}"
    );
    let shown = show_json(&iso, "ai-kit");
    assert!(
        shown["categories"]
            .as_array()
            .expect("categories")
            .iter()
            .any(|category| category["name"] == "开发"),
        "ai-kit 应分入开发：{shown}"
    );
    assert_eq!(full_snapshot(&x_dir, &[]), x_before, "AI 分类不得改 X");
    assert_eq!(full_snapshot(&z_dir, &[]), z_before, "AI 分类不得改 Z");
    assert_eq!(
        fs::read(iso.join("data/local-edits/state.json")).unwrap(),
        edits_before
    );
    assert_eq!(
        fs::read(iso.join("data/library-installs.json")).unwrap(),
        installs_before
    );

    let output = run(&["library-link-distribute", "--json"], &iso);
    let linked = json_stdout(&output, "library-link-distribute");
    for (target, state, label) in [
        ("cursor", "localModified", "本机已修改"),
        ("opencode", "kept", "本机自管"),
    ] {
        let entry = linked["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|entry| entry["skill"] == "ai-kit" && entry["target"] == target)
            .unwrap_or_else(|| panic!("关联分发应列出 ai-kit@{target}：{linked}"));
        assert_eq!(entry["selectable"], false, "{entry}");
        assert_eq!(entry["defaultSelected"], false, "{entry}");
        assert_eq!(entry["localEdit"]["state"], state, "{entry}");
        assert!(
            entry["reason"]
                .as_str()
                .expect("link guard reason")
                .contains(label),
            "关联分发 {target} 应说明 {label}：{entry}"
        );
    }

    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "ai-kit",
                "--category",
                "开发",
                "--json",
            ],
            &iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "library-category-set lock")["status"],
        "updated"
    );
    let request_count = server.requests().len();

    write_repo_file(
        &repo,
        "skills/ai-kit/SKILL.md",
        &upstream_skill_md("ai-kit", "1.1.0", "V2"),
    );
    commit_git_repo(&repo, &git_home);
    let _r2 = import_upstream_update_flow(&iso, "ai-kit", "cursor");
    assert_eq!(
        server.requests().len(),
        request_count,
        "锁定分类的上游导入不得产生新的 AI 请求"
    );
    // 上游换了内容后显式要求分类，锁定仍须生效。
    server.push(local_openai::classify_reply(&["文档"], &[], 0.95));
    let output = run(&["library-ai-classify", "ai-kit", "--json"], &iso);
    assert_eq!(
        json_stdout(&output, "锁定后 library-ai-classify")["results"][0]["outcome"],
        "skippedLocked"
    );
    assert_eq!(
        server.requests().len(),
        request_count,
        "锁定的 Skill 不得发起 AI 请求"
    );
    let shown = show_json(&iso, "ai-kit");
    let categories = shown["categories"].as_array().expect("categories");
    assert_eq!(categories.len(), 1, "分类应仍只有开发：{shown}");
    assert_eq!(categories[0]["name"], "开发");
    assert_eq!(categories[0]["locked"], true);
    assert_eq!(full_snapshot(&x_dir, &[]), x_before, "上游导入不得改 X");
    assert_eq!(full_snapshot(&z_dir, &[]), z_before, "上游导入不得改 Z");
}

#[test]
fn s5_local_only_data_stays_out_of_backup_and_sync() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );

    let iso_a = isolated_instance(temp.path(), "iso-a");
    let legacy_skill = iso_a.join("hub/pdf-tools");
    fs::create_dir_all(&legacy_skill).unwrap();
    fs::write(
        legacy_skill.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.0.0\"\n---\n\n正文。\n",
    )
    .unwrap();
    let legacy_skills = iso_a.join("home/.codex/skills");
    fs::create_dir_all(&legacy_skills).unwrap();
    fs::write(
        iso_a.join("data/state.json"),
        serde_json::to_vec_pretty(&json!({"agents": [{
            "id": format!("custom:{}", legacy_skills.display()),
            "name": "Codex Custom",
            "type": "custom",
            "skillsPath": legacy_skills.to_string_lossy(),
        }]}))
        .unwrap(),
    )
    .unwrap();

    let first_preview = preview_json(&iso_a);
    let first_preview_id = first_preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let first_manifest = backup_manifest(&first_preview);
    let first_fingerprint = first_manifest["legacyFingerprint"]
        .as_str()
        .expect("legacyFingerprint")
        .to_string();
    let excluded = first_manifest["excluded"].as_array().expect("excluded");
    for expected in [
        "local-edits",
        "library-mcp-installs.json",
        "library-mcp-local.json",
        "library-ai.json",
        "library",
    ] {
        assert!(
            excluded.iter().any(|entry| entry == expected),
            "首份迁移 manifest excluded 应列出 {expected}：{excluded:?}"
        );
    }
    let output = confirm::write(|| {
        run(
            &[
                "migration-confirm",
                "--preview-id",
                &first_preview_id,
                "--json",
            ],
            &iso_a,
        )
    });
    assert_eq!(
        json_stdout(&output, "migration-confirm A")["status"],
        "migrated"
    );

    let iso_b = isolated_instance(temp.path(), "iso-b");
    initialize_library(&iso_b);
    for iso in [&iso_a, &iso_b] {
        configure_sync(iso, &s3.endpoint);
    }

    add_agent(&iso_a, "codex");
    add_agent(&iso_a, "cursor");
    let shown_a = show_json(&iso_a, "pdf-tools");
    let r1 = recommended_revision(&shown_a);
    verify_revision(&iso_a, &r1, "cursor");
    install_copy_confirmed(&iso_a, "pdf-tools", &["cursor"]);
    let install_dir = skill_dir(&iso_a, "cursor", "pdf-tools");
    hand_edit(&install_dir, "A 本机自管标记");
    json_stdout(
        &confirm::write(|| {
            run(
                &[
                    "library-local-keep",
                    "pdf-tools",
                    "--target",
                    "cursor",
                    "--json",
                ],
                &iso_a,
            )
        }),
        "A library-local-keep",
    );
    let r11 = add_skill(&iso_a, "pdf-tools", "1.1.0", "s5-r11", true);
    verify_revision(&iso_a, &r11, "cursor");
    json_stdout(
        &confirm::write(|| {
            run(
                &[
                    "library-delete",
                    "pdf-tools",
                    "--variant",
                    "general",
                    "--version",
                    "1.1.0",
                    "--json",
                ],
                &iso_a,
            )
        }),
        "A library-delete version",
    );
    let _history = skill_history(&iso_a, "pdf-tools");

    let secret_a = "FAKE-sm-int12-sync-secret-A";
    add_library_mcp(&iso_a, "sync-mcp", &["--sync"], "initial-sync-secret");
    fill_mcp_secret(&iso_a, "sync-mcp", "SMINT12_MCP_SECRET", secret_a);
    let codex_a = iso_a.join("home/.codex/config.toml");
    write_file(&codex_a, "# A 用户配置\nmodel = \"o3\"\n");
    let write_a_args = ["--target", "sync-mcp=codex"];
    let planned = mcp_preview(&iso_a, &write_a_args);
    mcp_confirm(&iso_a, &write_a_args, &planned);

    let ai = LocalOpenAi::start();
    let ai_endpoint = ai.endpoint();
    configure_ai(&iso_a, &ai_endpoint);
    ai.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    json_stdout(
        &confirm::write(|| run(&["library-ai-classify", "pdf-tools", "--json"], &iso_a)),
        "A library-ai-classify",
    );

    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    add_agent(&iso_b, "codex");
    let secret_b = "FAKE-sm-int12-sync-secret-B";
    fill_mcp_secret(&iso_b, "sync-mcp", "SMINT12_MCP_SECRET_B", secret_b);
    let codex_b = iso_b.join("home/.codex/config.toml");
    write_file(&codex_b, "# B 用户配置\nmodel = \"o3\"\n");
    let write_b_args = ["--target", "sync-mcp=codex"];
    let planned = mcp_preview(&iso_b, &write_b_args);
    mcp_confirm(&iso_b, &write_b_args, &planned);
    let codex_b_bytes = fs::read(&codex_b).unwrap();

    let prefix = s3.bucket_dir(BUCKET).join("skills-manager-v2");
    let object_keys: Vec<String> = files_under(&prefix)
        .into_iter()
        .map(|path| {
            format!(
                "skills-manager-v2/{}",
                path.strip_prefix(&prefix)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            )
        })
        .collect();
    assert!(!object_keys.is_empty(), "同步后桶内应有对象");
    for key in &object_keys {
        assert!(
            key == "skills-manager-v2/format.json"
                || key.starts_with("skills-manager-v2/revisions/")
                || key.starts_with("skills-manager-v2/devices/")
                || key.starts_with("skills-manager-v2/meta/")
                || key.starts_with("skills-manager-v2/history/")
                || key.starts_with("skills-manager-v2/usage/"),
            "对象键不在产品 v2 前缀清单内：{key}"
        );
    }
    let corpus = bucket_corpus(&prefix);
    let forbidden = [
        "local-edits".to_string(),
        "library-mcp-installs".to_string(),
        "filledAt".to_string(),
        "writtenAt".to_string(),
        "entryFingerprint".to_string(),
        secret_a.to_string(),
        secret_b.to_string(),
        codex_a.to_string_lossy().to_string(),
        codex_b.to_string_lossy().to_string(),
        install_dir.to_string_lossy().to_string(),
        ai_endpoint.clone(),
        AI_MODEL.to_string(),
        AI_KEY.to_string(),
        "library-ai".to_string(),
    ];
    for needle in forbidden {
        assert!(
            !corpus_contains(&corpus, &needle),
            "同步对象明文不得包含 {needle}"
        );
    }

    assert!(
        !iso_b.join("data/local-edits").exists(),
        "B 不得复制 local-edits"
    );
    assert!(
        !iso_b.join("data/library-ai.json").exists(),
        "B 不得复制 library-ai.json"
    );
    let b_installs_text = fs::read_to_string(iso_b.join("data/library-mcp-installs.json"))
        .expect("B 自己的 MCP 安装记录");
    let b_installs: Value = serde_json::from_str(&b_installs_text).unwrap();
    let b_records = b_installs["installs"].as_array().expect("installs");
    assert_eq!(
        b_records.len(),
        1,
        "B 只应有自己的 MCP 写入记录：{b_installs}"
    );
    assert!(
        b_records[0]["configPath"]
            .as_str()
            .expect("configPath")
            .starts_with(&iso_b.to_string_lossy().as_ref()),
        "B 记录不得含 A 的配置路径：{b_installs}"
    );
    assert!(
        !b_installs_text.contains(&codex_a.to_string_lossy().as_ref()),
        "B 安装记录不得含 A 配置路径"
    );

    json_stdout(
        &confirm::write(|| run(&["remove-library-mcp", "sync-mcp", "--json"], &iso_a)),
        "A remove sync-mcp",
    );
    sync_ok(&iso_a, "A 删除 MCP 后同步");
    sync_ok(&iso_b, "B 应用 MCP 删除");
    assert_eq!(
        fs::read(&codex_b).unwrap(),
        codex_b_bytes,
        "同步删除不得改 B 的 Codex 配置"
    );
    let list = json_stdout(
        &run(&["list-library-mcp", "--json"], &iso_b),
        "B list-library-mcp",
    );
    assert!(
        !list
            .as_array()
            .expect("list")
            .iter()
            .any(|server| server["name"] == "sync-mcp"),
        "B 资源库应不再有 sync-mcp：{list}"
    );
    let remove_preview = mcp_preview(&iso_b, &["--remove", "sync-mcp=codex"]);
    let removal = mcp_item(&remove_preview, "sync-mcp@codex");
    assert_eq!(removal["action"], "remove");
    assert_eq!(removal["status"], "ready");
    assert_eq!(removal["defaultSelected"], false);

    let rollback = confirm::write(|| run(&["migration-rollback", "--yes", "--json"], &iso_a));
    assert_eq!(
        json_stdout(&rollback, "A migration-rollback")["status"],
        "rolledBack"
    );
    let second_preview = preview_json(&iso_a);
    let second_manifest = backup_manifest(&second_preview);
    assert_eq!(
        second_manifest["legacyFingerprint"],
        json!(first_fingerprint),
        "新版本地文件不得改变 legacyFingerprint"
    );
    assert_eq!(
        second_preview["backup"]["reused"], true,
        "指纹未变必须复用第一份备份：{second_preview}"
    );
}

fn impact_entry<'a>(outcome: &'a Value, target: &str) -> &'a Value {
    outcome["harnessImpact"]
        .as_array()
        .unwrap_or_else(|| panic!("应有 harnessImpact 数组：{outcome}"))
        .iter()
        .find(|entry| entry["target"] == target)
        .unwrap_or_else(|| panic!("harnessImpact 应含 {target}：{outcome}"))
}

/// 本机已修改或自管的安装：影响列表要说明保护状态，并指向处理本机修改的命令，
/// 不能像普通安装那样建议分发或更新；未修改的安装保持原建议。
fn assert_guarded_impact(outcome: &Value, label: &str, normal_next: &str) {
    for (target, state, state_label) in [
        ("cursor", "localModified", "本机已修改"),
        ("opencode", "kept", "本机自管"),
    ] {
        let entry = impact_entry(outcome, target);
        assert_eq!(
            entry["localEdit"]["state"], state,
            "{label}：{target} 应带保护状态：{entry}"
        );
        assert!(
            entry["reason"]
                .as_str()
                .is_some_and(|reason| reason.contains(state_label)),
            "{label}：{target} 应说明 {state_label}：{entry}"
        );
        assert_eq!(
            entry["next"], "library-local-edits --skill notes-kit",
            "{label}：{target} 应先处理本机修改：{entry}"
        );
    }
    let normal = impact_entry(outcome, "trae");
    assert_eq!(normal["next"], normal_next, "{label}：{normal}");
    assert!(normal.get("localEdit").is_none(), "{label}：{normal}");
    assert!(normal.get("reason").is_none(), "{label}：{normal}");
}

#[test]
fn s6_restore_impact_reports_local_edit_guard() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    let targets = ["cursor", "trae", "opencode"];
    fresh_library(&iso, &targets);
    let r1 = add_skill(&iso, "notes-kit", "1.0.0", "s6-r1", false);
    let r2 = add_skill(&iso, "notes-kit", "1.1.0", "s6-r2", true);
    for target in targets {
        verify_revision(&iso, &r1, target);
        verify_revision(&iso, &r2, target);
    }
    // 先记下推荐 1.1.0 的历史，再退回 1.0.0 安装，恢复该历史即会推进推荐。
    recommend_revision(&iso, "notes-kit", &r2);
    recommend_revision(&iso, "notes-kit", &r1);
    install_copy_confirmed(&iso, "notes-kit", &targets);

    let x_dir = skill_dir(&iso, "cursor", "notes-kit");
    let z_dir = skill_dir(&iso, "opencode", "notes-kit");
    hand_edit(&x_dir, "X 本机修改");
    hand_edit(&z_dir, "Z 本机自管");
    json_stdout(
        &confirm::write(|| {
            run(
                &[
                    "library-local-keep",
                    "notes-kit",
                    "--target",
                    "opencode",
                    "--json",
                ],
                &iso,
            )
        }),
        "library-local-keep",
    );
    let x_before = full_snapshot(&x_dir, &[]);
    let z_before = full_snapshot(&z_dir, &[]);

    json_stdout(
        &confirm::write(|| run(&["library-delete", "notes-kit", "--json"], &iso)),
        "library-delete notes-kit",
    );
    let restored = restore_trash(&iso, "skill:notes-kit");
    assert_guarded_impact(&restored, "回收站恢复", "library-distribute notes-kit");

    let history = skill_history(&iso, "notes-kit");
    let entry = history["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .find(|entry| !entry["value"].is_null() && history_recommended(entry) == "1.1.0")
        .unwrap_or_else(|| panic!("应有推荐 1.1.0 的历史条目：{history}"));
    let restored = restore_history(&iso, entry["id"].as_str().expect("entry id"));
    assert_guarded_impact(&restored, "历史恢复", "library-update --skill notes-kit");

    assert_eq!(full_snapshot(&x_dir, &[]), x_before, "恢复不得改 X");
    assert_eq!(full_snapshot(&z_dir, &[]), z_before, "恢复不得改 Z");
}
