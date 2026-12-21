//! 工单 12：推荐版本与历史版本管理。只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

use native_path::native;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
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

    write_hub_skill(&iso, "pdf-tools", PDF_SKILL_MD, &[]);
    write_hub_skill(&iso, "note-taker", NOTE_SKILL_MD, &[]);

    write_skill(&iso.join("home/.codex/skills/pdf-tools"), PDF_SKILL_MD, &[]);
    write_skill(
        &iso.join("home/.claude/skills/note-taker"),
        NOTE_SKILL_MD,
        &[],
    );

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
    let confirm_output = confirm::write(|| run(
        &["migration-confirm", "--preview-id", preview_id, "--json"],
        iso,
    ));
    let confirm = json_stdout(&confirm_output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn general_variant<'a>(show: &'a Value, skill: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .unwrap_or_else(|| panic!("{skill} 应有 variants"))
        .iter()
        .find(|variant| variant["name"] == "general")
        .unwrap_or_else(|| panic!("{skill} 应有 general 变体"))
}

#[test]
fn backfilled_older_version_keeps_first_recommendation_and_manual_reselect_leaves_harness_untouched(
) {
    let fix = fixture();
    migrate(&fix.iso);

    let fmt_v1_md =
        "---\nname: fmt-helper\ndescription: 格式化\nversion: \"1.0.0\"\n---\n\n格式化 1.0\n";
    let fmt_v1 = native(fix.iso.join("inbox/fmt-v1"));
    write_skill(&fmt_v1, fmt_v1_md, &[]);
    let fmt_v1_revision = spec_fingerprint(&[("SKILL.md", fmt_v1_md.as_bytes())]);
    let fmt_v1_arg = fmt_v1.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &fmt_v1_arg, "--json"], &fix.iso));
    let added = json_stdout(&output, "library-add fmt-v1");
    assert_eq!(added["status"], "added");
    assert_eq!(added["newSkill"], true);

    let fmt_v09_md =
        "---\nname: fmt-helper\ndescription: 格式化\nversion: \"0.9.0\"\n---\n\n格式化 0.9\n";
    let fmt_v09 = native(fix.iso.join("inbox/fmt-v09"));
    write_skill(&fmt_v09, fmt_v09_md, &[]);
    let fmt_v09_revision = spec_fingerprint(&[("SKILL.md", fmt_v09_md.as_bytes())]);
    let fmt_v09_arg = fmt_v09.to_string_lossy().to_string();
    let output = confirm::write(|| run(
        &[
            "library-add",
            &fmt_v09_arg,
            "--skill",
            "fmt-helper",
            "--json",
        ],
        &fix.iso,
    ));
    let added = json_stdout(&output, "library-add fmt-v09");
    assert_eq!(added["status"], "added");

    let output = run(&["library-show", "fmt-helper", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show fmt-helper");
    let recommended = &general_variant(&show, "fmt-helper")["recommended"];
    assert_eq!(
        recommended["version"], "1.0.0",
        "补录较早版本不得推进推荐：{recommended}"
    );
    assert_eq!(recommended["revision"], json!(fmt_v1_revision));
    assert_eq!(recommended["mode"], "auto");

    let before = full_snapshot(&fix.iso, &["data/library/library.json", "data/library/history.json"]);
    let t0 = chrono::Utc::now();

    let output = confirm::write(|| run(
        &[
            "library-recommend",
            "fmt-helper",
            "--version",
            "0.9.0",
            "--json",
        ],
        &fix.iso,
    ));
    let outcome = json_stdout(&output, "library-recommend fmt-helper");
    let t1 = chrono::Utc::now();
    assert_eq!(outcome["status"], "changed", "改选输出：{outcome}");
    assert_eq!(outcome["previous"]["version"], "1.0.0");
    assert_eq!(outcome["recommended"]["version"], "0.9.0");
    assert_eq!(outcome["recommended"]["revision"], json!(fmt_v09_revision));
    assert_eq!(outcome["recommended"]["mode"], "manual");

    let output = run(&["library-show", "fmt-helper", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show fmt-helper 改选后");
    let recommended = &general_variant(&show, "fmt-helper")["recommended"];
    assert_eq!(recommended["version"], "0.9.0");
    assert_eq!(recommended["revision"], json!(fmt_v09_revision));
    assert_eq!(recommended["mode"], "manual");
    let set_at = recommended["setAt"].as_str().expect("setAt 应为字符串");
    let set_time = chrono::DateTime::parse_from_rfc3339(set_at).expect("setAt 应可解析为 RFC3339");
    let tolerance = chrono::Duration::seconds(1);
    assert!(
        set_time >= t0 - tolerance && set_time <= t1 + tolerance,
        "setAt {set_at} 应在 {t0} 与 {t1} 之间"
    );

    let after = full_snapshot(&fix.iso, &["data/library/library.json", "data/library/history.json"]);
    assert_eq!(
        after, before,
        "改选推荐只应改动 library.json，Harness、state.json、中枢均不得变化"
    );
}

fn migrate_with_decisions(iso: &Path, decisions: &[&str]) {
    let preview_output = run(&["migration-preview", "--json"], iso);
    let preview = json_stdout(&preview_output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let mut args = vec!["migration-confirm", "--preview-id", preview_id];
    for decision in decisions {
        args.push("--decide");
        args.push(decision);
    }
    args.push("--json");
    let confirm_output = confirm::write(|| run(&args, iso));
    let confirm = json_stdout(&confirm_output, "migration-confirm");
    assert_eq!(confirm["status"], "migrated");
}

fn show_skill(iso: &Path, name: &str) -> Value {
    let output = run(&["library-show", name, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn variant_by_name<'a>(skill: &'a Value, variant: &str) -> &'a Value {
    skill["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|entry| entry["name"] == variant)
        .unwrap_or_else(|| panic!("应有变体 {variant}"))
}

/// 变体中某个修订的 importedAt（用于核对 auto 推荐的 setAt 派生）。
fn revision_imported_at<'a>(variant: &'a Value, revision: &str) -> &'a str {
    variant["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .flat_map(|version| version["revisions"].as_array().expect("revisions").iter())
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("应有修订 {revision}"))["importedAt"]
        .as_str()
        .expect("importedAt")
}

#[test]
fn first_version_of_each_new_variant_is_recommended_automatically() {
    let fix = fixture();
    let alt_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n不同的正文\n";
    let v2_md = "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"2.0.0\"\n---\n\n第二版\n";
    write_hub_skill(&fix.iso, "pdf-tools-alt", alt_md, &[]);
    write_hub_skill(&fix.iso, "pdf-tools-v2", v2_md, &[]);
    let alt_revision = spec_fingerprint(&[("SKILL.md", alt_md.as_bytes())]);
    let v2_revision = spec_fingerprint(&[("SKILL.md", v2_md.as_bytes())]);
    migrate_with_decisions(&fix.iso, &["pdf-tools-alt=variant", "pdf-tools-v2=history"]);

    let show = show_skill(&fix.iso, "pdf-tools");
    let general = variant_by_name(&show, "general");
    let recommended = &general["recommended"];
    // 迁移全部修订同一时间戳，推荐取版本最高者（2.0.0）。
    assert_eq!(recommended["version"], "2.0.0");
    assert_eq!(recommended["revision"], json!(v2_revision));
    assert_eq!(recommended["mode"], "auto");
    assert_eq!(
        recommended["setAt"],
        json!(revision_imported_at(general, &v2_revision)),
        "auto 推荐的 setAt 应派生自该修订 importedAt"
    );

    let alt_variant = variant_by_name(&show, "pdf-tools-alt");
    let alt_recommended = &alt_variant["recommended"];
    assert_eq!(alt_recommended["version"], "1.2.0");
    assert_eq!(alt_recommended["revision"], json!(alt_revision));
    assert_eq!(alt_recommended["mode"], "auto");

    let note = show_skill(&fix.iso, "note-taker");
    let note_recommended = &variant_by_name(&note, "general")["recommended"];
    assert_eq!(note_recommended["version"], "1.0.0");
    assert_eq!(note_recommended["versionInferred"], true);
    assert_eq!(note_recommended["mode"], "auto");

    // 存储格式断言（只在这里直接读 library.json）：迁移即应持久化推荐，
    // auto 推荐不存 setAt（时间派生自 importedAt）。
    let stored: Value = serde_json::from_str(
        &fs::read_to_string(fix.iso.join("data/library/library.json")).expect("library.json"),
    )
    .expect("library.json 应为 JSON");
    let stored_pdf = stored["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .find(|skill| skill["name"] == "pdf-tools")
        .expect("pdf-tools");
    let stored_general = variant_by_name(stored_pdf, "general");
    assert_eq!(stored_general["recommended"]["version"], "2.0.0");
    assert_eq!(
        stored_general["recommended"]["revision"],
        json!(v2_revision)
    );
    assert_eq!(stored_general["recommended"]["mode"], "auto");
    assert!(
        stored_general["recommended"].get("setAt").is_none(),
        "auto 推荐不应持久化 setAt：{}",
        stored_general["recommended"]
    );

    // 新 Skill 首个入库版本自动推荐。
    let fresh_md = "---\nname: fresh-skill\ndescription: 新\nversion: \"0.1.0\"\n---\n\n全新\n";
    let fresh_dir = native(fix.iso.join("inbox/fresh-skill"));
    write_skill(&fresh_dir, fresh_md, &[]);
    let fresh_revision = spec_fingerprint(&[("SKILL.md", fresh_md.as_bytes())]);
    let fresh_arg = fresh_dir.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &fresh_arg, "--json"], &fix.iso));
    let added = json_stdout(&output, "library-add fresh-skill");
    assert_eq!(added["status"], "added");
    let show = show_skill(&fix.iso, "fresh-skill");
    let general = variant_by_name(&show, "general");
    let recommended = &general["recommended"];
    assert_eq!(recommended["version"], "0.1.0");
    assert_eq!(recommended["revision"], json!(fresh_revision));
    assert_eq!(recommended["mode"], "auto");
    assert_eq!(
        recommended["setAt"],
        json!(revision_imported_at(general, &fresh_revision))
    );

    // library-list 与 library-show 的推荐一致。
    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    for skill in list["skills"].as_array().expect("skills") {
        let detail = show_skill(&fix.iso, skill["name"].as_str().expect("name"));
        for variant in skill["variants"].as_array().expect("variants") {
            let detail_variant = variant_by_name(&detail, variant["name"].as_str().expect("name"));
            assert_eq!(
                variant["recommended"], detail_variant["recommended"],
                "{} / {} 的 recommended 在 list 与 show 应一致",
                skill["name"], variant["name"]
            );
        }
    }
}

#[test]
fn manual_reselect_is_visible_in_list_detail_and_human_output_with_time() {
    let fix = fixture();
    migrate(&fix.iso);

    let old_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.0.0\"\n---\n\n早期版本\n";
    let old_dir = native(fix.iso.join("inbox/pdf-1-0-0"));
    write_skill(&old_dir, old_md, &[]);
    let old_revision = spec_fingerprint(&[("SKILL.md", old_md.as_bytes())]);
    let old_arg = old_dir.to_string_lossy().to_string();
    let output = confirm::write(|| run(
        &["library-add", &old_arg, "--skill", "pdf-tools", "--json"],
        &fix.iso,
    ));
    assert_eq!(json_stdout(&output, "library-add 1.0.0")["status"], "added");

    // 用修订 hex 前 12 位作为唯一前缀改选。
    let prefix12 = &old_revision.strip_prefix("sha256:").expect("hex")[..12];
    let output = confirm::write(|| run(
        &[
            "library-recommend",
            "pdf-tools",
            "--revision",
            prefix12,
            "--json",
        ],
        &fix.iso,
    ));
    let outcome = json_stdout(&output, "library-recommend pdf-tools");
    assert_eq!(outcome["status"], "changed");
    assert_eq!(outcome["recommended"]["version"], "1.0.0");
    assert_eq!(outcome["recommended"]["revision"], json!(old_revision));
    assert_eq!(outcome["recommended"]["mode"], "manual");
    let set_at = outcome["recommended"]["setAt"]
        .as_str()
        .expect("setAt")
        .to_string();

    let show = show_skill(&fix.iso, "pdf-tools");
    let recommended = &variant_by_name(&show, "general")["recommended"];
    assert_eq!(recommended["version"], "1.0.0");
    assert_eq!(recommended["mode"], "manual");
    assert_eq!(recommended["setAt"], json!(set_at));

    let output = run(&["library-list", "--json"], &fix.iso);
    let list = json_stdout(&output, "library-list");
    let listed = list["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .find(|skill| skill["name"] == "pdf-tools")
        .expect("pdf-tools");
    assert_eq!(
        variant_by_name(listed, "general")["recommended"],
        *recommended,
        "list 与 show 的 recommended 应一致"
    );

    let human_output = run(&["library-show", "pdf-tools"], &fix.iso);
    assert!(
        human_output.status.success(),
        "人类输出应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(human.contains("推荐 1.0.0"), "应含推荐行：\n{human}");
    assert!(
        human.contains(&format!("手动改选于 {set_at}")),
        "应含手动改选时间：\n{human}"
    );
    assert!(
        human
            .lines()
            .any(|line| line.contains(&old_revision) && line.contains("（推荐）")),
        "该修订行应有（推荐）标记：\n{human}"
    );

    // 重复同样改选 → unchanged，library.json 字节不变。
    let library_before = fs::read(fix.iso.join("data/library/library.json")).expect("library.json");
    let output = run(
        &[
            "library-recommend",
            "pdf-tools",
            "--revision",
            prefix12,
            "--json",
        ],
        &fix.iso,
    );
    let outcome = json_stdout(&output, "再次 library-recommend");
    assert_eq!(outcome["status"], "unchanged");
    assert_eq!(
        fs::read(fix.iso.join("data/library/library.json")).expect("library.json"),
        library_before,
        "unchanged 不得改写 library.json"
    );
}

fn pdf_a_revision() -> String {
    spec_fingerprint(&[("SKILL.md", PDF_SKILL_MD.as_bytes())])
}

fn add_pdf_tool(iso: &Path, dir: &str, version: &str, body: &str) -> String {
    let md = format!(
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"{version}\"\n---\n\n{body}\n"
    );
    let path = iso.join("inbox").join(dir);
    write_skill(&path, &md, &[]);
    let revision = spec_fingerprint(&[("SKILL.md", md.as_bytes())]);
    let arg = path.to_string_lossy().to_string();
    let output = confirm::write(|| run(
        &["library-add", &arg, "--skill", "pdf-tools", "--json"],
        iso,
    ));
    assert_eq!(json_stdout(&output, "library-add")["status"], "added");
    revision
}

#[test]
fn backfilling_older_versions_or_revisions_never_moves_recommendation() {
    let fix = fixture();
    migrate(&fix.iso);
    let a_revision = pdf_a_revision();

    let assert_still_a = |label: &str| {
        let show = show_skill(&fix.iso, "pdf-tools");
        let recommended = &variant_by_name(&show, "general")["recommended"];
        assert_eq!(recommended["version"], "1.2.0", "{label} 后推荐不得移动");
        assert_eq!(recommended["revision"], json!(a_revision), "{label}");
        assert_eq!(recommended["mode"], "auto", "{label}");
    };
    assert_still_a("迁移");

    // 同版本不同内容的新修订不推进推荐。
    add_pdf_tool(&fix.iso, "pdf-b", "1.2.0", "正文 B");
    assert_still_a("补录同版本新修订");
    // 更早版本不推进推荐。
    add_pdf_tool(&fix.iso, "pdf-1-0", "1.0.0", "早期版本");
    assert_still_a("补录更早版本");
    // 更高版本同样不推进：推进只经手动改选或 #23 上游更新确认，这是本工单的设计。
    add_pdf_tool(&fix.iso, "pdf-1-3", "1.3.0", "更高版本");
    assert_still_a("补录更高版本");

    // 旧格式资源库：模拟 #12 之前创建的资源库（变体没有 recommended 键）。
    let old = fixture();
    migrate(&old.iso);
    let library_path = native(old.iso.join("data/library/library.json"));
    let mut stored: Value =
        serde_json::from_str(&fs::read_to_string(&library_path).expect("library.json"))
            .expect("library.json 应为 JSON");
    for skill in stored["skills"].as_array_mut().expect("skills") {
        for variant in skill["variants"].as_array_mut().expect("variants") {
            variant.as_object_mut().expect("变体").remove("recommended");
        }
    }
    fs::write(
        &library_path,
        serde_json::to_string_pretty(&stored).expect("序列化"),
    )
    .expect("写回 library.json");

    // 读取时按初始规则现场推断，不写盘也可见。
    let show = show_skill(&old.iso, "pdf-tools");
    let recommended = &variant_by_name(&show, "general")["recommended"];
    assert_eq!(recommended["version"], "1.2.0");
    assert_eq!(recommended["revision"], json!(a_revision));
    assert_eq!(recommended["mode"], "auto");

    add_pdf_tool(&old.iso, "pdf-1-0", "1.0.0", "早期版本");
    let show = show_skill(&old.iso, "pdf-tools");
    let recommended = &variant_by_name(&show, "general")["recommended"];
    assert_eq!(
        recommended["version"], "1.2.0",
        "旧资源库补录后推荐不得移动"
    );
    assert_eq!(recommended["revision"], json!(a_revision));

    // 存储格式断言（只在这里直接读 library.json）：入库时的冻结已把推断出的推荐持久化。
    let stored: Value =
        serde_json::from_str(&fs::read_to_string(&library_path).expect("library.json"))
            .expect("library.json 应为 JSON");
    let stored_pdf = stored["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .find(|skill| skill["name"] == "pdf-tools")
        .expect("pdf-tools");
    let stored_recommended = &variant_by_name(stored_pdf, "general")["recommended"];
    assert_eq!(stored_recommended["version"], "1.2.0");
    assert_eq!(stored_recommended["revision"], json!(a_revision));
    assert_eq!(stored_recommended["mode"], "auto");
}

fn add_fmt_helper(iso: &Path, dir: &str, version: &str, body: &str) -> (String, String) {
    let md = format!(
        "---\nname: fmt-helper\ndescription: 格式化\nversion: \"{version}\"\n---\n\n{body}\n"
    );
    let path = iso.join("inbox").join(dir);
    write_skill(&path, &md, &[]);
    let revision = spec_fingerprint(&[("SKILL.md", md.as_bytes())]);
    let arg = path.to_string_lossy().to_string();
    let output = confirm::write(|| run(
        &["library-add", &arg, "--skill", "fmt-helper", "--json"],
        iso,
    ));
    assert_eq!(json_stdout(&output, "library-add")["status"], "added");
    (revision, arg)
}

#[test]
fn history_lists_versions_by_time_with_revision_origin_and_verification_status() {
    let fix = fixture();
    migrate(&fix.iso);

    let v1_md =
        "---\nname: fmt-helper\ndescription: 格式化\nversion: \"1.0.0\"\n---\n\n格式化 1.0\n";
    let v1_dir = native(fix.iso.join("inbox/fmt-v1"));
    write_skill(&v1_dir, v1_md, &[]);
    let v1_revision = spec_fingerprint(&[("SKILL.md", v1_md.as_bytes())]);
    let v1_arg = v1_dir.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &v1_arg, "--json"], &fix.iso));
    assert_eq!(json_stdout(&output, "library-add v1")["status"], "added");

    let (v09_revision, v09_arg) = add_fmt_helper(&fix.iso, "fmt-v09", "0.9.0", "格式化 0.9");
    let (v1b_revision, v1b_arg) = add_fmt_helper(&fix.iso, "fmt-v1b", "1.0.0", "格式化 1.0 另一份");

    let output = run(&["library-history", "fmt-helper", "--json"], &fix.iso);
    let history = json_stdout(&output, "library-history fmt-helper");
    assert_eq!(history["skill"], "fmt-helper");
    let variants = history["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 1);
    assert_eq!(variants[0]["name"], "general");
    let entries = variants[0]["history"].as_array().expect("history");
    assert_eq!(entries.len(), 3, "应恰好三条历史：{entries:?}");

    // importedAt 降序（新的在前）：v1b 最新，v09 次之，v1 最早。
    let expected = [
        ("1.0.0", &v1b_revision, &v1b_arg),
        ("0.9.0", &v09_revision, &v09_arg),
        ("1.0.0", &v1_revision, &v1_arg),
    ];
    for (entry, (version, revision, folder)) in entries.iter().zip(expected.iter()) {
        assert_eq!(entry["version"], *version);
        assert_eq!(entry["revision"], json!(revision));
        assert_eq!(entry["versionInferred"], false);
        assert!(
            entry["importedAt"].as_str().expect("importedAt").len() > 10,
            "importedAt 应为时间串"
        );
        assert_eq!(
            entry["origins"][0]["folder"],
            json!(folder),
            "origins 应记录入库文件夹"
        );
        assert_eq!(entry["integrity"], "ok");
        assert_eq!(entry["distributable"], true);
        assert_eq!(entry["verification"], json!({"status": "unverified"}));
    }
    // 推荐标记：只有首个入库的 v1 是推荐。
    assert_eq!(entries[0]["recommended"], false, "v1b 不是推荐");
    assert_eq!(entries[1]["recommended"], false, "v09 不是推荐");
    assert_eq!(entries[2]["recommended"], true, "v1 应是推荐");

    let show = show_skill(&fix.iso, "fmt-helper");
    assert_eq!(
        variants[0]["recommended"],
        variant_by_name(&show, "general")["recommended"],
        "history 的变体推荐应与 library-show 一致"
    );

    let human_output = run(&["library-history", "fmt-helper"], &fix.iso);
    assert!(
        human_output.status.success(),
        "人类输出应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(human.contains("未验证"), "应含验证状态：\n{human}");
    assert!(
        human
            .lines()
            .any(|line| line.contains(&v1_revision) && line.contains("（推荐）")),
        "v1 行应有（推荐）：\n{human}"
    );

    // 迁移并列：同一时间戳按版本降序。
    let fix2 = fixture();
    let alt_md =
        "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n不同的正文\n";
    let v2_md = "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"2.0.0\"\n---\n\n第二版\n";
    write_hub_skill(&fix2.iso, "pdf-tools-alt", alt_md, &[]);
    write_hub_skill(&fix2.iso, "pdf-tools-v2", v2_md, &[]);
    migrate_with_decisions(
        &fix2.iso,
        &["pdf-tools-alt=variant", "pdf-tools-v2=history"],
    );
    let output = run(
        &[
            "library-history",
            "pdf-tools",
            "--variant",
            "general",
            "--json",
        ],
        &fix2.iso,
    );
    let history = json_stdout(&output, "library-history pdf-tools --variant general");
    let variants = history["variants"].as_array().expect("variants");
    assert_eq!(variants.len(), 1, "--variant 应只含该变体");
    let entries = variants[0]["history"].as_array().expect("history");
    let versions: Vec<&str> = entries
        .iter()
        .map(|entry| entry["version"].as_str().expect("version"))
        .collect();
    assert_eq!(versions, ["2.0.0", "1.2.0"], "并列时间戳应按版本降序");

    let output = run(
        &[
            "library-history",
            "pdf-tools",
            "--variant",
            "nope",
            "--json",
        ],
        &fix2.iso,
    );
    assert!(!output.status.success(), "不存在的变体应失败");
    assert_eq!(output.status.code(), Some(1));
    let output = run(&["library-history", "no-such-skill", "--json"], &fix2.iso);
    assert!(!output.status.success(), "未知 Skill 应失败");
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn mcp_queries_match_cli_for_recommendation_and_history() {
    let fix = fixture();
    migrate(&fix.iso);

    let v1_md =
        "---\nname: fmt-helper\ndescription: 格式化\nversion: \"1.0.0\"\n---\n\n格式化 1.0\n";
    let v1_dir = native(fix.iso.join("inbox/fmt-v1"));
    write_skill(&v1_dir, v1_md, &[]);
    let v1_arg = v1_dir.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &v1_arg, "--json"], &fix.iso));
    assert_eq!(json_stdout(&output, "library-add v1")["status"], "added");
    add_fmt_helper(&fix.iso, "fmt-v09", "0.9.0", "格式化 0.9");
    let output = confirm::write(|| run(
        &[
            "library-recommend",
            "fmt-helper",
            "--version",
            "0.9.0",
            "--json",
        ],
        &fix.iso,
    ));
    assert_eq!(
        json_stdout(&output, "library-recommend")["status"],
        "changed"
    );

    let cli_show_output = run(&["library-show", "fmt-helper", "--json"], &fix.iso);
    let cli_show = json_stdout(&cli_show_output, "library-show --json");
    let cli_history_output = run(&["library-history", "fmt-helper", "--json"], &fix.iso);
    let cli_history = json_stdout(&cli_history_output, "library-history --json");
    let cli_history_variant_output = run(
        &[
            "library-history",
            "fmt-helper",
            "--variant",
            "general",
            "--json",
        ],
        &fix.iso,
    );
    let cli_history_variant = json_stdout(&cli_history_variant_output, "library-history --variant");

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
        tool_names.contains(&"get_library_skill_history"),
        "tools/list 缺少 get_library_skill_history：{tool_names:?}"
    );
    assert!(
        !tool_names.iter().any(|name| name.contains("recommend")),
        "MCP 不应提供改选工具：{tool_names:?}"
    );

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":3,
        "method":"tools/call",
        "params":{"name":"get_library_skill","arguments":{"name":"fmt-helper"}}
    }));
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("get_library_skill 文本");
    let mcp_show: Value = serde_json::from_str(text).expect("get_library_skill 文本应为 JSON");
    assert_eq!(mcp_show, cli_show, "MCP 详情应与 CLI --json 一致");
    assert_eq!(
        variant_by_name(&mcp_show, "general")["recommended"]["mode"],
        "manual",
        "MCP 详情应含手动改选后的推荐"
    );

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":4,
        "method":"tools/call",
        "params":{"name":"get_library_skill_history","arguments":{"name":"fmt-helper"}}
    }));
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("get_library_skill_history 文本");
    let mcp_history: Value =
        serde_json::from_str(text).expect("get_library_skill_history 文本应为 JSON");
    assert_eq!(mcp_history, cli_history, "MCP 历史应与 CLI --json 一致");

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":5,
        "method":"tools/call",
        "params":{"name":"get_library_skill_history","arguments":{"name":"fmt-helper","variant":"general"}}
    }));
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("get_library_skill_history --variant 文本");
    let mcp_history_variant: Value =
        serde_json::from_str(text).expect("get_library_skill_history --variant 文本应为 JSON");
    assert_eq!(
        mcp_history_variant, cli_history_variant,
        "MCP 带 variant 的历史应与 CLI --variant 一致"
    );

    let response = call(json!({
        "jsonrpc":"2.0",
        "id":6,
        "method":"tools/call",
        "params":{"name":"get_library_skill_history","arguments":{}}
    }));
    assert_eq!(response["error"]["code"], -32602);

    drop(call);
    drop(stdin);
    let _ = child.kill();
}

