//! 新版同步双实例共存验收：只同步可分发的资源库修订，不上传本机数据与元数据。
//!
//! 只通过真实程序子进程和进程内回环 S3 验收；子进程 PATH 不含任何真实 Harness CLI。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/revision_guard.rs"]
mod revision_guard;

use local_s3::{LocalS3, Policy};
use revision_guard::allow_tampering;
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM23TEST";
const SECRET_KEY: &str = "fake-secret-sm23-do-not-use";

fn token(prefix: &str) -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!("{}-{}", prefix, &id[..12])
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

fn isolated_instance(root: &Path, name: &str) -> PathBuf {
    let iso = root.join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    iso
}

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SM23_AK")
        .env_remove("SM23_SK")
        .env_remove("SM23_PW");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.entry_output().expect("启动程序失败")
}

fn run(args: &[&str], iso: &Path) -> Output {
    run_with_env(args, iso, &[])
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
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

fn configure_ok(iso: &Path, endpoint: &str, bucket: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                bucket,
                "--access-key-id-env",
                "SM23_AK",
                "--secret-access-key-env",
                "SM23_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("SM23_AK", ACCESS_KEY), ("SM23_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, "library-list 初始化");
}

fn write_skill(dir: &Path, name: &str, version: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!(
            "---\nname: {name}\ndescription: {name} 描述\nversion: \"{version}\"\n---\n\n{body}\n"
        ),
    )
    .unwrap();
}

fn add_skill_with_override(
    iso: &Path,
    directory: &str,
    skill: &str,
    version: &str,
    marker: &str,
    target_skill: Option<&str>,
) -> String {
    let source = iso.join("inbox").join(directory);
    write_skill(&source, skill, version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let mut args = vec!["library-add".to_string(), source_arg];
    if let Some(target_skill) = target_skill {
        args.push("--skill".to_string());
        args.push(target_skill.to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added["revision"]
        .as_str()
        .expect("修订应为字符串")
        .to_string()
}

fn add_skill(iso: &Path, directory: &str, skill: &str, version: &str, marker: &str) -> String {
    add_skill_with_override(iso, directory, skill, version, marker, None)
}

fn sync_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync", "--json"], iso);
    json_stdout(&output, label)
}

fn sync_status_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-status", "--json"], iso);
    json_stdout(&output, label)
}

fn mcp_roundtrip(
    stdin: &mut impl Write,
    stdout: &mut BufReader<std::process::ChildStdout>,
    request: Value,
) -> Value {
    writeln!(stdin, "{request}").unwrap();
    stdin.flush().unwrap();
    let mut line = String::new();
    let read = stdout.read_line(&mut line).unwrap();
    assert!(read > 0, "MCP 响应意外结束");
    serde_json::from_str(&line).unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}\n{line}"))
}

fn mcp_sync_status(iso: &Path) -> Value {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env("PATH", "/usr/bin:/bin")
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("启动 MCP 失败");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    mcp_roundtrip(
        &mut stdin,
        &mut stdout,
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sm23-sync-coexistence-test","version":"0"}}}),
    );
    let call_response = mcp_roundtrip(
        &mut stdin,
        &mut stdout,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_library_sync_status","arguments":{}}}),
    );
    drop(stdin);
    let status = child.wait().expect("等待 MCP 退出失败");
    assert!(status.success(), "MCP 进程退出状态失败：{status}");
    assert_ne!(
        call_response["result"]["isError"], true,
        "MCP 状态工具不应报错：{call_response}"
    );
    let text = call_response["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("MCP 状态结果缺少文本：{call_response}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("MCP 状态文本不是 JSON：{error}\n{text}"))
}

fn show_json(iso: &Path, skill: &str, label: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, label)
}

fn list_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-list", "--json"], iso);
    json_stdout(&output, label)
}

fn revision_entries(value: &Value) -> Vec<Value> {
    value["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .flat_map(|variant| {
            variant["versions"]
                .as_array()
                .expect("versions 应为数组")
                .iter()
        })
        .flat_map(|version| {
            version["revisions"]
                .as_array()
                .expect("revisions 应为数组")
                .iter()
        })
        .cloned()
        .collect()
}

fn revision_entry<'a>(value: &'a Value, revision: &str) -> &'a Value {
    value["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .flat_map(|variant| {
            variant["versions"]
                .as_array()
                .expect("versions 应为数组")
                .iter()
        })
        .flat_map(|version| {
            version["revisions"]
                .as_array()
                .expect("revisions 应为数组")
                .iter()
        })
        .find(|entry| entry["revision"] == revision)
        .unwrap_or_else(|| panic!("应包含修订 {revision}：{value}"))
}

