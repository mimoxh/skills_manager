//! 工单 23：上游更新检查与批量更新（T2 CLI 验收）。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

#[path = "support/disk_names.rs"]
mod disk_names;

use native_path::COPY_ONLY;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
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

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Symlink(String),
}

fn full_snapshot(root: &Path, exclude: &[&str]) -> std::collections::BTreeMap<String, SnapEntry> {
    fn walk(
        dir: &Path,
        root: &Path,
        exclude: &[&str],
        out: &mut std::collections::BTreeMap<String, SnapEntry>,
    ) {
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
    let mut out = std::collections::BTreeMap::new();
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

fn run_with_git_trace(args: &[&str], iso: &Path, trace: &Path) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("GIT_TRACE", trace)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    command.entry_output().expect("启动程序失败")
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
    let output = confirm::write(|| run_owned(&args, iso));
    json_stdout(&output, "library-upstream-check confirm")
}

fn verify_manual(iso: &Path, revision: &str, target: &str, verdict: &str) {
    let output = confirm::write(|| {
        run(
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
        )
    });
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

/// 上游新增了只差大小写的文件：磁盘不区分大小写时 Git 只检出一个，不得当成可用的更新。
#[test]
fn upstream_with_names_differing_only_in_case_is_not_offered_as_an_update() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/notes-repo");
    init_git_repo(&repo, &fix.git_home);
    write_repo_file(&repo, "skills/notes-kit/SKILL.md", &notes_skill_md("1.0.0", "V1"));
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "notes-kit");

    write_repo_file(&repo, "skills/notes-kit/SKILL.md", &notes_skill_md("1.1.0", "V2"));
    write_repo_file(&repo, "skills/notes-kit/a.md", "low");
    let repo_arg = repo.to_string_lossy().to_string();
    let git = |args: &[&str]| git_ok(&[&["-C", &repo_arg, "-c", "core.ignorecase=false"], args].concat(), &fix.git_home);
    git(&["add", "."]);
    let blob = git(&["hash-object", "-w", "skills/notes-kit/a.md"]);
    git(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},skills/notes-kit/A.md")]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-m", "v2"]);

    let preview = check(&fix.iso, &[]);
    let item = &preview["items"][0];
    if !cfg!(windows) && !disk_names::ignores_case(&fix.iso) {
        assert_eq!(item["selectable"], true, "区分大小写的磁盘不受影响：{item}");
        return;
    }
    let reason = item["reason"].as_str().unwrap();
    assert_eq!(item["status"], "failed", "{item}");
    assert!(reason.contains("A.md") && reason.contains("a.md"), "{reason}");
    assert_eq!(item["selectable"], false);
    assert_eq!(recommended(&fix.iso, "notes-kit")["revision"], r1);
}

fn kit_skill_md(name: &str, version: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: Kit\nversion: \"{version}\"\n---\n\n{body}\n")
}

