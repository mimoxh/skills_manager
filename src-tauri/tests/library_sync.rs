//! 工单 26：新版同步只通过真实程序子进程验收；S3 服务只监听本机回环地址。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

#[path = "support/disk_names.rs"]
mod disk_names;

use local_s3::{LocalS3, Policy};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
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
    let output = confirm::write(|| configure(iso, endpoint, bucket, extra_args, extra_envs));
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
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], iso));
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
        let output = confirm::write(|| {
            run_with_env(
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
            )
        });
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
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], &iso_a));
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
    let r2 = add_skill(&iso_b, "pdf-tools-b", "pdf-reader", "1.3.0", "s2-r2");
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
            "pdf-reader".to_string(),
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

/// 另一台设备上传的修订含冒号文件名：Windows 只跳过这个修订并说明原因，远端原件不变。
#[test]
fn colon_revision_is_skipped_on_windows_without_touching_the_remote_copy() {
    altered_revision_is_skipped(&["notes/ab:c.txt"], "冒号");
}

/// 结尾的点、设备名和只差大小写的文件同理；后一类在其他平台取决于磁盘是否区分大小写。
#[test]
fn revisions_windows_would_alter_are_skipped_without_touching_the_remote_copy() {
    altered_revision_is_skipped(&["notes/tail."], "结尾");
    altered_revision_is_skipped(&["notes/NUL"], "设备");
    altered_revision_is_skipped(&["notes/A.md", "notes/a.md"], "大小写");
    altered_revision_is_skipped(&["Docs/a.md", "docs/b.md"], "大小写");
}

fn altered_revision_is_skipped(names: &[&str], why: &str) {
    use sha2::{Digest, Sha256};
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let bucket = s3.bucket_dir("nas-skills");
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }
    let good = add_skill(&iso_a, "good", "good", "1.0.0", "good");
    sync_json(&iso_a, "A library-sync");

    // 在 A 的清单里加一个含冒号文件名的修订（按名称排序后逐个计入指纹）。
    let mut files: Vec<(&str, &[u8])> = vec![("SKILL.md", b"---\nname: colon\nversion: \"1.0.0\"\n---\n")];
    files.extend(names.iter().map(|name| (*name, name.as_bytes())));
    files.sort();
    let mut hasher = Sha256::new();
    for (name, bytes) in &files {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(bytes);
        hasher.update(b"\0");
    }
    let colon = format!("sha256:{:x}", hasher.finalize());
    let object = revision_object_file(&bucket, &colon);
    write_zip_file(&object, &files);
    let devices = bucket.join("skills-manager-v2/devices");
    let device = fs::read_dir(&devices).unwrap().next().unwrap().unwrap().path();
    let mut manifest: Value = serde_json::from_slice(&fs::read(&device).unwrap()).unwrap();
    let mut entry = manifest["entries"][0].clone();
    entry["skill"] = "colon".into();
    entry["revision"] = colon.clone().into();
    manifest["entries"].as_array_mut().unwrap().insert(0, entry);
    fs::write(&device, manifest.to_string()).unwrap();
    let remote = (fs::read(&object).unwrap(), fs::read(&device).unwrap());

    let report = sync_json(&iso_b, "B library-sync");
    let has = |list: &str, revision: &str| {
        let items = report[list].as_array().unwrap();
        items.iter().find(|item| item["revision"] == revision).cloned()
    };
    assert!(has("downloaded", &good).is_some(), "其余修订应照常同步：{report}");
    let content = iso_b.join("data/library/revisions").join(&colon["sha256:".len()..]);
    if cfg!(windows) || (names.len() > 1 && disk_names::ignores_case(&iso_b)) {
        let skipped = has("skipped", &colon).unwrap_or_else(|| panic!("应跳过：{report}"));
        let reason = skipped["reason"].as_str().unwrap();
        assert!(names.iter().all(|name| reason.contains(name)) && reason.contains(why), "{reason}");
        assert!(!content.exists());
        let staging = iso_b.join("data/library/.staging");
        assert!(!staging.exists() || fs::read_dir(staging).unwrap().count() == 0);
    } else {
        assert!(has("downloaded", &colon).is_some(), "{report}");
        for name in names {
            assert_eq!(fs::read(content.join("content").join(name)).unwrap(), name.as_bytes());
        }
    }
    assert_eq!(remote, (fs::read(&object).unwrap(), fs::read(&device).unwrap()), "远端原件不得改变");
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

