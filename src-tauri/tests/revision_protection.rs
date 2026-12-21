//! P9：资源库修订写入后不可原地改写的公开验收测试。
//! 全部经真实程序操作；「用户在 Harness 里改文件」用普通文件读写模拟。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/native_path.rs"]
mod native_path;
#[path = "support/revision_guard.rs"]
mod revision_guard;

use local_s3::{LocalS3, Policy};
use native_path::{is_link_install, native, COPY_ONLY};
use revision_guard::allow_tampering;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const FAIL_POINT: &str = "SKILLS_MANAGER_TEST_FAIL_POINT";
const ACCESS_KEY: &str = "sm-p9-access";
const SECRET_KEY: &str = "sm-p9-secret";
const BUCKET: &str = "nas-skills";

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    iso: PathBuf,
}

fn scaffold(iso: &Path) {
    for dir in [
        "home/.config",
        "home/.local/share",
        "home/.cache",
        "home/AppData/Roaming",
        "home/AppData/Local",
        "data/webview",
        "hub",
        "tmp",
        "secrets",
    ] {
        fs::create_dir_all(iso.join(dir)).unwrap();
    }
    fs::write(iso.join(MARKER), "").unwrap();
    let agents: Vec<Value> = [("trae", "Trae"), ("cursor", "Cursor")]
        .iter()
        .map(|(target, name)| {
            let skills = native(iso.join(format!("home/.{target}/skills")));
            json!({
                "id": format!("{target}:{}", skills.display()),
                "name": name,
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

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = native(temp.path());
    let iso = root.join("iso");
    scaffold(&iso);
    write_skill(&iso.join("hub/pdf-tools"), "pdf-tools", "1.2.0", "迁移正文");
    Fixture {
        _temp: temp,
        root,
        iso,
    }
}

fn write_skill(dir: &Path, name: &str, version: &str, body: &str) {
    fs::create_dir_all(dir.join("scripts/nested")).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {name} 说明\nversion: \"{version}\"\n---\n\n{body}\n"
        ),
    )
    .unwrap();
    fs::write(dir.join("scripts/run.txt"), format!("run {body}\n")).unwrap();
    fs::write(dir.join("scripts/nested/deep.txt"), "deep\n").unwrap();
}

fn run_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove(FAIL_POINT)
        .env_remove("SKILLS_MANAGER_TEST_NOW");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn json_of(output: &Output, label: &str) -> Value {
    assert!(
        output.status.success(),
        "{label} 应成功：{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{label} 应输出 JSON：{error}"))
}

fn ok(args: &[&str], iso: &Path) -> Value {
    json_of(&run_env(args, iso, &[]), &args.join(" "))
}

/// 先原样调用取得确认码，再由用例回传；用于预期失败的写入。
fn run_with_code(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let code = confirm::code_of(&run_env(args, iso, envs));
    run_env(&confirm::with_code(args, &code), iso, envs)
}

fn assert_failed(output: &Output, label: &str) {
    assert_eq!(
        output.status.code(),
        Some(1),
        "{label} 应失败：{}",
        String::from_utf8_lossy(&output.stdout)
    );
}

fn text(value: &Value) -> String {
    value.as_str().expect("应为字符串").to_string()
}

fn migrate(iso: &Path) -> String {
    let preview = ok(&["migration-preview", "--json"], iso);
    let id = text(&preview["previewId"]);
    let confirmed =
        confirm::write(|| ok(&["migration-confirm", "--preview-id", &id, "--json"], iso));
    assert_eq!(confirmed["status"], "migrated");
    text(&revisions_of(iso, "pdf-tools")[0]["revision"])
}

fn revisions_in(show: &Value) -> Vec<Value> {
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .flat_map(|variant| variant["versions"].as_array().unwrap().clone())
        .flat_map(|version| version["revisions"].as_array().unwrap().clone())
        .collect()
}

fn revisions_of(iso: &Path, skill: &str) -> Vec<Value> {
    revisions_in(&ok(&["library-show", skill, "--json"], iso))
}

fn shown(iso: &Path, skill: &str, revision: &str) -> Value {
    revisions_of(iso, skill)
        .into_iter()
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("{skill} 应有修订 {revision}"))
}