#[test]
fn check_lists_each_source_status_and_only_runs_when_asked() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/abc-repo");
    init_git_repo(&repo, &fix.git_home);
    for name in ["a-kit", "b-kit", "c-kit"] {
        write_repo_file(
            &repo,
            &format!("skills/{name}/SKILL.md"),
            &kit_skill_md(name, "1.0.0", "V1"),
        );
    }
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);

    let d_repo = fix.iso.join("inbox/d-repo");
    init_git_repo(&d_repo, &fix.git_home);
    write_repo_file(
        &d_repo,
        "skills/d-kit/SKILL.md",
        &kit_skill_md("d-kit", "1.0.0", "D1"),
    );
    commit_git_repo(&d_repo, &fix.git_home);
    let d_url = file_url(&d_repo);

    let mut revisions = std::collections::BTreeMap::new();
    for name in ["a-kit", "b-kit", "c-kit"] {
        let revision = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), name);
        verify_manual(&fix.iso, &revision, "cursor", "passed");
        revisions.insert(name.to_string(), revision);
    }
    let d_revision = import_git_skill(&fix.iso, &format!("{d_url}/tree/main/skills"), "d-kit");
    verify_manual(&fix.iso, &d_revision, "cursor", "passed");

    write_repo_file(
        &repo,
        "skills/a-kit/SKILL.md",
        &kit_skill_md("a-kit", "1.0.0", "V2"),
    );
    commit_git_repo(&repo, &fix.git_home);

    let c_local = fix.iso.join("inbox/c-local");
    fs::create_dir_all(&c_local).unwrap();
    fs::write(
        c_local.join("SKILL.md"),
        kit_skill_md("c-kit", "1.0.1", "本机改写"),
    )
    .unwrap();
    let c_local_arg = c_local.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &c_local_arg, "--skill", "c-kit", "--json"],
            &fix.iso,
        )
    });
    let added = json_stdout(&output, "library-add c-kit local");
    let c_local_revision = added["revision"].as_str().expect("本机修订").to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "c-kit",
                "--revision",
                &c_local_revision,
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-recommend c-kit local");
    fs::remove_dir_all(&d_repo).unwrap();

    let trace_dir = fix.iso.join("trace");
    fs::create_dir_all(&trace_dir).unwrap();
    for (index, args) in [
        vec!["library-list", "--json"],
        vec!["library-show", "a-kit", "--json"],
        vec!["library-history", "a-kit", "--json"],
        vec!["library-installs", "--json"],
        vec!["library-update", "--json"],
    ]
    .iter()
    .enumerate()
    {
        let trace = trace_dir.join(format!("{index}.log"));
        let output = run_with_git_trace(args, &fix.iso, &trace);
        assert!(
            output.status.success(),
            "{args:?} 应成功：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!trace.exists(), "{args:?} 不应调用 git");
    }
    let check_trace = trace_dir.join("check.log");
    let traced_output = run_with_git_trace(
        &["library-upstream-check", "--json"],
        &fix.iso,
        &check_trace,
    );
    assert!(
        traced_output.status.success(),
        "带 GIT_TRACE 的检查应成功：{}",
        String::from_utf8_lossy(&traced_output.stderr)
    );
    assert!(check_trace.exists(), "手动检查应调用 git");
    let trace_text = fs::read_to_string(&check_trace).unwrap();
    assert!(
        trace_text.contains("clone"),
        "trace 应含 clone：{trace_text}"
    );

    let preview = check(&fix.iso, &[]);
    let items = preview["items"].as_array().expect("items");
    assert_eq!(items.len(), 4, "应恰好四个来源项：{preview}");
    let item = |skill: &str| {
        items
            .iter()
            .find(|item| item["skill"] == skill)
            .unwrap_or_else(|| panic!("缺少 {skill}：{preview}"))
    };
    let a = item("a-kit");
    assert_eq!(a["status"], "updateAvailable");
    assert_eq!(a["selectable"], true);
    let b = item("b-kit");
    assert_eq!(b["status"], "upToDate");
    assert!(!b["reason"].as_str().expect("b reason").is_empty());
    assert_eq!(b["upstream"]["revision"], b["current"]["revision"]);
    assert_eq!(b["selectable"], false);
    let c = item("c-kit");
    assert_eq!(c["status"], "locallyModified");
    assert_eq!(c["selectable"], false);
    assert!(
        c["reason"]
            .as_str()
            .expect("c reason")
            .contains("不是来自该来源"),
        "c-kit reason：{c}"
    );
    let d = item("d-kit");
    assert_eq!(d["status"], "failed");
    assert!(
        d["reason"]
            .as_str()
            .expect("d reason")
            .contains("Git 拉取失败"),
        "d-kit reason：{d}"
    );
    assert_eq!(d["upstream"], Value::Null);
    let selectable: Vec<&str> = items
        .iter()
        .filter(|item| item["selectable"] == true)
        .map(|item| item["skill"].as_str().unwrap())
        .collect();
    assert_eq!(selectable, vec!["a-kit"]);

    let output = run(&["library-upstream-check"], &fix.iso);
    assert!(
        output.status.success(),
        "人类输出检查应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut position = 0;
    for word in ["可更新", "已最新", "本机已修改", "失败"] {
        let found = stdout[position..]
            .find(word)
            .unwrap_or_else(|| panic!("人类输出缺少或顺序错误 {word}：{stdout}"));
        position += found + word.len();
    }
    assert!(stdout.contains("--preview-id"), "人类输出：{stdout}");

    assert_eq!(revisions.len(), 3);
}

fn revision_count(show: &Value) -> usize {
    general_variant(show)["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| version["revisions"].as_array().expect("revisions").len())
        .sum()
}

fn preview_item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items")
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

fn confirm_json_command(args: Vec<String>, iso: &Path, label: &str) -> Value {
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, &format!("{label} preview"));
    let preview_id = preview["previewId"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} 预览应含 previewId"));
    let confirm_output = confirm::write(|| run_owned(&confirm_args(args, preview_id), iso));
    json_stdout(&confirm_output, &format!("{label} confirm"))
}

fn install_skill_confirmed(iso: &Path, skill: &str, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), skill.to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    confirm_json_command(args, iso, "library-install")
}

fn pin_skill_current_confirmed(iso: &Path, skill: &str, target: &str) -> Value {
    confirm_json_command(
        vec![
            "library-pin".to_string(),
            skill.to_string(),
            "--target".to_string(),
            target.to_string(),
            "--json".to_string(),
        ],
        iso,
        "library-pin",
    )
}

fn list_installs(iso: &Path) -> Value {
    let output = run(&["library-installs", "--json"], iso);
    json_stdout(&output, "library-installs")
}

fn update_suggestion<'a>(listing: &'a Value, target: &str) -> Option<&'a Value> {
    listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions")
        .iter()
        .find(|suggestion| suggestion["target"] == target)
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

fn assert_points_to_revision(iso: &Path, path: &Path, revision: &str) {
    let content = iso
        .join("data/library/revisions")
        .join(revision_hex(revision))
        .join("content");
    let meta = fs::symlink_metadata(path).expect("安装路径应存在");
    if meta.file_type().is_symlink() {
        assert_eq!(
            fs::canonicalize(path).expect("安装路径应可规范化"),
            fs::canonicalize(&content).expect("修订内容应可规范化"),
            "{} 应指向 {revision}",
            path.display()
        );
    } else {
        assert_eq!(
            full_snapshot(path, &[]),
            full_snapshot(&content, &[]),
            "{} 内容应等于 {revision}",
            path.display()
        );
    }
}