fn write_zip_file(path: &Path, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).unwrap();
    let mut writer = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    for (name, bytes) in entries {
        writer.start_file(name, options).unwrap();
        use std::io::Write as _;
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

fn git_output_for_fixture(args: &[&str], git_home: &Path) -> Output {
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

fn git_ok_for_fixture(args: &[&str], git_home: &Path) -> String {
    let output = git_output_for_fixture(args, git_home);
    assert!(
        output.status.success(),
        "git {:?} 应成功：{}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn file_url_for_fixture(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    if cfg!(windows) && !text.starts_with('/') {
        format!("file:///{text}")
    } else {
        format!("file://{text}")
    }
}

fn create_git_skill_repo(iso: &Path, marker: &str) -> String {
    let git_home = iso.join("githome");
    let repo = iso.join("inbox/repo");
    fs::create_dir_all(&repo).unwrap();
    let repo_arg = repo.to_string_lossy().to_string();
    git_ok_for_fixture(
        &["-c", "init.defaultBranch=main", "init", &repo_arg],
        &git_home,
    );
    let skill = repo.join("skills/git-skill");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("SKILL.md"),
        format!(
            "---\nname: git-skill\ndescription: Git skill\nversion: \"1.0.0\"\n---\n\nBody {marker}\n"
        ),
    )
    .unwrap();
    git_ok_for_fixture(&["-C", &repo_arg, "add", "."], &git_home);
    git_ok_for_fixture(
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
        &git_home,
    );
    file_url_for_fixture(&repo)
}

fn revision_origins<'a>(value: &'a Value, revision: &str) -> Option<&'a Value> {
    if value["revision"] == revision && value["origins"].is_array() {
        return Some(&value["origins"]);
    }
    if let Some(items) = value.as_array() {
        return items
            .iter()
            .find_map(|item| revision_origins(item, revision));
    }
    if let Some(object) = value.as_object() {
        return object
            .values()
            .find_map(|item| revision_origins(item, revision));
    }
    None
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

