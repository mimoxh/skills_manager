//! 工单 8：统一技能导入入口。只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

#[path = "support/disk_names.rs"]
mod disk_names;

use native_path::native;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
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
        .unwrap_or_else(|e| panic!("{label} stdout 应为 JSON：{e}"))
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
    three: PathBuf,
}

fn three_skill_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let three = native(iso.join("inbox/three"));
    let alpha = three.join("alpha");
    fs::create_dir_all(alpha.join("scripts")).unwrap();
    fs::write(
        alpha.join("SKILL.md"),
        "---\nname: alpha\ndescription: Alpha 技能\nversion: \"1.0.0\"\n---\n\nAlpha 正文。\n",
    )
    .unwrap();
    fs::write(alpha.join("scripts/run.sh"), "#!/bin/sh\necho alpha\n").unwrap();

    let beta = three.join("beta");
    fs::create_dir_all(&beta).unwrap();
    fs::write(
        beta.join("SKILL.md"),
        "---\nname: beta\ndescription: Beta 技能\n---\n\nBeta 正文。\n",
    )
    .unwrap();

    let gamma = native(three.join("nested/gamma"));
    fs::create_dir_all(&gamma).unwrap();
    fs::write(
        gamma.join("SKILL.md"),
        "---\nname: gamma\n---\n\nGamma 正文。\n",
    )
    .unwrap();

    Fixture {
        iso,
        three,
        _temp: temp,
    }
}

fn general_variant<'a>(show: &'a Value) -> &'a Value {
    let variants = show["variants"].as_array().expect("variants 应为数组");
    assert_eq!(variants.len(), 1, "应只有一个变体：{show}");
    let variant = &variants[0];
    assert_eq!(variant["name"], "general");
    variant
}

fn assert_single_revision_show(show: &Value, version: &str, version_inferred: bool) -> Value {
    let variant = general_variant(show);
    let versions = variant["versions"].as_array().expect("versions 应为数组");
    assert_eq!(versions.len(), 1, "应只有一个版本：{show}");
    assert_eq!(versions[0]["version"], version);
    assert_eq!(versions[0]["versionInferred"], version_inferred);
    let revisions = versions[0]["revisions"]
        .as_array()
        .expect("revisions 应为数组");
    assert_eq!(revisions.len(), 1, "应只有一个修订：{show}");
    revisions[0].clone()
}

#[test]
fn folder_import_takes_only_selected_skills_keeps_source_bytes_and_recommends_first_version() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let before = full_snapshot(&fix.three, &[]);
    let three_arg = fix.three.to_string_lossy().to_string();

    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &three_arg,
                "--select",
                "alpha",
                "--select",
                "nested/gamma",
                "--json",
            ],
            &fix.iso,
        )
    });
    let outcome = json_stdout(&output, "library-import selected");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    assert_eq!(imported.len(), 2, "应恰好导入两项：{outcome}");
    assert_eq!(
        imported
            .iter()
            .map(|item| item["path"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["alpha", "nested/gamma"]
    );
    for item in imported {
        assert_eq!(item["status"], "added");
        assert_eq!(item["newSkill"], true);
        assert_eq!(item["variant"], "general");
    }

    assert_eq!(
        before,
        full_snapshot(&fix.three, &[]),
        "导入后来源文件夹必须逐字节不变"
    );

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "导入后 library-list");
    let names: Vec<&str> = list["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["alpha", "gamma"], "beta 不应入库：{list}");

    let output = run(&["library-show", "alpha", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show alpha");
    let revision = assert_single_revision_show(&show, "1.0.0", false);
    let alpha_folder = fix.three.join("alpha").to_string_lossy().to_string();
    assert_eq!(
        revision["origins"],
        json!([{ "folder": alpha_folder, "source": null }])
    );
    let recommended = &general_variant(&show)["recommended"];
    assert_eq!(recommended["version"], "1.0.0");
    assert_eq!(recommended["revision"], revision["revision"]);
    assert_eq!(recommended["mode"], "auto");

    let output = run(&["library-show", "gamma", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show gamma");
    let revision = assert_single_revision_show(&show, "1.0.0", true);
    let recommended = &general_variant(&show)["recommended"];
    assert_eq!(recommended["version"], "1.0.0");
    assert_eq!(recommended["revision"], revision["revision"]);
    assert_eq!(recommended["mode"], "auto");
}

#[test]
fn scan_lists_name_description_location_unselected_and_writes_nothing() {
    let fix = three_skill_fixture();
    let existing_beta = native(fix.iso.join("inbox/existing-beta"));
    fs::create_dir_all(&existing_beta).unwrap();
    fs::write(
        existing_beta.join("SKILL.md"),
        "---\nname: Beta\ndescription: 既有 Beta\n---\n\n既有正文。\n",
    )
    .unwrap();
    let existing_beta_arg = existing_beta.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &existing_beta_arg], &fix.iso));
    assert!(
        output.status.success(),
        "library-add existing-beta 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let before = full_snapshot(&fix.iso, &[]);
    let three_arg = fix.three.to_string_lossy().to_string();

    let output = run(&["library-scan", &three_arg, "--json"], &fix.iso);
    let scan = json_stdout(&output, "library-scan json");
    let three_location = fix.three.to_string_lossy().to_string();
    assert_eq!(
        scan["source"],
        json!({
            "kind": "folder",
            "input": three_arg,
            "location": three_location,
            "ref": null,
            "subpath": null,
            "commit": null,
        })
    );
    let skills = scan["skills"].as_array().expect("skills 应为数组");
    assert_eq!(skills.len(), 3, "扫描应恰好三项：{scan}");
    let paths: Vec<&str> = skills
        .iter()
        .map(|skill| skill["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["alpha", "beta", "nested/gamma"]);

    let alpha_location = fix.three.join("alpha").to_string_lossy().to_string();
    let beta_location = fix.three.join("beta").to_string_lossy().to_string();
    let gamma_location = native(fix.three.join("nested/gamma"))
        .to_string_lossy()
        .to_string();
    assert_eq!(
        scan["skills"],
        json!([
            {
                "path": "alpha",
                "name": "alpha",
                "description": "Alpha 技能",
                "version": "1.0.0",
                "location": alpha_location,
                "selected": false,
                "existingSkill": null,
            },
            {
                "path": "beta",
                "name": "beta",
                "description": "Beta 技能",
                "version": null,
                "location": beta_location,
                "selected": false,
                "existingSkill": "Beta",
            },
            {
                "path": "nested/gamma",
                "name": "gamma",
                "description": null,
                "version": null,
                "location": gamma_location,
                "selected": false,
                "existingSkill": null,
            },
        ])
    );
    for skill in skills {
        let mut keys: Vec<&str> = skill
            .as_object()
            .expect("技能项应为对象")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort();
        assert_eq!(
            keys,
            vec![
                "description",
                "existingSkill",
                "location",
                "name",
                "path",
                "selected",
                "version"
            ]
        );
    }
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "library-scan 不得写入任何内容"
    );

    let output = run(&["library-scan", &three_arg], &fix.iso);
    assert!(
        output.status.success(),
        "人类输出 library-scan 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for name in ["alpha", "beta", "gamma"] {
        assert!(stdout.contains(name), "人类输出应含 {name}：{stdout}");
    }
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "人类输出 library-scan 不得写入任何内容"
    );

    let output = run(&["library-import", &three_arg, "--json"], &fix.iso);
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("未勾选"), "stderr 应含「未勾选」：{stderr}");
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "未勾选拒绝不得写入任何内容"
    );

    let output = run(
        &["library-import", &three_arg, "--select", "beta"],
        &fix.iso,
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("同名"), "stderr 应含「同名」：{stderr}");
    assert!(
        stderr.contains("不会自动合并"),
        "stderr 应含「不会自动合并」：{stderr}"
    );
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "同名拒绝不得写入任何内容"
    );

    let output = run(
        &[
            "library-import",
            &three_arg,
            "--select",
            "alpha",
            "--select",
            "nope",
        ],
        &fix.iso,
    );
    assert_eq!(output.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("nope"), "stderr 应含未知路径：{stderr}");
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "未知路径应整体拒绝，alpha 也不得入库"
    );
}