#[test]
fn user_can_confirm_only_some_updates() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/pqr-repo");
    init_git_repo(&repo, &fix.git_home);
    for name in ["p-kit", "q-kit", "r-kit"] {
        write_repo_file(
            &repo,
            &format!("skills/{name}/SKILL.md"),
            &kit_skill_md(name, "1.0.0", "V1"),
        );
    }
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    for name in ["p-kit", "q-kit"] {
        let revision = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), name);
        verify_manual(&fix.iso, &revision, "cursor", "passed");
    }
    for name in ["p-kit", "q-kit"] {
        write_repo_file(
            &repo,
            &format!("skills/{name}/SKILL.md"),
            &kit_skill_md(name, "1.0.0", "V2"),
        );
    }
    commit_git_repo(&repo, &fix.git_home);

    let first = check(&fix.iso, &[]);
    let items = first["items"].as_array().expect("items");
    assert_eq!(items.len(), 2, "初始应只有 p/q 两项：{first}");
    for item in items {
        assert_eq!(item["status"], "updateAvailable");
        assert_eq!(item["defaultSelected"], true);
    }
    let first_id = first["previewId"].as_str().expect("previewId").to_string();
    let excludes = ["inbox/pqr-repo", "githome"];
    let before = full_snapshot(&fix.iso, &excludes);
    let output = run(
        &[
            "library-upstream-check",
            "--preview-id",
            &first_id,
            "--select",
            "nope/general",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("更新项不存在"),
        "stderr 应含「更新项不存在」：{stderr}"
    );
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &excludes),
        "不存在更新项必须零写入"
    );

    let r_revision = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "r-kit");
    verify_manual(&fix.iso, &r_revision, "cursor", "passed");
    let second = check(&fix.iso, &[]);
    assert_eq!(
        second["items"].as_array().expect("items").len(),
        3,
        "加入 r-kit 后应有三项：{second}"
    );
    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let before = full_snapshot(&fix.iso, &excludes);
    let output = run(
        &[
            "library-upstream-check",
            "--preview-id",
            &second_id,
            "--select",
            "r-kit/general",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("不可执行"),
        "stderr 应含「不可执行」：{stderr}"
    );
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &excludes),
        "不可执行更新项必须零写入"
    );

    let confirmed = confirm(&fix.iso, &second_id, &["--deselect", "q-kit/general"]);
    let items = confirmed["items"].as_array().expect("items");
    let item = |skill: &str| {
        items
            .iter()
            .find(|item| item["skill"] == skill)
            .unwrap_or_else(|| panic!("缺少 {skill}：{confirmed}"))
    };
    assert_eq!(item("p-kit")["result"]["status"], "imported");
    assert_eq!(item("q-kit")["result"]["status"], "skipped");
    assert_eq!(confirmed["summary"]["imported"], 1);
    assert!(
        confirmed["summary"]["skipped"].as_u64().expect("skipped") >= 2,
        "q-kit 与 r-kit 都应跳过：{confirmed}"
    );
    assert_eq!(revision_count(&show(&fix.iso, "q-kit")), 1);
    assert_eq!(revision_count(&show(&fix.iso, "p-kit")), 2);

    let again = check(&fix.iso, &[]);
    let q = again["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["skill"] == "q-kit")
        .expect("q-kit");
    assert_eq!(q["status"], "updateAvailable");
    assert_eq!(q["upstream"]["inLibrary"], false);
}

#[test]
fn advanced_recommendation_gives_follow_installs_update_suggestions_but_not_pinned() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/install-repo");
    init_git_repo(&repo, &fix.git_home);
    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.0.0", "V1"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "notes-kit");
    for target in ["opencode", "trae"] {
        verify_manual(&fix.iso, &r1, target, "passed");
    }
    let installed = install_skill_confirmed(&fix.iso, "notes-kit", &["opencode", "trae"]);
    assert_eq!(installed["executed"], true);
    let pinned = pin_skill_current_confirmed(&fix.iso, "notes-kit", "trae");
    assert_eq!(pinned["executed"], true);

    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.1.0", "V2"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let first = check(&fix.iso, &[]);
    let first_item = preview_item(&first, "notes-kit/general");
    let r2 = first_item["upstream"]["revision"]
        .as_str()
        .expect("r2")
        .to_string();
    let first_id = first["previewId"].as_str().expect("previewId").to_string();
    let confirmed = confirm(&fix.iso, &first_id, &[]);
    assert_eq!(
        preview_item(&confirmed, "notes-kit/general")["result"]["status"],
        "imported"
    );
    let listing = list_installs(&fix.iso);
    assert_eq!(
        listing["updateSuggestions"],
        json!([]),
        "推荐未推进时更新建议应为空：{listing}"
    );

    for target in ["opencode", "trae"] {
        verify_manual(&fix.iso, &r2, target, "passed");
    }
    let second = check(&fix.iso, &[]);
    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let confirmed = confirm(&fix.iso, &second_id, &[]);
    assert_eq!(
        preview_item(&confirmed, "notes-kit/general")["result"]["status"],
        "advanced"
    );

    let listing = list_installs(&fix.iso);
    let suggestions = listing["updateSuggestions"]
        .as_array()
        .expect("updateSuggestions");
    assert_eq!(suggestions.len(), 1, "更新建议应只含 opencode：{listing}");
    let opencode = update_suggestion(&listing, "opencode").expect("opencode 更新建议");
    assert_eq!(opencode["status"], "ready");
    assert_eq!(opencode["version"], "1.1.0");
    assert_eq!(opencode["revision"], json!(r2));
    assert!(
        update_suggestion(&listing, "trae").is_none(),
        "trae 已固定，不应出现更新建议：{listing}"
    );

    let output = run(&["library-update", "--json"], &fix.iso);
    let update = json_stdout(&output, "library-update preview");
    let opencode_item = preview_item(&update, "notes-kit@opencode");
    assert_eq!(opencode_item["action"], "update");
    let trae_item = preview_item(&update, "notes-kit@trae");
    assert_eq!(trae_item["action"], "keep");
    assert!(
        trae_item["reason"]
            .as_str()
            .expect("trae keep reason")
            .contains("已固定"),
        "trae keep reason：{trae_item}"
    );
}