#[test]
fn synced_content_excludes_env_files_secrets_local_paths_and_harness_settings() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    let output = run(&["library-list", "--json"], &iso_a);
    json_stdout(&output, "A 首次 library-list 初始化");
    let output = run(&["library-list", "--json"], &iso_b);
    json_stdout(&output, "B 首次 library-list 初始化");
    configure_ok(
        &iso_a,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );
    configure_ok(
        &iso_b,
        &s3.endpoint,
        "nas-skills",
        &["--encrypt", "off"],
        &[],
    );

    let custom_mcp = iso_a.join("home/sm23-custom-mcp.json");
    fs::write(&custom_mcp, "{}\n").unwrap();
    let custom_skills = iso_a.join("home/sm23-custom-skills");
    let custom_mcp_arg = custom_mcp.to_string_lossy().to_string();
    let custom_skills_arg = custom_skills.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "add-agent",
                "custom",
                "--name",
                "sm23-harness-marker",
                "--path",
                &custom_skills_arg,
                "--mcp-config",
                &custom_mcp_arg,
                "--mcp-format",
                "generic",
            ],
            &iso_a,
        )
    });
    assert!(
        output.status.success(),
        "add-agent custom 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(
        iso_a.join("data/harness-tags.json"),
        br#"{"sm23-harness-tag-marker":["demo"]}"#,
    )
    .unwrap();
    let mcp_command = iso_a.join("home/bin/sm23-mcp-server");
    let mcp_config = serde_json::json!({
        "mcpServers": {
            "sm23-mcp-marker": {
                "command": mcp_command.to_string_lossy(),
                "env": {"GITHUB_TOKEN": "fake-mcp-secret-sm23-marker"}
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

    let m1 = format!("sm23-folder-marker-{}", uuid::Uuid::new_v4());
    let m2 = format!("sm23-zip-marker-{}", uuid::Uuid::new_v4());
    let m3 = format!("sm23-git-marker-{}", uuid::Uuid::new_v4());
    let r1 = add_skill(&iso_a, "folder-skill", "folder-skill", "1.0.0", &m1);

    let zip_path = iso_a.join("inbox/pack.zip");
    let zip_skill = format!(
        "---\nname: zip-skill\ndescription: Zip skill\nversion: \"1.0.0\"\n---\n\nBody {m2}\n"
    );
    write_zip_file(
        &zip_path,
        &[
            ("pack/zip-skill/SKILL.md", zip_skill.as_bytes()),
            (
                "pack/zip-skill/reference.md",
                format!("reference {m2}\n").as_bytes(),
            ),
        ],
    );
    let zip_arg = zip_path.to_string_lossy().to_string();
    let output = run(&["library-scan", &zip_arg, "--json"], &iso_a);
    json_stdout(&output, "ZIP library-scan");
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &zip_arg,
                "--select",
                "pack/zip-skill",
                "--json",
            ],
            &iso_a,
        )
    });
    let zip_import = json_stdout(&output, "ZIP library-import");
    let r2 = zip_import["imported"][0]["revision"]
        .as_str()
        .expect("ZIP 导入应返回 revision")
        .to_string();

    let repo_url = create_git_skill_repo(&iso_a, &m3);
    let tree_url = format!("{repo_url}/tree/main/skills");
    let gitconfig = iso_a.join("githome/.gitconfig");
    let gitconfig_arg = gitconfig.to_string_lossy().to_string();
    let git_envs = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", gitconfig_arg.as_str()),
        ("GIT_TERMINAL_PROMPT", "0"),
    ];
    let output = run_with_env(&["library-scan", &tree_url, "--json"], &iso_a, &git_envs);
    json_stdout(&output, "Git library-scan");
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-import",
                &tree_url,
                "--select",
                "git-skill",
                "--json",
            ],
            &iso_a,
            &git_envs,
        )
    });
    let git_import = json_stdout(&output, "Git library-import");
    let r3 = git_import["imported"][0]["revision"]
        .as_str()
        .expect("Git 导入应返回 revision")
        .to_string();

    let env_source = iso_a.join("inbox/env-skill");
    fs::create_dir_all(&env_source).unwrap();
    fs::write(
        env_source.join("SKILL.md"),
        "---\nname: env-skill\ndescription: Env skill\nversion: \"1.0.0\"\n---\n\nEnv body\n",
    )
    .unwrap();
    fs::write(env_source.join(".env"), "API_TOKEN=sm23-env-marker-value\n").unwrap();
    let env_arg = env_source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &env_arg, "--json"], &iso_a));
    let env_added = json_stdout(&output, "env-skill library-add");
    let r4 = env_added["revision"].as_str().unwrap().to_string();

    let key_source = iso_a.join("inbox/key-skill");
    fs::create_dir_all(&key_source).unwrap();
    fs::write(
        key_source.join("SKILL.md"),
        "---\nname: key-skill\ndescription: Key skill\nversion: \"1.0.0\"\n---\n\nKey body\n",
    )
    .unwrap();
    fs::write(
        key_source.join("key.txt"),
        "-----BEGIN OPENSSH PRIVATE KEY-----\nsm23-private-key-marker\n-----END OPENSSH PRIVATE KEY-----\n",
    )
    .unwrap();
    let key_arg = key_source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &key_arg, "--json"], &iso_a));
    let key_added = json_stdout(&output, "key-skill library-add");
    let r5 = key_added["revision"].as_str().unwrap().to_string();

    let report_a = sync_json(&iso_a, "A 敏感内容同步");
    for revision in [&r1, &r2, &r3] {
        assert!(
            report_a["uploaded"]
                .as_array()
                .expect("uploaded")
                .iter()
                .any(|item| { item["revision"] == *revision }),
            "普通修订 {revision} 应上传：{report_a}"
        );
    }
    assert!(
        report_a["excluded"]
            .as_array()
            .expect("excluded")
            .iter()
            .any(|item| { item["revision"] == r4 && item["reason"] == "envFile" }),
        "env-skill 应以 envFile 排除：{report_a}"
    );
    assert!(
        report_a["excluded"]
            .as_array()
            .expect("excluded")
            .iter()
            .any(|item| { item["revision"] == r5 && item["reason"] == "privateKey" }),
        "key-skill 应以 privateKey 排除：{report_a}"
    );

    let report_b = sync_json(&iso_b, "B 敏感内容同步");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    let output = run(&["library-list", "--json"], &iso_b);
    let list_b = json_stdout(&output, "B library-list");
    let names: Vec<&str> = list_b["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    for name in ["folder-skill", "zip-skill", "git-skill"] {
        assert!(names.contains(&name), "B 应看到 {name}：{list_b}");
    }
    for name in ["env-skill", "key-skill"] {
        assert!(!names.contains(&name), "B 不得看到 {name}：{list_b}");
    }

    for (skill, revision) in [
        ("folder-skill", &r1),
        ("zip-skill", &r2),
        ("git-skill", &r3),
    ] {
        let output = run(&["library-show", skill, "--json"], &iso_b);
        let show = json_stdout(&output, "B library-show");
        let origins = revision_origins(&show, revision)
            .unwrap_or_else(|| panic!("show 应包含 {revision}：{show}"));
        for origin in origins.as_array().expect("origins 应为数组") {
            assert!(
                origin.get("folder").is_none(),
                "origin 不得有 folder：{origin}"
            );
            assert!(
                origin.get("archive").is_none(),
                "origin 不得有 archive：{origin}"
            );
            if let Some(source) = origin.get("source").filter(|source| !source.is_null()) {
                assert!(
                    !source["sourceUrl"]
                        .as_str()
                        .unwrap_or_default()
                        .starts_with("file://"),
                    "origin 不得保留 file:// source：{origin}"
                );
            }
        }
    }

    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");
    let mut corpus = Vec::new();
    for path in files_under(&prefix_dir) {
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
    for marker in [&m1, &m2, &m3] {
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
    let iso_home = iso_a.join("home").to_string_lossy().to_string();
    for forbidden in [
        iso_text.as_str(),
        iso_canonical.as_str(),
        iso_home.as_str(),
        ".env",
        "sm23-env-marker-value",
        "sm23-private-key-marker",
        "fake-mcp-secret-sm23-marker",
        "sm23-mcp-server",
        "sm23-harness-tag-marker",
        "sm23-harness-marker",
        "file://",
        ACCESS_KEY,
        SECRET_KEY,
        "skillsPath",
        "adapterConfig",
        "pluginRoot",
        "manifestPath",
        "mcpConfigPath",
        "inMainList",
        "notDetected",
        "harnessTags",
        "localOnly",
        "linkedCategories",
    ] {
        assert_corpus_lacks(&corpus, forbidden);
    }
    let b_index = fs::read(iso_b.join("data/library/library.json")).unwrap();
    assert!(
        !b_index
            .windows(iso_text.len())
            .any(|window| window == iso_text.as_bytes()),
        "B 的 library.json 不得包含 A 的隔离路径"
    );
}

fn add_skill_with_files(
    iso: &Path,
    directory: &str,
    _skill: &str,
    files: &[(&str, &str)],
) -> String {
    let source = iso.join("inbox").join(directory);
    fs::create_dir_all(&source).unwrap();
    for (relative, content) in files {
        let path = source.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], iso));
    let added = json_stdout(&output, "library-add");
    added["revision"].as_str().expect("修订").to_string()
}