fn write_zip_file(path: &Path, entries: &[(&str, &[u8])]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

#[test]
fn zip_import_scans_like_folder_and_keeps_archive_bytes() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let zip_path = native(fix.iso.join("inbox/pack.zip"));
    let alpha_md =
        "---\nname: zalpha\ndescription: Z Alpha\nversion: \"2.0.0\"\n---\n\nZ Alpha 正文。\n";
    let beta_md = "---\nname: zbeta\n---\n\nZ Beta 正文。\n";
    write_zip_file(
        &zip_path,
        &[
            ("pack/alpha/SKILL.md", alpha_md.as_bytes()),
            ("pack/alpha/notes.txt", b"notes\n"),
            ("pack/beta/SKILL.md", beta_md.as_bytes()),
            ("pack/README.md", b"readme\n"),
        ],
    );
    let zip_bytes = fs::read(&zip_path).unwrap();
    let before = full_snapshot(&fix.iso, &[]);
    let zip_arg = zip_path.to_string_lossy().to_string();

    let output = run(&["library-scan", &zip_arg, "--json"], &fix.iso);
    let scan = json_stdout(&output, "library-scan zip");
    assert_eq!(
        scan["source"],
        json!({
            "kind": "zip",
            "input": zip_arg,
            "location": zip_path.to_string_lossy(),
            "ref": null,
            "subpath": null,
            "commit": null,
        })
    );
    let zip_location = zip_path.to_string_lossy().to_string();
    assert_eq!(
        scan["skills"],
        json!([
            {
                "path": "pack/alpha",
                "name": "zalpha",
                "description": "Z Alpha",
                "version": "2.0.0",
                "location": format!("{zip_location}!/pack/alpha"),
                "selected": false,
                "existingSkill": null,
            },
            {
                "path": "pack/beta",
                "name": "zbeta",
                "description": null,
                "version": null,
                "location": format!("{zip_location}!/pack/beta"),
                "selected": false,
                "existingSkill": null,
            },
        ])
    );
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "ZIP 扫描不得写入任何内容"
    );
    let before_import = full_snapshot(&fix.iso, &["data/library"]);

    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &zip_arg,
                "--select",
                "pack/alpha",
                "--json",
            ],
            &fix.iso,
        )
    });
    let outcome = json_stdout(&output, "library-import zip alpha");
    let imported = outcome["imported"].as_array().expect("imported");
    assert_eq!(imported.len(), 1, "应恰好导入一项：{outcome}");
    assert_eq!(imported[0]["path"], "pack/alpha");
    assert_eq!(imported[0]["status"], "added");
    assert_eq!(imported[0]["newSkill"], true);

    assert_eq!(fs::read(&zip_path).unwrap(), zip_bytes, "ZIP 字节不得变化");
    assert_eq!(
        before_import,
        full_snapshot(&fix.iso, &["data/library"]),
        "除 data/library 外不得有变化或 tmp 残留"
    );

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "ZIP 导入后 library-list");
    let names: Vec<&str> = list["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["zalpha"]);

    let output = run(&["library-show", "zalpha", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show zalpha");
    let revision = assert_single_revision_show(&show, "2.0.0", false);
    assert_eq!(
        revision["origins"],
        json!([{ "source": null, "archive": {"path": zip_location, "entry": "pack/alpha"} }])
    );
    let file_paths: Vec<&str> = revision["files"]
        .as_array()
        .expect("修订文件清单")
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert!(file_paths.contains(&"SKILL.md"), "文件清单：{file_paths:?}");
    assert!(
        file_paths.contains(&"notes.txt"),
        "文件清单：{file_paths:?}"
    );
    let recommended = &general_variant(&show)["recommended"];
    assert_eq!(recommended["version"], "2.0.0");
    assert_eq!(recommended["revision"], revision["revision"]);
    assert_eq!(recommended["mode"], "auto");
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

fn git_fixture() -> (Fixture, PathBuf, String, String) {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let git_home = fix.iso.join("githome");
    let repo = native(fix.iso.join("inbox/skills-repo"));
    init_git_repo(&repo, &git_home);
    write_repo_file(
        &repo,
        "skills/galpha/SKILL.md",
        "---\nname: galpha\ndescription: G Alpha\nversion: \"0.3.0\"\n---\n\nG Alpha 正文。\n",
    );
    write_repo_file(
        &repo,
        "skills/gbeta/SKILL.md",
        "---\nname: gbeta\n---\n\nG Beta 正文。\n",
    );
    write_repo_file(
        &repo,
        "other/gdelta/SKILL.md",
        "---\nname: gdelta\n---\n\nG Delta 正文。\n",
    );
    let sha = commit_git_repo(&repo, &git_home);
    let url = file_url(&repo);
    (fix, repo, sha, url)
}

#[test]
fn git_url_with_repo_subdirectory_imports_from_local_repository() {
    let (fix, _repo, sha, url) = git_fixture();
    let before = full_snapshot(&fix.iso, &[]);

    let output = run(&["library-scan", &url, "--json"], &fix.iso);
    let scan = json_stdout(&output, "library-scan git root");
    assert_eq!(
        scan["source"],
        json!({
            "kind": "git",
            "input": url,
            "location": url,
            "ref": null,
            "subpath": null,
            "commit": sha,
        })
    );
    let paths: Vec<&str> = scan["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["other/gdelta", "skills/galpha", "skills/gbeta"]);
    let alpha = scan["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["path"] == "skills/galpha")
        .expect("galpha");
    assert_eq!(alpha["location"], json!(format!("{url}!/skills/galpha")));

    let tree_url = format!("{url}/tree/main/skills");
    let output = run(&["library-scan", &tree_url, "--json"], &fix.iso);
    let scan = json_stdout(&output, "library-scan git tree");
    assert_eq!(
        scan["source"],
        json!({
            "kind": "git",
            "input": tree_url,
            "location": url,
            "ref": "main",
            "subpath": "skills",
            "commit": sha,
        })
    );
    let paths: Vec<&str> = scan["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["galpha", "gbeta"]);
    let alpha = &scan["skills"].as_array().unwrap()[0];
    assert_eq!(alpha["location"], json!(format!("{url}!/skills/galpha")));

    let blob_url = format!("{url}/blob/main/skills/gbeta/SKILL.md");
    let output = run(&["library-scan", &blob_url, "--json"], &fix.iso);
    let scan = json_stdout(&output, "library-scan git blob");
    assert_eq!(
        scan["source"],
        json!({
            "kind": "git",
            "input": blob_url,
            "location": url,
            "ref": "main",
            "subpath": "skills/gbeta",
            "commit": sha,
        })
    );
    assert_eq!(
        scan["skills"],
        json!([
            {
                "path": ".",
                "name": "gbeta",
                "description": null,
                "version": null,
                "location": format!("{url}!/skills/gbeta"),
                "selected": false,
                "existingSkill": null,
            }
        ])
    );
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "三次 Git 扫描不得写入任何内容"
    );
    let before_import = full_snapshot(&fix.iso, &["data/library"]);

    let output = confirm::write(|| {
        run(
            &["library-import", &tree_url, "--select", "galpha", "--json"],
            &fix.iso,
        )
    });
    let outcome = json_stdout(&output, "library-import git galpha");
    assert_eq!(outcome["imported"].as_array().expect("imported").len(), 1);
    assert_eq!(outcome["imported"][0]["status"], "added");
    assert_eq!(outcome["imported"][0]["newSkill"], true);
    assert_eq!(
        before_import,
        full_snapshot(&fix.iso, &["data/library"]),
        "除 data/library 外不得有变化或 tmp 残留"
    );

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "Git 导入后 library-list");
    let names: Vec<&str> = list["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["galpha"]);

    let output = run(&["library-show", "galpha", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show galpha");
    let revision = assert_single_revision_show(&show, "0.3.0", false);
    assert_eq!(
        revision["origins"],
        json!([{ "source": {"sourceUrl": url, "relativePath": "skills/galpha", "ref": "main", "commit": sha} }])
    );
    let recommended = &general_variant(&show)["recommended"];
    assert_eq!(recommended["version"], "0.3.0");
    assert_eq!(recommended["revision"], revision["revision"]);
    assert_eq!(recommended["mode"], "auto");
}

fn sorted_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value
        .as_object()
        .expect("应为 JSON 对象")
        .keys()
        .cloned()
        .collect();
    keys.sort();
    keys
}

#[test]
fn three_source_kinds_share_one_entry_and_one_scan_shape() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let skill_md =
        "---\nname: same-skill\ndescription: 同一份\nversion: \"1.1.0\"\n---\n\n同一正文。\n";

    let folder_skill = native(fix.iso.join("inbox/folder-src/same"));
    fs::create_dir_all(&folder_skill).unwrap();
    fs::write(folder_skill.join("SKILL.md"), skill_md).unwrap();
    fs::write(folder_skill.join("ref.md"), "reference\n").unwrap();
    let folder_arg = fix
        .iso
        .join("inbox/folder-src")
        .to_string_lossy()
        .to_string();

    let zip_path = native(fix.iso.join("inbox/same.zip"));
    write_zip_file(
        &zip_path,
        &[
            ("same/SKILL.md", skill_md.as_bytes()),
            ("same/ref.md", b"reference\n"),
        ],
    );
    let zip_arg = zip_path.to_string_lossy().to_string();

    let git_home = fix.iso.join("githome");
    let repo = native(fix.iso.join("inbox/same-repo"));
    init_git_repo(&repo, &git_home);
    write_repo_file(&repo, "same/SKILL.md", skill_md);
    write_repo_file(&repo, "same/ref.md", "reference\n");
    commit_git_repo(&repo, &git_home);
    let git_arg = file_url(&repo);

    let mut scans = Vec::new();
    for input in [&folder_arg, &zip_arg, &git_arg] {
        let output = run(&["library-scan", input, "--json"], &fix.iso);
        scans.push(json_stdout(&output, "library-scan 三来源"));
    }

    let source_keys: Vec<Vec<String>> = scans
        .iter()
        .map(|scan| sorted_keys(&scan["source"]))
        .collect();
    assert!(
        source_keys.iter().all(|keys| *keys == source_keys[0]),
        "三种来源 source 键集合应相同：{source_keys:?}"
    );
    assert_eq!(
        source_keys[0],
        vec!["commit", "input", "kind", "location", "ref", "subpath"]
    );

    let skill_keys: Vec<Vec<String>> = scans
        .iter()
        .map(|scan| sorted_keys(&scan["skills"][0]))
        .collect();
    assert!(
        skill_keys.iter().all(|keys| *keys == skill_keys[0]),
        "三种来源 skills 键集合应相同：{skill_keys:?}"
    );
    assert_eq!(
        skill_keys[0],
        vec![
            "description",
            "existingSkill",
            "location",
            "name",
            "path",
            "selected",
            "version"
        ]
    );

    let projections: Vec<Value> = scans
        .iter()
        .map(|scan| {
            let skills = scan["skills"].as_array().expect("skills");
            assert_eq!(skills.len(), 1, "每种来源应恰一项：{scan}");
            let skill = &skills[0];
            json!([
                skill["path"],
                skill["name"],
                skill["description"],
                skill["version"],
                skill["selected"],
                skill["existingSkill"],
            ])
        })
        .collect();
    assert_eq!(
        projections[0], projections[1],
        "folder 与 ZIP 扫描视图应一致"
    );
    assert_eq!(
        projections[0], projections[2],
        "folder 与 Git 扫描视图应一致"
    );
    assert_eq!(
        projections[0],
        json!(["same", "same-skill", "同一份", "1.1.0", false, null])
    );
}

#[test]
fn mcp_scan_matches_cli_for_folder_zip_and_git() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let skill_md =
        "---\nname: mcp-skill\ndescription: MCP 扫描\nversion: \"1.0.0\"\n---\n\n正文。\n";

    let folder_root = native(fix.iso.join("inbox/mcp-folder"));
    fs::create_dir_all(folder_root.join("same")).unwrap();
    fs::write(folder_root.join("same/SKILL.md"), skill_md).unwrap();
    let folder_arg = folder_root.to_string_lossy().to_string();

    let zip_path = native(fix.iso.join("inbox/mcp.zip"));
    write_zip_file(&zip_path, &[("same/SKILL.md", skill_md.as_bytes())]);
    let zip_arg = zip_path.to_string_lossy().to_string();

    let git_home = fix.iso.join("githome");
    let repo = native(fix.iso.join("inbox/mcp-repo"));
    init_git_repo(&repo, &git_home);
    write_repo_file(&repo, "skills/same/SKILL.md", skill_md);
    commit_git_repo(&repo, &git_home);
    let git_arg = format!("{}/tree/main/skills", file_url(&repo));

    let evil_zip = native(fix.iso.join("inbox/evil.zip"));
    write_zip_file(
        &evil_zip,
        &[
            ("../evil.txt", b"evil"),
            ("ok/SKILL.md", skill_md.as_bytes()),
        ],
    );
    {
        let bytes = fs::read(&evil_zip).unwrap();
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(archive.by_index(0).unwrap().name(), "../evil.txt");
    }
    let evil_arg = evil_zip.to_string_lossy().to_string();

    let mut cli_scans = Vec::new();
    for input in [&folder_arg, &zip_arg, &git_arg] {
        let output = run(&["library-scan", input, "--json"], &fix.iso);
        cli_scans.push(json_stdout(&output, "CLI library-scan"));
    }

    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", &fix.iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
    let mut stdin = child.stdin.take().expect("MCP stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("MCP stdout"));
    let mut call = |request: Value| -> Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    };
    call(json!({
        "jsonrpc":"2.0",
        "id":1,
        "method":"initialize",
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-import-test","version":"0"}}
    }));

    let tools = call(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools/list tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        tool_names.contains(&"scan_library_import"),
        "tools/list 缺少 scan_library_import：{tool_names:?}"
    );
    assert!(
        !tool_names.contains(&"library_import"),
        "MCP 不应提供直接导入的工具：{tool_names:?}"
    );
    confirm::assert_gated(&tools, "import_library_skills");

    for (index, (input, cli_scan)) in [&folder_arg, &zip_arg, &git_arg]
        .iter()
        .zip(cli_scans.iter())
        .enumerate()
    {
        let response = call(json!({
            "jsonrpc":"2.0",
            "id":10+index,
            "method":"tools/call",
            "params":{"name":"scan_library_import","arguments":{"source":input}}
        }));
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("scan_library_import 文本");
        let mcp_scan: Value = serde_json::from_str(text).expect("MCP 扫描文本应为 JSON");
        assert_eq!(&mcp_scan, cli_scan, "MCP 与 CLI 扫描结果应完全一致");
        assert_eq!(response["result"]["isError"], false);
    }

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":20,
        "method":"tools/call",
        "params":{"name":"scan_library_import","arguments":{}}
    }));
    assert_eq!(response["error"]["code"], -32602);

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":21,
        "method":"tools/call",
        "params":{"name":"scan_library_import","arguments":{"source":evil_arg}}
    }));
    assert_eq!(response["result"]["isError"], true);
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("ZIP 错误文本");
    assert!(text.contains("不安全"), "错误文本应含「不安全」：{text}");

    drop(call);
    drop(stdin);
    let _ = child.kill();
}

