//! 工单 07：资源库多修订存储与详情。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;
#[path = "support/revision_guard.rs"]
mod revision_guard;

use native_path::native;
use revision_guard::allow_tampering;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
const PDF_B_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文 B。\n";
const PDF_RUN_TXT: &str = "run-script-bytes\n";
const NOTE_SKILL_MD: &str = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";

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

fn write_skill(root: &Path, skill_md: &str, extra: &[(&str, &str)]) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join("SKILL.md"), skill_md).unwrap();
    for (rel, content) in extra {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
}

fn write_hub_skill(iso: &Path, dir_name: &str, skill_md: &str, extra: &[(&str, &str)]) {
    write_skill(&iso.join("hub").join(dir_name), skill_md, extra);
}

fn run_with_env(args: &[&str], iso: &Path, extra_env: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT");
    for (key, value) in extra_env {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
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

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 按 DESIGN.md 规格直接计算预期修订指纹（不调用产品代码）。
fn spec_fingerprint(entries: &[(&str, &[u8])]) -> String {
    let mut sorted: Vec<(&str, &[u8])> = entries.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut hasher = Sha256::new();
    for (rel, content) in sorted {
        hasher.update(rel.as_bytes());
        hasher.update(b"\0");
        hasher.update(content);
        hasher.update(b"\0");
    }
    format!("sha256:{:x}", hasher.finalize())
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

    write_hub_skill(
        &iso,
        "pdf-tools",
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);

    let codex_skills = native(iso.join("home/.codex/skills"));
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

fn pdf_a_revision() -> String {
    spec_fingerprint(&[
        ("SKILL.md", PDF_SKILL_MD.as_bytes()),
        ("scripts/run.txt", PDF_RUN_TXT.as_bytes()),
    ])
}

fn pdf_b_revision() -> String {
    spec_fingerprint(&[
        ("SKILL.md", PDF_B_SKILL_MD.as_bytes()),
        ("scripts/run.txt", PDF_RUN_TXT.as_bytes()),
    ])
}

fn pdf_tools(list: &Value) -> &Value {
    list["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .find(|skill| skill["name"] == "pdf-tools")
        .expect("pdf-tools")
}

#[test]
fn duplicate_content_yields_one_revision_and_same_version_different_content_stays_separate() {
    let fix = fixture();
    migrate(&fix.iso);

    let inbox = fix.iso.join("inbox");
    let pdf_b = inbox.join("pdf-b");
    write_skill(&pdf_b, PDF_B_SKILL_MD, &[("scripts/run.txt", PDF_RUN_TXT)]);
    let pdf_a_again = inbox.join("pdf-a-again");
    write_skill(
        &pdf_a_again,
        PDF_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );

    let before_output = run(&["library-list", "--json"], &fix.iso);
    let before = json_stdout(&before_output, "初次 library-list");
    let a_revision = pdf_a_revision();
    let b_revision = pdf_b_revision();
    let initial_revisions = pdf_tools(&before)["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("初始修订列表");
    assert_eq!(initial_revisions.len(), 1);
    assert_eq!(initial_revisions[0]["revision"], json!(a_revision));
    let initial_imported_at = initial_revisions[0]["importedAt"]
        .as_str()
        .expect("A importedAt")
        .to_string();

    let pdf_b_arg = pdf_b.to_string_lossy().to_string();
    let add_b_output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    let add_b = json_stdout(&add_b_output, "library-add pdf-b");
    assert_eq!(add_b["status"], "added");
    assert_eq!(add_b["skill"], "pdf-tools");
    assert_eq!(add_b["variant"], "general");
    assert_eq!(add_b["version"], "1.2.0");
    assert_eq!(add_b["revision"], json!(b_revision));

    let pdf_a_arg = pdf_a_again.to_string_lossy().to_string();
    let add_a_output = confirm::write(|| {
        run(
            &["library-add", &pdf_a_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    let add_a = json_stdout(&add_a_output, "library-add pdf-a-again");
    assert_eq!(add_a["status"], "duplicate");
    assert_eq!(add_a["revision"], json!(a_revision));

    let list_output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&list_output, "library-list");
    assert_eq!(list["initialized"], true);
    let names: Vec<&str> = list["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["note-taker", "pdf-tools"]);

    let pdf = pdf_tools(&list);
    assert_eq!(pdf["variants"].as_array().unwrap().len(), 1);
    assert_eq!(pdf["variants"][0]["name"], "general");
    assert_eq!(pdf["variants"][0]["versions"].as_array().unwrap().len(), 1);
    assert_eq!(pdf["variants"][0]["versions"][0]["version"], "1.2.0");
    let revisions = pdf["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("修订列表");
    assert_eq!(revisions.len(), 2, "同版本不同内容应分别保留");
    let revision_set: BTreeSet<&str> = revisions
        .iter()
        .map(|revision| revision["revision"].as_str().unwrap())
        .collect();
    assert_eq!(
        revision_set,
        BTreeSet::from([a_revision.as_str(), b_revision.as_str()])
    );

    let a = revisions
        .iter()
        .find(|revision| revision["revision"] == a_revision)
        .expect("A 修订");
    assert_eq!(a["importedAt"], json!(initial_imported_at));
    let a_origins = a["origins"].as_array().expect("A origins");
    assert!(
        a_origins
            .iter()
            .any(|origin| origin["legacyDir"] == "pdf-tools"),
        "A origins 应含 legacyDir=pdf-tools：{a_origins:?}"
    );
    assert!(
        a_origins.iter().any(|origin| origin["folder"] == pdf_a_arg),
        "A origins 应含 folder={pdf_a_arg}：{a_origins:?}"
    );

    let b = revisions
        .iter()
        .find(|revision| revision["revision"] == b_revision)
        .expect("B 修订");
    let b_origins = b["origins"].as_array().expect("B origins");
    assert_eq!(b_origins.len(), 1);
    assert_eq!(b_origins[0]["folder"], json!(pdf_b_arg));
    let b_imported_at = b["importedAt"].as_str().expect("B importedAt");
    let b_time =
        chrono::DateTime::parse_from_rfc3339(b_imported_at).expect("B importedAt 应为 RFC3339");
    let a_time = chrono::DateTime::parse_from_rfc3339(&initial_imported_at)
        .expect("A importedAt 应为 RFC3339");
    assert!(b_time >= a_time, "B 入库时间不得早于 A");

    for revision in revisions {
        assert_eq!(revision["integrity"], "ok");
        assert_eq!(revision["distributable"], true);
    }

    let revision_dirs: Vec<PathBuf> = fs::read_dir(fix.iso.join("data/library/revisions"))
        .expect("revisions 目录")
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(revision_dirs.len(), 3, "应恰好三个修订目录");
    let b_dir = fix
        .iso
        .join("data/library/revisions")
        .join(b_revision.strip_prefix("sha256:").unwrap());
    assert_eq!(
        full_snapshot(&b_dir.join("content"), &[]),
        full_snapshot(&pdf_b, &[]),
        "B content 应与 inbox/pdf-b 逐字节一致"
    );

    let human_output = run(&["library-list"], &fix.iso);
    assert!(
        human_output.status.success(),
        "人类输出 library-list 应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(
        human
            .lines()
            .any(|line| line.contains(&a_revision) && line.contains("入库")),
        "应有一行同时含 A 完整指纹和「入库」：\n{human}"
    );
    assert!(
        human
            .lines()
            .any(|line| line.contains(&b_revision) && line.contains(&pdf_b_arg)),
        "应有一行同时含 B 完整指纹和 pdf-b 路径：\n{human}"
    );
}

#[test]
fn same_name_without_skill_is_refused_and_new_name_creates_skill() {
    let fix = fixture();
    migrate(&fix.iso);
    let library = native(fix.iso.join("data/library"));

    let inbox = fix.iso.join("inbox");
    let same_name = inbox.join("same-name");
    write_skill(
        &same_name,
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n同名新内容。\n",
        &[],
    );
    let before = full_snapshot(&library, &[]);
    let same_name_arg = same_name.to_string_lossy().to_string();
    let output = run(&["library-add", &same_name_arg, "--json"], &fix.iso);
    assert!(!output.status.success(), "同名不带 --skill 应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("不会自动合并同名技能"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&library, &[]), before, "拒绝后资源库不应变化");

    let upper_name = inbox.join("upper-name");
    write_skill(
        &upper_name,
        "---\nname: PDF-Tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n大小写同名。\n",
        &[],
    );
    let before = full_snapshot(&library, &[]);
    let upper_name_arg = upper_name.to_string_lossy().to_string();
    let output = run(&["library-add", &upper_name_arg, "--json"], &fix.iso);
    assert!(!output.status.success(), "大小写同名不带 --skill 应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("不会自动合并同名技能"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&library, &[]), before, "拒绝后资源库不应变化");

    let brand_new = inbox.join("brand-new");
    write_skill(
        &brand_new,
        "---\nname: brand-new\ndescription: 新技能\n---\n\n全新内容。\n",
        &[],
    );
    let brand_new_arg = brand_new.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &brand_new_arg, "--json"], &fix.iso));
    let added = json_stdout(&output, "library-add brand-new");
    assert_eq!(added["status"], "added");
    assert_eq!(added["skill"], "brand-new");
    assert_eq!(added["newSkill"], true);
    assert_eq!(added["version"], "1.0.0");
    assert_eq!(added["versionInferred"], true);

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    let names: Vec<&str> = list["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["brand-new", "note-taker", "pdf-tools"]);
    let brand = list["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["name"] == "brand-new")
        .expect("brand-new");
    assert_eq!(brand["categories"], json!([]));
    assert_eq!(brand["variants"].as_array().unwrap().len(), 1);
    assert_eq!(brand["variants"][0]["name"], "general");

    let before = full_snapshot(&library, &[]);
    let output = run(
        &[
            "library-add",
            &brand_new_arg,
            "--skill",
            "no-such",
            "--json",
        ],
        &fix.iso,
    );
    assert!(!output.status.success(), "--skill no-such 应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("资源库中没有名为"), "stderr：{stderr}");
    assert_eq!(full_snapshot(&library, &[]), before, "拒绝后资源库不应变化");
}

#[test]
fn revisions_are_immutable_changes_create_new_revision_or_are_refused() {
    let fix = fixture();
    migrate(&fix.iso);

    let pdf_b = native(fix.iso.join("inbox/pdf-b"));
    write_skill(&pdf_b, PDF_B_SKILL_MD, &[("scripts/run.txt", PDF_RUN_TXT)]);
    let pdf_b_arg = pdf_b.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    let added = json_stdout(&output, "library-add pdf-b");
    assert_eq!(added["status"], "added");
    let b_revision = pdf_b_revision();
    let b_dir = fix
        .iso
        .join("data/library/revisions")
        .join(b_revision.strip_prefix("sha256:").unwrap());
    let b_snapshot = full_snapshot(&b_dir, &[]);

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "初次 library-list");
    let revisions = pdf_tools(&list)["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("修订列表");
    let b_imported_at = revisions
        .iter()
        .find(|revision| revision["revision"] == b_revision)
        .expect("B 修订")["importedAt"]
        .as_str()
        .expect("B importedAt")
        .to_string();

    let pdf_c_skill_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文 C。\n";
    fs::write(pdf_b.join("SKILL.md"), pdf_c_skill_md).unwrap();
    let c_revision = spec_fingerprint(&[
        ("SKILL.md", pdf_c_skill_md.as_bytes()),
        ("scripts/run.txt", PDF_RUN_TXT.as_bytes()),
    ]);
    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    let added_c = json_stdout(&output, "library-add 修改后的 pdf-b");
    assert_eq!(added_c["status"], "added");
    assert_eq!(added_c["revision"], json!(c_revision));
    assert_eq!(
        full_snapshot(&b_dir, &[]),
        b_snapshot,
        "新内容入库不得改动已入库 B 修订"
    );

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "C 入库后 library-list");
    let revisions = pdf_tools(&list)["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("修订列表");
    let revision_set: BTreeSet<&str> = revisions
        .iter()
        .map(|revision| revision["revision"].as_str().unwrap())
        .collect();
    assert_eq!(
        revision_set,
        BTreeSet::from([
            pdf_a_revision().as_str(),
            b_revision.as_str(),
            c_revision.as_str()
        ]),
        "1.2.0 下应恰好保留 A、B、C"
    );
    let b_after_c = revisions
        .iter()
        .find(|revision| revision["revision"] == b_revision)
        .expect("B 修订");
    assert_eq!(b_after_c["importedAt"], json!(b_imported_at));

    fs::write(pdf_b.join("SKILL.md"), PDF_B_SKILL_MD).unwrap();
    use std::io::Write;
    allow_tampering(&fix.iso, &b_dir.join("content/SKILL.md"));
    let mut tampered = fs::OpenOptions::new()
        .append(true)
        .open(b_dir.join("content/SKILL.md"))
        .unwrap();
    writeln!(tampered, "篡改").unwrap();
    drop(tampered);

    let library = native(fix.iso.join("data/library"));
    let before = full_snapshot(&library, &[]);
    let output = run(
        &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
        &fix.iso,
    );
    assert!(!output.status.success(), "篡改后重新入库原内容应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("拒绝覆盖已入库修订"), "stderr：{stderr}");
    assert_eq!(
        full_snapshot(&library, &[]),
        before,
        "拒绝后不得修复、覆盖或改动资源库"
    );
}

fn expected_revision_files(skill_md: &str) -> Value {
    json!([
        {
            "path": "SKILL.md",
            "sha256": sha256_hex(skill_md.as_bytes()),
            "size": skill_md.len(),
        },
        {
            "path": "scripts/run.txt",
            "sha256": sha256_hex(PDF_RUN_TXT.as_bytes()),
            "size": PDF_RUN_TXT.len(),
        }
    ])
}

/// 列表与详情给出 SKILL.md 里的简介：只当作文字读取、限制长度；没有或读不出时为 null。
#[test]
fn skills_carry_a_bounded_description_from_skill_md() {
    let fix = fixture();
    migrate(&fix.iso);
    let long = "很长的简介。".repeat(200);
    let cases = [
        ("plain-desc", "description: 提取并合并 PDF".to_string()),
        (
            "folded-desc",
            "description: >\n  第一行\n  第二行".to_string(),
        ),
        ("long-desc", format!("description: {long}")),
        ("no-desc", "version: 1.0.0".to_string()),
    ];
    for (name, line) in &cases {
        let source = native(fix.iso.join("inbox").join(name));
        write_skill(
            &source,
            &format!("---\nname: {name}\n{line}\n---\n\n正文。\n"),
            &[],
        );
        let path = source.to_string_lossy().to_string();
        let output = confirm::write(|| run(&["library-add", &path, "--json"], &fix.iso));
        assert_eq!(json_stdout(&output, name)["status"], "added");
    }
    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    let description = |name: &str| {
        list["skills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|skill| skill["name"] == name)
            .unwrap_or_else(|| panic!("缺少 {name}"))["description"]
            .clone()
    };
    assert_eq!(description("plain-desc"), "提取并合并 PDF");
    assert_eq!(description("folded-desc"), "第一行 第二行");
    let shown = description("long-desc");
    let shown = shown.as_str().unwrap();
    assert!(
        shown.chars().count() == 301 && shown.ends_with('…'),
        "{shown}"
    );
    assert_eq!(description("no-desc"), Value::Null);
    let output = run(&["library-show", "plain-desc", "--json"], &fix.iso);
    let detail = json_stdout(&output, "library-show");
    assert_eq!(detail["description"], "提取并合并 PDF");
}

#[test]
fn skill_detail_shows_categories_variants_versions_revisions_origins_and_files() {
    let fix = fixture();
    migrate(&fix.iso);
    let pdf_b = native(fix.iso.join("inbox/pdf-b"));
    write_skill(&pdf_b, PDF_B_SKILL_MD, &[("scripts/run.txt", PDF_RUN_TXT)]);
    let pdf_b_arg = pdf_b.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    let added = json_stdout(&output, "library-add pdf-b");
    assert_eq!(added["status"], "added");

    let output = run(&["library-show", "PDF-Tools", "--json"], &fix.iso);
    let detail = json_stdout(&output, "library-show PDF-Tools");
    assert_eq!(detail["name"], "pdf-tools");
    assert_eq!(
        detail["categories"],
        json!([{ "name": "文档", "locked": true }])
    );
    assert_eq!(detail["variants"].as_array().unwrap().len(), 1);
    let variant = &detail["variants"][0];
    assert_eq!(variant["name"], "general");
    assert_eq!(variant["targets"], json!([]));
    assert_eq!(variant["versions"].as_array().unwrap().len(), 1);
    let version = &variant["versions"][0];
    assert_eq!(version["version"], "1.2.0");
    let revisions = version["revisions"].as_array().expect("修订列表");
    assert_eq!(revisions.len(), 2);

    let a_revision = pdf_a_revision();
    let b_revision = pdf_b_revision();
    let a = revisions
        .iter()
        .find(|revision| revision["revision"] == a_revision)
        .expect("A 修订");
    let b = revisions
        .iter()
        .find(|revision| revision["revision"] == b_revision)
        .expect("B 修订");
    for revision in [a, b] {
        assert!(
            revision["importedAt"]
                .as_str()
                .is_some_and(|value| !value.is_empty()),
            "importedAt 应为非空字符串"
        );
        assert_eq!(revision["integrity"], "ok");
        assert_eq!(revision["distributable"], true);
    }

    let a_origins = a["origins"].as_array().expect("A origins");
    assert_eq!(a_origins.len(), 1);
    assert_eq!(a_origins[0]["legacyDir"], "pdf-tools");
    let b_origins = b["origins"].as_array().expect("B origins");
    assert_eq!(b_origins.len(), 1);
    assert_eq!(b_origins[0]["folder"], json!(pdf_b_arg));
    assert_eq!(a["files"], expected_revision_files(PDF_SKILL_MD));
    assert_eq!(b["files"], expected_revision_files(PDF_B_SKILL_MD));

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    let listed_revisions = pdf_tools(&list)["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("列表修订");
    for revision in listed_revisions {
        assert!(
            revision.get("files").is_none(),
            "library-list 不应包含 files：{revision}"
        );
    }

    let output = run(&["library-show", "no-such", "--json"], &fix.iso);
    assert!(!output.status.success(), "library-show no-such 应失败");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("资源库中没有名为"), "stderr：{stderr}");

    let output = run(&["library-show", "pdf-tools"], &fix.iso);
    assert!(
        output.status.success(),
        "人类输出 library-show 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let human = String::from_utf8_lossy(&output.stdout);
    assert!(human.contains("分类：文档（锁定）"), "输出：\n{human}");
    assert!(human.contains("变体 general"), "输出：\n{human}");
    assert!(human.contains("版本 1.2.0"), "输出：\n{human}");
    assert!(
        human.lines().any(|line| line.contains(&a_revision)
            && line.contains("入库")
            && line.contains("旧版目录 pdf-tools")),
        "A 应有一行含完整指纹、入库和旧版来源：\n{human}"
    );
    assert!(
        human.lines().any(|line| line.contains(&b_revision)
            && line.contains("入库")
            && line.contains(&pdf_b_arg)),
        "B 应有一行含完整指纹、入库和文件夹来源：\n{human}"
    );
}

#[test]
fn mcp_lists_library_same_as_cli() {
    let fix = fixture();
    migrate(&fix.iso);
    let pdf_b = native(fix.iso.join("inbox/pdf-b"));
    write_skill(&pdf_b, PDF_B_SKILL_MD, &[("scripts/run.txt", PDF_RUN_TXT)]);
    let pdf_b_arg = pdf_b.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "library-add pdf-b")["status"], "added");

    let cli_list_output = run(&["library-list", "--json"], &fix.iso);
    let cli_list = json_stdout(&cli_list_output, "library-list --json");
    let cli_show_output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let cli_show = json_stdout(&cli_show_output, "library-show --json");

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
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-test","version":"0"}}
    }));

    let tools = call(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools/list tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        tool_names.contains(&"list_library_skills"),
        "tools/list 缺少 list_library_skills：{tool_names:?}"
    );
    assert!(
        tool_names.contains(&"get_library_skill"),
        "tools/list 缺少 get_library_skill：{tool_names:?}"
    );

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":3,
        "method":"tools/call",
        "params":{"name":"list_library_skills","arguments":{}}
    }));
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("list_library_skills 文本");
    let mcp_list: Value = serde_json::from_str(text).expect("list_library_skills 文本应为 JSON");
    assert_eq!(mcp_list, cli_list, "MCP 列表应与 CLI --json 一致");

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":4,
        "method":"tools/call",
        "params":{"name":"get_library_skill","arguments":{"name":"pdf-tools"}}
    }));
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("get_library_skill 文本");
    let mcp_show: Value = serde_json::from_str(text).expect("get_library_skill 文本应为 JSON");
    assert_eq!(mcp_show, cli_show, "MCP 详情应与 CLI --json 一致");

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":5,
        "method":"tools/call",
        "params":{"name":"get_library_skill","arguments":{}}
    }));
    assert_eq!(response["error"]["code"], -32602);

    drop(call);
    drop(stdin);
    let _ = child.kill();
}

fn note_revision() -> String {
    spec_fingerprint(&[("SKILL.md", NOTE_SKILL_MD.as_bytes())])
}

fn revision_by_id<'a>(skill: &'a Value, revision: &str) -> &'a Value {
    skill["variants"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|variant| variant["versions"].as_array().unwrap().iter())
        .flat_map(|version| version["revisions"].as_array().unwrap().iter())
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("应有修订 {revision}"))
}