fn blocked_item<'a>(report: &'a Value, revision: &str) -> &'a Value {
    let items = if report["blocked"].is_array() {
        &report["blocked"]
    } else {
        &report["pendingReview"]
    };
    items
        .as_array()
        .expect("blocked/pendingReview 应为数组")
        .iter()
        .find(|item| item["revision"] == revision)
        .unwrap_or_else(|| panic!("blocked/pendingReview 应包含 {revision}：{report}"))
}

fn revision_object_file(bucket: &Path, revision: &str) -> PathBuf {
    let hex = revision.strip_prefix("sha256:").expect("修订前缀");
    bucket.join(format!("skills-manager-v2/revisions/{hex}.zip"))
}

#[test]
fn suspected_sensitive_revisions_are_held_back_until_excluded_or_confirmed() {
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
        let output = run(&["library-list", "--json"], iso);
        json_stdout(&output, "首次 library-list 初始化");
        configure_ok(iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);
    }

    let token = format!("ghp_{}", "abcdefghijklmnopqrstuvwxyz0123456789");
    let token_revision = add_skill_with_files(
        &iso_a,
        "token-skill",
        "token-skill",
        &[
            (
                "SKILL.md",
                "---\nname: token-skill\ndescription: Token skill\nversion: \"1.0.0\"\n---\n\nToken body\n",
            ),
            ("notes.md", &format!("token: {token}\n")),
        ],
    );
    let path_revision = add_skill_with_files(
        &iso_a,
        "path-skill",
        "path-skill",
        &[(
            "SKILL.md",
            "---\nname: path-skill\ndescription: Path skill\nversion: \"1.0.0\"\n---\n\nSee /Users/sm23fakeuser/projects/demo\n",
        )],
    );
    let clean_revision = add_skill(
        &iso_a,
        "clean-skill",
        "clean-skill",
        "1.0.0",
        "s6-clean-marker",
    );

    let output = run(&["library-sync", "--json"], &iso_a);
    let first = json_stdout(&output, "A 第一次敏感扫描同步");
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(
        !stdout.contains(&token) && !stderr.contains(&token),
        "完整令牌不得出现在输出中：stdout={stdout} stderr={stderr}"
    );
    assert_eq!(first["status"], "needsReview", "首次同步报告：{first}");
    let uploaded = first["uploaded"].as_array().expect("uploaded");
    assert!(
        uploaded
            .iter()
            .any(|item| item["revision"] == clean_revision),
        "clean-skill 应上传：{first}"
    );
    assert!(
        !uploaded.iter().any(|item| {
            item["revision"] == token_revision || item["revision"] == path_revision
        }),
        "疑似敏感修订不得上传：{first}"
    );

    let token_blocked = blocked_item(&first, &token_revision);
    let token_finding = token_blocked["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .find(|finding| finding["rule"] == "githubToken")
        .unwrap_or_else(|| panic!("应有 githubToken finding：{token_blocked}"));
    assert_eq!(token_finding["path"], "notes.md");
    assert!(
        token_finding["line"].as_u64().is_some(),
        "githubToken finding 应有行号：{token_finding}"
    );
    assert!(
        token_finding["reason"]
            .as_str()
            .is_some_and(|reason| !reason.is_empty()),
        "githubToken finding 应有中文 reason：{token_finding}"
    );
    let excerpt = token_finding["excerpt"].as_str().expect("excerpt");
    assert!(!excerpt.is_empty(), "excerpt 不应为空：{token_finding}");
    assert!(
        !excerpt.contains(&token),
        "excerpt 不得包含完整令牌：{token_finding}"
    );
    let path_blocked = blocked_item(&first, &path_revision);
    assert!(
        path_blocked["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|finding| finding["rule"] == "localUserPath"),
        "path-skill 应有 localUserPath finding：{path_blocked}"
    );

    let bucket = s3.bucket_dir("nas-skills");
    for revision in [&token_revision, &path_revision] {
        assert!(
            !revision_object_file(&bucket, revision).exists(),
            "被拦截修订不得有远端对象：{revision}"
        );
    }

    let output = run(&["library-sync-status", "--json"], &iso_a);
    let status = json_stdout(&output, "library-sync-status");
    assert_eq!(status["configured"], true);
    assert_eq!(status["hasAccessKeyId"], true);
    assert_eq!(status["hasSecretAccessKey"], true);
    let pending = status["pendingReview"].as_array().expect("pendingReview");
    assert_eq!(pending.len(), 2, "应有两个待审修订：{status}");
    assert_eq!(
        blocked_item(&status, &token_revision)["findings"],
        token_blocked["findings"],
        "status 中 token findings 应与同步报告一致"
    );
    assert!(
        blocked_item(&status, &path_revision)["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .any(|finding| finding["rule"] == "localUserPath"),
        "status 中 path findings 应与同步报告一致：{status}"
    );

    let token_hex = token_revision.strip_prefix("sha256:").unwrap();
    let token_prefix = &token_hex[..8];
    let output = confirm::write(|| {
        run(
            &["library-sync-decide", token_prefix, "--exclude", "--json"],
            &iso_a,
        )
    });
    let decision = json_stdout(&output, "token exclude decide");
    assert_eq!(decision["revision"], token_revision);
    assert_eq!(decision["decision"], "exclude");
    let output = confirm::write(|| {
        run(
            &[
                "library-sync-decide",
                &path_revision,
                "--not-sensitive",
                "--json",
            ],
            &iso_a,
        )
    });
    let decision = json_stdout(&output, "path not-sensitive decide");
    assert_eq!(decision["revision"], path_revision);
    assert_eq!(decision["decision"], "notSensitive");

    let second = sync_json(&iso_a, "A 第二次敏感扫描同步");
    assert_eq!(second["status"], "ok", "第二次同步报告：{second}");
    assert!(
        second["uploaded"]
            .as_array()
            .expect("uploaded")
            .iter()
            .any(|item| item["revision"] == path_revision),
        "确认非敏感后 path-skill 应上传：{second}"
    );
    assert!(
        second["excluded"]
            .as_array()
            .expect("excluded")
            .iter()
            .any(|item| item["revision"] == token_revision && item["reason"] == "userExcluded"),
        "token-skill 应以 userExcluded 排除：{second}"
    );

    let output = run(&["library-sync-status", "--json"], &iso_a);
    let status = json_stdout(&output, "第二次 library-sync-status");
    assert_eq!(
        status["pendingReview"].as_array().expect("pendingReview"),
        &Vec::<Value>::new(),
        "pendingReview 应为空：{status}"
    );
    let decisions = status["decisions"].as_array().expect("decisions");
    for (revision, decision) in [
        (&token_revision, "exclude"),
        (&path_revision, "notSensitive"),
    ] {
        assert!(
            decisions
                .iter()
                .any(|item| { item["revision"] == *revision && item["decision"] == decision }),
            "decisions 应包含 {decision} {revision}：{status}"
        );
    }
    assert!(
        status["excludedRevisions"]
            .as_array()
            .expect("excludedRevisions")
            .iter()
            .any(|item| item["revision"] == token_revision),
        "excludedRevisions 应包含 token-skill：{status}"
    );

    let report_b = sync_json(&iso_b, "B 敏感扫描同步");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");
    let output = run(&["library-list", "--json"], &iso_b);
    let list_b = json_stdout(&output, "B library-list");
    let names: Vec<&str> = list_b["skills"]
        .as_array()
        .expect("skills")
        .iter()
        .map(|skill| skill["name"].as_str().unwrap())
        .collect();
    assert!(
        names.contains(&"clean-skill"),
        "B 应看到 clean-skill：{list_b}"
    );
    assert!(
        names.contains(&"path-skill"),
        "B 应看到 path-skill：{list_b}"
    );
    assert!(
        !names.contains(&"token-skill"),
        "B 不得看到 token-skill：{list_b}"
    );

    let env_revision = add_skill_with_files(
        &iso_a,
        "decide-env-skill",
        "decide-env-skill",
        &[
            (
                "SKILL.md",
                "---\nname: decide-env-skill\ndescription: Env skill\nversion: \"1.0.0\"\n---\n\nBody\n",
            ),
            (".env", "API_TOKEN=sm23-decide-env-marker\n"),
        ],
    );
    let output = run(
        &[
            "library-sync-decide",
            &env_revision,
            "--not-sensitive",
            "--json",
        ],
        &iso_a,
    );
    assert_eq!(output.status.code(), Some(1), "硬排除不能确认非敏感");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("不能确认为非敏感"),
        "stderr 应说明不能确认：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = run(
        &["library-sync-decide", "deadbeef", "--exclude", "--json"],
        &iso_a,
    );
    assert_eq!(output.status.code(), Some(1), "未知前缀应失败");
}

fn connection_report(output: &Output, label: &str) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!("{label} stdout 应为 JSON：{error}\nstdout={stdout}\nstderr={stderr}")
    })
}