#[test]
fn zip_with_traversal_or_absolute_entries_is_refused_without_writing_files() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let parent = fix._temp.path().to_path_buf();
    let ok_md = "---\nname: zip-ok\n---\n\nOK 正文。\n";
    let malicious = [
        "../evil.txt",
        "pack/../../evil.txt",
        "/abs-evil/evil.txt",
        "C:\\evil\\evil.txt",
    ];

    for (index, evil_name) in malicious.iter().enumerate() {
        let zip_path = fix.iso.join(format!("inbox/malicious-{index}.zip"));
        write_zip_file(
            &zip_path,
            &[(evil_name, b"evil"), ("ok/SKILL.md", ok_md.as_bytes())],
        );
        {
            let bytes = fs::read(&zip_path).unwrap();
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            let names: Vec<String> = (0..archive.len())
                .map(|index| archive.by_index(index).unwrap().name().to_string())
                .collect();
            assert!(
                names.iter().any(|name| name == evil_name),
                "ZIP 读回应保留恶意原名 {evil_name}：{names:?}"
            );
        }
        let zip_arg = zip_path.to_string_lossy().to_string();

        for args in [
            vec!["library-scan", zip_arg.as_str()],
            vec!["library-import", zip_arg.as_str(), "--select", "ok"],
        ] {
            let before = full_snapshot(&parent, &[]);
            let output = run(&args, &fix.iso);
            assert_eq!(
                output.status.code(),
                Some(1),
                "{args:?} 应退出 1：{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(stderr.contains("不安全"), "{args:?} stderr：{stderr}");
            assert!(stderr.contains(evil_name), "{args:?} stderr：{stderr}");
            assert!(
                stderr.contains("未写出任何文件"),
                "{args:?} stderr：{stderr}"
            );
            assert_eq!(
                before,
                full_snapshot(&parent, &[]),
                "{args:?} 不得写出任何文件"
            );
        }

        let snapshot = full_snapshot(&parent, &[]);
        assert!(
            !snapshot.keys().any(|path| path.ends_with("evil.txt")),
            "任何位置都不应出现 evil.txt：{:?}",
            snapshot
                .keys()
                .filter(|path| path.contains("evil"))
                .collect::<Vec<_>>()
        );
    }
}

