//! 工单 23：上游更新检查与批量更新（T2 CLI 验收）。

use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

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

fn run(args: &[&str], iso: &Path) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.output().expect("启动程序失败")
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
    git_home: PathBuf,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let hub = iso.join("hub/pdf-tools");
    fs::create_dir_all(&hub).unwrap();
    fs::write(
        hub.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n",
    )
    .unwrap();

    let mut agents = Vec::new();
    for (target, name, leaf) in [
        ("opencode", "OpenCode", ".config/opencode/skills"),
        ("trae", "Trae", ".trae/skills"),
        ("cursor", "Cursor", ".cursor/skills"),
    ] {
        let skills = iso.join("home").join(leaf);
        agents.push(json!({
            "id": format!("{target}:{}", skills.display()),
            "name": name,
            "type": target,
            "skillsPath": skills.to_string_lossy(),
        }));
    }
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&json!({ "agents": agents })).unwrap(),
    )
    .unwrap();
    let git_home = iso.join("githome");
    Fixture {
        iso,
        git_home,
        _temp: temp,
    }
}

fn migrate(iso: &Path) {
    let output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = run(
        &["migration-confirm", "--preview-id", preview_id, "--json"],
        iso,
    );
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
}

fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) && !text.starts_with('/') {
        format!("file:///{text}")
    } else {
        format!("file://{text}")
    }
}