fn assert_connection_check(report: &Value, name: &str, status: &str, label: &str) -> String {
    let check = &report["checks"][name];
    assert_eq!(
        check["status"], status,
        "{label} checks.{name}.status 不符：{report}"
    );
    let message = check["message"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} checks.{name}.message 应为字符串：{report}"));
    assert!(
        !message.is_empty() && message.chars().any(|ch| !ch.is_ascii()),
        "{label} checks.{name}.message 应为非空中文：{report}"
    );
    message.to_string()
}

fn assert_no_test_secret(outputs: &[Output]) {
    for output in outputs {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for secret in [SECRET_KEY, "fake-secret-sm23-wrong-test"] {
            assert!(
                !stdout.contains(secret) && !stderr.contains(secret),
                "连接测试输出不得泄露 secret {secret}：stdout={stdout} stderr={stderr}"
            );
        }
    }
}

#[test]
fn connection_test_reports_address_credentials_and_bucket_problems_separately() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills", "locked-bucket", "readonly-bucket"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy {
            deny_all: vec!["locked-bucket".to_string()],
            read_only: vec!["readonly-bucket".to_string()],
        },
    );
    let iso = isolated_instance(temp.path(), "iso-a");
    let mut outputs = Vec::new();

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed_port = listener.local_addr().unwrap().port();
    drop(listener);
    let closed_endpoint = format!("http://127.0.0.1:{closed_port}");
    configure_ok(&iso, &closed_endpoint, "nas-skills", &[], &[]);
    let output = run(&["library-sync-test", "--json"], &iso);
    assert_eq!(output.status.code(), Some(1), "关闭端口应退出 1");
    let report = connection_report(&output, "关闭端口连接测试");
    assert_connection_check(&report, "address", "failed", "关闭端口");
    assert_connection_check(&report, "credentials", "skipped", "关闭端口");
    assert_connection_check(&report, "bucket", "skipped", "关闭端口");
    outputs.push(output);

    configure_ok(
        &iso,
        &s3.endpoint,
        "nas-skills",
        &[],
        &[("SM23_AK", "FAKEAKIDUNKNOWN")],
    );
    let output = run(&["library-sync-test", "--json"], &iso);
    assert_eq!(output.status.code(), Some(1), "未知访问密钥应退出 1");
    let report = connection_report(&output, "未知访问密钥连接测试");
    assert_connection_check(&report, "address", "ok", "未知访问密钥");
    let message = assert_connection_check(&report, "credentials", "failed", "未知访问密钥");
    assert!(
        [
            "InvalidAccessKeyId",
            "SignatureDoesNotMatch",
            "NotSignedUp",
            "InvalidClientTokenId",
            "AuthorizationHeaderMalformed",
            "InvalidToken",
            "ExpiredToken",
        ]
        .iter()
        .any(|code| message.contains(code)),
        "未知访问密钥 message 应提到 S3 Code：{message}"
    );
    assert_connection_check(&report, "bucket", "skipped", "未知访问密钥");
    outputs.push(output);

    configure_ok(
        &iso,
        &s3.endpoint,
        "nas-skills",
        &[],
        &[
            ("SM23_AK", ACCESS_KEY),
            ("SM23_SK", "fake-secret-sm23-wrong-test"),
        ],
    );
    let output = run(&["library-sync-test", "--json"], &iso);
    assert_eq!(output.status.code(), Some(1), "错误私有密钥应退出 1");
    let report = connection_report(&output, "错误私有密钥连接测试");
    assert_connection_check(&report, "address", "ok", "错误私有密钥");
    let message = assert_connection_check(&report, "credentials", "failed", "错误私有密钥");
    assert!(
        [
            "SignatureDoesNotMatch",
            "InvalidAccessKeyId",
            "AuthorizationHeaderMalformed",
        ]
        .iter()
        .any(|code| message.contains(code)),
        "错误私有密钥 message 应提到 S3 Code：{message}"
    );
    assert_connection_check(&report, "bucket", "skipped", "错误私有密钥");
    outputs.push(output);

    for (bucket, expected, label) in [
        ("missing-bucket", "不存在", "缺失桶"),
        ("locked-bucket", "无权访问", "拒绝访问桶"),
        ("readonly-bucket", "写入权限", "只读桶"),
    ] {
        configure_ok(&iso, &s3.endpoint, bucket, &[], &[]);
        let output = run(&["library-sync-test", "--json"], &iso);
        assert_eq!(output.status.code(), Some(1), "{label} 应退出 1");
        let report = connection_report(&output, label);
        assert_connection_check(&report, "address", "ok", label);
        assert_connection_check(&report, "credentials", "ok", label);
        let message = assert_connection_check(&report, "bucket", "failed", label);
        assert!(
            message.contains(expected),
            "{label} bucket message 应包含 {expected}：{message}"
        );
        assert!(
            files_under(&s3.bucket_dir(bucket).join("skills-manager-v2/.probe")).is_empty(),
            "{label} 探针不得留下对象"
        );
        outputs.push(output);
    }

    configure_ok(&iso, &s3.endpoint, "nas-skills", &[], &[]);
    let output = run(&["library-sync-test", "--json"], &iso);
    assert_eq!(output.status.code(), Some(0), "正常桶应退出 0");
    let report = connection_report(&output, "正常连接测试");
    assert_eq!(report["ok"], true, "正常连接测试报告：{report}");
    assert_connection_check(&report, "address", "ok", "正常连接");
    assert_connection_check(&report, "credentials", "ok", "正常连接");
    assert_connection_check(&report, "bucket", "ok", "正常连接");
    assert!(
        files_under(&s3.bucket_dir("nas-skills").join("skills-manager-v2/.probe")).is_empty(),
        "成功探针不得留下对象"
    );
    outputs.push(output);

    let iso_no_credentials = isolated_instance(temp.path(), "iso-no-credentials");
    let output = confirm::write(|| {
        run(
            &[
                "library-sync-config",
                "--endpoint",
                &s3.endpoint,
                "--bucket",
                "nas-skills",
                "--encrypt",
                "off",
                "--json",
            ],
            &iso_no_credentials,
        )
    });
    json_stdout(&output, "无凭据实例 library-sync-config");
    let before_requests = s3.requests().len();
    let output = run(&["library-sync-test", "--json"], &iso_no_credentials);
    assert_eq!(output.status.code(), Some(1), "缺少凭据应退出 1");
    let report = connection_report(&output, "缺少凭据连接测试");
    assert_connection_check(&report, "address", "skipped", "缺少凭据");
    let message = assert_connection_check(&report, "credentials", "failed", "缺少凭据");
    assert!(
        message.contains("未保存"),
        "缺少凭据 message 应包含 未保存：{message}"
    );
    assert_connection_check(&report, "bucket", "skipped", "缺少凭据");
    assert_eq!(
        s3.requests().len(),
        before_requests,
        "缺少凭据时不得向服务器发请求"
    );
    outputs.push(output);

    assert_no_test_secret(&outputs);
    for request in s3.requests() {
        if let Some(key) = &request.key {
            assert!(key.starts_with(PREFIX), "对象请求越出新版前缀：{request:?}");
        } else {
            let prefix = query_param(&request.query, "prefix").unwrap_or_default();
            assert!(
                prefix.starts_with(PREFIX),
                "列表请求 prefix 越出新版前缀：{request:?}"
            );
        }
    }
}