/// 带冒号的文件名在 macOS/Linux 合法；Windows 存不下，必须整体拒绝，不能入库一份残缺内容。
#[test]
fn colon_file_names_are_refused_on_windows_and_imported_elsewhere() {
    let fix = three_skill_fixture();
    json_stdout(&run(&["library-list", "--json"], &fix.iso), "首次 library-list");
    let zip_md = "---\nname: colon\nversion: \"1.0.0\"\n---\n\n正文。\n";
    let zip_path = native(fix.iso.join("inbox/colon.zip"));
    write_zip_file(
        &zip_path,
        &[("colon/SKILL.md", zip_md.as_bytes()), ("colon/notes/ab:c.txt", b"data\n")],
    );

    // Windows 上写不出这个文件，直接用 Git 对象造出同样的提交。
    let git_home = fix.iso.join("githome");
    let repo = native(fix.iso.join("inbox/colon-repo"));
    init_git_repo(&repo, &git_home);
    write_repo_file(&repo, "colon-git/SKILL.md", &zip_md.replace("name: colon", "name: colon-git"));
    let repo_arg = repo.to_string_lossy().to_string();
    let git = |args: &[&str]| git_ok(&[&["-C", &repo_arg, "-c", "core.protectNTFS=false"], args].concat(), &git_home);
    let blob = git(&["hash-object", "-w", "colon-git/SKILL.md"]);
    git(&["add", "."]);
    git(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},colon-git/notes/ab:c.txt")]);
    git(&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-m", "fixture"]);

    let zip_arg = zip_path.to_string_lossy().to_string();
    for (source, name) in [(zip_arg, "colon"), (file_url(&repo), "colon-git")] {
        let before = full_snapshot(&fix.iso, &[]);
        let scan = run(&["library-scan", &source, "--json"], &fix.iso);
        let args = ["library-import", source.as_str(), "--select", name, "--json"];
        if cfg!(windows) {
            for output in [scan, run(&args, &fix.iso)] {
                assert_eq!(output.status.code(), Some(1), "{source} 应拒绝");
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert!(stderr.contains("ab:c.txt"), "{source}：{stderr}");
            }
            assert_eq!(before, full_snapshot(&fix.iso, &[]), "{source}：拒绝时不得改动任何文件");
        } else {
            json_stdout(&scan, "library-scan");
            json_stdout(&confirm::write(|| run(&args, &fix.iso)), "library-import");
            let show = json_stdout(&run(&["library-show", name, "--json"], &fix.iso), "library-show");
            assert!(show.to_string().contains("notes/ab:c.txt"), "{source}：{show}");
        }
    }
}

/// Windows 会改名、丢内容或合并的文件名：ZIP 整包拒绝，Git 只拒绝受影响的技能；
/// 其他平台只在磁盘会合并时拒绝，其余照常导入。
#[test]
fn names_windows_would_alter_are_refused_before_the_library_changes() {
    let fix = three_skill_fixture();
    json_stdout(&run(&["library-list", "--json"], &fix.iso), "首次 library-list");
    let md = |name: &str| format!("---\nname: {name}\nversion: \"1.0.0\"\n---\n\n正文。\n");
    let cases: [(&str, &[&str]); 6] = [
        ("dot", &["tail."]),
        ("space", &["tail "]),
        ("device", &["NUL"]),
        ("case", &["a.md", "A.md"]),
        ("case-reversed", &["A.md", "a.md"]),
        ("case-dirs", &["Docs/a.md", "docs/b.md"]),
    ];
    let git_home = fix.iso.join("githome");
    let commit = ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", "commit", "-m", "fixture"];

    for (skill, names) in cases {
        let zip_path = native(fix.iso.join(format!("inbox/{skill}.zip")));
        let zip_skill = format!("{skill}-zip");
        let body = md(&zip_skill);
        let paths: Vec<String> = names.iter().map(|name| format!("{zip_skill}/{name}")).collect();
        let mut entries = vec![(format!("{zip_skill}/SKILL.md"), body.as_bytes())];
        entries.extend(paths.iter().map(|path| (path.clone(), path.as_bytes())));
        let entries: Vec<(&str, &[u8])> = entries.iter().map(|(name, bytes)| (name.as_str(), *bytes)).collect();
        write_zip_file(&zip_path, &entries);

        let repo = native(fix.iso.join(format!("inbox/{skill}-repo")));
        init_git_repo(&repo, &git_home);
        write_repo_file(&repo, &format!("{skill}-git/SKILL.md"), &md(&format!("{skill}-git")));
        write_repo_file(&repo, &format!("{skill}-good/SKILL.md"), &md(&format!("{skill}-good")));
        let repo_arg = repo.to_string_lossy().to_string();
        let git = |args: &[&str]| {
            let options = ["-C", &repo_arg, "-c", "core.protectNTFS=false", "-c", "core.ignorecase=false"];
            git_ok(&[&options, args].concat(), &git_home)
        };
        git(&["add", "."]);
        for name in names {
            write_repo_file(&repo, "content.tmp", name);
            let blob = git(&["hash-object", "-w", "content.tmp"]);
            git(&["update-index", "--add", "--cacheinfo", &format!("100644,{blob},{skill}-git/{name}")]);
        }
        git(&commit);

        for (source, selected) in [
            (zip_path.to_string_lossy().to_string(), zip_skill),
            (file_url(&repo), format!("{skill}-git")),
        ] {
            let before = full_snapshot(&fix.iso, &[]);
            let args = ["library-import", source.as_str(), "--select", &selected, "--json"];
            if cfg!(windows) || (names.len() > 1 && disk_names::ignores_case(&fix.iso)) {
                if source.ends_with(".zip") {
                    let scan = run(&["library-scan", &source, "--json"], &fix.iso);
                    assert_eq!(scan.status.code(), Some(1), "{source} 扫描就应拒绝");
                }
                let output = run(&args, &fix.iso);
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert_eq!(output.status.code(), Some(1), "{source} 应拒绝：{}", String::from_utf8_lossy(&output.stdout));
                assert!(names.iter().all(|name| stderr.contains(name.trim_end())), "{source}：{stderr}");
                assert_eq!(before, full_snapshot(&fix.iso, &[]), "{source}：拒绝时不得改动任何文件");
            } else {
                json_stdout(&confirm::write(|| run(&args, &fix.iso)), "library-import");
                let show = json_stdout(&run(&["library-show", &selected, "--json"], &fix.iso), "library-show").to_string();
                assert!(names.iter().all(|name| show.contains(name)), "{source}：{show}");
            }
        }
        // 同一仓库里没有冲突的技能不受牵连（其余几类 Git for Windows 自己就拒绝检出）。
        if names.len() > 1 {
            let source = file_url(&repo);
            json_stdout(&run(&["library-scan", &source, "--json"], &fix.iso), "library-scan");
            let args = ["library-import", source.as_str(), "--select", &format!("{skill}-good"), "--json"];
            json_stdout(&confirm::write(|| run(&args, &fix.iso)), "library-import case-good");
        }
    }
}

/// 一个 ZIP 里两个技能目录只差大小写：合并后会丢一份 SKILL.md 并混入对方附件，扫描、预览都要拒绝。
#[test]
fn skill_directories_differing_only_in_case_are_never_merged_into_one() {
    let fix = three_skill_fixture();
    json_stdout(&run(&["library-list", "--json"], &fix.iso), "首次 library-list");
    let md = |name: &str| format!("---\nname: {name}\nversion: \"1.0.0\"\n---\n\n{name}\n");
    let (upper, lower) = (md("upper-case"), md("lower-case"));
    let zip_path = native(fix.iso.join("inbox/case-dirs.zip"));
    write_zip_file(
        &zip_path,
        &[
            ("CaseSkill/SKILL.md", upper.as_bytes()),
            ("CaseSkill/upper.txt", b"upper"),
            ("caseskill/SKILL.md", lower.as_bytes()),
            ("caseskill/lower.txt", b"lower"),
        ],
    );
    let zip = zip_path.to_string_lossy().to_string();
    let before = full_snapshot(&fix.iso, &[]);
    let scan = run(&["library-scan", &zip, "--json"], &fix.iso);
    let import = |path: &str| ["library-import", &zip, "--select", path, "--json"].map(String::from);
    if cfg!(windows) || disk_names::ignores_case(&fix.iso) {
        let mut outputs = vec![scan];
        for path in ["CaseSkill", "caseskill"] {
            outputs.push(run(&import(path).each_ref().map(String::as_str), &fix.iso));
        }
        for output in outputs {
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "应拒绝：{}", String::from_utf8_lossy(&output.stdout));
            assert!(stderr.contains("CaseSkill/SKILL.md") && stderr.contains("caseskill/SKILL.md"), "{stderr}");
        }
        assert_eq!(before, full_snapshot(&fix.iso, &[]), "拒绝时不得改动任何文件");
    } else {
        json_stdout(&scan, "library-scan");
        for (path, name, own, other) in [
            ("CaseSkill", "upper-case", "upper.txt", "lower.txt"),
            ("caseskill", "lower-case", "lower.txt", "upper.txt"),
        ] {
            let args = import(path);
            json_stdout(&confirm::write(|| run(&args.each_ref().map(String::as_str), &fix.iso)), "library-import");
            let show = json_stdout(&run(&["library-show", name, "--json"], &fix.iso), "library-show").to_string();
            assert!(show.contains(own) && !show.contains(other), "{show}");
        }
    }
}

