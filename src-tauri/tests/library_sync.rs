//! 工单 26：新版同步只通过真实程序子进程验收；S3 服务只监听本机回环地址。

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDSM23TEST";
const SECRET_KEY: &str = "fake-secret-sm23-do-not-use";
const PREFIX: &str = "skills-manager-v2/";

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

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("SM23_AK")
        .env_remove("SM23_SK")
        .env_remove("SM23_PW");
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("启动程序失败")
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
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

fn placement_matches(
    item: &Value,
    skill: &str,
    variant: &str,
    version: &str,
    revision: &str,
) -> bool {
    item["skill"] == skill
        && item["variant"] == variant
        && item["version"] == version
        && item["revision"] == revision
}

fn revision_entry<'a>(skill_entry: &'a Value, revision: &str) -> &'a Value {
    let variant = skill_entry["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("应有 general 变体");
    let version = variant["versions"]
        .as_array()
        .expect("versions 应为数组")
        .iter()
        .find(|version| version["version"] == "1.2.0")
        .expect("应有 1.2.0 版本");
    version["revisions"]
        .as_array()
        .expect("revisions 应为数组")
        .iter()
        .find(|entry| entry["revision"] == revision)
        .expect("应有目标修订")
}

fn file_facts(show: &Value, revision: &str) -> Vec<Value> {
    let mut files: Vec<Value> = revision_entry(show, revision)["files"]
        .as_array()
        .expect("show 的修订应包含 files")
        .iter()
        .map(|file| {
            serde_json::json!({
                "path": file["path"],
                "sha256": file["sha256"],
                "size": file["size"],
            })
        })
        .collect();
    files.sort_by(|a, b| a["path"].as_str().unwrap().cmp(b["path"].as_str().unwrap()));
    files
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = &input[index + 1..index + 3];
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn query_param<'a>(query: &'a str, wanted: &str) -> Option<String> {
    query.split('&').find_map(|part| {
        let (key, value) = part.split_once('=')?;
        (percent_decode(key) == wanted).then(|| percent_decode(value))
    })
}

fn configure(
    iso: &Path,
    endpoint: &str,
    bucket: &str,
    extra_args: &[&str],
    extra_envs: &[(&str, &str)],
) -> Output {
    let mut args = vec![
        "library-sync-config",
        "--endpoint",
        endpoint,
        "--bucket",
        bucket,
        "--access-key-id-env",
        "SM23_AK",
        "--secret-access-key-env",
        "SM23_SK",
    ];
    args.extend_from_slice(extra_args);
    args.push("--json");
    let mut envs = vec![("SM23_AK", ACCESS_KEY), ("SM23_SK", SECRET_KEY)];
    envs.extend_from_slice(extra_envs);
    run_with_env(&args, iso, &envs)
}

fn configure_ok(
    iso: &Path,
    endpoint: &str,
    bucket: &str,
    extra_args: &[&str],
    extra_envs: &[(&str, &str)],
) {
    let output = configure(iso, endpoint, bucket, extra_args, extra_envs);
    json_stdout(&output, "library-sync-config");
}

fn add_skill(iso: &Path, directory: &str, skill: &str, version: &str, marker: &str) -> String {
    let source = iso.join("inbox").join(directory);
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("SKILL.md"),
        format!(
            "---\nname: {skill}\ndescription: {skill} description\nversion: \"{version}\"\n---\n\nBody {marker}\n"
        ),
    )
    .unwrap();
    fs::write(source.join("reference.md"), format!("reference {marker}\n")).unwrap();
    let source_arg = source.to_string_lossy().to_string();
    let output = run(&["library-add", &source_arg, "--json"], iso);
    let added = json_stdout(&output, "library-add");
    added["revision"]
        .as_str()
        .expect("修订应为字符串")
        .to_string()
}

fn sync_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync", "--json"], iso);
    json_stdout(&output, label)
}

