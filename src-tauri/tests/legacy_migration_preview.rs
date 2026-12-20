//! 工单 05（S1）：migration-preview 备份旧版数据并映射技能/标签，绝不触碰 Harness。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

use regex::Regex;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str = "---\nname: pdf-tools\ndescription: PDF 工具集\nversion: \"1.2.0\"\n---\n\n# PDF Tools\n\n正文。\n";
const PDF_RUN_TXT: &str = "run-script-bytes\n";
const NOTE_SKILL_MD: &str = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note Taker\n";

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

/// 递归快照目录：文件 → 字节，目录 → None。
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut map = BTreeMap::new();
    if !root.exists() {
        return map;
    }
    for entry in walkdir_entries(root) {
        let rel = entry.strip_prefix(root).unwrap().to_path_buf();
        if entry.is_dir() {
            map.insert(rel, None);
        } else if entry.is_file() {
            map.insert(rel, Some(fs::read(&entry).unwrap()));
        }
    }
    map
}

fn walkdir_entries(root: &Path) -> Vec<PathBuf> {
    let mut result = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            result.push(path);
        }
    }
    result.sort();
    result
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
    state_bytes: Vec<u8>,
    codex_id: String,
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::write(iso_path_setup(&iso), "").unwrap();
    // 中枢技能
    let pdf = iso.join("hub/pdf-tools");
    fs::create_dir_all(pdf.join("scripts")).unwrap();
    fs::write(pdf.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    fs::write(pdf.join("scripts/run.txt"), PDF_RUN_TXT).unwrap();
    let note = iso.join("hub/note-taker");
    fs::create_dir_all(&note).unwrap();
    fs::write(note.join("SKILL.md"), NOTE_SKILL_MD).unwrap();

    // 隔离层入场时会创建这些脚手架目录（非 Harness 数据），预先放好以便快照只反映 Harness 改动。
    for scaffold in [".config", ".cache", ".local/share"] {
        fs::create_dir_all(iso.join("home").join(scaffold)).unwrap();
    }

    // Harness：codex 用户目录中的技能副本与 MCP 配置
    let harness = iso.join("home/.codex");
    let harness_skill = harness.join("skills/pdf-tools");
    fs::create_dir_all(harness_skill.join("scripts")).unwrap();
    fs::write(harness_skill.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    fs::write(harness_skill.join("scripts/run.txt"), PDF_RUN_TXT).unwrap();
    fs::write(
        harness.join("config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();

    let codex_skills = harness.join("skills");
    let codex_id = format!("codex:{}", codex_skills.display());
    let state = json!({
        "agents": [{
            "id": codex_id,
            "name": "Codex",
            "type": "codex",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": { "pdf-tools": ["文档", "效率"] },
        "agentTags": { codex_id.clone(): ["工作"] },
    });
    let state_bytes = serde_json::to_vec_pretty(&state).unwrap();
    let data = iso.join("data");
    fs::create_dir_all(&data).unwrap();
    fs::write(data.join("state.json"), &state_bytes).unwrap();

    Fixture {
        iso,
        state_bytes,
        codex_id,
        _temp: temp,
    }
}

fn iso_path_setup(iso: &Path) -> PathBuf {
    fs::create_dir_all(iso).unwrap();
    iso.join(MARKER)
}

fn run(args: &[&str], iso: &Path) -> Output {
    Command::new(BIN)
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .output()
        .expect("启动程序失败")
}

#[test]
fn preview_backs_up_legacy_data_and_maps_skills_tags_without_touching_harnesses() {
    let fix = fixture();
    let before = snapshot(&fix.iso.join("home"));

    let output = run(&["migration-preview", "--json"], &fix.iso);
    assert!(
        output.status.success(),
        "退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let preview: Value =
        serde_json::from_str(&stdout).unwrap_or_else(|e| panic!("stdout 应为 JSON：{e}\n{stdout}"));

    // 备份目录
    let backup_path = PathBuf::from(preview["backup"]["path"].as_str().expect("backup.path"));
    assert!(backup_path.is_dir(), "备份目录应存在");
    let backups_root = fix.iso.join("data/migration/backups");
    assert!(
        backup_path.starts_with(&backups_root),
        "备份应位于 data/migration/backups 内：{}",
        backup_path.display()
    );

    // state.json 与中枢文件逐字节一致
    let backed_state = fs::read(backup_path.join("data/state.json")).unwrap();
    assert_eq!(
        backed_state, fix.state_bytes,
        "备份的 state.json 应与原字节一致"
    );
    let pdf_md = fs::read(backup_path.join("hub/pdf-tools/SKILL.md")).unwrap();
    assert_eq!(pdf_md, PDF_SKILL_MD.as_bytes());
    let run_txt = fs::read(backup_path.join("hub/pdf-tools/scripts/run.txt")).unwrap();
    assert_eq!(run_txt, PDF_RUN_TXT.as_bytes());

    // manifest 校验
    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(backup_path.join("manifest.json")).expect("manifest.json 应存在"),
    )
    .unwrap();
    let files: Vec<(String, String)> = manifest["files"]
        .as_array()
        .expect("manifest.files")
        .iter()
        .map(|f| {
            (
                f["path"].as_str().unwrap().to_string(),
                f["sha256"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let lookup = |path: &str| {
        files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, s)| s.clone())
    };
    assert_eq!(
        lookup("data/state.json"),
        Some(sha256_hex(&fix.state_bytes)),
        "state.json 的 sha256"
    );
    assert_eq!(
        lookup("hub/pdf-tools/SKILL.md"),
        Some(sha256_hex(PDF_SKILL_MD.as_bytes())),
        "SKILL.md 的 sha256"
    );

    // 技能映射
    let skills = preview["skills"].as_array().expect("skills");
    assert_eq!(skills.len(), 2, "应恰好两个技能：{skills:?}");
    let pdf = skills
        .iter()
        .find(|s| s["legacyDir"] == "pdf-tools")
        .expect("pdf-tools 项");
    assert_eq!(pdf["skill"], "pdf-tools");
    assert_eq!(pdf["variant"], "general");
    assert_eq!(pdf["version"], "1.2.0");
    assert_eq!(pdf["versionInferred"], false);
    let revision = pdf["revision"].as_str().unwrap();
    assert!(
        Regex::new(r"^sha256:[0-9a-f]{64}$")
            .unwrap()
            .is_match(revision),
        "revision 格式：{revision}"
    );
    let note = skills
        .iter()
        .find(|s| s["legacyDir"] == "note-taker")
        .expect("note-taker 项");
    assert_eq!(note["version"], "1.0.0");
    assert_eq!(note["versionInferred"], true);

    // 分类映射（按 legacySkill/legacyTag 排序比较）
    let mut categories: Vec<(String, String, String, bool)> = preview["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|c| {
            (
                c["legacySkill"].as_str().unwrap().to_string(),
                c["legacyTag"].as_str().unwrap().to_string(),
                c["category"].as_str().unwrap().to_string(),
                c["locked"].as_bool().unwrap(),
            )
        })
        .collect();
    categories.sort();
    assert_eq!(
        categories,
        vec![
            ("pdf-tools".into(), "效率".into(), "效率".into(), true),
            ("pdf-tools".into(), "文档".into(), "文档".into(), true),
        ]
    );

    // Harness 标签
    let harness_tags = preview["harnessTags"].as_array().expect("harnessTags");
    assert_eq!(harness_tags.len(), 1);
    assert_eq!(harness_tags[0]["harness"], json!(fix.codex_id));
    assert_eq!(harness_tags[0]["tags"], json!(["工作"]));
    assert_eq!(harness_tags[0]["localOnly"], true);
    assert_eq!(harness_tags[0]["linkedCategories"], json!([]));

    // Harness 目录与旧版数据未被改动
    assert_eq!(
        snapshot(&fix.iso.join("home")),
        before,
        "Harness 目录不得变化"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/state.json")).unwrap(),
        fix.state_bytes,
        "原 state.json 不得变化"
    );
    assert_eq!(
        fs::read(fix.iso.join("hub/pdf-tools/SKILL.md")).unwrap(),
        PDF_SKILL_MD.as_bytes()
    );
}

/// 构造带指定文件的 hub 技能目录。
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

fn migration_preview_json(iso: &Path) -> Value {
    let output = run(&["migration-preview", "--json"], iso);
    assert!(
        output.status.success(),
        "退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).expect("stdout 应为 JSON")
}

/// 按 DESIGN.md 规格直接计算预期指纹：条目按 `/` 分隔相对路径字符串排序，
/// 依次 update(相对路径) update(\0) update(内容) update(\0)。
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

#[test]
fn identical_legacy_copies_merge_into_one_revision_and_distinct_content_stays_separate() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();

    let pdf_md = "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文 A\n";
    let alt_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n不同的正文\n";
    let v2_md = "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"2.0.0\"\n---\n\n正文 A\n";
    let note_md = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";
    let pdf_files: [(&str, &str); 2] = [("a/b.txt", "nested\n"), ("a-b.txt", "flat\n")];

    write_hub_skill(&iso, "pdf-tools", pdf_md, &pdf_files);
    write_hub_skill(&iso, "pdf-tools-20240101120000000", pdf_md, &pdf_files);
    write_hub_skill(&iso, "pdf-tools-alt", alt_md, &[]);
    write_hub_skill(&iso, "pdf-tools-v2", v2_md, &[]);
    write_hub_skill(&iso, "note-taker", note_md, &[]);

    let preview = migration_preview_json(&iso);
    let skills = preview["skills"].as_array().expect("skills");
    assert_eq!(skills.len(), 5);

    let by_dir = |name: &str| {
        skills
            .iter()
            .find(|s| s["legacyDir"] == name)
            .unwrap_or_else(|| panic!("应有 {name} 项"))
    };
    let pdf = by_dir("pdf-tools");
    let dated = by_dir("pdf-tools-20240101120000000");
    let alt = by_dir("pdf-tools-alt");
    let v2 = by_dir("pdf-tools-v2");

    // 全部映射到同一 Skill / 通用变体
    for item in [pdf, dated, alt, v2] {
        assert_eq!(item["skill"], "pdf-tools");
        assert_eq!(item["variant"], "general");
    }
    assert_eq!(by_dir("note-taker")["skill"], "note-taker");

    // 内容相同的旧副本合并为同一修订
    assert_eq!(pdf["revision"], dated["revision"], "字节相同副本应同修订");
    assert_eq!(
        pdf["mergedWith"],
        serde_json::json!(["pdf-tools-20240101120000000"]),
        "pdf-tools mergedWith"
    );
    assert_eq!(
        dated["mergedWith"],
        serde_json::json!(["pdf-tools"]),
        "dated copy mergedWith"
    );

    // 内容不同则修订不同、不合并
    assert_eq!(alt["version"], "1.2.0");
    assert_ne!(alt["revision"], pdf["revision"]);
    assert_eq!(alt["mergedWith"], serde_json::json!([]));
    assert_eq!(v2["version"], "2.0.0");
    assert_ne!(v2["revision"], pdf["revision"]);
    assert_ne!(v2["revision"], alt["revision"]);

    // pdf-tools* 中恰好 3 个不同修订
    let distinct: std::collections::HashSet<&str> = [pdf, dated, alt, v2]
        .iter()
        .map(|s| s["revision"].as_str().unwrap())
        .collect();
    assert_eq!(distinct.len(), 3, "应恰好 3 个不同修订");

    // 工作实例指纹校验：按规格直接计算（不调用产品代码）
    let note_expected = spec_fingerprint(&[("SKILL.md", note_md.as_bytes())]);
    assert_eq!(by_dir("note-taker")["revision"], json!(note_expected));
    // 字符串排序：'-'(0x2D) < '/'(0x2F)，顺序为 SKILL.md, a-b.txt, a/b.txt
    let pdf_expected = spec_fingerprint(&[
        ("SKILL.md", pdf_md.as_bytes()),
        ("a-b.txt", "flat\n".as_bytes()),
        ("a/b.txt", "nested\n".as_bytes()),
    ]);
    assert_eq!(pdf["revision"], json!(pdf_expected));

    // 人类可读输出
    let output = run(&["migration-preview"], &iso);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let pdf_line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("pdf-tools →"))
        .expect("应有 pdf-tools 映射行");
    assert!(
        pdf_line.contains("合并为同一修订"),
        "技能行应说明合并：{pdf_line}"
    );
    assert!(
        pdf_line.contains("pdf-tools-20240101120000000"),
        "技能行应列出相同副本：{pdf_line}"
    );
}