#[test]
fn one_failing_source_does_not_block_other_sources() {
    let fix = fixture();
    migrate(&fix.iso);
    let mut imported = Vec::new();
    for (repo_name, skills) in [
        ("a-repo", vec!["a-kit"]),
        ("b-repo", vec!["b-kit"]),
        ("c-repo", vec!["c-kit", "c2-kit"]),
    ] {
        let repo = fix.iso.join(format!("inbox/{repo_name}"));
        init_git_repo(&repo, &fix.git_home);
        for skill in &skills {
            write_repo_file(
                &repo,
                &format!("skills/{skill}/SKILL.md"),
                &kit_skill_md(skill, "1.0.0", "V1"),
            );
        }
        commit_git_repo(&repo, &fix.git_home);
        let url = file_url(&repo);
        for skill in &skills {
            let revision = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), skill);
            verify_manual(&fix.iso, &revision, "cursor", "passed");
            imported.push((repo.clone(), (*skill).to_string(), revision));
        }
    }

    let a_repo = fix.iso.join("inbox/a-repo");
    write_repo_file(
        &a_repo,
        "skills/a-kit/SKILL.md",
        &kit_skill_md("a-kit", "1.1.0", "A2"),
    );
    commit_git_repo(&a_repo, &fix.git_home);
    fs::remove_dir_all(fix.iso.join("inbox/b-repo")).unwrap();
    let c_repo = fix.iso.join("inbox/c-repo");
    fs::remove_dir_all(c_repo.join("skills/c-kit")).unwrap();
    write_repo_file(
        &c_repo,
        "skills/c2-kit/SKILL.md",
        &kit_skill_md("c2-kit", "1.1.0", "C2"),
    );
    commit_git_repo(&c_repo, &fix.git_home);

    let first = check(&fix.iso, &[]);
    assert_eq!(first["executed"], false);
    let items = first["items"].as_array().expect("items");
    assert_eq!(items.len(), 4, "应恰好四项：{first}");
    let item = |skill: &str| {
        items
            .iter()
            .find(|item| item["skill"] == skill)
            .unwrap_or_else(|| panic!("缺少 {skill}：{first}"))
    };
    let a = item("a-kit");
    assert_eq!(a["status"], "updateAvailable");
    assert_eq!(a["selectable"], true);
    assert_eq!(a["defaultSelected"], true);
    let b = item("b-kit");
    assert_eq!(b["status"], "failed");
    assert!(
        b["reason"]
            .as_str()
            .expect("b reason")
            .contains("Git 拉取失败"),
        "b-kit reason：{b}"
    );
    let c = item("c-kit");
    assert_eq!(c["status"], "failed");
    assert!(
        c["reason"]
            .as_str()
            .expect("c reason")
            .contains("来源中已不存在"),
        "c-kit reason：{c}"
    );
    let c2 = item("c2-kit");
    assert_eq!(c2["status"], "updateAvailable");
    assert_eq!(c2["selectable"], true);
    assert_eq!(c2["defaultSelected"], true);

    let first_id = first["previewId"].as_str().expect("previewId").to_string();
    let second = check(&fix.iso, &[]);
    assert_eq!(
        second["previewId"], first_id,
        "同一状态下失败说明与预览编号应稳定"
    );
    let confirmed = confirm(&fix.iso, &first_id, &[]);
    assert_eq!(confirmed["executed"], true);
    let item = |skill: &str| preview_item(&confirmed, &format!("{skill}/general"));
    assert_eq!(item("a-kit")["result"]["status"], "imported");
    assert_eq!(item("c2-kit")["result"]["status"], "imported");
    assert_eq!(item("b-kit")["result"]["status"], "skipped");
    assert_eq!(item("c-kit")["result"]["status"], "skipped");
    assert_eq!(confirmed["summary"]["imported"], 2);
    assert_eq!(confirmed["summary"]["skipped"], 2);
    assert_eq!(revision_count(&show(&fix.iso, "a-kit")), 2);
    assert_eq!(revision_count(&show(&fix.iso, "c2-kit")), 2);
    assert_eq!(revision_count(&show(&fix.iso, "b-kit")), 1);
    assert_eq!(revision_count(&show(&fix.iso, "c-kit")), 1);
    for (_, _, revision) in imported {
        assert!(!revision.is_empty());
    }
}