fn placement_set(list: &Value) -> BTreeSet<(String, String, String, String)> {
    let mut out = BTreeSet::new();
    for skill in list["skills"].as_array().expect("skills 应为数组") {
        for variant in skill["variants"].as_array().expect("variants 应为数组") {
            for version in variant["versions"].as_array().expect("versions 应为数组") {
                for revision in version["revisions"].as_array().expect("revisions 应为数组") {
                    assert_eq!(revision["integrity"], "ok", "修订完整性应为 ok：{list}");
                    assert_eq!(revision["distributable"], true, "修订应可分发：{list}");
                    out.insert((
                        skill["name"].as_str().unwrap().to_string(),
                        variant["name"].as_str().unwrap().to_string(),
                        version["version"].as_str().unwrap().to_string(),
                        revision["revision"].as_str().unwrap().to_string(),
                    ));
                }
            }
        }
    }
    out
}

#[test]
fn revision_added_on_one_instance_reaches_the_other_and_legacy_objects_stay_untouched() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let bucket = s3.bucket_dir("nas-skills");
    fs::create_dir_all(bucket.join("blobs")).unwrap();
    fs::create_dir_all(bucket.join("devices")).unwrap();
    fs::create_dir_all(bucket.join("notes")).unwrap();
    fs::write(bucket.join("blobs/legacy-blob.bin"), b"legacy blob").unwrap();
    fs::write(
        bucket.join("devices/legacy-device.json"),
        br#"{"formatVersion":0}"#,
    )
    .unwrap();
    fs::write(bucket.join("_format.json"), br#"{"legacy":true}"#).unwrap();
    fs::write(bucket.join("notes/readme.txt"), b"unrelated\n").unwrap();

    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    let endpoint = s3.endpoint.clone();
    for iso in [&iso_a, &iso_b] {
        let output = run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                &endpoint,
                "--bucket",
                "nas-skills",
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
        );
        json_stdout(&output, "library-sync-config");
    }

    let source = iso_a.join("inbox/pdf-tools");
    fs::create_dir_all(&source).unwrap();
    let marker = format!("sm23-unique-marker-{}", uuid::Uuid::new_v4());
    fs::write(
        source.join("SKILL.md"),
        format!(
            "---\nname: pdf-tools\ndescription: PDF tools\nversion: \"1.2.0\"\n---\n\nBody {marker}\n"
        ),
    )
    .unwrap();
    fs::write(source.join("reference.md"), format!("reference {marker}\n")).unwrap();
    let source_arg = source.to_string_lossy().to_string();
    let output = run(&["library-add", &source_arg, "--json"], &iso_a);
    let added = json_stdout(&output, "A library-add");
    let revision = added["revision"]
        .as_str()
        .expect("修订应为字符串")
        .to_string();
    assert!(revision.starts_with("sha256:"));

    let before = full_snapshot(&bucket, &["skills-manager-v2"]);

    let output = run(&["library-sync", "--json"], &iso_a);
    let report_a = json_stdout(&output, "A library-sync");
    assert_eq!(report_a["status"], "ok", "A 同步报告：{report_a}");
    assert!(
        report_a["uploaded"]
            .as_array()
            .expect("uploaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "pdf-tools", "general", "1.2.0", &revision)),
        "A uploaded 应包含修订 {revision}：{report_a}"
    );

    let output = run(&["library-sync", "--json"], &iso_b);
    let report_b = json_stdout(&output, "B library-sync");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "pdf-tools", "general", "1.2.0", &revision)),
        "B downloaded 应包含修订 {revision}：{report_b}"
    );

    let output = run(&["library-list", "--json"], &iso_b);
    let list_b = json_stdout(&output, "B library-list");
    let skill_b = list_b["skills"]
        .as_array()
        .expect("skills 应为数组")
        .iter()
        .find(|skill| skill["name"] == "pdf-tools")
        .expect("B 应看到 pdf-tools");
    let listed_revision = revision_entry(skill_b, &revision);
    assert_eq!(listed_revision["integrity"], "ok");
    assert_eq!(listed_revision["distributable"], true);

    let output = run(&["library-show", "pdf-tools", "--json"], &iso_a);
    let show_a = json_stdout(&output, "A library-show");
    let output = run(&["library-show", "pdf-tools", "--json"], &iso_b);
    let show_b = json_stdout(&output, "B library-show");
    assert_eq!(
        file_facts(&show_b, &revision),
        file_facts(&show_a, &revision),
        "B 的修订文件清单应与 A 完全一致"
    );

    assert_eq!(
        before,
        full_snapshot(&bucket, &["skills-manager-v2"]),
        "skills-manager-v2/ 之外的桶内容必须逐字节不变"
    );

    let requests = s3.requests();
    assert!(!requests.is_empty(), "应记录到 S3 请求");
    for request in &requests {
        if let Some(key) = &request.key {
            assert!(key.starts_with(PREFIX), "对象请求越出新版前缀：{request:?}");
        } else {
            let prefix = query_param(&request.query, "prefix")
                .unwrap_or_else(|| panic!("ListObjectsV2 请求缺少 prefix：{request:?}"));
            assert!(
                prefix.starts_with(PREFIX),
                "列表请求越出新版前缀：{request:?}，解码 prefix={prefix}"
            );
        }
    }
    assert!(
        requests.iter().any(|request| {
            request.op == "PutObject"
                && request
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("skills-manager-v2/revisions/"))
        }),
        "应至少 PUT 一个新版修订对象：{requests:?}"
    );
    assert!(
        requests.iter().any(|request| {
            request.op == "PutObject"
                && request
                    .key
                    .as_deref()
                    .is_some_and(|key| key.starts_with("skills-manager-v2/devices/"))
        }),
        "应至少 PUT 一个新版设备清单：{requests:?}"
    );
}

