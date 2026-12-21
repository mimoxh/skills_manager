//! 工单 05（S1）：migration-preview 备份旧版数据并映射技能/标签，绝不触碰 Harness。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/native_path.rs"]
mod native_path;

use native_path::native;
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
    let pdf = native(iso.join("hub/pdf-tools"));
    fs::create_dir_all(pdf.join("scripts")).unwrap();
    fs::write(pdf.join("SKILL.md"), PDF_SKILL_MD).unwrap();
    fs::write(pdf.join("scripts/run.txt"), PDF_RUN_TXT).unwrap();
    let note = native(iso.join("hub/note-taker"));
    fs::create_dir_all(&note).unwrap();
    fs::write(note.join("SKILL.md"), NOTE_SKILL_MD).unwrap();

    // 隔离层入场时会创建这些脚手架目录（非 Harness 数据），预先放好以便快照只反映 Harness 改动。
    for scaffold in [".config", ".cache", ".local/share"] {
        fs::create_dir_all(iso.join("home").join(scaffold)).unwrap();
    }

    if cfg!(windows) {
        for scaffold in ["AppData/Roaming", "AppData/Local"] {
            fs::create_dir_all(iso.join("home").join(scaffold)).unwrap();
        }
    }

    // Harness：codex 用户目录中的技能副本与 MCP 配置
    let harness = native(iso.join("home/.codex"));
    let harness_skill = native(harness.join("skills/pdf-tools"));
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
    let backups_root = native(fix.iso.join("data/migration/backups"));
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

    // 同名不同内容不再自动归到同一 Skill：四项进入待决定组
    for item in [pdf, dated, alt, v2] {
        assert_eq!(item["pendingGroup"], "pdf-tools");
        assert_eq!(item["skill"], Value::Null);
        assert_eq!(item["variant"], Value::Null);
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

// ---------- S3/S4 共享辅助 ----------

/// 预先创建隔离入场（enter_from_env/propagate_env）每次启动都会创建的空目录：
/// SUBDIRS home/data/hub/tmp/secrets，home/.config、home/.local/share、home/.cache，
/// 以及 data/webview（webview_data_dir 在隔离下总是 Some 并随环境变量传播创建）；
/// Windows 另有 home/AppData/Roaming 与 home/AppData/Local。
/// 这样前后快照只反映被测行为本身的改动，而非隔离脚手架。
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
/// `exclude` 为 `/` 规范化的相对子树前缀。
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

// ---------- S3：取消预览后一切逐字节一致 ----------

const S3_PDF_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
const S3_NOTE_MD: &str = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";

/// S3 fixture：隔离根 + 脚手架 + 两个 Agent 的 state.json + 中枢技能 + Harness 副本/符号链接 + MCP 配置。
fn s3_fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    write_hub_skill(&iso, "pdf-tools", S3_PDF_MD, &[]);
    write_hub_skill(&iso, "note-taker", S3_NOTE_MD, &[]);

    let codex_skills = native(iso.join("home/.codex/skills"));
    let claude_skills = native(iso.join("home/.claude/skills"));
    let codex_id = format!("codex:{}", codex_skills.display());
    let claude_id = format!("claudeCode:{}", claude_skills.display());
    let state = json!({
        "agents": [
            {"id": codex_id, "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
            {"id": claude_id, "name": "Claude Code", "type": "claudeCode", "skillsPath": claude_skills.to_string_lossy()},
        ],
        "skillTags": { "pdf-tools": ["文档"] },
        "agentTags": { codex_id: ["工作"] },
        "skillSources": {
            "pdf-tools": {
                "sourceUrl": "https://example.invalid/owner/repo",
                "relativePath": "skills/pdf-tools",
                "upstreamHash": "abc"
            }
        },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    // Harness：codex 为副本，claude 为指向中枢的符号链接（仅 unix）
    let harness_skill = native(iso.join("home/.codex/skills/pdf-tools"));
    fs::create_dir_all(&harness_skill).unwrap();
    fs::write(harness_skill.join("SKILL.md"), S3_PDF_MD).unwrap();
    #[cfg(unix)]
    {
        fs::create_dir_all(&claude_skills).unwrap();
        std::os::unix::fs::symlink(iso.join("hub/pdf-tools"), claude_skills.join("pdf-tools"))
            .unwrap();
    }
    #[cfg(not(unix))]
    {
        let claude_skill = claude_skills.join("pdf-tools");
        fs::create_dir_all(&claude_skill).unwrap();
        fs::write(claude_skill.join("SKILL.md"), S3_PDF_MD).unwrap();
    }

    fs::write(
        iso.join("home/.codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();
    fs::write(
        iso.join("home/.claude.json"),
        r#"{"mcpServers":{"demo":{"command":"demo-server"}}}"#,
    )
    .unwrap();

    (temp, iso)
}

#[test]
fn cancelling_preview_leaves_legacy_data_hub_and_harnesses_byte_identical() {
    let (_temp, iso) = s3_fixture();
    let snap = || full_snapshot(&iso, &["data/migration"]);
    let before = snap();

    // 人类可读预览：CLI 结束即用户未确认（取消）
    let output = run(&["migration-preview"], &iso);
    assert!(
        output.status.success(),
        "退出码应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(snap(), before, "人类可读预览后一切应逐字节一致");

    let output = run(&["migration-preview", "--json"], &iso);
    assert!(output.status.success());
    assert_eq!(snap(), before, "JSON 预览后一切应逐字节一致");

    // 备份目录存在且无 partial 残留
    let backups = native(iso.join("data/migration/backups"));
    let entries: Vec<String> = fs::read_dir(&backups)
        .expect("backups 目录应存在")
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    // S8 起旧版数据未变化时复用同一完整备份：两次预览（数据未变）共用恰好一个备份目录。
    assert_eq!(
        entries
            .iter()
            .filter(|name| !name.starts_with(".partial-"))
            .count(),
        1,
        "数据未变的两次预览应复用同一备份：{entries:?}"
    );
    assert!(
        !entries.iter().any(|name| name.starts_with(".partial-")),
        "不应残留 partial：{entries:?}"
    );
}

// ---------- S4：预览阶段无网络上传、不写 Harness ----------

use std::io::Write as IoWrite;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

/// 在 127.0.0.1:0 上启动真实 TCP 监听，线程统计 accept 到的连接数；
/// 立即回复 500 并关闭，避免客户端长时间挂起。
fn counting_listener() -> (u16, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let counter = count.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            match stream {
                Ok(mut s) => {
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = s.write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    let _ = s.flush();
                }
                Err(_) => break,
            }
        }
    });
    (port, count)
}

enum SyncFixture {
    S3(u16),
    Local,
}

/// S4 fixture：state.json 带启用的 syncConfig；S3 变体写入隔离机密文件。
fn s4_fixture(temp: &tempfile::TempDir, name: &str, variant: &SyncFixture) -> PathBuf {
    let iso = temp.path().join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools", S3_PDF_MD, &[]);

    let codex_skills = native(iso.join("home/.codex/skills"));
    let codex_id = format!("codex:{}", codex_skills.display());
    let harness_skill = codex_skills.join("pdf-tools");
    fs::create_dir_all(&harness_skill).unwrap();
    fs::write(harness_skill.join("SKILL.md"), S3_PDF_MD).unwrap();
    fs::write(
        iso.join("home/.codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();

    let sync_config = match variant {
        SyncFixture::S3(port) => json!({
            "enabled": true,
            "endpoint": format!("http://127.0.0.1:{port}"),
            "bucket": "preview-test",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "SYNTHETICAK",
            "pollSecs": 5,
            "encrypt": false,
        }),
        SyncFixture::Local => json!({
            "enabled": true,
            "endpoint": format!("local://{}", iso.join("remote").display()),
            "bucket": "",
            "region": "us-east-1",
            "pathStyle": true,
            "accessKeyId": "",
            "pollSecs": 5,
            "encrypt": false,
        }),
    };
    let state = json!({
        "agents": [
            {"id": codex_id, "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
        ],
        "skillTags": { "pdf-tools": ["文档"] },
        "syncConfig": sync_config,
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    if matches!(variant, SyncFixture::S3(_)) {
        // 合成机密通过隔离文件机密存储提供（绝不触碰钥匙串）
        fs::write(
            iso.join("secrets/secrets.json"),
            serde_json::to_string_pretty(&json!({"s3-secret": "synthetic-secret-key"})).unwrap(),
        )
        .unwrap();
    }
    iso
}

fn run_preview_and_assert_no_upload(iso: &Path, connections: &Arc<AtomicUsize>, label: &str) {
    let home_before = full_snapshot(&iso.join("home"), &[]);
    let output = run(&["migration-preview", "--json"], iso);
    assert!(
        output.status.success(),
        "{label} 预览应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "{label} 预览不应产生任何网络连接"
    );
    let remote = iso.join("remote");
    if remote.exists() {
        let entries: Vec<_> = fs::read_dir(&remote).unwrap().collect();
        assert!(entries.is_empty(), "{label} 本地远端目录应为空");
    }
    assert_eq!(
        full_snapshot(&iso.join("home"), &[]),
        home_before,
        "{label} Harness 目录不应变化"
    );
}

#[test]
fn preview_never_uploads_even_when_legacy_sync_is_enabled() {
    let temp = tempfile::tempdir().unwrap();
    let (port, connections) = counting_listener();

    let iso_s3 = s4_fixture(&temp, "iso-s3", &SyncFixture::S3(port));
    run_preview_and_assert_no_upload(&iso_s3, &connections, "S3");

    let iso_local = s4_fixture(&temp, "iso-local", &SyncFixture::Local);
    run_preview_and_assert_no_upload(&iso_local, &connections, "local");
}

/// 已迁移前置（#6）：写入全新安装形状的空资源库，使迁移守卫放行 sync；对照测试的断言不依赖迁移状态。
fn migrated_library(iso: &Path) {
    let library = iso.join("data").join("library");
    fs::create_dir_all(&library).unwrap();
    fs::write(
        library.join("library.json"),
        r#"{"formatVersion":1,"createdAt":"2026-01-01T00:00:00Z","migration":null,"categories":[],"skills":[]}"#,
    )
    .unwrap();
}

#[test]
fn control_legacy_sync_config_really_uploads_through_sync_command() {
    let temp = tempfile::tempdir().unwrap();
    let (port, connections) = counting_listener();

    // 负责人决定：资源库初始化后旧版同步停用（#3、#26）
    let iso_local = s4_fixture(&temp, "iso-local", &SyncFixture::Local);
    migrated_library(&iso_local);
    let remote = iso_local.join("remote");
    let remote_before = full_snapshot(&remote, &[]);
    assert!(!remote.exists(), "local 夹具的旧版远端应先不存在");
    let output = run(&["sync"], &iso_local);
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !output.status.success(),
        "资源库初始化后旧版 sync 应非零退出：\n{text}"
    );
    assert!(
        text.contains("旧版同步已停用"),
        "输出应说明旧版同步已停用：\n{text}"
    );
    assert!(
        text.contains("library-sync"),
        "输出应指向新版 library-sync：\n{text}"
    );
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        full_snapshot(&remote, &[]),
        remote_before,
        "被拒绝的旧版 sync 不得改变本地远端目录"
    );
    assert!(!remote.exists(), "本地远端目录仍不得存在");

    let iso_s3 = s4_fixture(&temp, "iso-s3", &SyncFixture::S3(port));
    migrated_library(&iso_s3);
    let output = run(&["sync"], &iso_s3);
    assert!(
        !output.status.success(),
        "S3 变体旧版 sync 应非零退出：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "资源库初始化后旧版 sync 不得产生任何网络连接"
    );
}

// ---------- S5：备份失败保护 ----------

/// S5 小型旧版夹具：state.json（含 skillTags）、hub/pdf-tools、codex Harness 副本与 MCP 配置。
fn s5_fixture(temp: &tempfile::TempDir, name: &str) -> PathBuf {
    let iso = temp.path().join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools", S3_PDF_MD, &[]);
    let codex_skills = native(iso.join("home/.codex/skills"));
    let harness_skill = codex_skills.join("pdf-tools");
    fs::create_dir_all(&harness_skill).unwrap();
    fs::write(harness_skill.join("SKILL.md"), S3_PDF_MD).unwrap();
    fs::write(
        iso.join("home/.codex/config.toml"),
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();
    let state = json!({
        "agents": [{"id": format!("codex:{}", codex_skills.display()), "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()}],
        "skillTags": { "pdf-tools": ["文档"] },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
    iso
}

#[test]
fn backup_failure_stops_before_preview_and_explains_why() {
    let temp = tempfile::tempdir().unwrap();

    // (a) 备份位置不可写（跨平台）：data/migration 是一个普通文件
    let iso_a = s5_fixture(&temp, "iso-a");
    fs::write(iso_a.join("data/migration"), "not a directory").unwrap();
    let before_a = full_snapshot(&iso_a, &[]);
    let output = run(&["migration-preview", "--json"], &iso_a);
    assert!(!output.status.success(), "(a) 应非零退出");
    assert!(
        output.stdout.is_empty(),
        "(a) stdout 应为空（无 JSON、无预览）：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("备份失败"),
        "(a) stderr 应含 备份失败：{stderr}"
    );
    assert!(
        stderr.contains("未生成迁移预览"),
        "(a) stderr 应含 未生成迁移预览：{stderr}"
    );
    let reason = stderr
        .split("备份失败：")
        .nth(1)
        .and_then(|rest| rest.split("，未生成迁移预览").next())
        .unwrap_or("");
    assert!(
        !reason.trim().is_empty(),
        "(a) 冒号后应有系统原因：{stderr}"
    );
    assert_eq!(
        full_snapshot(&iso_a, &[]),
        before_a,
        "(a) 任何位置都不应有写入"
    );

    // (b) 源文件复制中途不可读（仅 unix）
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let iso_b = s5_fixture(&temp, "iso-b");
        let secret = native(iso_b.join("hub/pdf-tools/secret.txt"));
        fs::write(&secret, "secret-bytes").unwrap();
        // 快照在 chmod 之前取：快照只记录字节，不记录权限。
        let home_before = full_snapshot(&iso_b.join("home"), &[]);
        let hub_before = full_snapshot(&iso_b.join("hub"), &[]);
        let state_before = fs::read(iso_b.join("data/state.json")).unwrap();
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o000)).unwrap();

        let output = run(&["migration-preview"], &iso_b);
        fs::set_permissions(&secret, fs::Permissions::from_mode(0o644)).unwrap();

        assert!(!output.status.success(), "(b) 应非零退出");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.contains("技能映射"),
            "(b) stdout 不应包含预览内容：{stdout}"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("备份失败"),
            "(b) stderr 应含 备份失败：{stderr}"
        );
        let backups = native(iso_b.join("data/migration/backups"));
        let leftover: Vec<_> = match fs::read_dir(&backups) {
            Ok(entries) => entries.collect(),
            Err(_) => Vec::new(),
        };
        assert!(
            leftover.is_empty(),
            "(b) backups 不应有任何条目（无 partial、无最终目录）：{leftover:?}"
        );
        assert_eq!(full_snapshot(&iso_b.join("home"), &[]), home_before);
        assert_eq!(full_snapshot(&iso_b.join("hub"), &[]), hub_before);
        assert_eq!(
            fs::read(iso_b.join("data/state.json")).unwrap(),
            state_before
        );
    }
}

// ---------- S6：损坏旧版状态保留 + 无法识别项列出 ----------

fn unrecognized_items(preview: &Value) -> Vec<String> {
    preview["unrecognized"]
        .as_array()
        .expect("unrecognized")
        .iter()
        .map(|u| u["item"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn corrupt_legacy_state_is_kept_and_unrecognized_items_are_listed() {
    let temp = tempfile::tempdir().unwrap();

    // (a) state.json 不是合法 JSON
    let iso_a = s5_fixture(&temp, "iso-a");
    let corrupt = b"{ \"agents\": [ broken";
    fs::write(iso_a.join("data/state.json"), corrupt).unwrap();
    let preview = migration_preview_json(&iso_a);
    let items = unrecognized_items(&preview);
    assert!(
        items.iter().any(|i| i == "state.json"),
        "(a) unrecognized 应含 state.json：{items:?}"
    );
    let entry = preview["unrecognized"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["item"] == "state.json")
        .unwrap();
    assert_eq!(
        entry["path"],
        json!(native(iso_a.join("data/state.json"))
            .to_string_lossy()
            .to_string()),
        "(a) path 应为原始 state.json 路径"
    );
    let reason = entry["reason"].as_str().unwrap();
    assert!(
        reason.contains("无法解析"),
        "(a) reason 应含 无法解析：{reason}"
    );
    // 技能仍列出 pdf-tools；分类与 Harness 标签为空
    let skills = preview["skills"].as_array().unwrap();
    assert!(skills.iter().any(|s| s["legacyDir"] == "pdf-tools"));
    assert_eq!(preview["categories"], json!([]));
    assert_eq!(preview["harnessTags"], json!([]));
    // 原文件原字节保留；data/ 内不出现 state.json.corrupt 等新文件（data/migration 除外）
    assert_eq!(fs::read(iso_a.join("data/state.json")).unwrap(), corrupt);
    let data_entries: Vec<String> = fs::read_dir(iso_a.join("data"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        data_entries
            .iter()
            .filter(|n| *n != "migration" && *n != "webview")
            .count(),
        1,
        "(a) data/ 下应只有原 state.json：{data_entries:?}"
    );
    assert!(data_entries.contains(&"state.json".to_string()));
    // 备份中的副本等于损坏字节
    let backup_path = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    assert_eq!(
        fs::read(backup_path.join("data/state.json")).unwrap(),
        corrupt,
        "(a) 备份应原样保留损坏字节"
    );

    // (b) 合法 JSON 但部分形状错误 + hub 中的非技能项
    let iso_b = s5_fixture(&temp, "iso-b");
    let state_b = json!({
        "agents": [],
        "skillTags": { "pdf-tools": ["文档", 5], "broken-skill": 42 },
        "agentTags": { "codex:x": "not-an-array", "codex:y": ["工作"] },
    });
    fs::write(
        iso_b.join("data/state.json"),
        serde_json::to_vec_pretty(&state_b).unwrap(),
    )
    .unwrap();
    // hub：mystery/ 无 SKILL.md/skill.json；stray.txt 顶层文件；.skill-lock.json 点文件（静默忽略）
    let mystery = native(iso_b.join("hub/mystery"));
    fs::create_dir_all(&mystery).unwrap();
    fs::write(mystery.join("notes.txt"), "not a skill\n").unwrap();
    fs::write(iso_b.join("hub/stray.txt"), "stray\n").unwrap();
    fs::write(iso_b.join("hub/.skill-lock.json"), "{}").unwrap();

    let preview = migration_preview_json(&iso_b);
    assert_eq!(
        preview["categories"],
        json!([{ "legacySkill": "pdf-tools", "legacyTag": "文档", "category": "文档", "locked": true }]),
        "(b) 合法字符串仍映射"
    );
    assert_eq!(
        preview["harnessTags"],
        json!([{ "harness": "codex:y", "tags": ["工作"], "localOnly": true, "linkedCategories": [] }])
    );
    let mut items = unrecognized_items(&preview);
    items.sort();
    let mut expected = vec![
        "agentTags.codex:x",
        "hub/mystery",
        "hub/stray.txt",
        "skillTags.broken-skill",
        "skillTags.pdf-tools",
    ];
    expected.sort();
    assert_eq!(items, expected, "(b) unrecognized 项集合");
    for u in preview["unrecognized"].as_array().unwrap() {
        assert!(
            !u["reason"].as_str().unwrap().is_empty(),
            "(b) 每项应有非空 reason：{u}"
        );
    }
    let skills = preview["skills"].as_array().unwrap();
    assert!(
        !skills.iter().any(|s| s["legacyDir"] == "mystery"),
        "(b) mystery 不应是技能"
    );
    assert!(
        !items.iter().any(|i| i.contains("skill-lock")),
        "(b) 点文件应静默忽略：{items:?}"
    );
    // 备份中仍有点文件
    let backup_path = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    assert!(backup_path.join("hub/.skill-lock.json").exists());

    // 人类可读输出列出 hub/mystery
    let output = run(&["migration-preview"], &iso_b);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("hub/mystery"),
        "(b) 人类输出应列出 hub/mystery：{stdout}"
    );

    // (c) 顶层字段类型错误：skillTags 是字符串
    let iso_c = s5_fixture(&temp, "iso-c");
    let state_c = json!({
        "agents": [],
        "skillTags": "not-an-object",
    });
    fs::write(
        iso_c.join("data/state.json"),
        serde_json::to_vec_pretty(&state_c).unwrap(),
    )
    .unwrap();
    let preview = migration_preview_json(&iso_c);
    let items = unrecognized_items(&preview);
    assert!(
        items.iter().any(|i| i == "skillTags"),
        "(c) unrecognized 应含 skillTags：{items:?}"
    );
}

// ---------- S7：来源记录与 MCP 配置引用 ----------

/// 在备份树中递归收集所有文件名。
fn backup_file_names(root: &Path) -> Vec<String> {
    let mut names = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path.clone());
            }
            if path.is_file() {
                names.push(path.file_name().unwrap().to_string_lossy().to_string());
            }
        }
    }
    names
}

#[test]
fn backup_records_skill_sources_and_mcp_config_references() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools", S3_PDF_MD, &[]);
    write_hub_skill(&iso, "note-taker", S3_NOTE_MD, &[]);

    let codex_skills = native(iso.join("home/.codex/skills"));
    let claude_skills = native(iso.join("home/.claude/skills"));
    let codex_id = format!("codex:{}", codex_skills.display());
    let claude_id = format!("claudeCode:{}", claude_skills.display());
    let state = json!({
        "agents": [
            {"id": codex_id, "name": "Codex", "type": "codex", "skillsPath": codex_skills.to_string_lossy()},
            {"id": claude_id, "name": "Claude Code", "type": "claudeCode", "skillsPath": claude_skills.to_string_lossy()},
        ],
        "skillSources": {
            "pdf-tools": {
                "sourceUrl": "https://example.invalid/owner/repo",
                "relativePath": "skills/pdf-tools",
                "upstreamHash": "abc"
            },
            "note-taker": 7
        },
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    // MCP 配置：隔离下 codex → home/.codex/config.toml，claudeCode → home/.claude.json
    let codex_conf = native(iso.join("home/.codex/config.toml"));
    fs::create_dir_all(codex_conf.parent().unwrap()).unwrap();
    fs::write(
        &codex_conf,
        "[mcp_servers.demo]\ncommand = \"demo-server\"\n",
    )
    .unwrap();
    let claude_conf = native(iso.join("home/.claude.json"));
    fs::write(
        &claude_conf,
        r#"{"mcpServers":{"demo":{"command":"demo-server"}}}"#,
    )
    .unwrap();
    let codex_conf_bytes = fs::read(&codex_conf).unwrap();
    let claude_conf_bytes = fs::read(&claude_conf).unwrap();

    let preview = migration_preview_json(&iso);
    let skills = preview["skills"].as_array().unwrap();
    let pdf = skills
        .iter()
        .find(|s| s["legacyDir"] == "pdf-tools")
        .unwrap();
    assert_eq!(
        pdf["source"],
        json!({
            "sourceUrl": "https://example.invalid/owner/repo",
            "relativePath": "skills/pdf-tools"
        }),
        "pdf-tools.source"
    );
    let note = skills
        .iter()
        .find(|s| s["legacyDir"] == "note-taker")
        .unwrap();
    assert_eq!(note["source"], Value::Null, "note-taker.source 应为 null");
    let items = unrecognized_items(&preview);
    assert!(
        items.iter().any(|i| i == "skillSources.note-taker"),
        "unrecognized 应含 skillSources.note-taker：{items:?}"
    );

    // manifest.mcpConfigRefs：恰好 2 项，指向两个 Harness 配置文件
    let backup_path = PathBuf::from(preview["backup"]["path"].as_str().unwrap());
    let manifest: Value =
        serde_json::from_str(&fs::read_to_string(backup_path.join("manifest.json")).unwrap())
            .unwrap();
    let refs = manifest["mcpConfigRefs"].as_array().expect("mcpConfigRefs");
    assert_eq!(refs.len(), 2, "应恰好两条 MCP 配置引用：{refs:?}");
    let by_agent = |id: &str| {
        refs.iter()
            .find(|r| r["agentId"] == id)
            .unwrap_or_else(|| panic!("应有 {id} 引用"))
    };
    let codex_ref = by_agent(&codex_id);
    assert_eq!(codex_ref["agentType"], "codex");
    assert_eq!(
        codex_ref["path"],
        json!(codex_conf.to_string_lossy().to_string())
    );
    assert_eq!(codex_ref["exists"], true);
    assert_eq!(codex_ref["sha256"], json!(sha256_hex(&codex_conf_bytes)));
    let claude_ref = by_agent(&claude_id);
    assert_eq!(claude_ref["agentType"], "claudeCode");
    assert_eq!(
        claude_ref["path"],
        json!(claude_conf.to_string_lossy().to_string())
    );
    assert_eq!(claude_ref["exists"], true);
    assert_eq!(claude_ref["sha256"], json!(sha256_hex(&claude_conf_bytes)));

    // 备份中不得复制 MCP 配置文件本体
    let names = backup_file_names(&backup_path);
    assert!(
        !names.iter().any(|n| n == "config.toml"),
        "备份不应含 config.toml：{names:?}"
    );
    assert!(
        !names.iter().any(|n| n == ".claude.json"),
        "备份不应含 .claude.json：{names:?}"
    );

    // MCP 文件保持原字节
    assert_eq!(fs::read(&codex_conf).unwrap(), codex_conf_bytes);
    assert_eq!(fs::read(&claude_conf).unwrap(), claude_conf_bytes);
}

#[test]
fn isolated_preview_refuses_legacy_paths_outside_root() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    write_hub_skill(&iso, "pdf-tools", S3_PDF_MD, &[]);

    let outside = temp.path().join("outside");
    let outside_skills = outside.join("skills");
    let state = json!({
        "agents": [
            {"id": format!("codex:{}", outside_skills.display()), "name": "Codex", "type": "codex", "skillsPath": outside_skills.to_string_lossy()},
        ],
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    let output = run(&["migration-preview", "--json"], &iso);
    assert!(!output.status.success(), "应非零退出");
    assert!(
        output.stdout.is_empty(),
        "stdout 应为空：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("隔离"), "stderr 应含 隔离：{stderr}");
    assert!(
        stderr.contains(&outside_skills.to_string_lossy().to_string()),
        "stderr 应含越界路径：{stderr}"
    );
    assert!(
        !iso.join("data/migration").exists(),
        "data/migration 不应存在（任何写入之前拒绝）"
    );
    assert!(!outside.exists(), "outside 不应被创建");
}

// ---------- S8：旧版数据未变化时复用完整备份 ----------

fn backup_entries(iso: &Path) -> Vec<String> {
    let backups = native(iso.join("data/migration/backups"));
    match fs::read_dir(&backups) {
        Ok(entries) => {
            let mut names: Vec<String> = entries
                .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
        }
        Err(_) => Vec::new(),
    }
}

#[test]
fn unchanged_legacy_data_reuses_the_complete_backup() {
    let temp = tempfile::tempdir().unwrap();
    let iso = s5_fixture(&temp, "iso");

    // 1. 连跑两次：同一路径；第一次 reused=false，第二次 reused=true；backups 恰好 1 项
    let first = migration_preview_json(&iso);
    let second = migration_preview_json(&iso);
    let path1 = first["backup"]["path"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], json!(false), "首次应为新建");
    assert_eq!(second["backup"]["reused"], json!(true), "第二次应复用");
    assert_eq!(second["backup"]["path"].as_str().unwrap(), path1);
    assert_eq!(
        backup_entries(&iso).len(),
        1,
        "应恰好一个备份目录：{:?}",
        backup_entries(&iso)
    );

    // 2. 改动 state.json（加标签）→ 新备份，reused=false，2 项
    let state_path = native(iso.join("data/state.json"));
    let mut state: Value = serde_json::from_slice(&fs::read(&state_path).unwrap()).unwrap();
    state["skillTags"]["pdf-tools"]
        .as_array_mut()
        .unwrap()
        .push(json!("新增"));
    fs::write(&state_path, serde_json::to_vec_pretty(&state).unwrap()).unwrap();
    // 快照基线：在改动之后取，结尾比较（排除 data/migration）
    let baseline = full_snapshot(&iso, &["data/migration"]);

    let third = migration_preview_json(&iso);
    let path2 = third["backup"]["path"].as_str().unwrap().to_string();
    assert_eq!(third["backup"]["reused"], json!(false), "变化后应新建");
    assert_ne!(path2, path1, "变化后应为新路径");
    assert_eq!(backup_entries(&iso).len(), 2);

    // 3. 再跑一次：复用第二个备份
    let fourth = migration_preview_json(&iso);
    assert_eq!(fourth["backup"]["reused"], json!(true));
    assert_eq!(fourth["backup"]["path"].as_str().unwrap(), path2);
    assert_eq!(backup_entries(&iso).len(), 2);

    // 4. 篡改第二个备份的 hub/pdf-tools/SKILL.md → 新备份（reused=false，3 项），篡改文件原样保留
    let tampered = PathBuf::from(&path2).join("hub/pdf-tools/SKILL.md");
    fs::write(&tampered, "tampered-by-test\n").unwrap();
    let fifth = migration_preview_json(&iso);
    assert_eq!(
        fifth["backup"]["reused"],
        json!(false),
        "备份被篡改后不得复用"
    );
    assert_eq!(backup_entries(&iso).len(), 3);
    assert_eq!(
        fs::read(&tampered).unwrap(),
        b"tampered-by-test\n",
        "被篡改的备份不得修复或删除"
    );

    // 5. 人类可读输出首行：沿用已有完整备份
    let output = run(&["migration-preview"], &iso);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or("");
    assert!(
        first_line.starts_with("沿用已有完整备份："),
        "首行应为沿用：{first_line}"
    );

    // 6. 除第 2 步的刻意改动外，一切逐字节一致
    assert_eq!(
        full_snapshot(&iso, &["data/migration"]),
        baseline,
        "预览不得改动旧版数据、中枢或 Harness"
    );
}

// ---------- P1：同名不同内容保留为待决定组 ----------

#[test]
fn same_title_different_content_is_listed_as_pending_group_with_sources_and_diffs() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);

    let pdf_md = "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文 A\n";
    let alt_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n不同的正文\n";
    write_hub_skill(
        &iso,
        "pdf-tools",
        pdf_md,
        &[("a.txt", "shared\n"), ("only-base.txt", "base\n")],
    );
    write_hub_skill(
        &iso,
        "pdf-tools-copy",
        pdf_md,
        &[("a.txt", "shared\n"), ("only-base.txt", "base\n")],
    );
    write_hub_skill(
        &iso,
        "pdf-tools-alt",
        alt_md,
        &[("a.txt", "shared\n"), ("new.txt", "new\n")],
    );
    let note_md = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";
    write_hub_skill(&iso, "note-taker", note_md, &[]);
    write_hub_skill(&iso, "note-taker-copy", note_md, &[]);

    let state = json!({
        "skillSources": {
            "pdf-tools-alt": {
                "sourceUrl": "https://example.invalid/alt.git",
                "relativePath": null,
                "updatedAt": "2024-05-01T00:00:00Z"
            }
        }
    });
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();

    let preview = migration_preview_json(&iso);
    let groups = preview["nameConflicts"].as_array().expect("nameConflicts");
    assert_eq!(groups.len(), 1, "应恰好一个同名待决定组：{groups:?}");
    let group = &groups[0];
    assert_eq!(group["group"], "pdf-tools");
    assert_eq!(group["title"], "pdf-tools");
    assert_eq!(group["options"], json!(["history", "variant", "separate"]));

    let members = group["members"].as_array().expect("members");
    assert_eq!(members.len(), 2, "应有两个成员：{members:?}");
    let pdf_item = preview["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["legacyDir"] == "pdf-tools")
        .unwrap();
    assert_eq!(members[0]["primary"], true);
    assert_eq!(
        members[0]["legacyDirs"],
        json!(["pdf-tools", "pdf-tools-copy"])
    );
    assert_eq!(members[0]["revision"], pdf_item["revision"]);
    assert_eq!(members[1]["primary"], false);
    assert_eq!(members[1]["legacyDirs"], json!(["pdf-tools-alt"]));

    let time_re = Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}").unwrap();
    for member in members {
        for source in member["sources"].as_array().expect("sources") {
            let legacy_dir = source["legacyDir"].as_str().unwrap();
            assert_eq!(
                source["legacyPath"],
                json!(iso
                    .join("hub")
                    .join(legacy_dir)
                    .to_string_lossy()
                    .to_string())
            );
            let modified = source["modifiedAt"].as_str().expect("modifiedAt");
            assert!(
                time_re.is_match(modified),
                "modifiedAt 应为 RFC3339：{modified}"
            );
        }
    }
    let alt_sources = members[1]["sources"].as_array().unwrap();
    assert_eq!(alt_sources.len(), 1);
    assert_eq!(
        alt_sources[0]["source"]["sourceUrl"],
        "https://example.invalid/alt.git"
    );
    assert_eq!(alt_sources[0]["sourceUpdatedAt"], "2024-05-01T00:00:00Z");
    assert_eq!(members[0]["sources"][0]["source"], Value::Null);
    assert_eq!(members[0]["sources"][1]["source"], Value::Null);

    let diffs = group["diffs"].as_array().expect("diffs");
    assert_eq!(diffs.len(), 1);
    assert_eq!(diffs[0]["base"], members[0]["revision"]);
    assert_eq!(diffs[0]["other"], members[1]["revision"]);
    assert_eq!(diffs[0]["otherLegacyDir"], "pdf-tools-alt");
    assert_eq!(diffs[0]["added"], json!(["new.txt"]));
    assert_eq!(diffs[0]["removed"], json!(["only-base.txt"]));
    let modified = diffs[0]["modified"].as_array().expect("modified");
    assert_eq!(modified.len(), 1);
    assert_eq!(modified[0]["path"], "SKILL.md");
    assert_eq!(modified[0]["summary"], "+1 -1 行");
    let line_diff = modified[0]["lineDiff"].as_str().expect("lineDiff");
    assert!(
        line_diff.starts_with("@@ "),
        "lineDiff 应以 hunk 开头：{line_diff}"
    );
    assert!(
        line_diff.contains("-正文 A"),
        "lineDiff 应含删除行：{line_diff}"
    );
    assert!(
        line_diff.contains("+不同的正文"),
        "lineDiff 应含新增行：{line_diff}"
    );

    let skills = preview["skills"].as_array().unwrap();
    let by_dir = |name: &str| skills.iter().find(|s| s["legacyDir"] == name).unwrap();
    for name in ["pdf-tools", "pdf-tools-copy", "pdf-tools-alt"] {
        let item = by_dir(name);
        assert_eq!(item["pendingGroup"], "pdf-tools", "{name} pendingGroup");
        assert_eq!(item["skill"], Value::Null, "{name} skill");
        assert_eq!(item["variant"], Value::Null, "{name} variant");
    }
    assert_eq!(by_dir("note-taker")["pendingGroup"], Value::Null);
    assert_eq!(by_dir("note-taker")["skill"], "note-taker");
    assert_eq!(by_dir("note-taker")["variant"], "general");
    assert_eq!(
        by_dir("note-taker")["mergedWith"],
        json!(["note-taker-copy"])
    );
    assert_eq!(
        by_dir("note-taker-copy")["mergedWith"],
        json!(["note-taker"])
    );

    let output = run(&["migration-preview"], &iso);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("同名待决定"),
        "人类输出应含同名待决定：{stdout}"
    );
    let alt_line = stdout
        .lines()
        .find(|line| line.trim_start().starts_with("pdf-tools-alt →"))
        .expect("应有 pdf-tools-alt 行");
    assert!(
        alt_line.contains("同名待决定"),
        "alt 行应标明待决定：{alt_line}"
    );
    assert!(stdout.contains("-正文 A"), "人类输出应含删除行：{stdout}");
    assert!(
        stdout.contains("+不同的正文"),
        "人类输出应含新增行：{stdout}"
    );
}