#[test]
fn unverified_new_version_does_not_advance_and_old_version_keeps_serving() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/unverified-repo");
    init_git_repo(&repo, &fix.git_home);
    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.0.0", "V1"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "notes-kit");
    verify_manual(&fix.iso, &r1, "opencode", "passed");
    let installed = install_skill_confirmed(&fix.iso, "notes-kit", &["opencode"]);
    assert_eq!(installed["executed"], true);
    let install_path = fix.iso.join("home/.config/opencode/skills/notes-kit");
    assert_points_to_revision(&fix.iso, &install_path, &r1);

    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.1.0", "V2"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let first = check(&fix.iso, &[]);
    let first_item = preview_item(&first, "notes-kit/general");
    let r2 = first_item["upstream"]["revision"]
        .as_str()
        .expect("r2")
        .to_string();
    let first_id = first["previewId"].as_str().expect("previewId").to_string();
    let confirmed = confirm(&fix.iso, &first_id, &[]);
    assert_eq!(
        preview_item(&confirmed, "notes-kit/general")["result"]["status"],
        "imported"
    );

    assert_eq!(recommended(&fix.iso, "notes-kit")["revision"], json!(r1));
    let listing = list_installs(&fix.iso);
    assert_eq!(
        listing["updateSuggestions"],
        json!([]),
        "未验证的新版本不应产生更新建议：{listing}"
    );
    let output = run(&["library-update", "--json"], &fix.iso);
    let update = json_stdout(&output, "library-update preview");
    assert_eq!(
        preview_item(&update, "notes-kit@opencode")["action"],
        "keep"
    );
    assert_points_to_revision(&fix.iso, &install_path, &r1);

    let second = check(&fix.iso, &[]);
    let second_item = preview_item(&second, "notes-kit/general");
    assert_eq!(second_item["status"], "updateAvailable");
    assert_eq!(second_item["upstream"]["inLibrary"], true);
    assert_eq!(second_item["upstream"]["passedTargets"], json!([]));
    assert_eq!(second_item["selectable"], false);
    assert_eq!(second_item["defaultSelected"], false);
    assert!(
        second_item["reason"]
            .as_str()
            .expect("unverified reason")
            .contains("尚未通过任何目标验证"),
        "reason：{second_item}"
    );
    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "library-upstream-check",
            "--preview-id",
            &second_id,
            "--select",
            "notes-kit/general",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("不可执行"),
        "stderr：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "拒绝选择不可执行项不应写入任何文件"
    );

    verify_manual(&fix.iso, &r2, "opencode", "failed");
    let third = check(&fix.iso, &[]);
    let third_item = preview_item(&third, "notes-kit/general");
    assert_eq!(third_item["selectable"], false);
    assert_eq!(third_item["defaultSelected"], false);
    let third_id = third["previewId"].as_str().expect("previewId").to_string();
    let confirmed = confirm(&fix.iso, &third_id, &[]);
    assert_eq!(
        preview_item(&confirmed, "notes-kit/general")["result"]["status"],
        "skipped"
    );
    assert_eq!(recommended(&fix.iso, "notes-kit")["revision"], json!(r1));
    assert_points_to_revision(&fix.iso, &install_path, &r1);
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
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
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
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-upstream-test","version":"0"}}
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