#[test]
fn both_instances_converge_to_the_union_of_revisions() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let r1 = add_skill(&iso_a, "pdf-tools-a", "pdf-tools", "1.2.0", "s2-r1");
    let r2 = add_skill(&iso_b, "pdf-tools-b", "pdf-tools", "1.3.0", "s2-r2");
    let r3 = add_skill(&iso_b, "note-taker-b", "note-taker", "1.0.0", "s2-r3");
    assert_ne!(r1, r2);

    let report_a1 = sync_json(&iso_a, "A 第一次同步");
    assert_eq!(report_a1["status"], "ok");
    let report_b = sync_json(&iso_b, "B 同步");
    assert_eq!(report_b["status"], "ok");
    let report_a2 = sync_json(&iso_a, "A 第二次同步");
    assert_eq!(report_a2["status"], "ok");

    let output = run(&["library-list", "--json"], &iso_a);
    let list_a = json_stdout(&output, "A library-list");
    let output = run(&["library-list", "--json"], &iso_b);
    let list_b = json_stdout(&output, "B library-list");
    let expected = BTreeSet::from([
        (
            "pdf-tools".to_string(),
            "general".to_string(),
            "1.2.0".to_string(),
            r1.clone(),
        ),
        (
            "pdf-tools".to_string(),
            "general".to_string(),
            "1.3.0".to_string(),
            r2.clone(),
        ),
        (
            "note-taker".to_string(),
            "general".to_string(),
            "1.0.0".to_string(),
            r3.clone(),
        ),
    ]);
    assert_eq!(placement_set(&list_a), expected, "A 应为两边修订并集");
    assert_eq!(
        placement_set(&list_a),
        placement_set(&list_b),
        "A/B 的 (skill, variant, version, revision) 集合应一致"
    );

    let final_b = sync_json(&iso_b, "B 最终同步");
    assert_eq!(final_b["status"], "ok", "最终同步报告：{final_b}");
    assert_eq!(
        final_b["uploaded"].as_array().expect("uploaded 应为数组"),
        &Vec::<Value>::new(),
        "最终同步不应再上传：{final_b}"
    );
    assert_eq!(
        final_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组"),
        &Vec::<Value>::new(),
        "最终同步不应再下载：{final_b}"
    );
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