fn revision_dir(iso: &Path, revision: &str) -> PathBuf {
    let hex = revision.strip_prefix("sha256:").expect("修订指纹");
    native(iso.join("data/library/revisions").join(hex))
}

fn content_dir(iso: &Path, revision: &str) -> PathBuf {
    revision_dir(iso, revision).join("content")
}

/// 目录树快照：目录记 None，文件记字节；不跟随链接。
fn snapshot(root: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
    fn walk(dir: &Path, root: &Path, out: &mut BTreeMap<String, Option<Vec<u8>>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                out.insert(relative, None);
                walk(&path, root, out);
            } else if meta.is_file() {
                out.insert(relative, Some(fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

/// 逐一尝试在 `dir` 下原地改写；返回意外成功的操作。
fn successful_edits(dir: &Path, scratch: &Path) -> Vec<&'static str> {
    fs::create_dir_all(scratch).unwrap();
    let replacement = scratch.join("editor-temp.md");
    fs::write(&replacement, "编辑器写临时文件后改名替换\n").unwrap();
    let mut succeeded = Vec::new();
    let mut attempt = |label: &'static str, result: std::io::Result<()>| {
        if result.is_ok() {
            succeeded.push(label);
        }
    };
    attempt("覆盖文件", fs::write(dir.join("SKILL.md"), "改写\n"));
    attempt(
        "追加文件",
        fs::OpenOptions::new()
            .append(true)
            .open(dir.join("scripts/nested/deep.txt"))
            .and_then(|mut file| file.write_all("追加\n".as_bytes())),
    );
    attempt("根目录新增文件", fs::write(dir.join("new.md"), "新增\n"));
    attempt(
        "子目录新增文件",
        fs::write(dir.join("scripts/new.txt"), "新增\n"),
    );
    attempt("新增目录", fs::create_dir(dir.join("scripts/new-dir")));
    attempt("改名替换", fs::rename(&replacement, dir.join("SKILL.md")));
    attempt(
        "文件改名",
        fs::rename(dir.join("scripts/run.txt"), dir.join("scripts/moved.txt")),
    );
    attempt(
        "目录改名",
        fs::rename(dir.join("scripts/nested"), dir.join("scripts/moved")),
    );
    attempt("删除文件", fs::remove_file(dir.join("scripts/run.txt")));
    attempt("删除目录", fs::remove_dir_all(dir.join("scripts")));
    succeeded
}

/// 断言某修订已受保护：原地改写全部失败、内容不变，`library-show` 如实报告。
fn assert_protected(fix: &Fixture, iso: &Path, skill: &str, revision: &str, label: &str) {
    let dir = content_dir(iso, revision);
    let before = snapshot(&dir);
    let edits = successful_edits(&dir, &fix.root.join("scratch"));
    assert!(edits.is_empty(), "{label}：这些改写不应成功：{edits:?}");
    let manifest = revision_dir(iso, revision).join("revision.json");
    assert!(fs::write(manifest, "{}").is_err(), "{label}：清单不应可写");
    assert_eq!(snapshot(&dir), before, "{label}：修订内容不得变化");
    let entry = shown(iso, skill, revision);
    assert_eq!(entry["integrity"], "ok", "{label}：{entry}");
    assert_eq!(entry["writeProtected"], true, "{label}：{entry}");
}

fn verify(iso: &Path, revision: &str, target: &str) {
    confirm::write(|| {
        ok(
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
}

fn install(iso: &Path, skill: &str, target: &str, copy: bool) -> Value {
    let envs: &[(&str, &str)] = if copy {
        &[(FAIL_POINT, COPY_ONLY)]
    } else {
        &[]
    };
    let args = ["library-install", skill, "--target", target];
    let preview = json_of(
        &run_env(&[&args[..], &["--json"]].concat(), iso, envs),
        "安装预览",
    );
    let id = text(&preview["previewId"]);
    let confirm = [&args[..], &["--preview-id", &id, "--json"]].concat();
    let confirmed = json_of(&confirm::write(|| run_env(&confirm, iso, envs)), "安装确认");
    assert_eq!(confirmed["executed"], true);
    ok(&["library-installs", "--json"], iso)["installs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|record| record["target"] == target && record["skill"] == skill)
        .expect("安装记录")
        .clone()
}

fn library_add(iso: &Path, name: &str, version: &str, body: &str) -> String {
    let source = iso.join("inbox").join(format!("{name}-{version}"));
    write_skill(&source, name, version, body);
    let args = ["library-add", &source.to_string_lossy(), "--json"];
    text(&confirm::write(|| ok(&args, iso))["revision"])
}

/// 模拟绕过保护改坏修订（旧版程序、管理员或其他工具）。
fn tamper(iso: &Path, revision: &str) {
    let dir = content_dir(iso, revision);
    allow_tampering(iso, &dir);
    fs::write(dir.join("SKILL.md"), "被改坏的内容\n").unwrap();
    fs::write(dir.join("extra.md"), "多出的文件\n").unwrap();
}

/// 预览并确认恢复，返回备份目录。
fn restore(iso: &Path, revision: &str) -> PathBuf {
    let preview = ok(&["library-revision-restore", revision, "--json"], iso);
    let id = text(&preview["previewId"]);
    let confirm = [
        "library-revision-restore",
        revision,
        "--preview-id",
        &id,
        "--json",
    ];
    let restored = confirm::write(|| ok(&confirm, iso));
    assert_eq!(restored["status"], "restored");
    PathBuf::from(text(&restored["backup"]["path"]))
}

#[test]
fn edits_through_a_linked_install_fail_and_never_reach_the_library() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    verify(&fix.iso, &revision, "cursor");
    let record = install(&fix.iso, "pdf-tools", "cursor", false);
    assert!(is_link_install(record["method"].as_str()), "{record}");
    let before = snapshot(&content_dir(&fix.iso, &revision));

    let installed = native(fix.iso.join("home/.cursor/skills/pdf-tools"));
    let edits = successful_edits(&installed, &fix.root.join("scratch"));
    assert!(edits.is_empty(), "经链接的改写不应成功：{edits:?}");
    assert_eq!(snapshot(&content_dir(&fix.iso, &revision)), before);
    let entry = shown(&fix.iso, "pdf-tools", &revision);
    assert_eq!(entry["integrity"], "ok");
    assert_eq!(entry["writeProtected"], true);
    // 仍可正常读取，也没有产生「本机修改」。
    assert!(fs::read_to_string(installed.join("SKILL.md"))
        .unwrap()
        .contains("迁移正文"));
    let edits = ok(&["library-local-edits", "--json"], &fix.iso);
    assert_eq!(edits["installs"], json!([]));
    assert_eq!(edits["revisions"], json!([]));
}

#[test]
fn migrated_added_and_imported_revisions_are_protected() {
    let fix = fixture();
    let migrated = migrate(&fix.iso);
    assert_protected(&fix, &fix.iso, "pdf-tools", &migrated, "迁移");

    let added = library_add(&fix.iso, "added-kit", "1.0.0", "入库");
    assert_protected(&fix, &fix.iso, "added-kit", &added, "入库");

    let bundle = fix.iso.join("inbox/bundle");
    write_skill(&bundle.join("alpha"), "alpha-kit", "1.0.0", "导入");
    let bundle_arg = bundle.to_string_lossy().to_string();
    let args = ["library-import", &bundle_arg, "--select", "alpha", "--json"];
    let imported = text(&confirm::write(|| ok(&args, &fix.iso))["imported"][0]["revision"]);
    assert_protected(&fix, &fix.iso, "alpha-kit", &imported, "导入");
}

#[test]
fn drafts_stay_editable_and_promoted_revisions_are_protected() {
    let fix = fixture();
    let source = migrate(&fix.iso);
    let created = ok(&["draft-create", "--from", &source, "--json"], &fix.iso);
    let draft = text(&created["id"]);
    let path = PathBuf::from(text(&created["path"]));
    // 草稿来自受保护的修订，但自身必须能改、能增、能删，再次启动也不得被加保护。
    ok(&["library-list", "--json"], &fix.iso);
    fs::write(path.join("notes.txt"), "草稿新增\n").unwrap();
    let skill_md = fs::read_to_string(path.join("SKILL.md")).unwrap();
    fs::write(path.join("SKILL.md"), skill_md.replace("1.2.0", "1.3.0")).unwrap();
    fs::remove_file(path.join("scripts/run.txt")).unwrap();
    fs::write(path.join("scripts/run.txt"), "草稿脚本\n").unwrap();
    for target in ["cursor", "trae"] {
        let args = [
            "draft-verify",
            &draft,
            "--target",
            target,
            "--manual",
            "passed",
            "--json",
        ];
        ok(&args, &fix.iso);
    }
    let args = ["draft-promote", &draft, "--variant", "general", "--json"];
    let promoted = text(&confirm::write(|| ok(&args, &fix.iso))["revision"]);
    assert_protected(&fix, &fix.iso, "pdf-tools", &promoted, "草稿晋升");
    assert_protected(&fix, &fix.iso, "pdf-tools", &source, "草稿来源");
}

fn git(args: &[&str], home: &Path) {
    fs::create_dir_all(home).unwrap();
    let config = home.join(".gitconfig");
    if !config.exists() {
        fs::write(
            &config,
            "[init]\ndefaultBranch = main\n[user]\nname = t\nemail = t@example.invalid\n[commit]\ngpgsign = false\n",
        )
        .unwrap();
    }
    let output = Command::new("git")
        .args(args)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", &config)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .expect("启动 git 失败");
    assert!(
        output.status.success(),
        "git {args:?}：{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn upstream_updates_are_protected_and_keep_the_old_revision_intact() {
    let fix = fixture();
    migrate(&fix.iso);
    let home = fix.iso.join("githome");
    let repo = fix.iso.join("inbox/repo");
    let repo_arg = repo.to_string_lossy().to_string();
    write_skill(&repo.join("skills/kit"), "kit", "1.0.0", "V1");
    git(&["init", &repo_arg], &home);
    git(&["-C", &repo_arg, "add", "."], &home);
    git(&["-C", &repo_arg, "commit", "-m", "v1"], &home);
    let slashed = repo_arg.replace('\\', "/");
    let separator = if slashed.starts_with('/') { "" } else { "/" };
    let url = format!("file://{separator}{slashed}/tree/main/skills");
    let args = ["library-import", &url, "--select", "kit", "--json"];
    let first = text(&confirm::write(|| ok(&args, &fix.iso))["imported"][0]["revision"]);
    write_skill(&repo.join("skills/kit"), "kit", "1.1.0", "V2");
    git(&["-C", &repo_arg, "add", "."], &home);
    git(&["-C", &repo_arg, "commit", "-m", "v2"], &home);

    let preview = ok(&["library-upstream-check", "--json"], &fix.iso);
    let second = text(&preview["items"][0]["upstream"]["revision"]);
    let id = text(&preview["previewId"]);
    let args = ["library-upstream-check", "--preview-id", &id, "--json"];
    let confirmed = confirm::write(|| ok(&args, &fix.iso));
    assert_eq!(confirmed["items"][0]["result"]["status"], "imported");
    assert_protected(&fix, &fix.iso, "kit", &first, "上游首次导入");
    assert_protected(&fix, &fix.iso, "kit", &second, "上游更新");
}

fn configure_sync(iso: &Path, endpoint: &str) {
    let args = [
        "library-sync-config",
        "--endpoint",
        endpoint,
        "--bucket",
        BUCKET,
        "--access-key-id-env",
        "SM_P9_AK",
        "--secret-access-key-env",
        "SM_P9_SK",
        "--json",
    ];
    let envs = [("SM_P9_AK", ACCESS_KEY), ("SM_P9_SK", SECRET_KEY)];
    json_of(
        &confirm::write(|| run_env(&args, iso, &envs)),
        "library-sync-config",
    );
}

#[test]
fn synced_and_remotely_restored_revisions_are_protected() {
    let fix = fixture();
    let s3 = LocalS3::start(
        &fix.root.join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let revision = migrate(&fix.iso);
    let other = fix.root.join("iso-b");
    scaffold(&other);
    fs::remove_file(other.join("data/state.json")).unwrap();
    ok(&["library-list", "--json"], &other);
    for iso in [&fix.iso, &other] {
        configure_sync(iso, &s3.endpoint);
        ok(&["library-sync", "--json"], iso);
    }
    assert_protected(&fix, &other, "pdf-tools", &revision, "同步拉取");
    assert_protected(&fix, &fix.iso, "pdf-tools", &revision, "同步推送方");

    // 另一台设备的修订被改坏后从远端恢复：回到原内容并重新受保护，备份可以编辑。
    let before = snapshot(&content_dir(&other, &revision));
    tamper(&other, &revision);
    let backup = restore(&other, &revision);
    assert_eq!(snapshot(&content_dir(&other, &revision)), before);
    assert_protected(&fix, &other, "pdf-tools", &revision, "远端恢复");
    fs::write(backup.join("SKILL.md"), "备份可改\n").unwrap();
    fs::write(backup.join("new.md"), "备份可增\n").unwrap();
}

#[test]
fn copy_installs_stay_editable_after_being_kept_as_local() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    verify(&fix.iso, &revision, "trae");
    let record = install(&fix.iso, "pdf-tools", "trae", true);
    assert_eq!(record["method"], "copy");
    let original = snapshot(&content_dir(&fix.iso, &revision));

    let copy = native(fix.iso.join("home/.trae/skills/pdf-tools"));
    fs::write(copy.join("SKILL.md"), "自管内容\n").unwrap();
    let args = [
        "library-local-keep",
        "pdf-tools",
        "--target",
        "trae",
        "--json",
    ];
    confirm::write(|| ok(&args, &fix.iso));
    ok(&["library-list", "--json"], &fix.iso);
    let edits = successful_edits(&copy, &fix.root.join("scratch"));
    assert!(edits.contains(&"覆盖文件"), "{edits:?}");
    assert!(edits.contains(&"根目录新增文件"), "{edits:?}");
    assert!(edits.contains(&"文件改名"), "{edits:?}");
    assert!(edits.contains(&"删除目录"), "{edits:?}");
    assert_eq!(snapshot(&content_dir(&fix.iso, &revision)), original);
}

#[test]
fn failed_restore_keeps_previous_content_protected_and_retry_succeeds() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    verify(&fix.iso, &revision, "cursor");
    install(&fix.iso, "pdf-tools", "cursor", true);
    let original = snapshot(&content_dir(&fix.iso, &revision));
    tamper(&fix.iso, &revision);
    let tampered = snapshot(&content_dir(&fix.iso, &revision));
    let preview = ok(&["library-revision-restore", &revision, "--json"], &fix.iso);
    let id = text(&preview["previewId"]);
    let args = [
        "library-revision-restore",
        &revision,
        "--preview-id",
        &id,
        "--json",
    ];
    let dir = revision_dir(&fix.iso, &revision);
    let content = dir.join("content");
    let output = run_with_code(&args, &fix.iso, &[(FAIL_POINT, "revision-restore:swap")]);
    assert_failed(&output, "换上新内容失败");
    assert_eq!(snapshot(&content), tampered, "应保留恢复前的内容");
    assert_eq!(names_in(&dir), ["content", "revision.json"], "不得残留");
    assert!(
        fs::write(content.join("SKILL.md"), "x").is_err(),
        "失败后仍应受保护"
    );

    // 进程停在「旧内容已移开、新内容还没换上」：下次启动把旧内容放回。
    fs::rename(&content, dir.join(".content-old-interrupted")).unwrap();
    ok(&["library-list", "--json"], &fix.iso);
    assert_eq!(snapshot(&content), tampered, "中断后应找回恢复前的内容");
    assert_eq!(names_in(&dir), ["content", "revision.json"]);

    // 新内容已经换上、只是旧内容没删掉：恢复算成功，下次启动再清理。
    let output =
        confirm::write(|| run_env(&args, &fix.iso, &[(FAIL_POINT, "revision-restore:cleanup")]));
    assert_eq!(json_of(&output, "恢复")["status"], "restored");
    assert_eq!(snapshot(&content), original);
    ok(&["library-list", "--json"], &fix.iso);
    assert_eq!(names_in(&dir), ["content", "revision.json"]);
    assert_protected(&fix, &fix.iso, "pdf-tools", &revision, "从复制安装恢复");
    assert!(!fix.iso.join("data/library/.staging").exists());
}

#[test]
fn existing_unprotected_revisions_are_protected_on_next_start_without_changing_bytes() {
    let fix = fixture();
    let intact = migrate(&fix.iso);
    let broken = library_add(&fix.iso, "broken-kit", "1.0.0", "旧内容");
    allow_tampering(&fix.iso, &content_dir(&fix.iso, &intact));
    tamper(&fix.iso, &broken);
    let library = snapshot(&fix.iso.join("data/library"));

    // 中途失败（只处理了一部分）不能算完成，也不影响使用；下次启动继续。
    let output = run_env(
        &["library-show", "pdf-tools", "--json"],
        &fix.iso,
        &[(FAIL_POINT, "revision-guard:partial")],
    );
    let entry = revisions_in(&json_of(&output, "保护中断"))[0].clone();
    assert_eq!(entry["integrity"], "ok", "保护失败不影响使用：{entry}");
    assert_eq!(entry["writeProtected"], false, "未完成要如实报告：{entry}");

    ok(&["library-list", "--json"], &fix.iso);
    assert_eq!(
        snapshot(&fix.iso.join("data/library")),
        library,
        "补保护只改权限，不改任何内容"
    );
    assert_protected(&fix, &fix.iso, "pdf-tools", &intact, "旧有修订");
    // 早已被改坏的修订也不再继续变化。
    let entry = shown(&fix.iso, "broken-kit", &broken);
    assert_eq!(entry["integrity"], "mismatch");
    assert_eq!(entry["writeProtected"], true);
}

#[test]
fn startup_does_not_wait_for_a_running_sync_to_add_protection() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    allow_tampering(&fix.iso, &content_dir(&fix.iso, &revision));
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(fix.iso.join("data/library-sync.lock"))
        .unwrap();
    lock.lock().unwrap();
    // 其他进程占着锁时命令照常返回，并如实报告还没有保护。
    let mut child = Command::new(BIN)
        .args(["library-show", "pdf-tools", "--json"])
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &fix.iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove(FAIL_POINT)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("锁被占用时启动不应等待");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let output = child.wait_with_output().unwrap();
    let entry = revisions_in(&json_of(&output, "锁被占用时"))[0].clone();
    assert_eq!(entry["integrity"], "ok");
    assert_eq!(entry["writeProtected"], false);
    lock.unlock().unwrap();
    ok(&["library-list", "--json"], &fix.iso);
    assert_protected(&fix, &fix.iso, "pdf-tools", &revision, "锁释放之后");
}

#[test]
fn protection_never_follows_links_out_of_the_revision() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    let elsewhere = library_add(&fix.iso, "moved-kit", "1.0.0", "外置");
    let outside = fix.root.join("outside");
    fs::create_dir_all(outside.join("dir")).unwrap();
    fs::write(outside.join("dir/file.txt"), "外部\n").unwrap();
    fs::write(outside.join("hard.txt"), "硬链接\n").unwrap();

    // 修订里混进目录链接与硬链接；另一个修订的 content 整个换成指向外部的链接。
    let content = content_dir(&fix.iso, &revision);
    allow_tampering(&fix.iso, &content);
    link_dir(&outside.join("dir"), &content.join("linked"));
    fs::hard_link(outside.join("hard.txt"), content.join("hard.txt")).unwrap();
    let moved = content_dir(&fix.iso, &elsewhere);
    allow_tampering(&fix.iso, &moved);
    write_skill(&outside.join("whole"), "moved-kit", "1.0.0", "外置");
    fs::remove_dir_all(&moved).unwrap();
    link_dir(&outside.join("whole"), &moved);

    ok(&["library-list", "--json"], &fix.iso);
    let entry = shown(&fix.iso, "pdf-tools", &revision);
    assert_eq!(
        entry["writeProtected"], false,
        "硬链接文件没有加保护，要如实报告：{entry}"
    );
    let entry = shown(&fix.iso, "moved-kit", &elsewhere);
    assert_eq!(entry["writeProtected"], false, "{entry}");
    // 自有文件照样受保护，外部全部照常可写、可增、可删。
    assert!(fs::write(content.join("SKILL.md"), "x").is_err());
    fs::write(outside.join("hard.txt"), "改硬链接\n").unwrap();
    fs::write(outside.join("dir/file.txt"), "改外部\n").unwrap();
    fs::write(outside.join("dir/new.txt"), "增外部\n").unwrap();
    fs::write(outside.join("whole/SKILL.md"), "改外部\n").unwrap();
    fs::remove_dir_all(outside.join("whole/scripts")).unwrap();

    // 删除整棵隔离目录同样不得碰到链接另一端。
    let runner = fix.root.join("runner");
    fs::create_dir_all(&runner).unwrap();
    fs::write(runner.join(MARKER), "").unwrap();
    let output = run_env(
        &["isolation-clean", &fix.iso.to_string_lossy()],
        &runner,
        &[],
    );
    assert!(
        output.status.success(),
        "isolation-clean：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!fix.iso.exists());
    fs::write(outside.join("hard.txt"), "仍可写\n").unwrap();
    let kept = fs::read_to_string(outside.join("dir/file.txt")).unwrap();
    assert_eq!(kept, "改外部\n");
}

/// 夹具自检：只放开本测试资源库里的内容，真实位置在外面就拒绝，也不顺着链接出去。
#[test]
fn fixture_release_stays_inside_the_test_library() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    let content = content_dir(&fix.iso, &revision);
    let outside = fix.root.join("outside");
    fs::create_dir_all(&outside).unwrap();
    let file = outside.join("read-only.txt");
    fs::write(&file, "外部\n").unwrap();
    let mut permissions = fs::metadata(&file).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&file, permissions).unwrap();
    let still_read_only = || fs::metadata(&file).unwrap().permissions().readonly();

    link_dir(&outside, &fix.iso.join("data/library/escape"));
    for target in [
        outside.clone(),
        fix.iso.join("data/library/escape"),
        fix.iso.join("hub/pdf-tools"),
    ] {
        let refused = std::panic::catch_unwind(|| allow_tampering(&fix.iso, &target));
        assert!(refused.is_err(), "应拒绝：{}", target.display());
    }
    let refused = std::panic::catch_unwind(|| allow_tampering(&fix.root, &content));
    assert!(refused.is_err(), "没有隔离标记的根应拒绝");
    assert!(fs::write(content.join("SKILL.md"), "x").is_err());

    allow_tampering(&fix.iso, &content);
    link_dir(&outside, &content.join("linked"));
    allow_tampering(&fix.iso, &content);
    assert!(still_read_only(), "不得顺着链接改外部权限");
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// 目录联接不需要符号链接权限。
#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(native(link))
        .arg(native(target))
        .output()
        .unwrap();
    assert!(output.status.success(), "建目录联接失败");
}

#[test]
fn failed_or_interrupted_writes_leave_no_protected_leftovers() {
    let fix = fixture();
    let preview = ok(&["migration-preview", "--json"], &fix.iso);
    let id = text(&preview["previewId"]);
    let args = ["migration-confirm", "--preview-id", &id, "--json"];
    for point in ["confirm:revisions", "confirm:index", "confirm:commit"] {
        assert_failed(
            &run_with_code(&args, &fix.iso, &[(FAIL_POINT, point)]),
            point,
        );
        assert!(!fix.iso.join("data/library").exists(), "{point}");
        let mut leftovers = names_in(&fix.iso.join("data/migration"));
        leftovers.retain(|name| name.starts_with(".library-staging"));
        assert!(leftovers.is_empty(), "{point} 残留：{leftovers:?}");
    }
    let revision = migrate(&fix.iso);
    let before = snapshot(&fix.iso.join("data/library"));

    let source = fix.iso.join("inbox/late");
    write_skill(&source, "late-kit", "1.0.0", "失败注入");
    let source_arg = source.to_string_lossy().to_string();
    let args = ["library-add", &source_arg, "--json"];
    for point in [
        "library-add:staging",
        "library-add:revision",
        "library-add:index",
    ] {
        assert_failed(
            &run_with_code(&args, &fix.iso, &[(FAIL_POINT, point)]),
            point,
        );
        assert_eq!(
            snapshot(&fix.iso.join("data/library")),
            before,
            "{point} 后资源库不得变化或残留"
        );
    }

    // 进程中断留下的受保护临时目录，下次写入时照样清得掉。
    let doomed = library_add(&fix.iso, "doomed-kit", "1.0.0", "中断");
    let staging = native(fix.iso.join("data/library/.staging/deadbeef"));
    fs::create_dir_all(&staging).unwrap();
    fs::rename(revision_dir(&fix.iso, &doomed), staging.join("rev")).unwrap();
    library_add(&fix.iso, "next-kit", "1.0.0", "下一次");
    assert!(!fix.iso.join("data/library/.staging").exists());
    assert_protected(&fix, &fix.iso, "pdf-tools", &revision, "失败注入之后");
}

#[test]
fn unsupported_protection_does_not_block_adding_and_is_retried() {
    let fix = fixture();
    migrate(&fix.iso);
    let source = fix.iso.join("inbox/fat");
    write_skill(&source, "fat-kit", "1.0.0", "不支持");
    let output = confirm::write(|| {
        run_env(
            &["library-add", &source.to_string_lossy(), "--json"],
            &fix.iso,
            &[(FAIL_POINT, "revision-guard:protect")],
        )
    });
    let revision = text(&json_of(&output, "library-add")["revision"]);
    let output = run_env(
        &["library-show", "fat-kit", "--json"],
        &fix.iso,
        &[(FAIL_POINT, "revision-guard:protect")],
    );
    let entry = revisions_in(&json_of(&output, "仍不支持"))[0].clone();
    assert_eq!(entry["integrity"], "ok");
    assert_eq!(entry["writeProtected"], false, "要如实报告：{entry}");
    ok(&["library-list", "--json"], &fix.iso);
    assert_protected(&fix, &fix.iso, "fat-kit", &revision, "重试后");
}

#[test]
fn purge_works_on_protected_revisions_and_failure_keeps_every_byte() {
    let fix = fixture();
    let kept = migrate(&fix.iso);
    let doomed = library_add(&fix.iso, "old-kit", "1.0.0", "待清理");
    confirm::write(|| ok(&["library-delete", "old-kit", "--json"], &fix.iso));
    let future = (chrono::Utc::now() + chrono::Duration::days(31))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let now = ("SKILLS_MANAGER_TEST_NOW", future.as_str());
    let output = run_env(&["library-purge", "--json"], &fix.iso, &[now]);
    let id = text(&json_of(&output, "清理预览")["previewId"]);
    let args = ["library-purge", "--preview-id", &id, "--json"];
    let before = snapshot(&revision_dir(&fix.iso, &doomed));

    let output = run_with_code(&args, &fix.iso, &[now, (FAIL_POINT, "library-purge:move")]);
    assert_failed(&output, "清理失败");
    assert_eq!(snapshot(&revision_dir(&fix.iso, &doomed)), before);
    #[cfg(windows)]
    {
        // Windows 上被其他程序占用的文件删不掉：不得先删掉其余文件。
        use std::os::windows::fs::OpenOptionsExt;
        let _held = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(content_dir(&fix.iso, &doomed).join("scripts/run.txt"))
            .unwrap();
        assert_failed(&run_with_code(&args, &fix.iso, &[now]), "文件被占用");
        assert_eq!(snapshot(&revision_dir(&fix.iso, &doomed)), before);
    }
    let edited = fs::write(content_dir(&fix.iso, &doomed).join("SKILL.md"), "x");
    assert!(edited.is_err(), "清理失败后仍应受保护");

    let purged = json_of(
        &confirm::write(|| run_env(&args, &fix.iso, &[now])),
        "清理确认",
    );
    assert_eq!(purged["removedRevisions"], json!([doomed]));
    assert!(!revision_dir(&fix.iso, &doomed).exists());
    assert!(!fix.iso.join("data/library/.staging").exists());
    assert_protected(&fix, &fix.iso, "pdf-tools", &kept, "清理之后");
}

#[test]
fn rollback_works_on_protected_revisions_and_leaves_a_deletable_archive() {
    let fix = fixture();
    let revision = migrate(&fix.iso);
    let library = snapshot(&fix.iso.join("data/library"));
    let args = ["migration-rollback", "--yes", "--json"];
    let output = run_with_code(&args, &fix.iso, &[(FAIL_POINT, "rollback:hub")]);
    assert_failed(&output, "回退失败");
    assert_eq!(snapshot(&fix.iso.join("data/library")), library);
    assert_protected(&fix, &fix.iso, "pdf-tools", &revision, "回退失败之后");

    confirm::write(|| ok(&args, &fix.iso));
    assert!(!fix.iso.join("data/library").exists());
    let rollbacks = native(fix.iso.join("data/migration/rollbacks"));
    let stamped = rollbacks.join(&names_in(&rollbacks)[0]);
    let archive = stamped.join("replaced/data/library");
    assert_eq!(snapshot(&archive), library, "存档内容完整");
    fs::remove_dir_all(&rollbacks).expect("回退存档应能直接删除");
}