#[test]
fn check_never_modifies_library_or_harness_and_mcp_matches_cli() {
    let fix = fixture();
    let before_premigration = full_snapshot(&fix.iso, &[]);
    let output = run(&["library-upstream-check", "--json"], &fix.iso);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("迁移"),
        "迁移前 stderr：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut premigration_mcp = McpSession::start(&fix.iso);
    let premigration_response = premigration_mcp.call_tool("check_library_upstream", json!({}));
    assert_eq!(
        premigration_response["result"]["isError"],
        json!(true),
        "迁移前 MCP 工具应返回错误结果：{premigration_response}"
    );
    drop(premigration_mcp);
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before_premigration,
        "迁移前拒绝不得写入隔离根"
    );

    migrate(&fix.iso);
    let update_repo = fix.iso.join("inbox/s7-update-repo");
    init_git_repo(&update_repo, &fix.git_home);
    write_repo_file(
        &update_repo,
        "skills/u-kit/SKILL.md",
        &kit_skill_md("u-kit", "1.0.0", "U1"),
    );
    commit_git_repo(&update_repo, &fix.git_home);
    let update_url = file_url(&update_repo);
    let u1 = import_git_skill(&fix.iso, &format!("{update_url}/tree/main/skills"), "u-kit");
    verify_manual(&fix.iso, &u1, "opencode", "passed");
    let installed = install_skill_confirmed(&fix.iso, "u-kit", &["opencode"]);
    assert_eq!(installed["executed"], true);
    assert_points_to_revision(
        &fix.iso,
        &fix.iso.join("home/.config/opencode/skills/u-kit"),
        &u1,
    );
    write_repo_file(
        &update_repo,
        "skills/u-kit/SKILL.md",
        &kit_skill_md("u-kit", "1.1.0", "U2"),
    );
    commit_git_repo(&update_repo, &fix.git_home);

    let same_repo = fix.iso.join("inbox/s7-same-repo");
    init_git_repo(&same_repo, &fix.git_home);
    write_repo_file(
        &same_repo,
        "skills/s-kit/SKILL.md",
        &kit_skill_md("s-kit", "1.0.0", "S1"),
    );
    commit_git_repo(&same_repo, &fix.git_home);
    let same_url = file_url(&same_repo);
    import_git_skill(&fix.iso, &format!("{same_url}/tree/main/skills"), "s-kit");

    let failed_repo = fix.iso.join("inbox/s7-failed-repo");
    init_git_repo(&failed_repo, &fix.git_home);
    write_repo_file(
        &failed_repo,
        "skills/f-kit/SKILL.md",
        &kit_skill_md("f-kit", "1.0.0", "F1"),
    );
    commit_git_repo(&failed_repo, &fix.git_home);
    let failed_url = file_url(&failed_repo);
    import_git_skill(&fix.iso, &format!("{failed_url}/tree/main/skills"), "f-kit");
    fs::remove_dir_all(&failed_repo).unwrap();

    // MCP 启动构造 AppService 时创建目录缓存，属既有行为，#17/#18 测试同样排除。
    let excludes = [
        "inbox",
        "githome",
        CACHE_EXCLUDES[0],
        CACHE_EXCLUDES[1],
        CACHE_EXCLUDES[2],
    ];
    let before = full_snapshot(&fix.iso, &excludes);
    let cli_output = run(&["library-upstream-check", "--json"], &fix.iso);
    assert!(
        cli_output.status.success(),
        "CLI 检查应成功：{}",
        String::from_utf8_lossy(&cli_output.stderr)
    );
    let cli_text = String::from_utf8_lossy(&cli_output.stdout).to_string();
    let cli_json: Value = serde_json::from_str(&cli_text).expect("CLI --json 应为 JSON");
    let item = |skill: &str| preview_item(&cli_json, &format!("{skill}/general"));
    assert_eq!(item("u-kit")["status"], "updateAvailable");
    assert_eq!(item("s-kit")["status"], "upToDate");
    assert_eq!(item("f-kit")["status"], "failed");

    let human_output = run(&["library-upstream-check"], &fix.iso);
    assert!(
        human_output.status.success(),
        "人类输出检查应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human_text = String::from_utf8_lossy(&human_output.stdout);
    for word in ["可更新", "已最新", "失败"] {
        assert!(
            human_text.contains(word),
            "人类输出缺少 {word}：{human_text}"
        );
    }

    let stale_output = run(
        &[
            "library-upstream-check",
            "--preview-id",
            "up-00000000000000000000000000000000",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(stale_output.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&stale_output.stderr).contains("预览编号已失效"),
        "失效编号 stderr：{}",
        String::from_utf8_lossy(&stale_output.stderr)
    );

    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools/list tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        tool_names.contains(&"check_library_upstream"),
        "tools/list 缺少 check_library_upstream：{tool_names:?}"
    );
    let response = mcp.call_tool("check_library_upstream", json!({}));
    assert_eq!(response["result"]["isError"], json!(false), "{response}");
    let mcp_text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 文本结果");
    assert_eq!(
        serde_json::from_str::<Value>(mcp_text).unwrap(),
        confirm::plain_preview(&serde_json::from_str(&cli_text).unwrap()),
        "MCP 文本 JSON 应与 CLI --json 相同"
    );
    let invalid_response = mcp.call_tool("check_library_upstream", json!({"skills":"x"}));
    assert_eq!(
        invalid_response["error"]["code"],
        json!(-32602),
        "非法 skills 应返回 JSON-RPC -32602：{invalid_response}"
    );
    drop(mcp);

    assert_eq!(
        full_snapshot(&fix.iso, &excludes),
        before,
        "所有只读检查与失效确认之后隔离根应逐字节不变"
    );
}

