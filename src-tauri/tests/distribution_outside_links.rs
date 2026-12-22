//! 工单 16/17/10：安装、更新与内容检查对越界链接的判定一致，字段统一为 outsideLinks。
#![cfg(unix)]

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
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
    let agents: Vec<Value> = ["cursor", "trae"]
        .iter()
        .map(|target| {
            let directory = match *target {
                "cursor" => ".cursor",
                "trae" => ".trae",
                other => panic!("未知测试 Harness：{other}"),
            };
            let skills = iso.join("home").join(directory).join("skills");
            json!({
                "id": format!("{}:{}", target, skills.display()),
                "name": match *target {
                    "cursor" => "Cursor",
                    _ => "Trae",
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
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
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

fn item<'a>(preview: &'a Value, id: &str) -> &'a Value {
    preview["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("缺少项 {id}：{preview}"))
}

fn distribute_args(targets: &[&str]) -> Vec<String> {
    let mut args = vec!["library-distribute".to_string(), "chain".to_string()];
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

fn add_source_skill(iso: &Path, source: &Path, merge: bool) -> Value {
    let source = source.to_string_lossy().to_string();
    let mut args = vec!["library-add", &source];
    if merge {
        args.push("--skill");
        args.push("chain");
    }
    args.push("--json");
    let output = confirm::write(|| run(&args, iso));
    json_stdout(&output, "library-add chain source")
}

/// 写 chain 技能源目录；with_escape 时加入判别对 d（绝对越界）与 x（词法在内、解析越界）。
fn write_chain_source(dir: &Path, version: &str, outside_dir: &Path, with_escape: bool) {
    fs::create_dir_all(dir.join("docs")).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: chain\ndescription: 链式链接\nversion: \"{version}\"\n---\n\n正文。\n"),
    )
    .unwrap();
    fs::write(dir.join("docs/guide.md"), "guide\n").unwrap();
    std::os::unix::fs::symlink("docs/guide.md", dir.join("alias.md")).unwrap();
    std::os::unix::fs::symlink("../SKILL.md", dir.join("docs/up.md")).unwrap();
    if with_escape {
        std::os::unix::fs::symlink(outside_dir, dir.join("d")).unwrap();
        std::os::unix::fs::symlink("d/../SKILL.md", dir.join("x")).unwrap();
    }
}

fn install_confirmed(iso: &Path, targets: &[&str]) -> Value {
    let args = distribute_args(targets);
    let preview_output = run_owned(&args, iso);
    let preview = json_stdout(&preview_output, "chain distribute preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let args = confirm_args(args, preview_id, &[]);
    let confirm = confirm::write(|| run_owned(&args, iso));
    json_stdout(&confirm, "chain distribute confirm")
}

#[test]
fn install_update_and_content_check_share_one_outside_link_rule() {
    let fix = fixture();
    migrate(&fix.iso);
    let outside_dir = fix.iso.join("outside-dir");
    fs::create_dir_all(&outside_dir).unwrap();
    fs::write(outside_dir.join("secret.txt"), "outside\n").unwrap();

    let sources = fix.iso.join("sources");
    let v1 = sources.join("chain-v1");
    write_chain_source(&v1, "1.0.0", &outside_dir, false);
    let add1 = add_source_skill(&fix.iso, &v1, false);
    assert_eq!(add1["status"], "added");
    let rev1 = add1["revision"].as_str().expect("v1 修订").to_string();
    verify_revision(&fix.iso, &rev1, "trae");
    let confirmed = install_confirmed(&fix.iso, &["trae"]);
    assert_eq!(
        item(&confirmed, "chain@trae")["result"],
        "succeeded",
        "v1 应安装到 trae：{confirmed}"
    );
    let installs: Value = serde_json::from_slice(
        &fs::read(fix.iso.join("data/library-installs.json")).expect("安装记录"),
    )
    .unwrap();
    assert_eq!(
        installs["installs"][0]["revision"],
        json!(rev1),
        "安装记录应为 v1"
    );

    let v2 = sources.join("chain-v2");
    write_chain_source(&v2, "2.0.0", &outside_dir, true);
    let add2 = add_source_skill(&fix.iso, &v2, true);
    assert_eq!(add2["status"], "added");
    let rev2 = add2["revision"].as_str().expect("v2 修订").to_string();
    assert_ne!(rev1, rev2);
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "chain",
                "--variant",
                "general",
                "--revision",
                &rev2,
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "library-recommend v2");
    verify_revision(&fix.iso, &rev2, "trae");
    verify_revision(&fix.iso, &rev2, "cursor");

    let expected_links = json!([
        {"path": "d", "target": outside_dir.to_string_lossy()},
        {"path": "x", "target": "d/../SKILL.md"},
    ]);

    let output = confirm::write(|| {
        run(
            &["library-verify", &rev2, "--target", "trae", "--json"],
            &fix.iso,
        )
    });
    let verified = json_stdout(&output, "library-verify v2 content check");
    let outside_flags: Vec<&Value> = verified["content"]["flags"]
        .as_array()
        .expect("content flags 应为数组")
        .iter()
        .filter(|flag| {
            flag["kinds"]
                .as_array()
                .expect("kinds 应为数组")
                .iter()
                .any(|kind| kind == "outsideLink")
        })
        .collect();
    let flag_paths: Vec<&str> = outside_flags
        .iter()
        .map(|flag| flag["path"].as_str().expect("flag path"))
        .collect();
    assert_eq!(
        flag_paths,
        vec!["d", "x"],
        "内容检查应恰好标出 d 与 x：{}",
        verified["content"]["flags"]
    );

    let args = distribute_args(&["trae"]);
    let preview_output = run_owned(&args.clone(), &fix.iso);
    let preview = json_stdout(&preview_output, "chain update preview");
    let entry = item(&preview, "chain@trae");
    assert_eq!(entry["action"], "update", "应为更新项：{entry}");
    assert_eq!(entry["status"], "blocked", "更新应阻断：{entry}");
    assert_eq!(entry["selectable"], false, "阻断项不可选择：{entry}");
    assert_eq!(entry["defaultSelected"], false, "阻断项默认不选：{entry}");
    assert_eq!(
        entry["outsideLinks"], expected_links,
        "更新项越界链接清单应含 d 与 x：{entry}"
    );
    assert!(
        entry.get("escapingLinks").is_none(),
        "不应再有 escapingLinks 字段：{entry}"
    );
    let reason = entry["reason"].as_str().expect("blocked reason");
    assert!(
        reason.contains("指向修订内容之外的符号链接"),
        "reason 应说明越界链接：{reason}"
    );
    assert!(reason.contains('d'), "reason 应含 d：{reason}");
    assert!(reason.contains('x'), "reason 应含 x：{reason}");

    let preview_id = preview["previewId"].as_str().expect("previewId");
    let before = full_snapshot(&fix.iso, &CACHE_EXCLUDES);
    let output = run_owned(
        &confirm_args(args, preview_id, &["--select", "chain@trae"]),
        &fix.iso,
    );
    assert!(
        !output.status.success(),
        "选择不可执行项应失败：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &CACHE_EXCLUDES),
        before,
        "拒绝 --select 不得写入隔离根"
    );
    let installs: Value = serde_json::from_slice(
        &fs::read(fix.iso.join("data/library-installs.json")).expect("安装记录"),
    )
    .unwrap();
    assert_eq!(
        installs["installs"][0]["revision"],
        json!(rev1),
        "拒绝后安装记录应仍为 v1"
    );

    for command in ["library-distribute", "library-install"] {
        let output = run(
            &[command, "chain", "--target", "cursor", "--json"],
            &fix.iso,
        );
        let preview = json_stdout(&output, "chain fresh install preview");
        let entry = item(&preview, "chain@cursor");
        assert_eq!(
            entry["action"], "install",
            "{command} 应为新安装项：{entry}"
        );
        assert_eq!(
            entry["status"], "blocked",
            "{command} 新安装应阻断：{entry}"
        );
        assert_eq!(
            entry["outsideLinks"], expected_links,
            "{command} 新安装越界链接清单应含 d 与 x：{entry}"
        );
        assert!(
            entry.get("escapingLinks").is_none(),
            "{command} 不应再有 escapingLinks 字段：{entry}"
        );
    }
}