#[test]
fn git_failure_or_no_skills_leaves_library_unchanged_with_reason() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let git_home = fix.iso.join("githome");

    let readme_repo = native(fix.iso.join("inbox/readme-repo"));
    init_git_repo(&readme_repo, &git_home);
    write_repo_file(&readme_repo, "README.md", "readme\n");
    commit_git_repo(&readme_repo, &git_home);
    let readme_url = file_url(&readme_repo);

    let empty_folder = native(fix.iso.join("inbox/empty-folder"));
    fs::create_dir_all(&empty_folder).unwrap();
    let empty_zip = native(fix.iso.join("inbox/empty.zip"));
    write_zip_file(&empty_zip, &[("README.md", b"readme\n")]);

    let outside_repo = fix._temp.path().join("outside-repo");
    init_git_repo(&outside_repo, &git_home);
    write_repo_file(
        &outside_repo,
        "SKILL.md",
        "---\nname: outside\n---\n\noutside\n",
    );
    commit_git_repo(&outside_repo, &git_home);

    let cases: Vec<(String, Vec<&str>)> = vec![
        (
            file_url(&fix.iso.join("inbox/missing-repo")),
            vec!["Git 拉取失败", "资源库未改动"],
        ),
        (readme_url.clone(), vec!["未在来源中发现技能"]),
        (
            empty_folder.to_string_lossy().to_string(),
            vec!["未在来源中发现技能"],
        ),
        (
            empty_zip.to_string_lossy().to_string(),
            vec!["未在来源中发现技能"],
        ),
        (
            format!("{readme_url}/tree/main/no-such-dir"),
            vec!["仓库中不存在子目录"],
        ),
        (file_url(&outside_repo), vec!["隔离根目录"]),
        ("not-a-source-xyz".to_string(), vec!["来源不存在"]),
    ];

    for (source, fragments) in cases {
        for args in [
            vec!["library-scan", source.as_str()],
            vec!["library-import", source.as_str(), "--select", "x"],
        ] {
            let before = full_snapshot(&fix.iso, &[]);
            let output = run(&args, &fix.iso);
            assert_eq!(
                output.status.code(),
                Some(1),
                "{args:?} 应退出 1：{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let stderr = String::from_utf8_lossy(&output.stderr);
            for fragment in &fragments {
                assert!(
                    stderr.contains(fragment),
                    "{args:?} stderr 应含「{fragment}」：{stderr}"
                );
            }
            assert_eq!(
                before,
                full_snapshot(&fix.iso, &[]),
                "{args:?} 失败不得改动隔离根目录"
            );
        }
    }
}

