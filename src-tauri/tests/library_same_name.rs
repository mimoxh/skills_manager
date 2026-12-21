//! 工单 9：同名技能差异比较与归并。只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/native_path.rs"]
mod native_path;

use native_path::native;
use serde_json::Value;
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
}

fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    Fixture { iso, _temp: temp }
}

fn write_skill(dir: &Path, name: &str, version: Option<&str>, body: &str, extra: &[(&str, &str)]) {
    fs::create_dir_all(dir).unwrap();
    let version = version
        .map(|version| format!("version: \"{version}\"\n"))
        .unwrap_or_default();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} 描述\n{version}---\n\n{body}\n"),
    )
    .unwrap();
    for (path, content) in extra {
        let target = dir.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, content).unwrap();
    }
}

fn import_dir(fix: &Fixture, dir: &Path, extra_args: &[&str]) -> Output {
    let dir_arg = dir.to_string_lossy().to_string();
    let mut args = vec!["library-import", &dir_arg, "--select", "."];
    args.extend_from_slice(extra_args);
    args.push("--json");
    run(&args, &fix.iso)
}

fn show(fix: &Fixture, name: &str) -> Value {
    let output = run(&["library-show", name, "--json"], &fix.iso);
    json_stdout(&output, "library-show")
}

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("缺少变体 {name}：{show}"))
}