fn library_revision_set(list_or_skill: &Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    if let Some(skills) = list_or_skill["skills"].as_array() {
        for skill in skills {
            out.extend(
                revision_entries(skill)
                    .iter()
                    .map(|entry| entry["revision"].as_str().unwrap().to_string()),
            );
        }
    } else {
        out.extend(
            revision_entries(list_or_skill)
                .iter()
                .map(|entry| entry["revision"].as_str().unwrap().to_string()),
        );
    }
    out
}

fn placement_report_contains(report: &Value, key: &str, revision: &str) -> bool {
    report[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} 应为数组"))
        .iter()
        .any(|item| item["revision"] == revision)
}

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
}

fn files_under(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let metadata = fs::symlink_metadata(&path).unwrap();
            if metadata.is_dir() {
                stack.push(path);
            } else if metadata.is_file() {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn bucket_corpus(prefix_dir: &Path) -> Vec<u8> {
    let mut corpus = Vec::new();
    for path in files_under(prefix_dir) {
        let bytes = fs::read(&path).unwrap();
        if path.extension().is_some_and(|extension| extension == "zip") {
            let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
            for index in 0..archive.len() {
                use std::io::Read as _;
                let mut file = archive.by_index(index).unwrap();
                let mut content = Vec::new();
                file.read_to_end(&mut content).unwrap();
                corpus.extend_from_slice(&content);
                corpus.push(0);
            }
        } else {
            corpus.extend_from_slice(&bytes);
            corpus.push(0);
        }
    }
    corpus
}

fn corpus_contains(corpus: &[u8], needle: &str) -> bool {
    corpus
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

fn assert_corpus_lacks(corpus: &[u8], needle: &str) {
    assert!(
        needle.is_empty() || !corpus_contains(corpus, needle),
        "同步明文语料不得包含 {needle:?}"
    );
}

fn collect_json_keys(value: &Value, keys: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            for (key, child) in object {
                keys.insert(key.clone());
                collect_json_keys(child, keys);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_json_keys(child, keys);
            }
        }
        _ => {}
    }
}

fn add_custom_harness(iso: &Path, name: &str, skills_dir: &Path) -> String {
    let path = skills_dir.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "add-agent",
                "custom",
                "--name",
                name,
                "--path",
                &path,
                "--json",
            ],
            iso,
        )
    });
    let added = json_stdout(&output, "add-agent custom");
    added["id"].as_str().map(str::to_string).unwrap_or_else(|| {
        let output = run(&["list-agents", "--json"], iso);
        let agents = json_stdout(&output, "list-agents");
        agents
            .as_array()
            .expect("list-agents 应为数组")
            .iter()
            .find(|agent| agent["name"] == name)
            .unwrap_or_else(|| panic!("list-agents 缺少 {name}：{agents}"))["id"]
            .as_str()
            .expect("自定义 Harness id")
            .to_string()
    })
}