#[test]
fn tampered_revision_is_flagged_and_not_distributable() {
    let fix = fixture();
    migrate(&fix.iso);
    let pdf_b = native(fix.iso.join("inbox/pdf-b"));
    write_skill(&pdf_b, PDF_B_SKILL_MD, &[("scripts/run.txt", PDF_RUN_TXT)]);
    let pdf_b_arg = pdf_b.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "library-add pdf-b")["status"], "added");

    let a_revision = pdf_a_revision();
    let b_revision = pdf_b_revision();
    let note_revision = note_revision();
    let b_dir = fix
        .iso
        .join("data/library/revisions")
        .join(b_revision.strip_prefix("sha256:").unwrap());
    use std::io::Write as _;
    allow_tampering(&fix.iso, &b_dir.join("content/SKILL.md"));
    let mut tampered = fs::OpenOptions::new()
        .append(true)
        .open(b_dir.join("content/SKILL.md"))
        .unwrap();
    writeln!(tampered, "篡改").unwrap();
    drop(tampered);
    let note_dir = fix
        .iso
        .join("data/library/revisions")
        .join(note_revision.strip_prefix("sha256:").unwrap());
    allow_tampering(&fix.iso, &note_dir.join("content"));
    fs::remove_dir_all(note_dir.join("content")).unwrap();

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    let pdf = pdf_tools(&list);
    let a = revision_by_id(pdf, &a_revision);
    let b = revision_by_id(pdf, &b_revision);
    assert_eq!(a["integrity"], "ok");
    assert_eq!(a["distributable"], true);
    assert_eq!(b["integrity"], "mismatch");
    assert_eq!(b["distributable"], false);
    let note = list["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|skill| skill["name"] == "note-taker")
        .expect("note-taker");
    let missing = revision_by_id(note, &note_revision);
    assert_eq!(missing["integrity"], "missing");
    assert_eq!(missing["distributable"], false);

    let output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let detail = json_stdout(&output, "library-show");
    let shown_b = revision_by_id(&detail, &b_revision);
    assert_eq!(shown_b["integrity"], "mismatch");
    assert_eq!(shown_b["distributable"], false);

    let output = run(&["library-list"], &fix.iso);
    assert!(
        output.status.success(),
        "library-list 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let human = String::from_utf8_lossy(&output.stdout);
    assert!(
        human
            .lines()
            .any(|line| line.contains(&b_revision) && line.contains("指纹不符，不可分发")),
        "B 行应含指纹不符与不可分发：\n{human}"
    );
}

fn write_pdf_b(iso: &Path) -> (PathBuf, String) {
    let pdf_b = native(iso.join("inbox/pdf-b"));
    write_skill(&pdf_b, PDF_B_SKILL_MD, &[("scripts/run.txt", PDF_RUN_TXT)]);
    let arg = pdf_b.to_string_lossy().to_string();
    (pdf_b, arg)
}

#[test]
fn interrupted_add_leaves_no_partial_revision() {
    let fix = fixture();
    migrate(&fix.iso);
    let (_pdf_b, pdf_b_arg) = write_pdf_b(&fix.iso);
    let library = native(fix.iso.join("data/library"));

    for point in [
        "library-add:staging",
        "library-add:revision",
        "library-add:index",
    ] {
        let before = full_snapshot(&library, &[]);
        let args = ["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"];
        let envs = [("SKILLS_MANAGER_TEST_FAIL_POINT", point)];
        let code = confirm::code_of(&run_with_env(&args, &fix.iso, &envs));
        let output = run_with_env(&confirm::with_code(&args, &code), &fix.iso, &envs);
        assert!(!output.status.success(), "{point} 应失败");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("入库失败"), "{point} stderr：{stderr}");
        assert!(
            stderr.contains("未留下不完整的修订"),
            "{point} stderr：{stderr}"
        );
        assert_eq!(
            full_snapshot(&library, &[]),
            before,
            "{point} 失败后资源库应逐字节不变"
        );
    }

    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    let added = json_stdout(&output, "无注入 library-add");
    assert_eq!(added["status"], "added");
    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    let b = revision_by_id(pdf_tools(&list), &pdf_b_revision());
    assert_eq!(b["integrity"], "ok");
}