#[test]
fn same_name_import_as_variant_creates_new_variant_and_keeps_original_recommendation() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools"));
    write_skill(&base, "pdf-tools", Some("1.0.0"), "原正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    json_stdout(&output, "导入原 pdf-tools");
    let before = show(&fix, "pdf-tools");
    let original_recommended = variant(&before, "general")["recommended"].clone();

    let alt = native(fix.iso.join("inbox/pdf-tools-alt"));
    write_skill(
        &alt,
        "pdf-tools",
        Some("1.0.0"),
        "变体正文",
        &[("notes.txt", "变体笔记\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &alt, &["--decide", ".=variant"]));
    let outcome = json_stdout(&output, "同名导入为变体");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    assert_eq!(imported.len(), 1, "应恰好导入一项：{outcome}");
    assert_eq!(imported[0]["status"], "added");
    assert_eq!(imported[0]["decision"], "variant");
    assert_eq!(imported[0]["variant"], "pdf-tools-alt");
    assert_eq!(imported[0]["newSkill"], false);

    let after = show(&fix, "pdf-tools");
    let names: Vec<&str> = after["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .map(|variant| variant["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["general", "pdf-tools-alt"]);

    let new_variant = variant(&after, "pdf-tools-alt");
    assert_eq!(new_variant["targets"], serde_json::json!([]));
    let versions = new_variant["versions"]
        .as_array()
        .expect("versions 应为数组");
    assert_eq!(versions.len(), 1, "新变体应只有一个版本：{after}");
    let revisions = versions[0]["revisions"]
        .as_array()
        .expect("revisions 应为数组");
    assert_eq!(revisions.len(), 1, "新变体应只有一个修订：{after}");
    assert_eq!(new_variant["recommended"]["mode"], "auto");
    assert_eq!(
        new_variant["recommended"]["revision"],
        revisions[0]["revision"]
    );
    assert_eq!(
        variant(&after, "general")["recommended"],
        original_recommended,
        "原推荐必须完整不变"
    );
}

#[test]
fn compare_shows_file_level_diff_against_latest_revision_of_each_variant_with_both_sources() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools"));
    write_skill(
        &base,
        "pdf-tools",
        Some("2.0.0"),
        "现正文",
        &[("notes.txt", "同一笔记\n"), ("old.txt", "旧文件\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    json_stdout(&output, "导入 2.0.0");

    let history = native(fix.iso.join("inbox/pdf-tools-history"));
    write_skill(
        &history,
        "pdf-tools",
        Some("1.5.0"),
        "旧正文",
        &[("notes.txt", "同一笔记\n"), ("old.txt", "旧文件\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &history, &["--decide", ".=history"]));
    let history_import = json_stdout(&output, "history 导入 1.5.0");
    let history_revision = history_import["imported"][0]["revision"]
        .as_str()
        .expect("history revision")
        .to_string();

    let alt = native(fix.iso.join("inbox/pdf-tools-alt"));
    write_skill(
        &alt,
        "pdf-tools",
        Some("2.5.0"),
        "变体正文",
        &[("notes.txt", "变体笔记\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &alt, &["--decide", ".=variant"]));
    json_stdout(&output, "创建 pdf-tools-alt 变体");

    let candidate = native(fix.iso.join("inbox/pdf-tools-next"));
    write_skill(
        &candidate,
        "pdf-tools",
        Some("3.0.0"),
        "新正文",
        &[("notes.txt", "同一笔记\n"), ("new.txt", "新文件\n")],
    );
    let candidate_arg = candidate.to_string_lossy().to_string();
    let before = full_snapshot(&fix.iso, &[]);

    let output = run(&["library-compare", &candidate_arg, "--json"], &fix.iso);
    let compare = json_stdout(&output, "library-compare json");
    let items = compare["items"].as_array().expect("items 应为数组");
    assert_eq!(items.len(), 1, "应恰有一个同名项：{compare}");
    let item = &items[0];
    let candidate_location = candidate.to_string_lossy().to_string();
    assert_eq!(item["path"], ".");
    assert_eq!(item["name"], "pdf-tools");
    assert_eq!(item["version"], "3.0.0");
    assert_eq!(item["existingSkill"], "pdf-tools");
    assert_eq!(item["identical"], serde_json::Value::Null);
    assert_eq!(
        item["options"],
        serde_json::json!(["history", "variant", "separate"])
    );
    assert_eq!(item["suggested"]["variant"], "pdf-tools-next");
    assert_eq!(item["suggested"]["separate"], "pdf-tools-next");
    assert_eq!(item["location"], candidate_location);
    assert_eq!(item["origin"]["folder"], candidate_location);
    assert!(
        item["revision"]
            .as_str()
            .expect("候选 revision")
            .starts_with("sha256:"),
        "候选 revision 应为 sha256：{item}"
    );

    let comparisons = item["comparisons"]
        .as_array()
        .expect("comparisons 应为数组");
    assert_eq!(comparisons.len(), 2, "两个变体都应参与比较：{item}");
    assert_eq!(comparisons[0]["variant"], "general");
    assert_eq!(comparisons[1]["variant"], "pdf-tools-alt");
    let general = &comparisons[0];
    assert_eq!(general["revision"], history_revision);
    assert_eq!(general["version"], "1.5.0");
    assert_eq!(
        general["origins"][0]["folder"],
        history.to_string_lossy().to_string()
    );
    assert_eq!(general["integrity"], "ok");
    assert_eq!(general["added"], serde_json::json!(["new.txt"]));
    assert_eq!(general["removed"], serde_json::json!(["old.txt"]));
    let modified = general["modified"].as_array().expect("modified 应为数组");
    let modified_paths: Vec<&str> = modified
        .iter()
        .map(|entry| entry["path"].as_str().unwrap())
        .collect();
    assert_eq!(modified_paths, vec!["SKILL.md"]);
    let line_diff = modified[0]["lineDiff"].as_str().expect("lineDiff");
    assert!(line_diff.contains("-旧正文"), "lineDiff：{line_diff}");
    assert!(line_diff.contains("+新正文"), "lineDiff：{line_diff}");

    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "library-compare --json 不得写入任何内容"
    );
    let output = run(&["library-compare", &candidate_arg], &fix.iso);
    assert!(
        output.status.success(),
        "人类输出 library-compare 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        before,
        full_snapshot(&fix.iso, &[]),
        "人类输出 library-compare 不得写入任何内容"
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
    let mut call = |request: serde_json::Value| -> serde_json::Value {
        writeln!(stdin, "{request}").unwrap();
        stdin.flush().unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    };
    call(serde_json::json!({
        "jsonrpc":"2.0",
        "id":1,
        "method":"initialize",
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"library-same-name-test","version":"0"}}
    }));
    let tools = call(serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools/list tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        tool_names.contains(&"compare_library_import"),
        "tools/list 缺少 compare_library_import：{tool_names:?}"
    );
    assert!(
        !tool_names.contains(&"library_import"),
        "MCP 不应提供直接导入的工具：{tool_names:?}"
    );
    confirm::assert_gated(&tools, "import_library_skills");

    let response = call(serde_json::json!({
        "jsonrpc":"2.0",
        "id":3,
        "method":"tools/call",
        "params":{"name":"compare_library_import","arguments":{"source":candidate_arg}}
    }));
    assert_eq!(response["result"]["isError"], false);
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("compare_library_import 文本");
    let mcp_compare: serde_json::Value = serde_json::from_str(text).expect("MCP 比较文本应为 JSON");
    assert_eq!(&mcp_compare, &compare, "MCP 与 CLI 比较结果应完全一致");

    let response = call(serde_json::json!({
        "jsonrpc":"2.0",
        "id":4,
        "method":"tools/call",
        "params":{"name":"compare_library_import","arguments":{}}
    }));
    assert_eq!(response["error"]["code"], -32602);
    let response = call(serde_json::json!({
        "jsonrpc":"2.0",
        "id":5,
        "method":"tools/call",
        "params":{"name":"compare_library_import","arguments":{"source":candidate_arg,"paths":"."}}
    }));
    assert_eq!(response["error"]["code"], -32602);
    drop(call);
    drop(stdin);
    let _ = child.kill();

    let output = run(
        &["library-compare", &candidate_arg, "--select", "nope"],
        &fix.iso,
    );
    assert_eq!(output.status.code(), Some(1));
}

#[test]
fn history_choice_adds_new_version_or_new_revision_and_never_moves_recommendation() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools"));
    write_skill(&base, "pdf-tools", Some("1.0.0"), "第一版正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    let seed = json_stdout(&output, "导入 1.0.0");
    let seed_revision = seed["imported"][0]["revision"].clone();
    let initial_show = show(&fix, "pdf-tools");
    let general_recommended = variant(&initial_show, "general")["recommended"].clone();
    assert_eq!(general_recommended["revision"], seed_revision);
    assert_eq!(general_recommended["mode"], "auto");

    let v2 = native(fix.iso.join("inbox/pdf-tools-v2"));
    write_skill(&v2, "pdf-tools", Some("2.0.0"), "第二版正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &v2, &["--decide", ".=history"]));
    let v2_import = json_stdout(&output, "history 导入 2.0.0");
    assert_eq!(v2_import["imported"][0]["decision"], "history");
    assert_eq!(v2_import["imported"][0]["variant"], "general");
    let v2_revision = v2_import["imported"][0]["revision"].clone();

    let after_v2 = show(&fix, "pdf-tools");
    let general = variant(&after_v2, "general");
    let versions: Vec<&str> = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| version["version"].as_str().unwrap())
        .collect();
    assert_eq!(versions, vec!["1.0.0", "2.0.0"]);
    assert_eq!(
        general["recommended"], general_recommended,
        "history 新版本不得移动推荐"
    );

    let v1b = native(fix.iso.join("inbox/pdf-tools-v1b"));
    write_skill(&v1b, "pdf-tools", Some("1.0.0"), "第一版另一正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &v1b, &["--decide", ".=history"]));
    let v1b_import = json_stdout(&output, "history 导入另一 1.0.0");
    let v1b_revision = v1b_import["imported"][0]["revision"].clone();
    let after_v1b = show(&fix, "pdf-tools");
    let general = variant(&after_v1b, "general");
    let v1 = general["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .find(|version| version["version"] == "1.0.0")
        .expect("1.0.0 版本");
    assert_eq!(
        v1["revisions"].as_array().expect("revisions").len(),
        2,
        "同版不同内容应成为第二修订：{after_v1b}"
    );
    assert_eq!(
        general["recommended"], general_recommended,
        "history 新修订不得移动推荐"
    );

    let alt = native(fix.iso.join("inbox/pdf-tools-alt"));
    write_skill(&alt, "pdf-tools", Some("2.5.0"), "变体首版正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &alt, &["--decide", ".=variant"]));
    let alt_import = json_stdout(&output, "创建 pdf-tools-alt");
    let alt_first_revision = alt_import["imported"][0]["revision"].clone();
    let before_alt_history = show(&fix, "pdf-tools");
    let alt_recommended = variant(&before_alt_history, "pdf-tools-alt")["recommended"].clone();
    assert_eq!(alt_recommended["revision"], alt_first_revision);

    let alt_v11 = native(fix.iso.join("inbox/pdf-tools-alt-v11"));
    write_skill(&alt_v11, "pdf-tools", Some("1.1.0"), "变体历史正文", &[]);
    let output =
        confirm::write(|| import_dir(&fix, &alt_v11, &["--decide", ".=history:pdf-tools-alt"]));
    let alt_v11_import = json_stdout(&output, "history 导入变体 1.1.0");
    assert_eq!(alt_v11_import["imported"][0]["variant"], "pdf-tools-alt");
    let alt_v11_revision = alt_v11_import["imported"][0]["revision"].clone();
    let after_alt_history = show(&fix, "pdf-tools");
    let alt_variant = variant(&after_alt_history, "pdf-tools-alt");
    let alt_versions: Vec<&str> = alt_variant["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| version["version"].as_str().unwrap())
        .collect();
    assert_eq!(alt_versions, vec!["1.1.0", "2.5.0"]);
    assert_eq!(
        alt_variant["recommended"], alt_recommended,
        "history 到指定变体不得移动该变体推荐"
    );

    let missing = native(fix.iso.join("inbox/pdf-tools-missing-target"));
    write_skill(&missing, "pdf-tools", Some("3.0.0"), "不应入库", &[]);
    let before_reject = full_snapshot(&fix.iso, &[]);
    let output = import_dir(&fix, &missing, &["--decide", ".=history:missing"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        before_reject,
        full_snapshot(&fix.iso, &[]),
        "history 指定不存在变体必须零写入"
    );

    let output = run(&["library-history", "pdf-tools", "--json"], &fix.iso);
    let history = json_stdout(&output, "library-history pdf-tools");
    let variants = history["variants"].as_array().expect("variants");
    let general_history = variants
        .iter()
        .find(|entry| entry["name"] == "general")
        .expect("general history")["history"]
        .as_array()
        .expect("general history entries");
    let general_revisions: Vec<&serde_json::Value> = general_history
        .iter()
        .map(|entry| &entry["revision"])
        .collect();
    for revision in [&seed_revision, &v2_revision, &v1b_revision] {
        assert!(
            general_revisions.contains(&revision),
            "general 历史应含 {revision}：{history}"
        );
    }
    let alt_history = variants
        .iter()
        .find(|entry| entry["name"] == "pdf-tools-alt")
        .expect("alt history")["history"]
        .as_array()
        .expect("alt history entries");
    let alt_revisions: Vec<&serde_json::Value> =
        alt_history.iter().map(|entry| &entry["revision"]).collect();
    for revision in [&alt_first_revision, &alt_v11_revision] {
        assert!(
            alt_revisions.contains(&revision),
            "pdf-tools-alt 历史应含 {revision}：{history}"
        );
    }
}

#[test]
fn separate_choice_creates_new_skill_and_leaves_existing_skill_untouched() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools"));
    write_skill(&base, "pdf-tools", Some("1.0.0"), "原正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    json_stdout(&output, "导入原 pdf-tools");
    let original_show = show(&fix, "pdf-tools");

    let other = native(fix.iso.join("inbox/other/pdf-tools"));
    write_skill(&other, "pdf-tools", Some("1.0.0"), "独立正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &other, &["--decide", ".=separate"]));
    let outcome = json_stdout(&output, "同名导入为独立 Skill");
    assert_eq!(outcome["imported"].as_array().expect("imported").len(), 1);
    assert_eq!(outcome["imported"][0]["status"], "added");
    assert_eq!(outcome["imported"][0]["decision"], "separate");
    assert_eq!(outcome["imported"][0]["skill"], "pdf-tools-2");
    assert_eq!(outcome["imported"][0]["variant"], "general");
    assert_eq!(outcome["imported"][0]["newSkill"], true);

    let separate_show = show(&fix, "pdf-tools-2");
    let general = variant(&separate_show, "general");
    assert_eq!(general["recommended"]["mode"], "auto");
    assert_eq!(
        general["recommended"]["revision"],
        outcome["imported"][0]["revision"]
    );
    assert_eq!(
        show(&fix, "pdf-tools"),
        original_show,
        "separate 不得改动已有 Skill 的展示 JSON"
    );

    let named = native(fix.iso.join("inbox/named/pdf-tools"));
    write_skill(&named, "pdf-tools", Some("1.0.0"), "命名独立正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &named, &["--decide", ".=separate:pdf-notes"]));
    let outcome = json_stdout(&output, "显式命名 separate");
    assert_eq!(outcome["imported"][0]["skill"], "pdf-notes");
    assert_eq!(outcome["imported"][0]["newSkill"], true);
    let named_show = show(&fix, "pdf-notes");
    assert_eq!(named_show["name"], "pdf-notes");

    let collision = native(fix.iso.join("inbox/collision/pdf-tools"));
    write_skill(&collision, "pdf-tools", Some("1.0.0"), "拒绝正文", &[]);
    let before_reject = full_snapshot(&fix.iso, &[]);
    let output = import_dir(&fix, &collision, &["--decide", ".=separate:PDF-Tools"]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        before_reject,
        full_snapshot(&fix.iso, &[]),
        "separate 规范化重名必须零写入"
    );
}

fn copy_dir_recursive(source: &Path, target: &Path) {
    fs::create_dir_all(target).unwrap();
    for entry in fs::read_dir(source).unwrap() {
        let path = entry.unwrap().path();
        let destination = target.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir_recursive(&path, &destination);
        } else {
            fs::copy(&path, &destination).unwrap();
        }
    }
}

#[test]
fn identical_content_reports_existing_revision_without_new_revision() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools"));
    write_skill(&base, "pdf-tools", Some("1.0.0"), "原正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    json_stdout(&output, "导入原 pdf-tools");

    let source_a = native(fix.iso.join("inbox/pdf-tools-alt"));
    write_skill(
        &source_a,
        "pdf-tools",
        Some("1.5.0"),
        "变体正文",
        &[("notes.txt", "同一笔记\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &source_a, &["--decide", ".=variant"]));
    let variant_import = json_stdout(&output, "创建 pdf-tools-alt");
    let expected_revision = variant_import["imported"][0]["revision"].clone();
    assert_eq!(variant_import["imported"][0]["variant"], "pdf-tools-alt");

    let source_a2 = native(fix.iso.join("inbox/pdf-tools-alt-copy"));
    copy_dir_recursive(&source_a, &source_a2);
    let a2_arg = source_a2.to_string_lossy().to_string();
    let output = run(&["library-compare", &a2_arg, "--json"], &fix.iso);
    let compare = json_stdout(&output, "library-compare identical");
    assert_eq!(compare["items"].as_array().expect("items").len(), 1);
    assert_eq!(
        compare["items"][0]["identical"],
        serde_json::json!({
            "variant": "pdf-tools-alt",
            "version": "1.5.0",
            "revision": expected_revision,
        })
    );

    let revisions_root = native(fix.iso.join("data/library/revisions"));
    let revision_count_before = fs::read_dir(&revisions_root)
        .expect("revisions 目录")
        .count();
    let revision_files_before = full_snapshot(&revisions_root, &[]);
    let output = confirm::write(|| import_dir(&fix, &source_a2, &[]));
    let outcome = json_stdout(&output, "无决定导入相同内容");
    assert_eq!(outcome["imported"].as_array().expect("imported").len(), 1);
    assert_eq!(outcome["imported"][0]["status"], "duplicate");
    assert_eq!(outcome["imported"][0]["variant"], "pdf-tools-alt");
    assert_eq!(outcome["imported"][0]["decision"], serde_json::Value::Null);
    assert_eq!(outcome["pending"], serde_json::json!([]));
    assert_eq!(
        fs::read_dir(&revisions_root)
            .expect("revisions 目录")
            .count(),
        revision_count_before,
        "duplicate 不得新增修订目录"
    );
    assert_eq!(
        revision_files_before,
        full_snapshot(&revisions_root, &[]),
        "duplicate 不得改动任何既有修订文件"
    );

    let output = import_dir(&fix, &source_a2, &["--decide", ".=separate"]);
    let outcome = json_stdout(&output, "带 separate 决定导入相同内容");
    assert_eq!(outcome["imported"][0]["status"], "duplicate");
    assert_eq!(outcome["imported"][0]["variant"], "pdf-tools-alt");
    assert_eq!(outcome["imported"][0]["decision"], serde_json::Value::Null);
    assert_eq!(
        fs::read_dir(&revisions_root)
            .expect("revisions 目录")
            .count(),
        revision_count_before,
        "带决定的 duplicate 也不得新增修订目录"
    );
    assert_eq!(
        revision_files_before,
        full_snapshot(&revisions_root, &[]),
        "带决定的 duplicate 也不得改动既有修订文件"
    );
    let output = run(&["library-show", "pdf-tools-2", "--json"], &fix.iso);
    assert_eq!(
        output.status.code(),
        Some(1),
        "duplicate 不得创建 separate 新 Skill"
    );
}

#[test]
fn undecided_same_name_items_wait_individually_without_blocking_others() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    for (dir, name, body) in [
        ("existing-beta", "beta", "既有 Beta 正文"),
        ("existing-gamma", "gamma", "既有 Gamma 正文"),
    ] {
        let path = fix.iso.join("inbox").join(dir);
        write_skill(&path, name, Some("1.0.0"), body, &[]);
        let output = confirm::write(|| import_dir(&fix, &path, &[]));
        json_stdout(&output, "导入既有同名 Skill");
    }
    let beta_before = show(&fix, "beta");

    let three = native(fix.iso.join("inbox/three"));
    write_skill(
        &three.join("alpha"),
        "alpha",
        Some("1.0.0"),
        "新 Alpha 正文",
        &[],
    );
    write_skill(
        &three.join("alpha2"),
        "alpha2",
        Some("1.0.0"),
        "新 Alpha2 正文",
        &[],
    );
    write_skill(
        &three.join("beta"),
        "beta",
        Some("1.1.0"),
        "候选 Beta 正文",
        &[],
    );
    write_skill(
        &three.join("gamma"),
        "gamma",
        Some("1.1.0"),
        "候选 Gamma 正文",
        &[],
    );
    let three_arg = three.to_string_lossy().to_string();

    let args = [
        "library-import",
        &three_arg,
        "--select",
        "alpha",
        "--select",
        "beta",
        "--select",
        "gamma",
        "--decide",
        "gamma=variant",
        "--json",
    ];
    let code = confirm::code_of(&run(&args, &fix.iso));
    let output = run(&confirm::with_code(&args, &code), &fix.iso);
    assert_eq!(output.status.code(), Some(1));
    let outcome: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .expect("pending 批量 stdout 应为 JSON");
    let imported_paths: Vec<&str> = outcome["imported"]
        .as_array()
        .expect("imported")
        .iter()
        .map(|item| item["path"].as_str().unwrap())
        .collect();
    assert_eq!(imported_paths, vec!["alpha", "gamma"]);
    assert_eq!(
        outcome["pending"],
        serde_json::json!([{
            "path": "beta",
            "name": "beta",
            "existingSkill": "beta",
            "options": ["history", "variant", "separate"],
        }])
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    for text in ["同名", "不会自动合并", "library-compare", "--decide"] {
        assert!(stderr.contains(text), "stderr 应含 {text}：{stderr}");
    }
    assert_eq!(show(&fix, "beta"), beta_before, "未确认的 beta 不得改动");

    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &three_arg,
                "--select",
                "beta",
                "--decide",
                "beta=history",
                "--json",
            ],
            &fix.iso,
        )
    });
    let confirmed = json_stdout(&output, "确认 beta 为 history");
    assert_eq!(confirmed["imported"][0]["status"], "added");
    assert_eq!(confirmed["imported"][0]["decision"], "history");

    let rejections: Vec<Vec<&str>> = vec![
        vec!["--decide", "beta=merge"],
        vec!["--decide", "beta"],
        vec!["--select", "alpha", "--decide", "beta=variant"],
        vec!["--select", "alpha2", "--decide", "alpha2=variant"],
        vec![
            "--select",
            "beta",
            "--decide",
            "beta=history",
            "--decide",
            "beta=variant",
        ],
        vec!["--select", "beta", "--decide", "beta=variant:"],
        vec!["--select", "beta", "--decide", "beta=variant:general"],
    ];
    for extra in rejections {
        let before = full_snapshot(&fix.iso, &[]);
        let mut args = vec!["library-import", &three_arg];
        args.extend(extra.iter().copied());
        args.push("--json");
        let output = run(&args, &fix.iso);
        assert_eq!(
            output.status.code(),
            Some(1),
            "预检应拒绝 {extra:?}：{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert_eq!(
            before,
            full_snapshot(&fix.iso, &[]),
            "预检拒绝必须零写入：{extra:?}"
        );
    }
}

#[test]
fn no_choice_rewrites_existing_revision_content() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools"));
    write_skill(
        &base,
        "pdf-tools",
        Some("1.0.0"),
        "第一修订正文",
        &[("notes.txt", "第一修订笔记\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    json_stdout(&output, "导入第一修订");
    let second = native(fix.iso.join("inbox/pdf-tools-second"));
    write_skill(
        &second,
        "pdf-tools",
        Some("1.0.0"),
        "第二修订正文",
        &[("notes.txt", "第二修订笔记\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &second, &["--decide", ".=history"]));
    json_stdout(&output, "导入第二修订");
    let before_show = show(&fix, "pdf-tools");
    let revision_count: usize = variant(&before_show, "general")["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .map(|version| version["revisions"].as_array().expect("revisions").len())
        .sum();
    assert_eq!(revision_count, 2, "种子应有两个修订：{before_show}");

    let revisions_root = native(fix.iso.join("data/library/revisions"));
    let before_revisions = full_snapshot(&revisions_root, &[]);

    let history = native(fix.iso.join("inbox/pdf-tools-history-new"));
    write_skill(&history, "pdf-tools", Some("1.0.0"), "历史新增正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &history, &["--decide", ".=history"]));
    json_stdout(&output, "history 导入");

    let variant = native(fix.iso.join("inbox/pdf-tools-variant-new"));
    write_skill(&variant, "pdf-tools", Some("1.2.0"), "变体新增正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &variant, &["--decide", ".=variant"]));
    json_stdout(&output, "variant 导入");

    let separate = native(fix.iso.join("inbox/separate/pdf-tools"));
    write_skill(&separate, "pdf-tools", Some("1.3.0"), "独立新增正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &separate, &["--decide", ".=separate"]));
    json_stdout(&output, "separate 导入");

    let duplicate = native(fix.iso.join("inbox/pdf-tools-duplicate"));
    copy_dir_recursive(&variant, &duplicate);
    let output = confirm::write(|| import_dir(&fix, &duplicate, &[]));
    let duplicate_outcome = json_stdout(&output, "duplicate 导入");
    assert_eq!(duplicate_outcome["imported"][0]["status"], "duplicate");

    let after_revisions = full_snapshot(&revisions_root, &[]);
    for (path, before) in &before_revisions {
        assert_eq!(
            after_revisions.get(path),
            Some(before),
            "既有修订路径不得变化：{path}"
        );
    }
}

#[test]
fn compare_human_output_lists_files_and_both_sources() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");

    let base = native(fix.iso.join("inbox/pdf-tools-a"));
    write_skill(
        &base,
        "pdf-tools",
        Some("1.0.0"),
        "旧正文",
        &[("old.txt", "旧文件\n")],
    );
    let output = confirm::write(|| import_dir(&fix, &base, &[]));
    json_stdout(&output, "导入原 pdf-tools");

    let candidate = native(fix.iso.join("inbox/pdf-tools-b"));
    write_skill(
        &candidate,
        "pdf-tools",
        Some("1.0.0"),
        "新正文",
        &[("new.txt", "新文件\n")],
    );
    let candidate_arg = candidate.to_string_lossy().to_string();
    let output = run(&["library-compare", &candidate_arg], &fix.iso);
    assert!(
        output.status.success(),
        "library-compare 人类输出应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        candidate.to_string_lossy().as_ref(),
        base.to_string_lossy().as_ref(),
        "new.txt",
        "old.txt",
        "SKILL.md",
        "-旧正文",
        "+新正文",
    ] {
        assert!(stdout.contains(expected), "输出缺少 {expected}：\n{stdout}");
    }
}

#[test]
fn separate_name_conflicting_with_batch_new_item_is_rejected_and_new_items_go_first() {
    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let existing_x = native(fix.iso.join("inbox/existing-x"));
    write_skill(&existing_x, "x", Some("1.0.0"), "既有 X 正文", &[]);
    let output = confirm::write(|| import_dir(&fix, &existing_x, &[]));
    json_stdout(&output, "导入既有 x");

    let batch = native(fix.iso.join("inbox/batch-a"));
    write_skill(
        &batch.join("alpha"),
        "alpha",
        Some("1.0.0"),
        "新 Alpha 正文",
        &[],
    );
    write_skill(&batch.join("x"), "x", Some("1.1.0"), "候选 X 正文", &[]);
    let batch_arg = batch.to_string_lossy().to_string();
    let before = full_snapshot(&fix.iso, &[]);
    let output = run(
        &[
            "library-import",
            &batch_arg,
            "--select",
            "alpha",
            "--select",
            "x",
            "--decide",
            "x=separate:alpha",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "显式 separate 与新项冲突应预检拒绝：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        full_snapshot(&fix.iso, &[]),
        before,
        "显式 separate 与新项冲突必须零写入"
    );

    let fix = fixture();
    let initial = run(&["library-list", "--json"], &fix.iso);
    json_stdout(&initial, "首次 library-list");
    let existing_pdf = native(fix.iso.join("inbox/existing-pdf-tools"));
    write_skill(
        &existing_pdf,
        "pdf-tools",
        Some("1.0.0"),
        "既有 PDF 正文",
        &[],
    );
    let output = confirm::write(|| import_dir(&fix, &existing_pdf, &[]));
    json_stdout(&output, "导入既有 pdf-tools");

    let batch = native(fix.iso.join("inbox/batch-b"));
    write_skill(
        &batch.join("pdf-tools"),
        "pdf-tools",
        Some("1.1.0"),
        "候选 PDF 正文",
        &[],
    );
    write_skill(
        &batch.join("pdf-tools-2"),
        "pdf-tools-2",
        Some("1.0.0"),
        "新 PDF Tools 2 正文",
        &[],
    );
    let batch_arg = batch.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &batch_arg,
                "--select",
                "pdf-tools",
                "--select",
                "pdf-tools-2",
                "--decide",
                "pdf-tools=separate",
                "--json",
            ],
            &fix.iso,
        )
    });
    let outcome = json_stdout(&output, "批量独立 Skill 默认命名");
    let imported = outcome["imported"].as_array().expect("imported 应为数组");
    let by_path = |path: &str| {
        imported
            .iter()
            .find(|item| item["path"] == path)
            .unwrap_or_else(|| panic!("缺少导入项 {path}：{outcome}"))
    };
    assert_eq!(by_path("pdf-tools-2")["skill"], "pdf-tools-2");
    assert_eq!(by_path("pdf-tools")["skill"], "pdf-tools-3");
    assert_eq!(by_path("pdf-tools")["decision"], "separate");
}