#[test]
fn encrypted_bucket_hides_plaintext_and_same_password_decrypts() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(
            iso,
            &s3.endpoint,
            "nas-skills",
            &["--encrypt", "on", "--password-env", "SM23_PW"],
            &[("SM23_PW", "fake-pass-sm23-same")],
        );
    }

    let marker = format!("sm23-encrypted-marker-{}", uuid::Uuid::new_v4());
    let revision = add_skill(&iso_a, "pdf-tools-a", "pdf-tools", "1.2.0", &marker);
    let report_a = sync_json(&iso_a, "A 加密同步");
    assert_eq!(report_a["status"], "ok", "A 同步报告：{report_a}");
    assert_eq!(report_a["encrypted"], true, "A 同步报告：{report_a}");
    let report_b = sync_json(&iso_b, "B 加密同步");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "pdf-tools", "general", "1.2.0", &revision)),
        "B 应下载加密修订：{report_b}"
    );

    let output = run(&["library-show", "pdf-tools", "--json"], &iso_a);
    let show_a = json_stdout(&output, "A library-show");
    let output = run(&["library-show", "pdf-tools", "--json"], &iso_b);
    let show_b = json_stdout(&output, "B library-show");
    assert_eq!(
        file_facts(&show_b, &revision),
        file_facts(&show_a, &revision),
        "B 解密后的修订文件清单应与 A 一致"
    );

    let revision_hex = revision.strip_prefix("sha256:").expect("修订前缀");
    let forbidden = [
        marker.as_str(),
        "pdf-tools",
        "SKILL.md",
        "reference.md",
        revision_hex,
        "sha256:",
    ];
    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");
    let files = files_under(&prefix_dir);
    assert!(!files.is_empty(), "加密同步应写入远端对象");
    for path in &files {
        let relative = path.strip_prefix(&prefix_dir).unwrap().to_string_lossy();
        let bytes = fs::read(path).unwrap();
        if relative == "format.json" {
            continue;
        }
        for needle in forbidden {
            assert!(
                !bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes()),
                "{relative} 不得包含明文 {needle}"
            );
        }
        assert!(
            !bytes.starts_with(b"PK\x03\x04"),
            "{relative} 不得是明文 zip"
        );
        if relative.starts_with("devices/") {
            assert!(
                serde_json::from_slice::<Value>(&bytes).is_err(),
                "设备清单 {relative} 不得是可解析 JSON"
            );
        }
        if relative.starts_with("revisions/") {
            assert!(
                !relative.contains(revision_hex),
                "加密修订对象名不得包含修订 hex：{relative}"
            );
        }
    }

    let format_path = prefix_dir.join("format.json");
    let format_bytes = fs::read(&format_path).expect("format.json 应存在");
    let format: Value = serde_json::from_slice(&format_bytes).expect("format.json 应为 JSON");
    assert_eq!(format["formatVersion"], 1);
    assert_eq!(format["encryption"]["cipher"], "chacha20poly1305");
    assert_eq!(format["encryption"]["kdf"], "argon2id");
    assert!(
        format["encryption"]["salt"]
            .as_str()
            .is_some_and(|salt| !salt.is_empty()),
        "format.json 应有 salt：{format}"
    );
    assert!(
        format["encryption"]["check"]
            .as_str()
            .is_some_and(|check| !check.is_empty()),
        "format.json 应有 check：{format}"
    );
    for needle in forbidden {
        assert!(
            !format_bytes
                .windows(needle.len())
                .any(|window| window == needle.as_bytes()),
            "format.json 不得包含明文 {needle}"
        );
    }
}