#[test]
fn recommending_missing_targets_is_refused_without_any_change() {
    let fix = fixture();
    migrate(&fix.iso);

    let v1_md =
        "---\nname: fmt-helper\ndescription: 格式化\nversion: \"1.0.0\"\n---\n\n格式化 1.0\n";
    let v1_dir = native(fix.iso.join("inbox/fmt-v1"));
    write_skill(&v1_dir, v1_md, &[]);
    let v1_arg = v1_dir.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &v1_arg, "--json"], &fix.iso));
    assert_eq!(json_stdout(&output, "library-add v1")["status"], "added");
    let (v09a_revision, _) = add_fmt_helper(&fix.iso, "fmt-v09a", "0.9.0", "格式化 0.9 甲");
    add_fmt_helper(&fix.iso, "fmt-v09b", "0.9.0", "格式化 0.9 乙");
    let a_revision = pdf_a_revision();

    let before = full_snapshot(&fix.iso, &[]);
    let invocations: Vec<Vec<String>> = vec![
        // 未知 Skill。
        vec!["library-recommend", "no-such-skill", "--version", "1.0.0"]
            .into_iter()
            .map(String::from)
            .collect(),
        // 不存在的变体。
        vec![
            "library-recommend",
            "fmt-helper",
            "--variant",
            "nope",
            "--version",
            "1.0.0",
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        // 不存在的版本。
        vec!["library-recommend", "fmt-helper", "--version", "9.9.9"]
            .into_iter()
            .map(String::from)
            .collect(),
        // 修订不在该变体。
        vec!["library-recommend", "fmt-helper", "--revision", &a_revision]
            .into_iter()
            .map(String::from)
            .collect(),
        // 修订不在指定版本下。
        vec![
            "library-recommend",
            "fmt-helper",
            "--version",
            "1.0.0",
            "--revision",
            &v09a_revision,
        ]
        .into_iter()
        .map(String::from)
        .collect(),
        // 版本下有多个修订却未指定 --revision。
        vec!["library-recommend", "fmt-helper", "--version", "0.9.0"]
            .into_iter()
            .map(String::from)
            .collect(),
        // 既无 --version 也无 --revision。
        vec!["library-recommend", "fmt-helper"]
            .into_iter()
            .map(String::from)
            .collect(),
        // 修订格式非法。
        vec!["library-recommend", "fmt-helper", "--revision", "xyz"]
            .into_iter()
            .map(String::from)
            .collect(),
    ];
    for args in invocations {
        let label = args.join(" ");
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = run(&refs, &fix.iso);
        assert!(
            !output.status.success(),
            "{label} 应失败，stdout：{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(output.status.code(), Some(1), "{label} 退出码应为 1");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("未做任何改动"),
            "{label} stderr 应含「未做任何改动」：{stderr}"
        );
        assert_eq!(
            full_snapshot(&fix.iso, &[]),
            before,
            "{label} 之后整个 iso 不得变化"
        );
    }
    // 回收站拒绝（version_in_trash 接入点）待 #30 接入后覆盖。

    // 迁移前：两条命令都拒绝且零写入。
    let fresh = fixture();
    let before = full_snapshot(&fresh.iso, &[]);
    for args in [
        vec!["library-history", "pdf-tools"],
        vec!["library-recommend", "pdf-tools", "--version", "1.2.0"],
    ] {
        let label = args.join(" ");
        let output = run(&args, &fresh.iso);
        assert!(!output.status.success(), "{label} 迁移前应失败");
        assert_eq!(output.status.code(), Some(1), "{label} 退出码应为 1");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("请先完成迁移"),
            "{label} stderr 应提示先迁移：{stderr}"
        );
    }
    assert_eq!(
        full_snapshot(&fresh.iso, &[]),
        before,
        "迁移前两条命令应零写入"
    );
}