#[cfg(unix)]
struct PermissionsGuard {
    path: PathBuf,
    mode: u32,
}

#[cfg(unix)]
impl PermissionsGuard {
    fn set_readonly(path: PathBuf) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o555)).unwrap();
        Self { path, mode }
    }
}

#[cfg(unix)]
impl Drop for PermissionsGuard {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.mode));
    }
}

#[cfg(unix)]
#[test]
fn add_fails_cleanly_when_revisions_dir_is_not_writable() {
    let fix = fixture();
    migrate(&fix.iso);
    let (_pdf_b, pdf_b_arg) = write_pdf_b(&fix.iso);
    let library = native(fix.iso.join("data/library"));
    let revisions = library.join("revisions");
    let _guard = PermissionsGuard::set_readonly(revisions);

    let before = full_snapshot(&library, &[]);
    let args = ["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"];
    let code = confirm::code_of(&run(&args, &fix.iso));
    let output = run(&confirm::with_code(&args, &code), &fix.iso);
    assert!(!output.status.success(), "revisions 只读时入库应失败");
    assert_eq!(
        full_snapshot(&library, &[]),
        before,
        "权限失败后资源库结构不应变化"
    );
}

#[test]
fn leftover_staging_from_killed_process_is_ignored_and_cleaned() {
    let fix = fixture();
    migrate(&fix.iso);
    let library = native(fix.iso.join("data/library"));
    let output = run(&["library-list", "--json"], &fix.iso);
    let before_list = json_stdout(&output, "放遗留 staging 前 library-list");

    let leftover = native(library.join(".staging/deadbeef/rev/content"));
    fs::create_dir_all(&leftover).unwrap();
    fs::write(leftover.join("half-file.txt"), "半截").unwrap();
    let output = run(&["library-list", "--json"], &fix.iso);
    let after_list = json_stdout(&output, "放遗留 staging 后 library-list");
    assert_eq!(after_list, before_list, "library-list 应忽略遗留 staging");

    let (_pdf_b, pdf_b_arg) = write_pdf_b(&fix.iso);
    let output = confirm::write(|| {
        run(
            &["library-add", &pdf_b_arg, "--skill", "pdf-tools", "--json"],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "library-add")["status"], "added");
    assert!(
        !library.join(".staging").exists(),
        "成功入库后应清理 .staging"
    );
}

#[test]
fn library_commands_refuse_before_migration() {
    let fix = fixture();
    let inbox_skill = native(fix.iso.join("inbox/pdf-b"));
    write_skill(
        &inbox_skill,
        PDF_B_SKILL_MD,
        &[("scripts/run.txt", PDF_RUN_TXT)],
    );
    let inbox_arg = inbox_skill.to_string_lossy().to_string();
    let before = full_snapshot(&fix.iso, &[]);

    let invocations: Vec<Vec<&str>> = vec![
        vec!["library-list"],
        vec!["library-list", "--json"],
        vec!["library-show", "pdf-tools"],
        vec!["library-add", &inbox_arg],
    ];
    for args in invocations {
        let label = args.join(" ");
        let output = run(&args, &fix.iso);
        assert!(
            !output.status.success(),
            "{label} 迁移前应失败，stdout：{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(output.status.code(), Some(1), "{label} 退出码应为 1");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("请先完成迁移"),
            "{label} stderr 应提示先迁移：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "迁移前资源库命令应零写入"
    );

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
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-test","version":"0"}}
    }));

    for (id, params) in [
        (2, json!({"name":"list_library_skills","arguments":{}})),
        (
            3,
            json!({"name":"get_library_skill","arguments":{"name":"pdf-tools"}}),
        ),
    ] {
        let response = call(json!({
            "jsonrpc":"2.0",
            "id":id,
            "method":"tools/call",
            "params":params
        }));
        let result = &response["result"];
        assert_eq!(
            result["isError"],
            json!(true),
            "MCP 应返回 isError 结果：{response}"
        );
        let message = result["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("MCP 结果应含文本：{response}"));
        assert!(
            message.contains("请先完成迁移"),
            "MCP 错误应提示先迁移：{message}"
        );
    }
    assert!(
        !fix.iso.join("data/library").exists(),
        "MCP 调用不得创建资源库"
    );

    drop(call);
    drop(stdin);
    let _ = child.kill();
}