fn assert_failed_sync_zero_writes(
    iso: &Path,
    s3_root: &Path,
    s3: &LocalS3,
    expected_stderr: &str,
    leaked_passwords: &[&str],
    label: &str,
) {
    let remote_before = full_snapshot(s3_root, &[]);
    let library_before = full_snapshot(&iso.join("data/library"), &[]);
    let request_count = s3.requests().len();
    let output = run(&["library-sync", "--json"], iso);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{label} 应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(expected_stderr),
        "{label} stderr 应包含 {expected_stderr}：{stderr}"
    );
    for password in leaked_passwords {
        assert!(
            !stdout.contains(password) && !stderr.contains(password),
            "{label} 输出不得泄露口令 {password}：stdout={stdout} stderr={stderr}"
        );
    }
    assert_eq!(
        remote_before,
        full_snapshot(s3_root, &[]),
        "{label} 整个 S3 根目录必须逐字节不变"
    );
    let requests = s3.requests();
    assert!(
        !requests[request_count..]
            .iter()
            .any(|request| matches!(request.op.as_str(), "PutObject" | "DeleteObject")),
        "{label} 不得产生写请求：{:?}",
        &requests[request_count..]
    );
    assert_eq!(
        library_before,
        full_snapshot(&iso.join("data/library"), &[]),
        "{label} 本机 data/library 必须逐字节不变"
    );
}

#[test]
fn wrong_password_or_encryption_mismatch_never_touches_remote() {
    let temp = tempfile::tempdir().unwrap();
    let s3_root = temp.path().join("s3");
    let s3 = LocalS3::start(
        &s3_root,
        &["nas-skills", "plain-bucket"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(
            iso,
            &s3.endpoint,
            "nas-skills",
            &["--encrypt", "on", "--password-env", "SM23_PW"],
            &[("SM23_PW", "fake-pass-sm23-p1")],
        );
    }
    let revision = add_skill(&iso_a, "encrypted-a", "pdf-tools", "1.2.0", "s4-encrypted");
    assert_eq!(sync_json(&iso_a, "A 加密同步")["status"], "ok");

    let iso_c = isolated_instance(temp.path(), "iso-c");
    configure_ok(
        &iso_c,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "on", "--password-env", "SM23_PW"],
        &[("SM23_PW", "fake-pass-sm23-other")],
    );
    add_skill(
        &iso_c,
        "wrong-password-c",
        "wrong-password-skill",
        "1.0.0",
        "s4-c",
    );
    assert_failed_sync_zero_writes(
        &iso_c,
        &s3_root,
        &s3,
        "口令不一致",
        &["fake-pass-sm23-p1", "fake-pass-sm23-other"],
        "错误口令",
    );

    let iso_d = isolated_instance(temp.path(), "iso-d");
    configure_ok(
        &iso_d,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );
    add_skill(&iso_d, "plaintext-d", "plaintext-skill", "1.0.0", "s4-d");
    assert_failed_sync_zero_writes(&iso_d, &s3_root, &s3, "已加密", &[], "明文客户端访问加密桶");

    let iso_e = isolated_instance(temp.path(), "iso-e");
    configure_ok(
        &iso_e,
        &s3.endpoint,
        "plain-bucket",
        &["--encrypt", "off"],
        &[],
    );
    add_skill(&iso_e, "plain-e", "plain-skill", "1.0.0", "s4-e");
    assert_eq!(sync_json(&iso_e, "E 明文同步")["status"], "ok");

    let iso_f = isolated_instance(temp.path(), "iso-f");
    configure_ok(
        &iso_f,
        &s3.endpoint,
        "plain-bucket",
        &["--encrypt", "on", "--password-env", "SM23_PW"],
        &[("SM23_PW", "fake-pass-sm23-p1")],
    );
    add_skill(&iso_f, "encrypted-f", "encrypted-skill", "1.0.0", "s4-f");
    assert_failed_sync_zero_writes(
        &iso_f,
        &s3_root,
        &s3,
        "未加密",
        &["fake-pass-sm23-p1"],
        "加密客户端访问明文桶",
    );

    let report_b = sync_json(&iso_b, "B 正确口令同步");
    assert_eq!(report_b["status"], "ok", "正控 B 应同步成功：{report_b}");
    assert!(
        report_b["downloaded"]
            .as_array()
            .expect("downloaded 应为数组")
            .iter()
            .any(|item| placement_matches(item, "pdf-tools", "general", "1.2.0", &revision)),
        "正控 B 应看到 A 的修订：{report_b}"
    );
}