fn git_output(args: &[&str], git_home: &Path) -> Output {
    fs::create_dir_all(git_home).unwrap();
    let gitconfig = git_home.join(".gitconfig");
    if !gitconfig.exists() {
        fs::write(&gitconfig, "").unwrap();
    }
    Command::new("git")
        .args(args)
        .env("HOME", git_home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", &gitconfig)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("启动 git 失败")
}

fn git_ok(args: &[&str], git_home: &Path) -> String {
    let output = git_output(args, git_home);
    assert!(
        output.status.success(),
        "git {:?} 应成功：{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write_repo_file(repo: &Path, relative: &str, content: &str) {
    let path = repo.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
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

fn import_git_skill(iso: &Path, url: &str, select_path: &str) -> String {
    let output = run(
        &["library-import", url, "--select", select_path, "--json"],
        iso,
    );
    let outcome = json_stdout(&output, "library-import git");
    let imported = outcome["imported"].as_array().expect("imported");
    assert_eq!(imported.len(), 1, "应恰好导入一项：{outcome}");
    imported[0]["revision"]
        .as_str()
        .expect("导入修订")
        .to_string()
}

fn check(iso: &Path, extra_args: &[&str]) -> Value {
    let mut args = vec!["library-upstream-check".to_string()];
    args.extend(extra_args.iter().map(|arg| (*arg).to_string()));
    args.push("--json".to_string());
    let output = run_owned(&args, iso);
    json_stdout(&output, "library-upstream-check")
}

fn confirm(iso: &Path, preview_id: &str, extra_args: &[&str]) -> Value {
    let mut args = vec![
        "library-upstream-check".to_string(),
        "--preview-id".to_string(),
        preview_id.to_string(),
    ];
    args.extend(extra_args.iter().map(|arg| (*arg).to_string()));
    args.push("--json".to_string());
    let output = run_owned(&args, iso);
    json_stdout(&output, "library-upstream-check confirm")
}

fn verify_manual(iso: &Path, revision: &str, target: &str, verdict: &str) {
    let output = run(
        &[
            "library-verify",
            revision,
            "--target",
            target,
            "--manual",
            verdict,
            "--json",
        ],
        iso,
    );
    assert!(
        output.status.success(),
        "library-verify 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn show(iso: &Path, skill: &str) -> Value {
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

fn recommended(iso: &Path, skill: &str) -> Value {
    general_variant(&show(iso, skill))["recommended"].clone()
}

fn notes_skill_md(version: &str, body: &str) -> String {
    format!("---\nname: notes-kit\ndescription: Notes\nversion: \"{version}\"\n---\n\n{body}\n")
}

#[test]
fn upstream_update_imports_new_version_and_advances_recommendation_after_verification() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/notes-repo");
    init_git_repo(&repo, &fix.git_home);
    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.0.0", "V1"),
    );
    let c1 = commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "notes-kit");
    verify_manual(&fix.iso, &r1, "cursor", "passed");

    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.1.0", "V2"),
    );
    write_repo_file(&repo, "skills/notes-kit/extra.md", "extra\n");
    let c2 = commit_git_repo(&repo, &fix.git_home);

    let preview = check(&fix.iso, &[]);
    assert!(
        preview["previewId"]
            .as_str()
            .expect("previewId")
            .starts_with("up-"),
        "previewId 应以 up- 开头：{preview}"
    );
    assert_eq!(preview["executed"], false);
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 1, "应只有 notes-kit 一项：{preview}");
    let item = &items[0];
    assert_eq!(item["id"], "notes-kit/general");
    assert_eq!(item["skill"], "notes-kit");
    assert_eq!(item["variant"], "general");
    assert_eq!(item["status"], "updateAvailable");
    assert_eq!(item["current"]["revision"], r1);
    assert_eq!(item["current"]["version"], "1.0.0");
    assert_eq!(item["upstream"]["commit"], c2);
    assert_eq!(item["upstream"]["version"], "1.1.0");
    assert_eq!(item["upstream"]["inLibrary"], false);
    assert_eq!(item["selectable"], true);
    assert_eq!(item["defaultSelected"], true);
    assert!(
        item["added"]
            .as_array()
            .expect("added")
            .iter()
            .any(|path| path == "extra.md"),
        "added 应含 extra.md：{item}"
    );
    assert!(
        item["modified"]
            .as_array()
            .expect("modified")
            .iter()
            .any(|diff| diff["path"] == "SKILL.md"),
        "modified 应含 SKILL.md：{item}"
    );
    assert_eq!(item["source"]["sourceUrl"], url);
    assert_eq!(item["source"]["relativePath"], "skills/notes-kit");
    assert_eq!(item["source"]["commit"], c1);
    let r2 = item["upstream"]["revision"]
        .as_str()
        .expect("upstream revision")
        .to_string();

    let first_id = preview["previewId"]
        .as_str()
        .expect("previewId")
        .to_string();
    let confirmed = confirm(&fix.iso, &first_id, &[]);
    assert_eq!(confirmed["executed"], true);
    let item = &confirmed["items"].as_array().expect("items")[0];
    assert_eq!(item["result"]["status"], "imported");
    let after = show(&fix.iso, "notes-kit");
    let variant = general_variant(&after);
    let version = variant["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .find(|entry| entry["version"] == "1.1.0")
        .expect("1.1.0 版本");
    let revision = version["revisions"]
        .as_array()
        .expect("revisions")
        .iter()
        .find(|entry| entry["revision"] == r2)
        .expect("r2 修订");
    assert_eq!(
        revision["origins"][0]["source"]["commit"], c2,
        "r2 origin 应记录新提交：{revision}"
    );
    assert_eq!(variant["recommended"]["revision"], r1);

    verify_manual(&fix.iso, &r2, "cursor", "passed");
    let second = check(&fix.iso, &[]);
    let item = &second["items"].as_array().expect("items")[0];
    assert_eq!(item["status"], "updateAvailable");
    assert_eq!(item["upstream"]["inLibrary"], true);
    assert_eq!(item["upstream"]["passedTargets"], json!(["cursor"]));
    assert_eq!(item["defaultSelected"], true);

    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let confirmed = confirm(&fix.iso, &second_id, &[]);
    let item = &confirmed["items"].as_array().expect("items")[0];
    assert_eq!(item["result"]["status"], "advanced");
    assert_eq!(item["result"]["recommended"]["revision"], r2);
    let recommended = recommended(&fix.iso, "notes-kit");
    assert_eq!(recommended["revision"], r2);
    assert_eq!(recommended["version"], "1.1.0");
    assert_eq!(recommended["mode"], "manual");
}