fn prepare_synced_instances(temp: &Path) -> (LocalS3, PathBuf, PathBuf) {
    let s3 = LocalS3::start(
        &temp.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp, "iso-a");
    let iso_b = isolated_instance(temp, "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_ok(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b)
}

fn import_draft(iso: &Path, folder: &Path) -> Value {
    let folder_arg = folder.to_string_lossy().to_string();
    let output = run(&["draft-import", &folder_arg, "--json"], iso);
    json_stdout(&output, "draft-import")
}

fn draft_verify_manual(iso: &Path, draft_id: &str, target: &str) {
    let args = vec![
        "draft-verify".to_string(),
        draft_id.to_string(),
        "--target".to_string(),
        target.to_string(),
        "--manual".to_string(),
        "passed".to_string(),
        "--json".to_string(),
    ];
    let output = run_owned(&args, iso);
    let verified = json_stdout(&output, "draft-verify manual passed");
    assert_eq!(verified["status"], "passed");
}

fn create_takeover_registration(iso: &Path, harness_skills: &Path, marker: &str) {
    let orphan = harness_skills.join("orphan-skill");
    write_skill(&orphan, "orphan-skill", "1.0.0", marker);
    let output = run(&["harness-scan", "--json"], iso);
    let scan = json_stdout(&output, "harness-scan");
    let orphan_id = scan["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .find(|skill| skill["name"] == "orphan-skill")
        .unwrap_or_else(|| panic!("harness-scan 应发现 orphan-skill：{scan}"))["id"]
        .as_str()
        .expect("orphan id")
        .to_string();
    let output =
        confirm::write(|| run(&["harness-takeover", "--select", &orphan_id, "--json"], iso));
    let outcome = json_stdout(&output, "harness-takeover orphan-skill");
    assert_eq!(outcome["imported"].as_array().expect("imported").len(), 1);

    let registry_text =
        fs::read_to_string(iso.join("data/harness-takeovers.json")).expect("接管登记文件应存在");
    let registry: Value = serde_json::from_str(&registry_text).expect("接管登记应为 JSON");
    assert!(
        registry["copies"]
            .as_array()
            .expect("copies 应为数组")
            .iter()
            .any(|record| record["status"] == "pending" && record["registeredAt"].is_null()),
        "应存在待确认接管登记：{registry}"
    );
}

#[test]
fn sync_does_not_upload_local_only_data_or_metadata() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let base_marker = token("base-content");
    let base_revision = add_skill(
        &iso_a,
        "coexist-base",
        "coexist-base",
        "1.2.0",
        &base_marker,
    );

    let desk_marker = token("desk-content");
    let desk_folder = iso_a.join("inbox/desk-draft");
    write_skill(&desk_folder, "coexist-base", "1.3.0", &desk_marker);
    let desk_draft = import_draft(&iso_a, &desk_folder);
    let desk_draft_id = desk_draft["id"]
        .as_str()
        .expect("desk draft id")
        .to_string();
    draft_verify_manual(&iso_a, &desk_draft_id, "cursor");
    let promote_args = vec![
        "draft-promote".to_string(),
        desk_draft_id,
        "--skill".to_string(),
        "coexist-base".to_string(),
        "--variant".to_string(),
        "desk".to_string(),
        "--target".to_string(),
        "cursor".to_string(),
        "--json".to_string(),
    ];
    let output = confirm::write(|| run_owned(&promote_args, &iso_a));
    let desk_promoted = json_stdout(&output, "draft-promote desk");
    let desk_revision = desk_promoted["revision"]
        .as_str()
        .expect("desk revision")
        .to_string();

    let draft_only_marker = token("draft-only-content");
    let unpromoted_folder = iso_a.join("inbox/unpromoted-draft");
    write_skill(
        &unpromoted_folder,
        "unpromoted-draft",
        "1.0.0",
        &draft_only_marker,
    );
    import_draft(&iso_a, &unpromoted_folder);

    let output = run(
        &["draft-create", "--from", &base_revision, "--json"],
        &iso_a,
    );
    let derived_draft = json_stdout(&output, "draft-create derived");
    let derived_draft_id = derived_draft["id"]
        .as_str()
        .expect("derived draft id")
        .to_string();
    let derived_path = PathBuf::from(derived_draft["path"].as_str().expect("derived draft path"));
    let derived_marker = token("derived-content");
    let mut derived_skill = fs::read_to_string(derived_path.join("SKILL.md")).unwrap();
    derived_skill.push_str(&derived_marker);
    derived_skill.push('\n');
    fs::write(derived_path.join("SKILL.md"), derived_skill).unwrap();
    draft_verify_manual(&iso_a, &derived_draft_id, "cursor");
    let output = confirm::write(|| run(&["draft-promote", &derived_draft_id, "--json"], &iso_a));
    let derived_promoted = json_stdout(&output, "draft-promote derived");
    let derived_revision = derived_promoted["revision"]
        .as_str()
        .expect("derived revision")
        .to_string();
    let show_a = show_json(&iso_a, "coexist-base", "A library-show derived");
    let derived_entry = revision_entry(&show_a, &derived_revision);
    assert!(
        derived_entry["origins"]
            .as_array()
            .expect("origins 应为数组")
            .iter()
            .any(|origin| origin["derivedFrom"] == base_revision),
        "本机 derivedFrom 正控失败：{derived_entry}"
    );

    let recommend_away_marker = token("recommend-away-content");
    let recommend_away_revision = add_skill_with_override(
        &iso_a,
        "coexist-base-newer",
        "coexist-base",
        "1.4.0",
        &recommend_away_marker,
        Some("coexist-base"),
    );
    let prefix12 = &revision_hex(&recommend_away_revision)[..12];
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "coexist-base",
                "--revision",
                prefix12,
                "--json",
            ],
            &iso_a,
        )
    });
    let recommended = json_stdout(&output, "library-recommend manual");
    assert_eq!(recommended["recommended"]["mode"], "manual");

    let category_marker = token("sync-category");
    let output = confirm::write(|| {
        run(
            &["library-category-add", &category_marker, "--json"],
            &iso_a,
        )
    });
    json_stdout(&output, "library-category-add");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "coexist-base",
                "--category",
                &category_marker,
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "library-category-set");

    let custom_skills = iso_a.join("home/tools/acme/skills");
    let custom_id = add_custom_harness(&iso_a, "Acme", &custom_skills);
    let custom_target = format!("custom:{custom_id}");
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &base_revision,
                "--target",
                &custom_target,
                "--manual",
                "passed",
                "--json",
            ],
            &iso_a,
        )
    });
    let verified = json_stdout(&output, "library-verify custom manual");
    assert_eq!(verified["status"], "passed");

    let verification_marker = token("verification-dir-only");
    let verification_dir = iso_a.join("data/verification/local-only");
    fs::create_dir_all(&verification_dir).unwrap();
    fs::write(
        verification_dir.join("marker.txt"),
        format!("{verification_marker}\n"),
    )
    .unwrap();

    let harness_tag_marker = token("harness-tags-local");
    fs::write(
        iso_a.join("data/harness-tags.json"),
        format!("{{\"{harness_tag_marker}\":[\"demo\"]}}\n"),
    )
    .unwrap();
    let mcp_secret_marker = token("mcp-local-secret");
    let mcp_local_marker = token("mcp-local-path");
    let mcp_command = iso_a.join("home/bin").join(&mcp_local_marker);
    let mcp_config = json!({
        "mcpServers": {
            "sync-coexistence-mcp": {
                "command": mcp_command.to_string_lossy(),
                "env": {"LOCAL_TOKEN": mcp_secret_marker}
            }
        }
    })
    .to_string();
    let output = confirm::write(|| run(&["add-library-mcp", "--config", &mcp_config], &iso_a));
    assert!(
        output.status.success(),
        "add-library-mcp 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let orphan_marker = token("orphan-content");
    create_takeover_registration(&iso_a, &custom_skills, &orphan_marker);

    let list_a_before = list_json(&iso_a, "A sync 前 library-list");
    let a_revisions = library_revision_set(&list_a_before);
    for revision in [&base_revision, &desk_revision, &derived_revision] {
        assert!(a_revisions.contains(revision), "A 正控缺少 {revision}");
    }

    let report_a = sync_json(&iso_a, "A library-sync");
    assert_eq!(report_a["status"], "ok", "A 同步报告：{report_a}");
    for revision in [&base_revision, &desk_revision, &derived_revision] {
        assert!(
            placement_report_contains(&report_a, "uploaded", revision),
            "A uploaded 应包含 {revision}：{report_a}"
        );
    }

    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");
    let devices_dir = prefix_dir.join("devices");
    let device_files = files_under(&devices_dir);
    assert!(!device_files.is_empty(), "应写入设备清单");
    let expected_entry_keys = BTreeSet::from([
        "skill",
        "variant",
        "version",
        "versionInferred",
        "revision",
        "importedAt",
        "origins",
    ]);
    let mut entry_count = 0usize;
    for path in &device_files {
        let manifest: Value =
            serde_json::from_slice(&fs::read(path).unwrap()).expect("未加密设备清单应为 JSON");
        let mut recursive_keys = BTreeSet::new();
        collect_json_keys(&manifest, &mut recursive_keys);
        for forbidden in [
            "targets",
            "recommended",
            "categories",
            "derivedFrom",
            "folder",
            "archive",
            "verification",
            "verifications",
            "distributableTo",
            "pendingTargets",
        ] {
            assert!(
                !recursive_keys.contains(forbidden),
                "设备清单不得含键 {forbidden}：{}",
                path.display()
            );
        }
        for entry in manifest["entries"].as_array().expect("entries 应为数组") {
            entry_count += 1;
            let keys: BTreeSet<&str> = entry
                .as_object()
                .expect("设备清单条目应为对象")
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(keys, expected_entry_keys, "设备清单条目键集合必须精确");
        }
    }
    assert!(entry_count >= 4, "设备清单应包含多条修订：{entry_count}");

    let corpus = bucket_corpus(&prefix_dir);
    for marker in [&base_marker, &desk_marker, &derived_marker, &orphan_marker] {
        assert!(
            corpus_contains(&corpus, marker),
            "正控：同步明文语料应包含 {marker}"
        );
    }
    let iso_text = iso_a.to_string_lossy().to_string();
    let iso_canonical = fs::canonicalize(&iso_a)
        .unwrap()
        .to_string_lossy()
        .to_string();
    for forbidden in [
        draft_only_marker.as_str(),
        verification_marker.as_str(),
        harness_tag_marker.as_str(),
        mcp_secret_marker.as_str(),
        mcp_local_marker.as_str(),
        iso_text.as_str(),
        iso_canonical.as_str(),
        "harness-takeovers",
        "pendingConfirmation",
    ] {
        assert_corpus_lacks(&corpus, forbidden);
    }

    let report_b = sync_json(&iso_b, "B library-sync");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    let list_b = list_json(&iso_b, "B library-list");
    let b_revisions = library_revision_set(&list_b);
    assert_eq!(a_revisions, b_revisions, "B 应恰好得到 A 的全部资源库修订");

    let show_b = show_json(&iso_b, "coexist-base", "B library-show coexist-base");
    let desk = show_b["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == "desk")
        .expect("B 应有 desk 变体");
    assert_eq!(
        desk["targets"],
        json!(["cursor"]),
        "#27：专用变体目标随资源库同步"
    );
    assert_eq!(
        show_b["categories"],
        json!([{"name": category_marker, "locked": true}]),
        "#27：分类与锁定随资源库同步"
    );

    let skill_names: Vec<&str> = list_b["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    let cursor_verified = BTreeSet::from([desk_revision.clone(), derived_revision.clone()]);
    for skill in skill_names {
        let show = show_json(&iso_b, skill, "B library-show downloaded skill");
        for revision in revision_entries(&show) {
            let id = revision["revision"].as_str().unwrap();
            if cursor_verified.contains(id) {
                let verifications = revision["verifications"]
                    .as_array()
                    .expect("verifications 应为数组");
                assert_eq!(
                    verifications.len(),
                    1,
                    "#27：只同步预设目标的验证：{revision}"
                );
                assert_eq!(verifications[0]["target"], "cursor", "{revision}");
                assert_eq!(verifications[0]["status"], "passed", "{revision}");
                assert_eq!(
                    revision["distributableTo"],
                    json!(["cursor"]),
                    "#27：同步来的通过记录使修订可分发到 cursor：{revision}"
                );
            } else {
                assert_eq!(
                    revision["verifications"],
                    json!([]),
                    "自定义 Harness 的验证与未验证修订不带验证记录：{revision}"
                );
                assert_eq!(
                    revision["distributableTo"],
                    json!([]),
                    "未同步验证的修订不应可分发到任何目标：{revision}"
                );
            }
        }
    }

    let output = run(&["draft-list", "--json"], &iso_b);
    let drafts = json_stdout(&output, "B draft-list");
    assert_eq!(drafts["drafts"], json!([]), "草稿不得同步：{drafts}");
    assert!(
        !iso_b.join("data/harness-takeovers.json").exists(),
        "接管登记不得同步"
    );
    assert!(
        !iso_b.join("data/harness-tags.json").exists(),
        "Harness 标签不得同步"
    );

    for args in [
        vec!["library-list", "--json"],
        vec!["library-show", "coexist-base", "--json"],
        vec!["library-categories", "--json"],
        vec!["library-history", "coexist-base", "--json"],
        vec!["draft-list", "--json"],
        vec!["library-sync-status", "--json"],
        vec!["harness-scan", "--json"],
    ] {
        let output = run(&args, &iso_b);
        assert!(
            output.status.success(),
            "B 命令 {args:?} 应退出 0：{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn same_name_skills_are_not_auto_merged_by_sync() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let revision_a = add_skill(
        &iso_a,
        "pdf-tools-a",
        "pdf-tools",
        "1.0.0",
        "same-name-content-x",
    );
    let revision_b = add_skill(
        &iso_b,
        "pdf-tools-b",
        "pdf-tools",
        "1.0.0",
        "same-name-content-y",
    );
    assert_ne!(revision_a, revision_b);

    let report_a1 = sync_json(&iso_a, "A 第一次同步");
    assert!(placement_report_contains(
        &report_a1,
        "uploaded",
        &revision_a
    ));
    let report_b = sync_json(&iso_b, "B 第一次同步");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    assert!(
        !placement_report_contains(&report_b, "downloaded", &revision_a),
        "无共同修订的同名修订不得下载归并：{report_b}"
    );
    assert!(
        report_b["skipped"]
            .as_array()
            .expect("skipped 应为数组")
            .iter()
            .any(|item| {
                item["revision"] == revision_a
                    && item["skill"] == "pdf-tools"
                    && item["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains("同名"))
            }),
        "B skipped 应说明同名未归并：{report_b}"
    );
    let show_b = show_json(&iso_b, "pdf-tools", "B library-show pdf-tools");
    assert_eq!(
        library_revision_set(&show_b),
        BTreeSet::from([revision_b.clone()]),
        "B 的 pdf-tools 只应保留本机修订：{show_b}"
    );
    let list_b = list_json(&iso_b, "B library-list pdf-tools");
    let matching = list_b["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .filter(|skill| {
            skill["name"]
                .as_str()
                .unwrap()
                .eq_ignore_ascii_case("pdf-tools")
        })
        .count();
    assert_eq!(matching, 1, "B 不得额外创建同名 Skill：{list_b}");

    let report_a2 = sync_json(&iso_a, "A 第二次同步");
    assert_eq!(report_a2["status"], "ok", "A 第二次同步报告：{report_a2}");
    let show_a = show_json(&iso_a, "pdf-tools", "A library-show pdf-tools");
    assert_eq!(
        library_revision_set(&show_a),
        BTreeSet::from([revision_a.clone()]),
        "A 的 pdf-tools 只应保留本机修订：{show_a}"
    );
    assert!(
        report_a2["skipped"]
            .as_array()
            .expect("skipped 应为数组")
            .iter()
            .any(|item| {
                item["revision"] == revision_b
                    && item["skill"] == "pdf-tools"
                    && item["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains("同名"))
            }),
        "A skipped 应说明同名未归并：{report_a2}"
    );

    let docx_r1 = add_skill(
        &iso_a,
        "docx-tools-r1",
        "docx-tools",
        "1.0.0",
        "docx-content-r1",
    );
    let report_a_docx1 = sync_json(&iso_a, "A docx 第一次同步");
    assert!(placement_report_contains(
        &report_a_docx1,
        "uploaded",
        &docx_r1
    ));
    let report_b_docx1 = sync_json(&iso_b, "B docx 第一次同步");
    assert!(
        placement_report_contains(&report_b_docx1, "downloaded", &docx_r1),
        "共享谱系正控：B 应下载 docx-tools r1：{report_b_docx1}"
    );

    let docx_r2 = add_skill_with_override(
        &iso_a,
        "docx-tools-r2",
        "docx-tools",
        "1.1.0",
        "docx-content-r2",
        Some("docx-tools"),
    );
    sync_json(&iso_a, "A docx 第二次同步");
    sync_json(&iso_b, "B docx 第二次同步");
    let show_b_docx = show_json(&iso_b, "docx-tools", "B library-show docx-tools");
    assert_eq!(
        library_revision_set(&show_b_docx),
        BTreeSet::from([docx_r1, docx_r2]),
        "共享谱系的 docx-tools 应在 B 合并两个修订：{show_b_docx}"
    );
}

#[test]
fn downloaded_revisions_coexist_with_integrity_and_same_name_import() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let revision_x = add_skill(
        &iso_a,
        "pdf-tools-x",
        "pdf-tools",
        "1.0.0",
        "coexist-content-x",
    );
    sync_json(&iso_a, "A 初始同步");
    let report_b1 = sync_json(&iso_b, "B 初始同步");
    assert!(placement_report_contains(
        &report_b1,
        "downloaded",
        &revision_x
    ));
    let show_b = show_json(&iso_b, "pdf-tools", "B 初始 library-show");
    assert_eq!(revision_entry(&show_b, &revision_x)["integrity"], "ok");

    let folder_z = iso_b.join("inbox/pdf-tools-z");
    write_skill(&folder_z, "pdf-tools", "1.0.0", "coexist-content-z");
    let folder_z_arg = folder_z.to_string_lossy().to_string();
    let output = run(&["library-compare", &folder_z_arg, "--json"], &iso_b);
    let compare = json_stdout(&output, "B library-compare pdf-tools-z");
    assert!(
        compare["items"]
            .as_array()
            .expect("items 应为数组")
            .iter()
            .any(|item| {
                item["name"] == "pdf-tools"
                    && item["comparisons"]
                        .as_array()
                        .expect("comparisons 应为数组")
                        .iter()
                        .any(|comparison| comparison["revision"] == revision_x)
            }),
        "library-compare 应与已同步修订比较：{compare}"
    );

    let output = run(
        &["library-import", &folder_z_arg, "--select", ".", "--json"],
        &iso_b,
    );
    assert_eq!(output.status.code(), Some(1), "未决同名导入应退出 1");
    let undecided: Value = serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .expect("未决同名导入 stdout 应为 JSON");
    assert!(
        undecided["pending"]
            .as_array()
            .expect("pending 应为数组")
            .iter()
            .any(|item| item["path"] == "." && item["existingSkill"] == "pdf-tools"),
        "未决同名导入应 pending：{undecided}"
    );

    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &folder_z_arg,
                "--select",
                ".",
                "--decide",
                ".=history",
                "--json",
            ],
            &iso_b,
        )
    });
    let decided = json_stdout(&output, "B history 导入 pdf-tools-z");
    let revision_z = decided["imported"][0]["revision"]
        .as_str()
        .expect("Z revision")
        .to_string();
    assert_eq!(decided["imported"][0]["variant"], "general");
    let show_b_merged = show_json(&iso_b, "pdf-tools", "B 合并后 library-show");
    assert_eq!(
        library_revision_set(&show_b_merged),
        BTreeSet::from([revision_x.clone(), revision_z.clone()]),
        "history 应并入已同步的 general 谱系：{show_b_merged}"
    );

    let report_b2 = sync_json(&iso_b, "B 上传 Z 同步");
    assert!(placement_report_contains(
        &report_b2,
        "uploaded",
        &revision_z
    ));
    let report_a = sync_json(&iso_a, "A 下载 Z 同步");
    assert!(
        placement_report_contains(&report_a, "downloaded", &revision_z),
        "共享谱系后 A 应下载 Z：{report_a}"
    );
    let show_a = show_json(&iso_a, "pdf-tools", "A 合并后 library-show");
    assert_eq!(
        library_revision_set(&show_a),
        BTreeSet::from([revision_x.clone(), revision_z.clone()]),
        "A 应有共享谱系的两个修订：{show_a}"
    );

    let tampered = iso_b
        .join("data/library/revisions")
        .join(revision_hex(&revision_x))
        .join("content/SKILL.md");
    allow_tampering(&iso_b, &tampered);
    fs::write(&tampered, "tampered local content\n").unwrap();
    let show_b_tampered = show_json(&iso_b, "pdf-tools", "B 篡改后 library-show");
    assert_eq!(
        revision_entry(&show_b_tampered, &revision_x)["integrity"],
        "mismatch"
    );
    let report_b3 = sync_json(&iso_b, "B 篡改后同步");
    assert_eq!(report_b3["status"], "ok", "篡改后同步应退出 0：{report_b3}");
    assert!(
        !placement_report_contains(&report_b3, "downloaded", &revision_x),
        "不得重新下载覆盖被篡改修订：{report_b3}"
    );
    assert!(
        !placement_report_contains(&report_b3, "uploaded", &revision_x),
        "不得上传被篡改修订：{report_b3}"
    );
    assert_eq!(
        fs::read_to_string(&tampered).unwrap(),
        "tampered local content\n",
        "被篡改文件必须保持原样，不得静默覆盖"
    );
}