#[test]
fn upstream_lower_than_current_recommendation_is_not_default_selected() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/lower-repo");
    init_git_repo(&repo, &fix.git_home);
    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.2.0", "V1"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "notes-kit");
    verify_manual(&fix.iso, &r1, "cursor", "passed");

    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.1.0", "LOWER"),
    );
    commit_git_repo(&repo, &fix.git_home);

    let first = check(&fix.iso, &[]);
    let first_item = preview_item(&first, "notes-kit/general");
    assert_eq!(first_item["status"], "updateAvailable");
    assert_eq!(first_item["selectable"], true);
    assert_eq!(
        first_item["defaultSelected"], false,
        "上游版本低于当前推荐时不得默认勾选：{first_item}"
    );
    assert!(
        first_item["reason"]
            .as_str()
            .expect("first reason")
            .contains("低于当前推荐"),
        "reason 应说明低于当前推荐：{first_item}"
    );
    let r2 = first_item["upstream"]["revision"]
        .as_str()
        .expect("r2")
        .to_string();
    let first_id = first["previewId"].as_str().expect("previewId").to_string();

    let unselected = confirm(&fix.iso, &first_id, &[]);
    assert_eq!(
        preview_item(&unselected, "notes-kit/general")["result"]["status"],
        "skipped",
        "不带 --select 确认应跳过低版本上游：{unselected}"
    );
    assert_eq!(
        revision_count(&show(&fix.iso, "notes-kit")),
        1,
        "不带 --select 不得入库新修订"
    );
    assert_eq!(recommended(&fix.iso, "notes-kit")["revision"], json!(r1));

    let selected = confirm(&fix.iso, &first_id, &["--select", "notes-kit/general"]);
    assert_eq!(
        preview_item(&selected, "notes-kit/general")["result"]["status"],
        "imported",
        "显式 --select 应允许采用低版本上游：{selected}"
    );
    assert_eq!(revision_count(&show(&fix.iso, "notes-kit")), 2);
    assert_eq!(recommended(&fix.iso, "notes-kit")["revision"], json!(r1));

    verify_manual(&fix.iso, &r2, "cursor", "passed");
    let second = check(&fix.iso, &[]);
    let second_item = preview_item(&second, "notes-kit/general");
    assert_eq!(second_item["status"], "updateAvailable");
    assert_eq!(second_item["upstream"]["inLibrary"], true);
    assert_eq!(second_item["selectable"], true);
    assert_eq!(
        second_item["defaultSelected"], false,
        "已入库并通过验证的低版本上游仍不得默认勾选：{second_item}"
    );
    assert!(
        second_item["reason"]
            .as_str()
            .expect("second reason")
            .contains("低于当前推荐"),
        "第二次 reason 应说明低于当前推荐：{second_item}"
    );
    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let advanced = confirm(&fix.iso, &second_id, &["--select", "notes-kit/general"]);
    assert_eq!(
        preview_item(&advanced, "notes-kit/general")["result"]["status"],
        "advanced"
    );
    let recommended = recommended(&fix.iso, "notes-kit");
    assert_eq!(recommended["revision"], json!(r2));
    assert_eq!(recommended["version"], "1.1.0");
}

fn install_copy_skill_confirmed(iso: &Path, skill: &str, targets: &[&str]) -> Value {
    let mut args = vec!["library-install".to_string(), skill.to_string()];
    for target in targets {
        args.push("--target".to_string());
        args.push((*target).to_string());
    }
    args.push("--json".to_string());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let preview_output = Command::new(BIN)
        .args(&refs)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("SKILLS_MANAGER_TEST_FAIL_POINT", COPY_ONLY)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_NOW")
        .entry_output()
        .expect("启动程序失败");
    let preview = json_stdout(&preview_output, "library-install copy preview");
    let preview_id = preview["previewId"]
        .as_str()
        .expect("copy install previewId")
        .to_string();
    let confirmed_args = confirm_args(args, &preview_id);
    let refs: Vec<&str> = confirmed_args.iter().map(String::as_str).collect();
    let confirm_output = confirm::write(|| {
        Command::new(BIN)
            .args(&refs)
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env("SKILLS_MANAGER_TEST_FAIL_POINT", COPY_ONLY)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_NOW")
            .entry_output()
    })
    .expect("启动程序失败");
    json_stdout(&confirm_output, "library-install copy confirm")
}

fn install_dir_for_target(iso: &Path, target: &str, skill: &str) -> PathBuf {
    let leaf = match target {
        "opencode" => ".config/opencode/skills",
        "trae" => ".trae/skills",
        "cursor" => ".cursor/skills",
        other => panic!("未知测试目标 {other}"),
    };
    iso.join("home").join(leaf).join(skill)
}

fn append_local_edit(iso: &Path, target: &str, skill: &str, marker: &str) {
    let skill_md = install_dir_for_target(iso, target, skill).join("SKILL.md");
    let mut text = fs::read_to_string(&skill_md).unwrap();
    text.push_str(marker);
    fs::write(skill_md, text).unwrap();
}