fn assert_files_do_not_contain(root: &Path, secrets: &[&str], label: &str) {
    for path in files_under(root) {
        let bytes = fs::read(&path).unwrap();
        for secret in secrets {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "{label} 文件 {} 不得包含机密 {secret}",
                path.display()
            );
        }
    }
}

#[test]
fn credentials_and_password_live_only_in_the_secret_store() {
    const LEAK_AK: &str = "FAKEAKIDSM23LEAKCHECK";
    const LEAK_SK: &str = "fake-secret-sm23-leak-check-value";
    const WRONG_SK: &str = "fake-secret-sm23-leak-check-wrong";
    const LEAK_PASSWORD: &str = "fake-pass-sm23-leak-check";

    let temp = tempfile::tempdir().unwrap();
    let s3_root = temp.path().join("s3");
    let s3 = LocalS3::start(
        &s3_root,
        &["nas-skills"],
        &[(LEAK_AK, LEAK_SK)],
        Policy::default(),
    );
    let iso = isolated_instance(temp.path(), "iso-a");
    let mut outputs = Vec::new();

    let output = confirm::write(|| {
        configure(
            &iso,
            &s3.endpoint,
            "nas-skills",
            &["--encrypt", "on", "--password-env", "SM23_PW"],
            &[
                ("SM23_AK", LEAK_AK),
                ("SM23_SK", LEAK_SK),
                ("SM23_PW", LEAK_PASSWORD),
            ],
        )
    });
    json_stdout(&output, "泄露检查 library-sync-config");
    outputs.push(output);

    let output = run(&["library-sync-test", "--json"], &iso);
    let report = json_stdout(&output, "泄露检查 library-sync-test");
    assert_eq!(report["ok"], true, "连接测试应成功：{report}");
    outputs.push(output);

    add_skill(
        &iso,
        "leak-check-skill",
        "leak-check-skill",
        "1.0.0",
        "s8-leak-check",
    );
    let output = run(&["library-sync", "--json"], &iso);
    let synced = json_stdout(&output, "泄露检查首次同步");
    assert_eq!(synced["status"], "ok", "首次同步应成功：{synced}");
    outputs.push(output);

    let output = run(&["library-sync-status", "--json"], &iso);
    let status_before = json_stdout(&output, "泄露检查首次状态");
    outputs.push(output);

    let output = confirm::write(|| {
        configure(
            &iso,
            &s3.endpoint,
            "nas-skills",
            &["--encrypt", "on"],
            &[("SM23_AK", LEAK_AK), ("SM23_SK", WRONG_SK)],
        )
    });
    json_stdout(&output, "泄露检查重配错误私有密钥");
    outputs.push(output);

    let output = run(&["library-sync", "--json"], &iso);
    assert_eq!(
        output.status.code(),
        Some(1),
        "错误私有密钥同步应退出 1：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    outputs.push(output);

    let output = run(&["library-sync-status", "--json"], &iso);
    let status_after = json_stdout(&output, "泄露检查错误后状态");
    assert!(
        status_after["lastError"]
            .as_str()
            .is_some_and(|error| !error.is_empty()),
        "错误后状态应有 lastError：{status_after}"
    );
    outputs.push(output);

    let secrets = [LEAK_AK, LEAK_SK, WRONG_SK, LEAK_PASSWORD];
    for output in &outputs {
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        for secret in secrets {
            assert!(
                !stdout.contains(secret) && !stderr.contains(secret),
                "stdout/stderr 不得泄露 {secret}：stdout={stdout} stderr={stderr}"
            );
        }
    }

    assert_files_do_not_contain(&s3_root, &secrets, "S3 根目录");
    let secret_store_dir = iso.join("secrets");
    for path in files_under(&iso) {
        if path.starts_with(&secret_store_dir) {
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        for secret in secrets {
            assert!(
                !bytes
                    .windows(secret.len())
                    .any(|window| window == secret.as_bytes()),
                "隔离根目录非机密存储文件 {} 不得包含机密 {secret}",
                path.display()
            );
        }
    }

    let secrets_json: Value = serde_json::from_slice(
        &fs::read(iso.join("secrets/secrets.json")).expect("secrets.json 应存在"),
    )
    .expect("secrets.json 应为 JSON");
    assert_eq!(secrets_json["library-sync:access-key-id"], LEAK_AK);
    assert_eq!(secrets_json["library-sync:secret-access-key"], WRONG_SK);
    assert_eq!(secrets_json["library-sync:password"], LEAK_PASSWORD);

    let state: Value = serde_json::from_slice(
        &fs::read(iso.join("data/library-sync.json")).expect("library-sync.json 应存在"),
    )
    .expect("library-sync.json 应为 JSON");
    assert_eq!(
        state["encrypt"], true,
        "状态文件应记录 encrypt:true：{state}"
    );
    for field in ["hasAccessKeyId", "hasSecretAccessKey", "hasPassword"] {
        assert_eq!(
            status_after[field], true,
            "状态应显示 {field}: true：{status_after}"
        );
    }
    assert_eq!(status_before["hasPassword"], true, "首次状态应显示已有口令");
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

fn mcp_tools_and_sync_status(iso: &Path) -> (Vec<Value>, Value) {
    let mut child = Command::new(BIN)
        .arg("mcp")
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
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
        serde_json::json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sm23-library-sync-test","version":"0"}}}),
    );
    let tools_response = mcp_roundtrip(
        &mut stdin,
        &mut stdout,
        serde_json::json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
    );
    let tools = tools_response["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list 缺少 tools：{tools_response}"))
        .clone();
    let call_response = mcp_roundtrip(
        &mut stdin,
        &mut stdout,
        serde_json::json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_library_sync_status","arguments":{}}}),
    );
    let result = if call_response["result"].is_null() {
        serde_json::json!({"isError": true, "content": [{"type":"text","text":call_response["error"]["message"].as_str().unwrap_or("")}]})
    } else {
        call_response["result"].clone()
    };
    drop(stdin);
    let status = child.wait().expect("等待 MCP 退出失败");
    assert!(status.success(), "MCP 进程退出状态失败：{status}");
    (tools, result)
}

#[test]
fn mcp_exposes_read_only_sync_status_matching_cli() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso = isolated_instance(temp.path(), "iso-a");
    configure_ok(&iso, &s3.endpoint, "nas-skills", &["--encrypt", "off"], &[]);

    let token = format!("ghp_{}", "a".repeat(36));
    let source = iso.join("inbox/token-skill");
    fs::create_dir_all(&source).unwrap();
    fs::write(
        source.join("SKILL.md"),
        "---\nname: token-skill\ndescription: token skill\nversion: \"1.0.0\"\n---\n\nBody\n",
    )
    .unwrap();
    fs::write(source.join("notes.md"), format!("token: {token}\n")).unwrap();
    let source_arg = source.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &source_arg, "--json"], &iso));
    json_stdout(&output, "token skill library-add");
    add_skill(&iso, "clean-skill", "clean-skill", "1.0.0", "s9-clean");

    let report = sync_json(&iso, "首次同步");
    assert_eq!(report["status"], "needsReview", "应有待审修订：{report}");
    assert_eq!(
        report["uploaded"]
            .as_array()
            .expect("uploaded 应为数组")
            .len(),
        1,
        "clean-skill 应已同步：{report}"
    );

    let (tools, result) = mcp_tools_and_sync_status(&iso);
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        names.contains(&"get_library_sync_status"),
        "tools/list 应包含 get_library_sync_status：{names:?}"
    );
    let sync_tool_names: Vec<&&str> = names
        .iter()
        .filter(|name| name.contains("library_sync"))
        .collect();
    assert_eq!(
        sync_tool_names,
        vec![
            &"get_library_sync_status",
            &"list_library_sync_conflicts",
            &"get_library_sync_conflict"
        ],
        "MCP 不得暴露其他 library_sync 工具：{names:?}"
    );
    assert_ne!(result["isError"], true, "MCP 状态工具不应报错：{result}");
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("MCP 状态结果缺少文本：{result}"));
    let mcp_json: Value = serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("MCP 状态文本不是 JSON：{error}\n{text}"));

    let output = run(&["library-sync-status", "--json"], &iso);
    let cli_json = json_stdout(&output, "MCP 对照 library-sync-status");
    assert_eq!(
        mcp_json, cli_json,
        "MCP 状态 JSON 必须与紧随其后的 CLI JSON 完全一致"
    );
    assert!(
        cli_json["pendingReview"]
            .as_array()
            .expect("pendingReview 应为数组")
            .iter()
            .any(|item| item["skill"] == "token-skill"),
        "状态应包含待审 token-skill：{cli_json}"
    );
}