#[test]
fn import_never_touches_harness_directories() {
    let fix = three_skill_fixture();
    for (relative, content) in [
        (
            "home/.codex/skills/codex-own/SKILL.md",
            "---\nname: codex-own\n---\n\ncodex\n",
        ),
        (
            "home/.claude/skills/claude-own/SKILL.md",
            "---\nname: claude-own\n---\n\nclaude\n",
        ),
        ("home/.claude.json", "{\"mcpServers\":{}}"),
        (
            "home/.cursor/skills/cursor-own/SKILL.md",
            "---\nname: cursor-own\n---\n\ncursor\n",
        ),
    ] {
        let path = fix.iso.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    let folder_root = native(fix.iso.join("inbox/harness-folder"));
    fs::create_dir_all(folder_root.join("folder-one")).unwrap();
    fs::write(
        folder_root.join("folder-one/SKILL.md"),
        "---\nname: folder-one\n---\n\nfolder\n",
    )
    .unwrap();
    let zip_path = native(fix.iso.join("inbox/harness.zip"));
    write_zip_file(
        &zip_path,
        &[("zip-one/SKILL.md", b"---\nname: zip-one\n---\n\nzip\n")],
    );
    let git_home = fix.iso.join("githome");
    let repo = native(fix.iso.join("inbox/harness-repo"));
    init_git_repo(&repo, &git_home);
    write_repo_file(
        &repo,
        "git-one/SKILL.md",
        "---\nname: git-one\n---\n\ngit\n",
    );
    commit_git_repo(&repo, &git_home);

    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let before = full_snapshot(&fix.iso, &["data/library"]);

    let folder_arg = folder_root.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &folder_arg,
                "--select",
                "folder-one",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "导入 folder-one");

    let zip_arg = zip_path.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-import", &zip_arg, "--select", "zip-one", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "导入 zip-one");

    let git_arg = file_url(&repo);
    let output = confirm::write(|| {
        run(
            &["library-import", &git_arg, "--select", "git-one", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "导入 git-one");

    assert_eq!(
        before,
        full_snapshot(&fix.iso, &["data/library"]),
        "文件夹/ZIP/Git 导入都不得触碰 Harness、来源、tmp 或 state"
    );
    assert!(
        !fix.iso.join("data/state.json").exists(),
        "导入不得创建 data/state.json"
    );
}

#[test]
fn file_url_outside_isolation_is_refused_even_when_git_would_append_suffix() {
    let fix = three_skill_fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let git_home = fix.iso.join("githome");

    let outside_root = fix._temp.path().join("outside-bare");
    let source_repo = outside_root.join("source-repo");
    init_git_repo(&source_repo, &git_home);
    write_repo_file(
        &source_repo,
        "outside-skill/SKILL.md",
        "---\nname: outside-skill\n---\n\noutside\n",
    );
    commit_git_repo(&source_repo, &git_home);
    let source_arg = source_repo.to_string_lossy().to_string();
    let bare_arg = outside_root
        .join("outside.git")
        .to_string_lossy()
        .to_string();
    git_ok(&["clone", "--bare", &source_arg, &bare_arg], &git_home);
    let missing_without_suffix = outside_root.join("outside");
    assert!(
        !missing_without_suffix.exists(),
        "不带 .git 的路径本身应不存在"
    );
    let url = file_url(&missing_without_suffix);

    for args in [
        vec!["library-scan", url.as_str()],
        vec!["library-import", url.as_str(), "--select", "x"],
    ] {
        let before = full_snapshot(&fix.iso, &[]);
        let output = run(&args, &fix.iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "{args:?} 应退出 1：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("隔离根目录"),
            "{args:?} stderr 应含隔离根目录提示：{stderr}"
        );
        assert_eq!(
            before,
            full_snapshot(&fix.iso, &[]),
            "{args:?} 失败不得改动隔离根目录"
        );
    }
}

/// 依赖目录只提示：写明有多少文件、在哪里；要导入的内容和来源都不动。
#[test]
fn large_dependency_folders_are_reported_and_imported_whole() {
    let fix = three_skill_fixture();
    let modules = native(fix.three.join("alpha/scripts/node_modules"));
    for index in 0..200 {
        let package = modules.join(format!("pkg-{}", index % 20));
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join(format!("{index}.js")),
            format!("module.exports = {index};\n"),
        )
        .unwrap();
    }
    // 只有几个文件的不值得打扰。
    let few = native(fix.three.join("beta/node_modules/tiny"));
    fs::create_dir_all(&few).unwrap();
    fs::write(few.join("index.js"), "module.exports = 1;\n").unwrap();
    let before = full_snapshot(&fix.three, &[]);
    let source = fix.three.to_string_lossy().to_string();

    let scan = json_stdout(
        &run(&["library-scan", &source, "--json"], &fix.iso),
        "library-scan",
    );
    let found = |name: &str| {
        let skills = scan["skills"].as_array().unwrap();
        skills.iter().find(|skill| skill["name"] == name).unwrap()
    };
    assert_eq!(
        found("alpha")["dependencies"],
        json!([{"path": "scripts/node_modules", "files": 200}])
    );
    assert_eq!(found("alpha")["selected"], false);
    assert!(found("beta").get("dependencies").is_none(), "{scan}");
    let output = run(&["library-scan", &source], &fix.iso);
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        text.contains("含 200 个依赖文件（scripts/node_modules）"),
        "{text}"
    );
    assert_eq!(text.matches("个依赖文件").count(), 1, "{text}");

    let output = confirm::write(|| {
        run(&["library-import", &source, "--select", "alpha", "--json"], &fix.iso)
    });
    json_stdout(&output, "library-import");
    let show = json_stdout(
        &run(&["library-show", "alpha", "--json"], &fix.iso),
        "library-show",
    );
    let revision = assert_single_revision_show(&show, "1.0.0", false);
    let paths: Vec<&str> = revision["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| file["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths.len(), 2 + 200, "勾选了就整份带入，一个文件都不能少");
    assert!(paths.contains(&"scripts/node_modules/pkg-19/199.js"));
    assert_eq!(full_snapshot(&fix.three, &[]), before, "来源不动");
}