#[test]
fn same_name_conflicts_stay_visible_in_status_and_mcp() {
    let temp = tempfile::tempdir().unwrap();
    let (mut s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let revision_a = add_skill(
        &iso_a,
        "conflict-pdf-a",
        "pdf-tools",
        "1.0.0",
        "same-name-conflict-content-x",
    );
    let revision_b = add_skill(
        &iso_b,
        "conflict-pdf-b",
        "pdf-tools",
        "1.0.0",
        "same-name-conflict-content-y",
    );
    assert_ne!(revision_a, revision_b);
    let status_a_before = sync_status_json(&iso_a, "A 初始 library-sync-status");
    let device_a = status_a_before["deviceId"]
        .as_str()
        .expect("A deviceId 应为字符串")
        .to_string();
    let status_b_before = sync_status_json(&iso_b, "B 初始 library-sync-status");
    let device_b = status_b_before["deviceId"]
        .as_str()
        .expect("B deviceId 应为字符串")
        .to_string();

    sync_json(&iso_a, "A 第一次同步");
    sync_json(&iso_b, "B 第一次同步");

    let status_b = sync_status_json(&iso_b, "B library-sync-status");
    assert_eq!(
        status_b["sameNameConflictCount"], 1,
        "B 应报告 1 项同名冲突：{status_b}"
    );
    let conflicts = status_b["sameNameConflicts"]
        .as_array()
        .expect("sameNameConflicts 应为数组");
    assert_eq!(conflicts.len(), 1, "B 同名冲突应恰好一项：{status_b}");
    let conflict = &conflicts[0];
    let keys = conflict
        .as_object()
        .expect("冲突项应为对象")
        .keys()
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    assert_eq!(
        keys,
        BTreeSet::from(["skill", "localSkill", "deviceId", "revisions", "detectedAt"]),
        "冲突项键集合应固定：{conflict}"
    );
    assert_eq!(conflict["skill"], "pdf-tools");
    assert_eq!(conflict["localSkill"], "pdf-tools");
    assert_eq!(conflict["deviceId"], device_a);
    let detected_at = conflict["detectedAt"]
        .as_str()
        .expect("detectedAt 应为字符串");
    chrono::DateTime::parse_from_rfc3339(detected_at).expect("detectedAt 应为 RFC3339");
    assert_eq!(
        conflict["revisions"],
        json!([{ "revision": revision_a, "variant": "general", "version": "1.0.0" }]),
        "冲突修订应只包含 A 的同名修订：{conflict}"
    );

    let output = run(&["library-sync-status"], &iso_b);
    assert!(
        output.status.success(),
        "B 人类可读状态应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let human = String::from_utf8_lossy(&output.stdout);
    assert!(
        human.contains("同名冲突待处理 1 项"),
        "人类可读状态应包含冲突数量：{human}"
    );
    assert!(
        human.contains(&revision_a),
        "人类可读状态应包含 A 的修订：{human}"
    );

    let mcp_status = mcp_sync_status(&iso_b);
    assert_eq!(
        mcp_status["sameNameConflicts"], status_b["sameNameConflicts"],
        "MCP 同名冲突应与 CLI JSON 一致\nMCP：{mcp_status}\nCLI：{status_b}"
    );

    sync_json(&iso_b, "B 第二次同步");
    let status_b_second = sync_status_json(&iso_b, "B 第二次 library-sync-status");
    assert_eq!(
        status_b_second["sameNameConflictCount"], 1,
        "再次成功同步后冲突仍应可见：{status_b_second}"
    );
    assert_eq!(
        status_b_second["sameNameConflicts"][0]["revisions"][0]["revision"], revision_a,
        "再次成功同步后冲突修订仍应可见：{status_b_second}"
    );

    let output = confirm::write(|| {
        run(
            &["library-sync-config", "--interval", "30", "--json"],
            &iso_b,
        )
    });
    json_stdout(&output, "B library-sync-config --interval 30");
    let status_b_configured = sync_status_json(&iso_b, "B 配置后 library-sync-status");
    assert_eq!(
        status_b_configured["sameNameConflictCount"], 1,
        "配置写入不得丢弃同名冲突：{status_b_configured}"
    );

    s3.stop();
    let output = run(&["library-sync", "--json"], &iso_b);
    assert!(
        !output.status.success(),
        "S3 停止后 B 同步应失败：{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let status_b_failed = sync_status_json(&iso_b, "B 失败同步后 library-sync-status");
    assert_eq!(
        status_b_failed["sameNameConflictCount"], 1,
        "失败同步不得丢弃同名冲突：{status_b_failed}"
    );
    assert_eq!(
        status_b_failed["sameNameConflicts"][0]["revisions"][0]["revision"], revision_a,
        "失败同步后冲突修订仍应可见：{status_b_failed}"
    );
    s3.resume();

    sync_json(&iso_a, "A 第二次同步");
    let status_a = sync_status_json(&iso_a, "A library-sync-status");
    assert_eq!(
        status_a["sameNameConflictCount"], 1,
        "A 应看到与 B 的同名冲突：{status_a}"
    );
    assert_eq!(
        status_a["sameNameConflicts"][0]["deviceId"], device_b,
        "A 的冲突项应指向 B 的 deviceId：{status_a}"
    );
    assert_eq!(
        status_a["sameNameConflicts"][0]["revisions"][0]["revision"], revision_b,
        "A 的冲突项应包含 B 的修订：{status_a}"
    );
}