/// 上游导入与推荐推进不得覆盖本机已修改或本机自管安装；更新建议要写出具体暂停原因。
#[test]
fn upstream_and_recommendation_updates_preserve_local_modified_and_kept_installs() {
    let fix = fixture();
    migrate(&fix.iso);
    let repo = fix.iso.join("inbox/guarded-upstream-repo");
    init_git_repo(&repo, &fix.git_home);
    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.0.0", "V1"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let url = file_url(&repo);
    let r1 = import_git_skill(&fix.iso, &format!("{url}/tree/main/skills"), "notes-kit");
    for target in ["opencode", "trae", "cursor"] {
        verify_manual(&fix.iso, &r1, target, "passed");
    }
    let installed =
        install_copy_skill_confirmed(&fix.iso, "notes-kit", &["opencode", "trae", "cursor"]);
    assert_eq!(installed["executed"], true);

    append_local_edit(&fix.iso, "opencode", "notes-kit", "X 本机修改\n");
    append_local_edit(&fix.iso, "cursor", "notes-kit", "Z 本机修改\n");
    let keep = confirm::write(|| {
        run(
            &[
                "library-local-keep",
                "notes-kit",
                "--target",
                "cursor",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&keep, "library-local-keep")["status"], "kept");
    let dirs = [
        install_dir_for_target(&fix.iso, "opencode", "notes-kit"),
        install_dir_for_target(&fix.iso, "trae", "notes-kit"),
        install_dir_for_target(&fix.iso, "cursor", "notes-kit"),
    ];
    let snapshots_before = dirs
        .iter()
        .map(|dir| full_snapshot(dir, &[]))
        .collect::<Vec<_>>();

    write_repo_file(
        &repo,
        "skills/notes-kit/SKILL.md",
        &notes_skill_md("1.1.0", "V2"),
    );
    commit_git_repo(&repo, &fix.git_home);
    let first = check(&fix.iso, &[]);
    let first_item = preview_item(&first, "notes-kit/general");
    let r2 = first_item["upstream"]["revision"]
        .as_str()
        .expect("r2")
        .to_string();
    let first_id = first["previewId"].as_str().expect("previewId").to_string();
    let imported = confirm(&fix.iso, &first_id, &[]);
    assert_eq!(
        preview_item(&imported, "notes-kit/general")["result"]["status"],
        "imported"
    );
    for (dir, before) in dirs.iter().zip(&snapshots_before) {
        assert_eq!(
            full_snapshot(dir, &[]),
            *before,
            "上游入库不得改动 {} 的安装目录",
            dir.display()
        );
    }

    for target in ["opencode", "trae", "cursor"] {
        verify_manual(&fix.iso, &r2, target, "passed");
    }
    let second = check(&fix.iso, &[]);
    let second_id = second["previewId"].as_str().expect("previewId").to_string();
    let advanced = confirm(&fix.iso, &second_id, &[]);
    assert_eq!(
        preview_item(&advanced, "notes-kit/general")["result"]["status"],
        "advanced"
    );
    for (dir, before) in dirs.iter().zip(&snapshots_before) {
        assert_eq!(
            full_snapshot(dir, &[]),
            *before,
            "推荐推进不得改动 {} 的安装目录",
            dir.display()
        );
    }

    let listing = list_installs(&fix.iso);
    let x = update_suggestion(&listing, "opencode").expect("X 更新建议");
    assert_eq!(x["status"], "blocked", "{x}");
    assert!(
        x["reason"]
            .as_str()
            .expect("X reason")
            .starts_with("本机已修改："),
        "X reason 应以本机已修改开头：{x}"
    );
    let z = update_suggestion(&listing, "cursor").expect("Z 更新建议");
    assert_eq!(z["status"], "blocked", "{z}");
    assert!(
        z["reason"]
            .as_str()
            .expect("Z reason")
            .starts_with("本机自管："),
        "Z reason 应以本机自管开头：{z}"
    );
    let y = update_suggestion(&listing, "trae").expect("Y 更新建议");
    assert_eq!(y["status"], "ready", "{y}");

    let output = run(&["library-update", "--json"], &fix.iso);
    let update = json_stdout(&output, "library-update preview");
    let x_item = preview_item(&update, "notes-kit@opencode");
    assert_eq!(x_item["status"], "blocked", "{x_item}");
    assert_eq!(x_item["selectable"], false, "{x_item}");
    assert!(
        x_item["reason"]
            .as_str()
            .expect("X update reason")
            .starts_with("本机已修改："),
        "library-update X reason：{x_item}"
    );
    let z_item = preview_item(&update, "notes-kit@cursor");
    assert_eq!(z_item["status"], "blocked", "{z_item}");
    assert_eq!(z_item["selectable"], false, "{z_item}");
    assert!(
        z_item["reason"]
            .as_str()
            .expect("Z update reason")
            .starts_with("本机自管："),
        "library-update Z reason：{z_item}"
    );
    let y_item = preview_item(&update, "notes-kit@trae");
    assert_eq!(y_item["status"], "ready", "{y_item}");
    assert_eq!(y_item["defaultSelected"], true, "{y_item}");

    let update_id = update["previewId"].as_str().expect("previewId").to_string();
    let confirm_output = confirm::write(|| {
        run_owned(
            &confirm_args(
                vec!["library-update".to_string(), "--json".to_string()],
                &update_id,
            ),
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&confirm_output, "library-update confirm");
    assert_eq!(
        preview_item(&confirmed, "notes-kit@trae")["result"],
        "succeeded",
        "{confirmed}"
    );
    for (index, dir) in [&dirs[0], &dirs[2]].into_iter().enumerate() {
        let before = &snapshots_before[if index == 0 { 0 } else { 2 }];
        assert_eq!(
            full_snapshot(dir, &[]),
            *before,
            "library-update 不得改动 {} 的本机内容",
            dir.display()
        );
    }
    assert_points_to_revision(&fix.iso, &dirs[1], &r2);
}
