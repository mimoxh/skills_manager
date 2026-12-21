//! #29 双端冲突处理验收：两端离线各改同一项后都保留双方、只暂停该项、两端都列出冲突。
//!
//! 只通过真实程序子进程与进程内回环 S3（127.0.0.1）验收；子进程 PATH 不含任何真实 Harness CLI，凭据均为假值。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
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

fn show_json(iso: &Path, skill: &str, label: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, label)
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

fn revision_hex(revision: &str) -> &str {
    revision.strip_prefix("sha256:").expect("sha256 修订指纹")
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

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("应有变体 {name}：{show}"))
}

fn recommend(iso: &Path, skill: &str, variant_name: &str, revision: &str) -> Value {
    let prefix = &revision_hex(revision)[..12];
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                skill,
                "--variant",
                variant_name,
                "--revision",
                prefix,
                "--json",
            ],
            iso,
        )
    });
    let outcome = json_stdout(&output, "library-recommend");
    assert_eq!(outcome["recommended"]["mode"], "manual", "{outcome}");
    outcome
}

fn add_category_locked(iso: &Path, skill: &str, category: &str) {
    let output = confirm::write(|| run(&["library-category-add", category, "--json"], iso));
    json_stdout(&output, "library-category-add");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                skill,
                "--category",
                category,
                "--json",
            ],
            iso,
        )
    });
    let set = json_stdout(&output, "library-category-set");
    assert_eq!(set["locked"], true, "手动设置分类即锁定：{set}");
}

fn sync_status(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-status", "--json"], iso);
    json_stdout(&output, label)
}

/// TDD 入口（#29）：两端离线各改同一推荐版本，恢复后双方都保留各自的改选，
/// 只有该项暂停同步，其他条目照常同步，且两端都在状态中列出同一冲突。
#[test]
fn offline_concurrent_recommendation_edits_keep_both_and_pause_only_that_item() {
    let temp = tempfile::tempdir().unwrap();
    let (mut s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm26-rec";
    let other = "sm26-other";
    add_skill(&iso_a, "sm26-rec-r1", skill, "1.0.0", &token("sm26-rec-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-rec-r2",
        skill,
        "1.1.0",
        &token("sm26-rec-r2"),
        Some(skill),
    );
    add_skill(
        &iso_a,
        "sm26-other-r1",
        other,
        "1.0.0",
        &token("sm26-other-r1"),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    s3.stop();
    recommend(&iso_a, skill, "general", &r2);
    let r3 = add_skill_with_override(
        &iso_b,
        "sm26-rec-r3",
        skill,
        "1.2.0",
        &token("sm26-rec-r3"),
        Some(skill),
    );
    recommend(&iso_b, skill, "general", &r3);
    let cat_a = token("sm26cata");
    let cat_b = token("sm26catb");
    add_category_locked(&iso_a, other, &cat_a);
    add_category_locked(&iso_b, skill, &cat_b);

    let offline_a = run(&["library-sync", "--json"], &iso_a);
    assert!(
        !offline_a.status.success(),
        "离线时 A 的同步应失败：{}",
        String::from_utf8_lossy(&offline_a.stdout)
    );
    let offline_b = run(&["library-sync", "--json"], &iso_b);
    assert!(
        !offline_b.status.success(),
        "离线时 B 的同步应失败：{}",
        String::from_utf8_lossy(&offline_b.stdout)
    );

    s3.resume();
    sync_json(&iso_a, "A 恢复后第一次同步");
    sync_json(&iso_b, "B 恢复后第一次同步");
    sync_json(&iso_a, "A 恢复后第二次同步");
    sync_json(&iso_b, "B 恢复后第二次同步");

    let show_a = show_json(&iso_a, skill, "A library-show sm26-rec");
    assert_eq!(
        variant(&show_a, "general")["recommended"]["revision"],
        r2,
        "A 应保留本机的改选：{show_a}"
    );
    let show_b = show_json(&iso_b, skill, "B library-show sm26-rec");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r3,
        "B 应保留本机的改选：{show_b}"
    );

    let show_other_b = show_json(&iso_b, other, "B library-show sm26-other");
    assert_eq!(
        show_other_b["categories"],
        json!([{"name": cat_a, "locked": true}]),
        "其他 Skill 的分类照常同步到 B：{show_other_b}"
    );
    assert_eq!(
        show_a["categories"],
        json!([{"name": cat_b, "locked": true}]),
        "sm26-rec 的分类照常同步到 A：{show_a}"
    );
    revision_entry(&show_a, &r3);

    let key = format!("variant/{}/general/recommended", skill);
    let status_a = sync_status(&iso_a, "A 状态");
    assert_eq!(
        status_a["metadataConflictCount"], 1,
        "只暂停冲突项，A 应恰好列出一条冲突：{status_a}"
    );
    let conflict_a = &status_a["metadataConflicts"][0];
    assert_eq!(conflict_a["key"], json!(key), "{status_a}");
    assert_eq!(conflict_a["kind"], "recommended", "{status_a}");
    assert_eq!(conflict_a["localValue"]["revision"], r2, "{status_a}");
    assert_eq!(conflict_a["remoteValue"]["revision"], r3, "{status_a}");

    let status_b = sync_status(&iso_b, "B 状态");
    assert_eq!(
        status_b["metadataConflictCount"], 1,
        "只暂停冲突项，B 应恰好列出一条冲突：{status_b}"
    );
    let conflict_b = &status_b["metadataConflicts"][0];
    assert_eq!(conflict_b["key"], json!(key), "{status_b}");
    assert_eq!(conflict_b["kind"], "recommended", "{status_b}");
    assert_eq!(conflict_b["localValue"]["revision"], r3, "{status_b}");
    assert_eq!(conflict_b["remoteValue"]["revision"], r2, "{status_b}");
}

fn conflicts_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-conflicts", "--json"], iso);
    json_stdout(&output, label)
}

fn resolve_args(id: &str, option: &str, device: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "library-sync-resolve".to_string(),
        id.to_string(),
        option.to_string(),
    ];
    if let Some(device) = device {
        args.push(device.to_string());
    }
    args.push("--json".to_string());
    args
}

/// 列出并解决元数据冲突（#29）：两端都看到相同的冲突，错误选项零写入拒绝，
/// 解决后无需同步即在本机生效，同步后两端收敛、冲突清零。
#[test]
fn resolving_metadata_conflicts_converges_both_instances() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm26-res";
    let cat_skill = "sm26-cat";
    add_skill(&iso_a, "sm26-res-r1", skill, "1.0.0", &token("sm26-res-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-res-r2",
        skill,
        "1.1.0",
        &token("sm26-res-r2"),
        Some(skill),
    );
    add_skill(
        &iso_a,
        "sm26-cat-r1",
        cat_skill,
        "1.0.0",
        &token("sm26-cat-r1"),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    recommend(&iso_a, skill, "general", &r2);
    let r3 = add_skill_with_override(
        &iso_b,
        "sm26-res-r3",
        skill,
        "1.2.0",
        &token("sm26-res-r3"),
        Some(skill),
    );
    recommend(&iso_b, skill, "general", &r3);
    let cat_a = token("sm26resa");
    let cat_b = token("sm26resb");
    add_category_locked(&iso_a, cat_skill, &cat_a);
    add_category_locked(&iso_b, cat_skill, &cat_b);

    sync_json(&iso_a, "A 改后同步");
    sync_json(&iso_b, "B 改后同步");
    sync_json(&iso_a, "A 再同步");

    let device_a = sync_status(&iso_a, "A 状态")["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();
    let device_b = sync_status(&iso_b, "B 状态")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let recommended_id = format!("variant/{}/general/recommended", skill);
    let categories_id = format!("skill/{}/categories", cat_skill);

    for (iso, device_self, device_other, local_revision, remote_revision, label) in [
        (&iso_a, &device_a, &device_b, &r2, &r3, "A 冲突列表"),
        (&iso_b, &device_b, &device_a, &r3, &r2, "B 冲突列表"),
    ] {
        let _ = device_self;
        let list = conflicts_json(iso, label);
        assert_eq!(list["conflictCount"], 2, "{label}：{list}");
        let entry = list["conflicts"]
            .as_array()
            .expect("conflicts 数组")
            .iter()
            .find(|entry| entry["id"] == recommended_id)
            .unwrap_or_else(|| panic!("{label} 应含推荐冲突：{list}"));
        assert_eq!(entry["category"], "modify", "{entry}");
        assert_eq!(entry["kind"], "recommended", "{entry}");
        assert_eq!(entry["key"], json!(recommended_id), "{entry}");
        assert_eq!(
            entry["local"]["value"]["revision"],
            json!(local_revision),
            "{entry}"
        );
        let remote = entry["remote"].as_array().expect("remote 数组");
        assert_eq!(remote.len(), 1, "{entry}");
        assert_eq!(
            remote[0]["value"]["revision"],
            json!(remote_revision),
            "{entry}"
        );
        assert_eq!(remote[0]["device"], json!(device_other), "{entry}");
        assert_eq!(entry["resolutions"], json!(["local", "remote"]), "{entry}");

        let output = run(&["library-sync-conflict", &recommended_id, "--json"], iso);
        let detail = json_stdout(&output, "library-sync-conflict");
        assert_eq!(&detail, entry, "详情应与列表条目一致");
    }

    let keep = run_owned(&resolve_args(&recommended_id, "--keep", None), &iso_b);
    assert!(
        !keep.status.success(),
        "modify 冲突用 --keep 应被拒绝：{}",
        String::from_utf8_lossy(&keep.stdout)
    );
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r3,
        "拒绝后不得有任何写入：{show_b}"
    );
    assert_eq!(conflicts_json(&iso_b, "B 冲突列表")["conflictCount"], 2);
    let missing = run(&["library-sync-conflict", "no-such-id", "--json"], &iso_b);
    assert!(
        !missing.status.success(),
        "未知冲突 id 应退出非零：{}",
        String::from_utf8_lossy(&missing.stdout)
    );

    let resolved =
        confirm::write(|| run_owned(&resolve_args(&recommended_id, "--remote", None), &iso_b));
    let outcome = json_stdout(&resolved, "B 解决推荐冲突");
    assert_eq!(outcome["id"], json!(recommended_id), "{outcome}");
    let show_b = show_json(&iso_b, skill, "B 解决后 library-show");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r2,
        "解决后无需同步即生效：{show_b}"
    );
    assert_eq!(
        conflicts_json(&iso_b, "B 解决后冲突列表")["conflictCount"],
        1
    );

    let resolved =
        confirm::write(|| run_owned(&resolve_args(&categories_id, "--local", None), &iso_a));
    json_stdout(&resolved, "A 解决分类冲突");
    let list_a = conflicts_json(&iso_a, "A 解决后冲突列表");
    assert_eq!(
        list_a["conflictCount"], 1,
        "A 只解决分类冲突，推荐冲突仍在：{list_a}"
    );
    assert_eq!(
        list_a["conflicts"][0]["id"],
        json!(recommended_id),
        "{list_a}"
    );

    sync_json(&iso_b, "B 解决后同步");
    sync_json(&iso_a, "A 解决后同步");
    sync_json(&iso_b, "B 再次同步");
    sync_json(&iso_a, "A 再次同步");

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let show = show_json(iso, skill, &format!("{label} 最终 library-show"));
        assert_eq!(
            variant(&show, "general")["recommended"]["revision"],
            r2,
            "{label} 应收敛到 r2：{show}"
        );
        let show_cat = show_json(iso, cat_skill, &format!("{label} 最终分类"));
        assert_eq!(
            show_cat["categories"],
            json!([{"name": cat_a, "locked": true}]),
            "{label} 分类应收敛：{show_cat}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突列表"))["conflictCount"],
            0
        );
        assert_eq!(
            sync_status(iso, &format!("{label} 最终状态"))["metadataConflictCount"],
            0
        );
    }
}

use std::io::{BufRead, BufReader, Write};
use std::process::Stdio;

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

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

fn mcp_start(iso: &Path) -> McpSession {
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
        serde_json::json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"sm26-conflict-test","version":"0"}}}),
    );
    McpSession {
        child,
        stdin,
        stdout,
        next_id: 1,
    }
}

impl McpSession {
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        mcp_roundtrip(
            &mut self.stdin,
            &mut self.stdout,
            serde_json::json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
        )
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.request(
            "tools/call",
            serde_json::json!({"name": name, "arguments": arguments}),
        )
    }

    fn finish(mut self) {
        drop(self.stdin);
        let status = self.child.wait().expect("等待 MCP 退出失败");
        assert!(status.success(), "MCP 进程退出状态失败：{status}");
    }
}

fn mcp_payload(response: &Value, label: &str) -> Value {
    let result = if response["result"].is_null() {
        panic!("{label} 不应是 JSON-RPC 错误：{response}")
    } else {
        response["result"].clone()
    };
    assert_ne!(result["isError"], true, "{label} 不应报错：{result}");
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{label} 缺少文本：{result}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("{label} 文本不是 JSON：{error}\n{text}"))
}

/// MCP 只读冲突工具（#29）：list/get 与 CLI 输出一致；不提供任何解决入口；未知 id 报错。
#[test]
fn mcp_lists_conflicts_read_only_and_matches_cli() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm26-mcpconf";
    add_skill(
        &iso_a,
        "sm26-mcpconf-r1",
        skill,
        "1.0.0",
        &token("sm26-mcpconf-r1"),
    );
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-mcpconf-r2",
        skill,
        "1.1.0",
        &token("sm26-mcpconf-r2"),
        Some(skill),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    recommend(&iso_a, skill, "general", &r2);
    let r3 = add_skill_with_override(
        &iso_b,
        "sm26-mcpconf-r3",
        skill,
        "1.2.0",
        &token("sm26-mcpconf-r3"),
        Some(skill),
    );
    recommend(&iso_b, skill, "general", &r3);

    sync_json(&iso_a, "A 改后同步");
    sync_json(&iso_b, "B 改后同步");
    sync_json(&iso_a, "A 再同步");

    let recommended_id = format!("variant/{}/general/recommended", skill);
    let cli_list = conflicts_json(&iso_a, "A CLI 冲突列表");
    assert_eq!(cli_list["conflictCount"], 1, "{cli_list}");
    let output = run(
        &["library-sync-conflict", &recommended_id, "--json"],
        &iso_a,
    );
    let cli_detail = json_stdout(&output, "A CLI 冲突详情");

    let mut session = mcp_start(&iso_a);
    let tools_response = session.request("tools/list", serde_json::json!({}));
    let tools = tools_response["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("tools/list 缺少 tools：{tools_response}"));
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        names.contains(&"list_library_sync_conflicts"),
        "tools/list 应包含 list_library_sync_conflicts：{names:?}"
    );
    assert!(
        names.contains(&"get_library_sync_conflict"),
        "tools/list 应包含 get_library_sync_conflict：{names:?}"
    );
    for name in &names {
        assert!(!name.contains("resolve"), "MCP 不得提供解决入口：{names:?}");
    }
    let conflict_tools: Vec<&&str> = names
        .iter()
        .filter(|name| name.contains("conflict"))
        .collect();
    assert_eq!(
        conflict_tools,
        vec![&"list_library_sync_conflicts", &"get_library_sync_conflict"],
        "冲突相关工具只应有这两个只读工具：{names:?}"
    );
    // 协调者要求的显式守卫：MCP 不得暴露改同步配置、触发同步、确认敏感项或解决冲突的工具。
    for name in &names {
        for forbidden in [
            "resolve",
            "decide",
            "sync_config",
            "run_library_sync",
            "save_library_sync",
            "test_library_sync",
            "library_sync_watch",
        ] {
            assert!(
                !name.contains(forbidden),
                "MCP 不得暴露含 {forbidden} 的工具：{names:?}"
            );
        }
    }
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
        "library_sync 工具只应有这三个只读工具：{names:?}"
    );

    let list_response = session.call_tool("list_library_sync_conflicts", serde_json::json!({}));
    let mcp_list = mcp_payload(&list_response, "MCP 冲突列表");
    assert_eq!(mcp_list, cli_list, "MCP 列表应与 CLI 一致");

    let detail_response = session.call_tool(
        "get_library_sync_conflict",
        serde_json::json!({"id": recommended_id}),
    );
    let mcp_detail = mcp_payload(&detail_response, "MCP 冲突详情");
    assert_eq!(mcp_detail, cli_detail, "MCP 详情应与 CLI 一致");

    let missing_args = session.call_tool("get_library_sync_conflict", serde_json::json!({}));
    let missing_error =
        missing_args["result"]["isError"] == true || !missing_args["error"].is_null();
    assert!(missing_error, "缺失 id 应报错：{missing_args}");

    let unknown = session.call_tool(
        "get_library_sync_conflict",
        serde_json::json!({"id": "no-such-id"}),
    );
    let unknown_error = unknown["result"]["isError"] == true || !unknown["error"].is_null();
    assert!(unknown_error, "未知 id 应报错：{unknown}");

    session.finish();
}

fn prepare_three_synced_instances(temp: &Path) -> (LocalS3, PathBuf, PathBuf, PathBuf) {
    let s3 = LocalS3::start(
        &temp.join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp, "iso-a");
    let iso_b = isolated_instance(temp, "iso-b");
    let iso_c = isolated_instance(temp, "iso-c");
    for iso in [&iso_a, &iso_b, &iso_c] {
        initialize_library(iso);
        configure_ok(iso, &s3.endpoint, "nas-skills");
    }
    (s3, iso_a, iso_b, iso_c)
}

/// 三台设备各改同一项（#29 验收 7）：每端都能看到另外两端的值，任何冲突处理都不静默丢弃一方；
/// 多端候选必须指定设备解决，解决后三端收敛。
#[test]
fn three_concurrent_edits_keep_every_value_visible_until_resolved() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b, iso_c) = prepare_three_synced_instances(temp.path());

    let skill = "sm26-tri";
    let r1 = add_skill(&iso_a, "sm26-tri-r1", skill, "1.0.0", &token("sm26-tri-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-tri-r2",
        skill,
        "1.1.0",
        &token("sm26-tri-r2"),
        Some(skill),
    );
    let r3 = add_skill_with_override(
        &iso_a,
        "sm26-tri-r3",
        skill,
        "1.2.0",
        &token("sm26-tri-r3"),
        Some(skill),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");
    sync_json(&iso_c, "C 初始同步");

    // 直接推荐当前修订是不变操作；先改选 r2 再改回 r1，得到手动模式的 r1 推荐（用户改动）。
    recommend(&iso_a, skill, "general", &r2);
    recommend(&iso_a, skill, "general", &r1);
    recommend(&iso_b, skill, "general", &r2);
    recommend(&iso_c, skill, "general", &r3);
    for (iso, label) in [
        (&iso_a, "A1"),
        (&iso_b, "B1"),
        (&iso_c, "C1"),
        (&iso_a, "A2"),
        (&iso_b, "B2"),
        (&iso_c, "C2"),
    ] {
        sync_json(iso, &format!("{label} 同步"));
    }

    let device_a = sync_status(&iso_a, "A 状态")["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();
    let device_b = sync_status(&iso_b, "B 状态")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let device_c = sync_status(&iso_c, "C 状态")["deviceId"]
        .as_str()
        .expect("C deviceId")
        .to_string();
    let id = format!("variant/{}/general/recommended", skill);

    for (iso, own_revision, others, label) in [
        (&iso_a, &r1, [(&device_b, &r2), (&device_c, &r3)], "A"),
        (&iso_b, &r2, [(&device_a, &r1), (&device_c, &r3)], "B"),
        (&iso_c, &r3, [(&device_a, &r1), (&device_b, &r2)], "C"),
    ] {
        let output = run(&["library-sync-conflict", &id, "--json"], iso);
        let detail = json_stdout(&output, &format!("{label} 冲突详情"));
        assert_eq!(
            detail["local"]["value"]["revision"],
            json!(own_revision),
            "{label} 本机值：{detail}"
        );
        let remote = detail["remote"].as_array().expect("remote 数组");
        assert_eq!(remote.len(), 2, "{label} 应看到两个远端候选：{detail}");
        for (device, revision) in others {
            assert!(
                remote.iter().any(|side| side["device"] == json!(device)
                    && side["value"]["revision"] == json!(revision)),
                "{label} 应看到 {device} 的值 {revision}：{detail}"
            );
        }
    }

    let no_device = run_owned(&resolve_args(&id, "--remote", None), &iso_c);
    assert!(
        !no_device.status.success(),
        "候选值不同时不指定设备应失败：{}",
        String::from_utf8_lossy(&no_device.stdout)
    );
    let prefix = &device_a[..8];
    let with_device =
        confirm::write(|| run_owned(&resolve_args(&id, "--remote", Some(prefix)), &iso_c));
    json_stdout(&with_device, "C 指定设备解决");

    for (iso, label) in [
        (&iso_c, "C1"),
        (&iso_a, "A1"),
        (&iso_b, "B1"),
        (&iso_c, "C2"),
        (&iso_a, "A2"),
        (&iso_b, "B2"),
    ] {
        sync_json(iso, &format!("{label} 解决后同步"));
    }

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        let show = show_json(iso, skill, &format!("{label} 最终 library-show"));
        assert_eq!(
            variant(&show, "general")["recommended"]["revision"],
            r1,
            "{label} 应收敛到 r1：{show}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突列表"))["conflictCount"],
            0,
            "{label} 冲突应清零"
        );
    }
}

fn add_library_mcp(iso: &Path, config: &Value) {
    let text = config.to_string();
    let output = confirm::write(|| run(&["add-library-mcp", "--config", &text, "--json"], iso));
    json_stdout(&output, "add-library-mcp");
}

fn library_mcp_names(iso: &Path, label: &str) -> Vec<String> {
    let output = run(&["list-library-mcp", "--json"], iso);
    json_stdout(&output, label)
        .as_array()
        .unwrap_or_else(|| panic!("{label} 应为数组"))
        .iter()
        .filter_map(|server| server["name"].as_str().map(str::to_string))
        .collect()
}

/// 一端删除 MCP 服务（#29 验收 4）：删除记录带版本向量同步到各端；
/// 未同步的旧设备文档里的旧数据不得回灌已删除的服务。
#[test]
fn removed_mcp_server_is_deleted_everywhere_and_never_restored_by_stale_peers() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b, iso_c) = prepare_three_synced_instances(temp.path());

    add_library_mcp(
        &iso_a,
        &json!({"mcpServers":{"sm26-gone":{"command":"npx","args":["-y","sm26-gone-server"]}}}),
    );
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers":{"sm26-stay":{"command":"npx","args":["-y","sm26-stay-server"]}}}),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");
    sync_json(&iso_c, "C 初始同步");
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        let names = library_mcp_names(iso, &format!("{label} 初始列表"));
        assert!(
            names.contains(&"sm26-gone".to_string()),
            "{label}：{names:?}"
        );
        assert!(
            names.contains(&"sm26-stay".to_string()),
            "{label}：{names:?}"
        );
    }

    // C 保持陈旧，直到第 5 步才同步。
    let removed = confirm::write(|| run(&["remove-library-mcp", "sm26-gone", "--json"], &iso_a));
    json_stdout(&removed, "A 删除 sm26-gone");
    assert!(
        !library_mcp_names(&iso_a, "A 删除后列表").contains(&"sm26-gone".to_string()),
        "A 删除后不应再有 sm26-gone"
    );
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers":{"sm26-new":{"command":"npx","args":["-y","sm26-new-server"]}}}),
    );
    let missing = run(&["remove-library-mcp", "no-such-server", "--json"], &iso_a);
    assert!(
        !missing.status.success(),
        "删除不存在的服务应失败：{}",
        String::from_utf8_lossy(&missing.stdout)
    );

    sync_json(&iso_a, "A 删除后同步");
    sync_json(&iso_b, "B 同步");
    let names_b = library_mcp_names(&iso_b, "B 同步后列表");
    assert!(
        !names_b.contains(&"sm26-gone".to_string()),
        "B 应删除 sm26-gone：{names_b:?}"
    );
    assert!(names_b.contains(&"sm26-stay".to_string()), "{names_b:?}");
    assert!(names_b.contains(&"sm26-new".to_string()), "{names_b:?}");

    sync_json(&iso_a, "A 再同步");
    let names_a = library_mcp_names(&iso_a, "A 再同步后列表");
    assert!(
        !names_a.contains(&"sm26-gone".to_string()),
        "C 的陈旧文档不得把 sm26-gone 回灌给 A：{names_a:?}"
    );

    sync_json(&iso_c, "C 同步");
    let names_c = library_mcp_names(&iso_c, "C 同步后列表");
    assert!(
        !names_c.contains(&"sm26-gone".to_string()),
        "C 应删除 sm26-gone：{names_c:?}"
    );
    assert!(names_c.contains(&"sm26-new".to_string()), "{names_c:?}");

    sync_json(&iso_a, "A 收尾同步");
    sync_json(&iso_b, "B 收尾同步");
    sync_json(&iso_c, "C 收尾同步");
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        let names = library_mcp_names(iso, &format!("{label} 最终列表"));
        assert!(
            !names.contains(&"sm26-gone".to_string()),
            "{label} 最终不得有 sm26-gone：{names:?}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突列表"))["conflictCount"],
            0,
            "{label} 不应有冲突"
        );
    }
}

fn library_list_skill_names(iso: &Path, label: &str) -> Vec<String> {
    let output = run(&["library-list", "--json"], iso);
    let list = json_stdout(&output, label);
    list["skills"]
        .as_array()
        .unwrap_or_else(|| panic!("{label} skills 应为数组：{list}"))
        .iter()
        .filter_map(|skill| skill["name"].as_str().map(str::to_string))
        .collect()
}

fn snapshot_tree(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    if !root.exists() {
        return out;
    }
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else if path.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .to_string();
                out.insert(relative, fs::read(&path).unwrap());
            }
        }
    }
    out
}

fn sorted_revisions(value: &Value) -> Vec<String> {
    let mut revisions: Vec<String> = value
        .as_array()
        .expect("revisions 应为数组")
        .iter()
        .filter_map(|item| item.as_str().map(str::to_string))
        .collect();
    revisions.sort();
    revisions
}

/// 删除 Skill（#29 验收 4、5）：各端从资源库删除、Harness 安装逐字节不变、
/// 陈旧设备的旧数据不回灌、其他条目照常同步、不产生冲突。
#[test]
fn deleted_skill_is_removed_everywhere_keeps_installs_and_is_never_restored() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b, iso_c) = prepare_three_synced_instances(temp.path());

    let skill = "sm26-del";
    let live = "sm26-live";
    let r1 = add_skill(&iso_a, "sm26-del-r1", skill, "1.0.0", &token("sm26-del-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "sm26-del-r2",
        skill,
        "1.1.0",
        &token("sm26-del-r2"),
        Some(skill),
    );
    // 自动推荐停留在 r1；显式推荐 r2 即手动模式的用户改动。
    recommend(&iso_a, skill, "general", &r2);
    add_category_locked(&iso_a, skill, &token("sm26delcat"));
    add_skill(
        &iso_a,
        "sm26-live-r1",
        live,
        "1.0.0",
        &token("sm26-live-r1"),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");
    sync_json(&iso_c, "C 初始同步");

    // 在 B 上模拟一份已安装副本，随后逐字节快照 B 的 home。
    let installed = iso_b.join("home/.claude/skills/sm26-del");
    fs::create_dir_all(&installed).unwrap();
    fs::write(
        installed.join("SKILL.md"),
        "---\nname: sm26-del\n---\n\n已安装副本\n",
    )
    .unwrap();
    fs::write(installed.join("extra.txt"), "额外文件\n").unwrap();
    let before = snapshot_tree(&iso_b.join("home"));

    // C 保持陈旧，直到第 6 步才同步。
    let deleted = confirm::write(|| run(&["library-delete", skill, "--json"], &iso_a));
    let outcome = json_stdout(&deleted, "A library-delete");
    assert_eq!(outcome["skill"], json!(skill), "{outcome}");
    let mut expected = vec![r1.clone(), r2.clone()];
    expected.sort();
    assert_eq!(
        sorted_revisions(&outcome["revisions"]),
        expected,
        "{outcome}"
    );
    assert!(
        !library_list_skill_names(&iso_a, "A 删除后 library-list").contains(&skill.to_string()),
        "A 删除后不应再有 {skill}"
    );
    let missing = run(&["library-delete", "no-such-skill", "--json"], &iso_a);
    assert!(
        !missing.status.success(),
        "删除不存在的 Skill 应失败：{}",
        String::from_utf8_lossy(&missing.stdout)
    );
    let live_r2 = add_skill_with_override(
        &iso_a,
        "sm26-live-r2",
        live,
        "1.1.0",
        &token("sm26-live-r2"),
        Some(live),
    );

    sync_json(&iso_a, "A 删除后同步");
    sync_json(&iso_b, "B 同步");
    assert!(
        !library_list_skill_names(&iso_b, "B library-list").contains(&skill.to_string()),
        "B 应删除 {skill}"
    );
    let show_live_b = show_json(&iso_b, live, "B library-show sm26-live");
    revision_entry(&show_live_b, &live_r2);
    let after = snapshot_tree(&iso_b.join("home"));
    assert_eq!(after, before, "B 的 Harness 安装不得有任何字节变化");

    let status_b = sync_status(&iso_b, "B 状态");
    let deletions_b = status_b["libraryDeletions"]
        .as_array()
        .unwrap_or_else(|| panic!("libraryDeletions 应为数组：{status_b}"));
    let entry_b = deletions_b
        .iter()
        .find(|entry| entry["skill"] == json!(skill))
        .unwrap_or_else(|| panic!("B 应有删除记录：{status_b}"));
    assert_eq!(entry_b["kind"], "skill", "{entry_b}");
    assert_eq!(
        sorted_revisions(&entry_b["revisions"]),
        expected,
        "{entry_b}"
    );
    assert_eq!(entry_b["source"], "sync", "{entry_b}");
    assert!(entry_b["deletedAt"].is_string(), "{entry_b}");
    let status_a = sync_status(&iso_a, "A 状态");
    let deletions_a = status_a["libraryDeletions"]
        .as_array()
        .expect("libraryDeletions 应为数组");
    let entry_a = deletions_a
        .iter()
        .find(|entry| entry["skill"] == json!(skill))
        .unwrap_or_else(|| panic!("A 应有删除记录：{status_a}"));
    assert_eq!(entry_a["source"], "local", "{entry_a}");

    let report_a = sync_json(&iso_a, "A 再同步");
    assert!(
        !library_list_skill_names(&iso_a, "A 再同步后 library-list").contains(&skill.to_string()),
        "C 的陈旧数据不得回灌 {skill}"
    );
    let deferred = report_a["metadataDeferred"]
        .as_array()
        .expect("metadataDeferred 应为数组");
    assert!(
        !deferred
            .iter()
            .any(|item| item["key"].as_str().unwrap_or("").contains("sm26-del")),
        "陈旧条目应被静默忽略而不是推迟：{report_a}"
    );

    sync_json(&iso_c, "C 同步");
    assert!(
        !library_list_skill_names(&iso_c, "C library-list").contains(&skill.to_string()),
        "C 应删除 {skill}"
    );
    let show_live_c = show_json(&iso_c, live, "C library-show sm26-live");
    revision_entry(&show_live_c, &live_r2);

    sync_json(&iso_a, "A 收尾同步");
    sync_json(&iso_b, "B 收尾同步");
    sync_json(&iso_c, "C 收尾同步");
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B"), (&iso_c, "C")] {
        assert!(
            !library_list_skill_names(iso, &format!("{label} 最终 library-list"))
                .contains(&skill.to_string()),
            "{label} 最终不得有 {skill}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突列表"))["conflictCount"],
            0,
            "{label} 不应有冲突"
        );
    }
}

fn library_mcp_args(iso: &Path, name: &str, label: &str) -> Vec<String> {
    let output = run(&["list-library-mcp", "--json"], iso);
    let servers = json_stdout(&output, label);
    let server = servers
        .as_array()
        .unwrap_or_else(|| panic!("{label} 应为数组"))
        .iter()
        .find(|server| server["name"] == json!(name))
        .unwrap_or_else(|| panic!("{label} 应列出 {name}：{servers}"));
    server["args"]
        .as_array()
        .unwrap_or_else(|| panic!("{label} args 应为数组：{server}"))
        .iter()
        .filter_map(|arg| arg.as_str().map(str::to_string))
        .collect()
}

fn dm_conflict<'a>(list: &'a Value, id: &str, label: &str) -> &'a Value {
    list["conflicts"]
        .as_array()
        .unwrap_or_else(|| panic!("{label} conflicts 应为数组：{list}"))
        .iter()
        .find(|conflict| conflict["id"] == json!(id))
        .unwrap_or_else(|| panic!("{label} 应包含冲突 {id}：{list}"))
}

/// MCP 删改冲突（#29 验收 6）：一端删除、另一端修改同一服务时两端都看到冲突，
/// 保留方选 --keep 恢复，删除方选 --delete 生效，同步后两端收敛、冲突清零。
#[test]
fn mcp_delete_modify_conflict_keeps_both_sides_and_resolves_either_way() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    for name in ["sm26-dm1", "sm26-dm2"] {
        add_library_mcp(
            &iso_a,
            &json!({"mcpServers":{name:{"command":"npx","args":["-y","v1"]}}}),
        );
    }
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    for name in ["sm26-dm1", "sm26-dm2"] {
        let removed = confirm::write(|| run(&["remove-library-mcp", name, "--json"], &iso_a));
        json_stdout(&removed, "A remove-library-mcp");
    }
    for name in ["sm26-dm1", "sm26-dm2"] {
        let removed = confirm::write(|| run(&["remove-library-mcp", name, "--json"], &iso_b));
        json_stdout(&removed, "B remove-library-mcp");
        add_library_mcp(
            &iso_b,
            &json!({"mcpServers":{name:{"command":"npx","args":["-y","v2-b"]}}}),
        );
    }
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers":{"sm26-other":{"command":"npx","args":["-y","other"]}}}),
    );
    sync_json(&iso_a, "A 删除后同步");
    sync_json(&iso_b, "B 修改后同步");
    sync_json(&iso_a, "A 再同步");

    for (iso, label, local_null) in [(&iso_a, "A", true), (&iso_b, "B", false)] {
        let list = conflicts_json(iso, &format!("{label} 冲突列表"));
        assert_eq!(
            list["conflictCount"],
            json!(2),
            "{label} 应恰好两个冲突：{list}"
        );
        for id in ["mcp/sm26-dm1", "mcp/sm26-dm2"] {
            let conflict = dm_conflict(&list, id, label);
            assert_eq!(conflict["category"], json!("deleteModify"), "{conflict}");
            assert_eq!(conflict["kind"], json!("mcpServer"), "{conflict}");
            assert_eq!(
                conflict["resolutions"],
                json!(["keep", "delete"]),
                "{conflict}"
            );
            assert_eq!(
                conflict["local"]["value"].is_null(),
                local_null,
                "{label} 本机值：{conflict}"
            );
            let remote = conflict["remote"]
                .as_array()
                .unwrap_or_else(|| panic!("{label} remote 应为数组：{conflict}"));
            assert_eq!(remote.len(), 1, "{conflict}");
            // 镜像：删除方的远端是修改值，修改方的远端是 null。
            assert_eq!(
                remote[0]["value"].is_null(),
                !local_null,
                "{label} 远端 null 镜像：{conflict}"
            );
            if local_null {
                assert_eq!(
                    remote[0]["value"]["args"],
                    json!(["-y", "v2-b"]),
                    "{label} 远端值：{conflict}"
                );
            }
        }
    }
    assert_eq!(
        library_mcp_args(&iso_b, "sm26-dm1", "B 列表"),
        vec!["-y".to_string(), "v2-b".to_string()],
        "B 仍应列出 v2-b 的 sm26-dm1"
    );
    assert!(
        library_mcp_names(&iso_a, "A 列表")
            .iter()
            .all(|name| !name.starts_with("sm26-dm")),
        "A 不应列出已删除服务"
    );
    assert!(
        library_mcp_names(&iso_b, "B 列表").contains(&"sm26-other".to_string()),
        "B 应收到 sm26-other"
    );

    let wrong = run_owned(&resolve_args("mcp/sm26-dm1", "--local", None), &iso_a);
    assert!(
        !wrong.status.success(),
        "删改冲突用 --local 应被拒绝：{}",
        String::from_utf8_lossy(&wrong.stdout)
    );
    assert!(
        !library_mcp_names(&iso_a, "A 拒绝后列表").contains(&"sm26-dm1".to_string()),
        "被拒绝的解决不得有任何写入"
    );
    let keep = confirm::write(|| run_owned(&resolve_args("mcp/sm26-dm1", "--keep", None), &iso_a));
    json_stdout(&keep, "A --keep sm26-dm1");
    assert_eq!(
        library_mcp_args(&iso_a, "sm26-dm1", "A keep 后列表"),
        vec!["-y".to_string(), "v2-b".to_string()],
        "A --keep 后应立即列出 v2-b 的 sm26-dm1"
    );
    let delete =
        confirm::write(|| run_owned(&resolve_args("mcp/sm26-dm2", "--delete", None), &iso_b));
    json_stdout(&delete, "B --delete sm26-dm2");
    assert!(
        !library_mcp_names(&iso_b, "B delete 后列表").contains(&"sm26-dm2".to_string()),
        "B --delete 后应立即没有 sm26-dm2"
    );

    sync_json(&iso_a, "A 收尾同步 1");
    sync_json(&iso_b, "B 收尾同步 1");
    sync_json(&iso_a, "A 收尾同步 2");
    sync_json(&iso_b, "B 收尾同步 2");
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        assert_eq!(
            library_mcp_args(iso, "sm26-dm1", &format!("{label} 最终列表")),
            vec!["-y".to_string(), "v2-b".to_string()],
            "{label} 最终应有 v2-b 的 sm26-dm1"
        );
        assert!(
            !library_mcp_names(iso, &format!("{label} 最终列表")).contains(&"sm26-dm2".to_string()),
            "{label} 最终不应有 sm26-dm2"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突"))["conflictCount"],
            json!(0),
            "{label} 冲突应清零"
        );
    }
}

fn library_delete_skill(iso: &Path, skill: &str, label: &str) -> Value {
    let output = confirm::write(|| run(&["library-delete", skill, "--json"], iso));
    json_stdout(&output, label)
}

fn deletion_entries(iso: &Path, label: &str) -> Vec<Value> {
    sync_status(iso, label)["libraryDeletions"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

fn revisions_in_value(value: &Value) -> Vec<String> {
    value["entries"]
        .as_array()
        .map(|entries| {
            let mut revisions: Vec<String> = entries
                .iter()
                .filter_map(|entry| entry["revision"].as_str().map(str::to_string))
                .collect();
            revisions.sort();
            revisions
        })
        .unwrap_or_default()
}

fn added_has_revision(value: &Value, revision: &str) -> bool {
    value["addedEntries"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .any(|entry| entry["revision"] == json!(revision))
        })
        .unwrap_or(false)
}

/// Skill 删改冲突（#29 验收 7）：一端删除、另一端新增内容或只改元数据时，
/// 两端都看到冲突、修改内容与删除记录都保留；保留/删除解决后两端收敛。
#[test]
fn skill_delete_modify_conflict_is_listed_on_both_ends_and_resolves() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let r1 = add_skill(
        &iso_a,
        "sm26-dmk-r1",
        "sm26-dmk",
        "1.0.0",
        &token("sm26-dmk-r1"),
    );
    let d1 = add_skill(
        &iso_a,
        "sm26-dmd-r1",
        "sm26-dmd",
        "1.0.0",
        &token("sm26-dmd-r1"),
    );
    let _ = &d1;
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    library_delete_skill(&iso_a, "sm26-dmk", "A 删除 sm26-dmk");
    library_delete_skill(&iso_a, "sm26-dmd", "A 删除 sm26-dmd");
    let r2 = add_skill_with_override(
        &iso_b,
        "sm26-dmk-r2",
        "sm26-dmk",
        "1.1.0",
        &token("sm26-dmk-r2"),
        Some("sm26-dmk"),
    );
    add_category_locked(&iso_b, "sm26-dmd", &token("sm26dmdcat"));
    add_skill(
        &iso_b,
        "sm26-free-r1",
        "sm26-free",
        "1.0.0",
        &token("sm26-free-r1"),
    );
    sync_json(&iso_a, "A 删除后同步");
    sync_json(&iso_b, "B 修改后同步");
    sync_json(&iso_a, "A 再同步");
    sync_json(&iso_b, "B 再同步");

    // 修改内容与删除记录都保留。
    let show_b = show_json(&iso_b, "sm26-dmk", "B library-show sm26-dmk");
    revision_entry(&show_b, &r1);
    revision_entry(&show_b, &r2);
    let show_dmd_b = show_json(&iso_b, "sm26-dmd", "B library-show sm26-dmd");
    assert!(
        show_dmd_b["categories"]
            .as_array()
            .is_some_and(|categories| !categories.is_empty()),
        "B 应保留 sm26-dmd 的分类：{show_dmd_b}"
    );
    assert!(
        !library_list_skill_names(&iso_a, "A library-list").contains(&"sm26-dmk".to_string()),
        "A 应仍没有 sm26-dmk"
    );
    assert!(
        !library_list_skill_names(&iso_a, "A library-list").contains(&"sm26-dmd".to_string()),
        "A 应仍没有 sm26-dmd"
    );
    let deletions_a = deletion_entries(&iso_a, "A 状态");
    for skill in ["sm26-dmk", "sm26-dmd"] {
        let entry = deletions_a
            .iter()
            .find(|entry| entry["skill"] == json!(skill))
            .unwrap_or_else(|| panic!("A 的删除记录应有 {skill}：{deletions_a:?}"));
        assert_eq!(entry["source"], json!("local"), "{entry}");
    }
    assert!(
        library_list_skill_names(&iso_a, "A library-list").contains(&"sm26-free".to_string()),
        "A 应收到 sm26-free"
    );
    let data_a = iso_a.join("data");
    let hex2 = revision_hex(&r2);
    assert!(
        !data_a.join("library/revisions").join(hex2).exists(),
        "A 不应拉取 r2 的内容"
    );

    // 两端都列出两个删改冲突。
    let key_categories = "skill/sm26-dmd/categories";
    for (iso, label, deleter_side) in [(&iso_a, "A", true), (&iso_b, "B", false)] {
        let list = conflicts_json(iso, &format!("{label} 冲突列表"));
        assert_eq!(
            list["conflictCount"],
            json!(2),
            "{label} 应恰好两个冲突：{list}"
        );
        let dmk = dm_conflict(&list, "tombstone/skill/sm26-dmk", label);
        assert_eq!(dmk["category"], json!("deleteModify"), "{dmk}");
        assert_eq!(dmk["kind"], json!("skillTombstone"), "{dmk}");
        assert_eq!(dmk["resolutions"], json!(["keep", "delete"]), "{dmk}");
        let dmd = dm_conflict(&list, "tombstone/skill/sm26-dmd", label);
        assert_eq!(dmd["category"], json!("deleteModify"), "{dmd}");
        assert_eq!(dmd["kind"], json!("skillTombstone"), "{dmd}");
        let remote = |conflict: &Value| {
            conflict["remote"]
                .as_array()
                .expect("remote 应为数组")
                .first()
                .expect("应有一个远端候选")
                .clone()
        };
        if deleter_side {
            assert_eq!(
                revisions_in_value(&dmk["local"]["value"]),
                vec![r1.clone()],
                "{label} dmk 本机墓碑条目：{dmk}"
            );
            let other_device = sync_status(&iso_b, "B 设备")["deviceId"].clone();
            assert_eq!(remote(&dmk)["device"], other_device, "{dmk}");
            assert!(
                added_has_revision(&remote(&dmk)["value"], &r2),
                "{label} dmk 远端 addedEntries 应含 r2：{dmk}"
            );
            assert!(
                remote(&dmd)["value"]["modifiedKeys"]
                    .as_object()
                    .is_some_and(|keys| keys.contains_key(key_categories)),
                "{label} dmd 远端 modifiedKeys 应含分类键：{dmd}"
            );
        } else {
            assert!(
                added_has_revision(&dmk["local"]["value"], &r2),
                "{label} dmk 本机 addedEntries 应含 r2：{dmk}"
            );
            assert_eq!(
                revisions_in_value(&remote(&dmk)["value"]),
                vec![r1.clone()],
                "{label} dmk 远端墓碑条目：{dmk}"
            );
            assert!(
                dmd["local"]["value"]["modifiedKeys"]
                    .as_object()
                    .is_some_and(|keys| keys.contains_key(key_categories)),
                "{label} dmd 本机 modifiedKeys 应含分类键：{dmd}"
            );
        }
    }

    let keep = confirm::write(|| {
        run_owned(
            &resolve_args("tombstone/skill/sm26-dmk", "--keep", None),
            &iso_a,
        )
    });
    json_stdout(&keep, "A --keep sm26-dmk");
    let show_a = show_json(&iso_a, "sm26-dmk", "A keep 后 library-show");
    revision_entry(&show_a, &r1);
    let delete = confirm::write(|| {
        run_owned(
            &resolve_args("tombstone/skill/sm26-dmd", "--delete", None),
            &iso_b,
        )
    });
    json_stdout(&delete, "B --delete sm26-dmd");
    assert!(
        !library_list_skill_names(&iso_b, "B delete 后 library-list")
            .contains(&"sm26-dmd".to_string()),
        "B --delete 后应立即没有 sm26-dmd"
    );

    sync_json(&iso_a, "A 收尾同步 1");
    sync_json(&iso_b, "B 收尾同步 1");
    sync_json(&iso_a, "A 收尾同步 2");
    sync_json(&iso_b, "B 收尾同步 2");
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let show = show_json(iso, "sm26-dmk", &format!("{label} 最终 library-show"));
        revision_entry(&show, &r1);
        revision_entry(&show, &r2);
        assert!(
            !library_list_skill_names(iso, &format!("{label} 最终 library-list"))
                .contains(&"sm26-dmd".to_string()),
            "{label} 最终不应有 sm26-dmd"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突"))["conflictCount"],
            json!(0),
            "{label} 冲突应清零"
        );
        let deletions = deletion_entries(iso, &format!("{label} 最终状态"));
        assert!(
            deletions
                .iter()
                .any(|entry| entry["skill"] == json!("sm26-dmd")),
            "{label} 的删除记录应有 sm26-dmd：{deletions:?}"
        );
        assert!(
            !deletions
                .iter()
                .any(|entry| entry["skill"] == json!("sm26-dmk")),
            "{label} 的删除记录不应有 sm26-dmk：{deletions:?}"
        );
    }
    let deletions_b = deletion_entries(&iso_b, "B 最终状态");
    let dmd_b = deletions_b
        .iter()
        .find(|entry| entry["skill"] == json!("sm26-dmd"))
        .expect("B 应有 sm26-dmd 删除记录");
    assert_eq!(dmd_b["source"], json!("local"), "{dmd_b}");
    // A 是本机最先删除的一端：对端删除收敛后来源仍应是 local。
    let deletions_a_final = deletion_entries(&iso_a, "A 最终状态");
    let dmd_a = deletions_a_final
        .iter()
        .find(|entry| entry["skill"] == json!("sm26-dmd"))
        .expect("A 应有 sm26-dmd 删除记录");
    assert_eq!(dmd_a["source"], json!("local"), "{dmd_a}");
}

/// Skill 删改冲突的另外两条路（#29）：删除方选 --delete 连新增内容一起删除；
/// 修改方选 --keep 删除被撤销、两端保留全部修订。
#[test]
fn skill_delete_modify_other_resolution_paths_converge() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let x1 = add_skill(&iso_a, "sm26-x-r1", "sm26-x", "1.0.0", &token("sm26-x-r1"));
    let y1 = add_skill(&iso_a, "sm26-y-r1", "sm26-y", "1.0.0", &token("sm26-y-r1"));
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");

    library_delete_skill(&iso_a, "sm26-x", "A 删除 sm26-x");
    library_delete_skill(&iso_a, "sm26-y", "A 删除 sm26-y");
    let x2 = add_skill_with_override(
        &iso_b,
        "sm26-x-r2",
        "sm26-x",
        "1.1.0",
        &token("sm26-x-r2"),
        Some("sm26-x"),
    );
    let y2 = add_skill_with_override(
        &iso_b,
        "sm26-y-r2",
        "sm26-y",
        "1.1.0",
        &token("sm26-y-r2"),
        Some("sm26-y"),
    );
    let _ = (x2.clone(), y2.clone());
    sync_json(&iso_a, "A 删除后同步");
    sync_json(&iso_b, "B 修改后同步");
    sync_json(&iso_a, "A 再同步");
    sync_json(&iso_b, "B 再同步");

    let delete = confirm::write(|| {
        run_owned(
            &resolve_args("tombstone/skill/sm26-x", "--delete", None),
            &iso_a,
        )
    });
    json_stdout(&delete, "A --delete sm26-x");
    let keep = confirm::write(|| {
        run_owned(
            &resolve_args("tombstone/skill/sm26-y", "--keep", None),
            &iso_b,
        )
    });
    json_stdout(&keep, "B --keep sm26-y");

    sync_json(&iso_a, "A 收尾同步 1");
    sync_json(&iso_b, "B 收尾同步 1");
    sync_json(&iso_a, "A 收尾同步 2");
    sync_json(&iso_b, "B 收尾同步 2");
    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        assert!(
            !library_list_skill_names(iso, &format!("{label} 最终 library-list"))
                .contains(&"sm26-x".to_string()),
            "{label} 最终不应有 sm26-x（含 x2）"
        );
        let show = show_json(iso, "sm26-y", &format!("{label} 最终 library-show"));
        revision_entry(&show, &y1);
        revision_entry(&show, &y2);
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突"))["conflictCount"],
            json!(0),
            "{label} 冲突应清零"
        );
    }
    let _ = x1;
}

fn structural_summary(show: &Value) -> Value {
    let mut variants: Vec<Value> = Vec::new();
    for variant in show["variants"].as_array().expect("variants 应为数组") {
        let mut versions = serde_json::Map::new();
        for version in variant["versions"].as_array().expect("versions 应为数组") {
            let mut revisions: Vec<String> = version["revisions"]
                .as_array()
                .expect("revisions 应为数组")
                .iter()
                .filter_map(|entry| entry["revision"].as_str().map(str::to_string))
                .collect();
            revisions.sort();
            versions.insert(
                version["version"].as_str().expect("版本号").to_string(),
                json!(revisions),
            );
        }
        variants.push(json!({
            "name": variant["name"],
            "versions": versions,
        }));
    }
    variants.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    json!(variants)
}

fn decide_args(id: &str, decision: &str) -> Vec<String> {
    vec![
        "library-sync-resolve".to_string(),
        id.to_string(),
        "--decide".to_string(),
        decision.to_string(),
        "--json".to_string(),
    ]
}

fn samename_conflict_id(list: &Value, label: &str) -> String {
    let conflicts = list["conflicts"].as_array().expect("conflicts 应为数组");
    let conflict = conflicts
        .iter()
        .find(|conflict| conflict["category"] == json!("sameName"))
        .unwrap_or_else(|| panic!("{label} 应有同名冲突：{list}"));
    conflict["id"].as_str().expect("id 应为字符串").to_string()
}

/// 同名冲突选择独立 Skill（#29 验收 3、DESIGN §4）：冲突两端列出、决定随同步两端执行，
/// 独立后双方内容都保留、结构一致、冲突清零，其他条目照常同步。
#[test]
fn same_name_conflict_resolved_as_separate_converges_both_ends() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let a1 = add_skill(
        &iso_a,
        "sm26-same-a-src",
        "sm26-same",
        "1.0.0",
        &token("sm26-same-a1"),
    );
    let cat_a = token("sm26-same-cat");
    add_category_locked(&iso_a, "sm26-same", &cat_a);
    let b1 = add_skill(
        &iso_b,
        "sm26-same-b-src",
        "sm26-same",
        "1.0.0",
        &token("sm26-same-b1"),
    );
    assert_ne!(a1, b1);
    add_skill(
        &iso_a,
        "sm26-side-r1",
        "sm26-side",
        "1.0.0",
        &token("sm26-side-r1"),
    );
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");
    sync_json(&iso_a, "A 再同步");

    for (iso, label, own, other) in [(&iso_a, "A", &a1, &b1), (&iso_b, "B", &b1, &a1)] {
        let _ = own;
        let list = conflicts_json(iso, &format!("{label} 冲突列表"));
        assert_eq!(
            list["conflictCount"],
            json!(1),
            "{label} 应恰好一个冲突：{list}"
        );
        let id = samename_conflict_id(&list, label);
        assert!(
            id.starts_with("samename/sm26-same/")
                && id.len() == "samename/sm26-same/".len() + 12
                && id["samename/sm26-same/".len()..]
                    .chars()
                    .all(|c| c.is_ascii_hexdigit()),
            "id 应为 samename/sm26-same/<12 hex>：{id}"
        );
        let conflict = dm_conflict(&list, &id, label);
        assert_eq!(conflict["kind"], json!("sameName"), "{conflict}");
        assert_eq!(conflict["skill"], json!("sm26-same"), "{conflict}");
        assert_eq!(
            conflict["resolutions"],
            json!(["history", "variant", "separate"]),
            "{conflict}"
        );
        let remote = conflict["remote"].as_array().expect("remote 应为数组");
        assert_eq!(remote.len(), 1, "{conflict}");
        assert!(
            remote[0]["value"]["revisions"]
                .as_array()
                .is_some_and(|revisions| revisions
                    .iter()
                    .any(|entry| entry["revision"] == json!(other))),
            "{label} 远端修订应含对端修订：{conflict}"
        );
        let detail = {
            let output = run(&["library-sync-conflict", &id, "--json"], iso);
            json_stdout(&output, &format!("{label} 冲突详情"))
        };
        assert_eq!(&detail, conflict, "{label} 详情应与列表项一致");
    }
    assert!(
        library_list_skill_names(&iso_b, "B library-list").contains(&"sm26-side".to_string()),
        "暂停期间其他条目照常同步：B 应有 sm26-side"
    );

    let id = samename_conflict_id(&conflicts_json(&iso_b, "B 冲突列表"), "B");
    let keep = run_owned(&resolve_args(&id, "--keep", None), &iso_b);
    assert!(
        !keep.status.success(),
        "同名冲突用 --keep 应被拒绝：{}",
        String::from_utf8_lossy(&keep.stdout)
    );
    let taken = run_owned(&decide_args(&id, "separate:sm26-side"), &iso_b);
    assert!(
        !taken.status.success(),
        "独立名称已被占用应被拒绝：{}",
        String::from_utf8_lossy(&taken.stdout)
    );
    let decide = confirm::write(|| run_owned(&decide_args(&id, "separate:sm26-same-a"), &iso_b));
    let outcome = json_stdout(&decide, "B --decide separate");
    assert_eq!(outcome["choice"], json!("separate"), "{outcome}");
    assert_eq!(outcome["name"], json!("sm26-same-a"), "{outcome}");

    sync_json(&iso_b, "B 决定后同步");
    sync_json(&iso_a, "A 同步");
    sync_json(&iso_b, "B 再同步");
    sync_json(&iso_a, "A 再同步");

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let show_main = show_json(iso, "sm26-same", &format!("{label} library-show sm26-same"));
        let summary_main = structural_summary(&show_main);
        assert!(
            summary_main.to_string().contains(&b1),
            "{label} sm26-same 应含 b1：{summary_main}"
        );
        assert!(
            !summary_main.to_string().contains(&a1),
            "{label} sm26-same 不应含 a1：{summary_main}"
        );
        let show_new = show_json(
            iso,
            "sm26-same-a",
            &format!("{label} library-show sm26-same-a"),
        );
        let summary_new = structural_summary(&show_new);
        assert!(
            summary_new.to_string().contains(&a1),
            "{label} sm26-same-a 应含 a1：{summary_new}"
        );
        assert!(
            !summary_new.to_string().contains(&b1),
            "{label} sm26-same-a 不应含 b1：{summary_new}"
        );
        let categories = show_new["categories"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            categories,
            vec![json!({"name": cat_a, "locked": true})],
            "{label} sm26-same-a 的分类：{show_new}"
        );
        let main_categories = show_main["categories"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            !main_categories
                .iter()
                .any(|category| category["name"] == json!(cat_a)),
            "{label} sm26-same 不应有 catA：{show_main}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突"))["conflictCount"],
            json!(0),
            "{label} 冲突应清零"
        );
        assert_eq!(
            sync_status(iso, &format!("{label} 最终状态"))["sameNameConflictCount"],
            json!(0),
            "{label} 同名冲突应清零"
        );
    }
    let summary_a_main = structural_summary(&show_json(&iso_a, "sm26-same", "A sm26-same"));
    let summary_b_main = structural_summary(&show_json(&iso_b, "sm26-same", "B sm26-same"));
    assert_eq!(summary_a_main, summary_b_main, "两端 sm26-same 结构应一致");
    let summary_a_new = structural_summary(&show_json(&iso_a, "sm26-same-a", "A sm26-same-a"));
    let summary_b_new = structural_summary(&show_json(&iso_b, "sm26-same-a", "B sm26-same-a"));
    assert_eq!(summary_a_new, summary_b_new, "两端 sm26-same-a 结构应一致");
}

/// 同名冲突选择新变体（#29 DESIGN §4）：远端支并入本机同名 Skill 的新变体，两端收敛。
#[test]
fn same_name_conflict_resolved_as_variant_converges_both_ends() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let a1 = add_skill(
        &iso_a,
        "sm26-var-a-src",
        "sm26-var",
        "1.0.0",
        &token("sm26-var-a1"),
    );
    let b1 = add_skill(
        &iso_b,
        "sm26-var-b-src",
        "sm26-var",
        "1.0.0",
        &token("sm26-var-b1"),
    );
    assert_ne!(a1, b1);
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");
    sync_json(&iso_a, "A 再同步");

    let id = samename_conflict_id(&conflicts_json(&iso_b, "B 冲突列表"), "B");
    let existing = run_owned(&decide_args(&id, "variant:general"), &iso_b);
    assert!(
        !existing.status.success(),
        "variant 目标已存在应被拒绝：{}",
        String::from_utf8_lossy(&existing.stdout)
    );
    let decide = confirm::write(|| run_owned(&decide_args(&id, "variant:alt"), &iso_b));
    let outcome = json_stdout(&decide, "B --decide variant");
    assert_eq!(outcome["choice"], json!("variant"), "{outcome}");
    assert_eq!(outcome["name"], json!("alt"), "{outcome}");

    sync_json(&iso_b, "B 决定后同步");
    sync_json(&iso_a, "A 同步");
    sync_json(&iso_b, "B 再同步");
    sync_json(&iso_a, "A 再同步");

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let show = show_json(iso, "sm26-var", &format!("{label} library-show sm26-var"));
        let summary = structural_summary(&show);
        let general = variant(&show, "general");
        assert!(
            general.to_string().contains(&b1),
            "{label} general 应含 b1：{summary}"
        );
        assert!(
            !general.to_string().contains(&a1),
            "{label} general 不应含 a1：{summary}"
        );
        let alt = variant(&show, "alt");
        assert!(
            alt.to_string().contains(&a1),
            "{label} alt 应含 a1：{summary}"
        );
        assert!(
            !alt.to_string().contains(&b1),
            "{label} alt 不应含 b1：{summary}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突"))["conflictCount"],
            json!(0),
            "{label} 冲突应清零"
        );
        assert_eq!(
            sync_status(iso, &format!("{label} 最终状态"))["sameNameConflictCount"],
            json!(0),
            "{label} 同名冲突应清零"
        );
    }
    let summary_a = structural_summary(&show_json(&iso_a, "sm26-var", "A sm26-var"));
    let summary_b = structural_summary(&show_json(&iso_b, "sm26-var", "B sm26-var"));
    assert_eq!(summary_a, summary_b, "两端 sm26-var 结构应一致");
}

/// 同名冲突选择历史版本（#29 DESIGN §4）：远端支按原版本号并入本机同名变体，两端收敛。
#[test]
fn same_name_conflict_resolved_as_history_converges_both_ends() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let a1 = add_skill(
        &iso_a,
        "sm26-hist-a-src",
        "sm26-hist",
        "1.0.0",
        &token("sm26-hist-a1"),
    );
    let b1 = add_skill(
        &iso_b,
        "sm26-hist-b-src",
        "sm26-hist",
        "2.0.0",
        &token("sm26-hist-b1"),
    );
    assert_ne!(a1, b1);
    sync_json(&iso_a, "A 初始同步");
    sync_json(&iso_b, "B 初始同步");
    sync_json(&iso_a, "A 再同步");

    let id = samename_conflict_id(&conflicts_json(&iso_b, "B 冲突列表"), "B");
    let missing = run_owned(&decide_args(&id, "history:nope"), &iso_b);
    assert!(
        !missing.status.success(),
        "history 目标变体不存在应被拒绝：{}",
        String::from_utf8_lossy(&missing.stdout)
    );
    let decide = confirm::write(|| run_owned(&decide_args(&id, "history"), &iso_b));
    let outcome = json_stdout(&decide, "B --decide history");
    assert_eq!(outcome["choice"], json!("history"), "{outcome}");
    assert_eq!(outcome["name"], json!("general"), "{outcome}");

    sync_json(&iso_b, "B 决定后同步");
    sync_json(&iso_a, "A 同步");
    sync_json(&iso_b, "B 再同步");
    sync_json(&iso_a, "A 再同步");

    for (iso, label) in [(&iso_a, "A"), (&iso_b, "B")] {
        let show = show_json(iso, "sm26-hist", &format!("{label} library-show sm26-hist"));
        let summary = structural_summary(&show);
        assert_eq!(
            summary.as_array().expect("variants 数组").len(),
            1,
            "{label} 应只有一个变体：{summary}"
        );
        assert_eq!(
            summary[0]["name"],
            json!("general"),
            "{label} 变体应为 general：{summary}"
        );
        assert_eq!(
            summary[0]["versions"]["1.0.0"],
            json!([a1.clone()]),
            "{label} 1.0.0 应为 a1：{summary}"
        );
        assert_eq!(
            summary[0]["versions"]["2.0.0"],
            json!([b1.clone()]),
            "{label} 2.0.0 应为 b1：{summary}"
        );
        assert_eq!(
            conflicts_json(iso, &format!("{label} 最终冲突"))["conflictCount"],
            json!(0),
            "{label} 冲突应清零"
        );
        assert_eq!(
            sync_status(iso, &format!("{label} 最终状态"))["sameNameConflictCount"],
            json!(0),
            "{label} 同名冲突应清零"
        );
    }
    let summary_a = structural_summary(&show_json(&iso_a, "sm26-hist", "A sm26-hist"));
    let summary_b = structural_summary(&show_json(&iso_b, "sm26-hist", "B sm26-hist"));
    assert_eq!(summary_a, summary_b, "两端 sm26-hist 结构应一致");
}

/// MCP 上传前被拦下后可确认非敏感（#26）：裸令牌确认后上传并到达对端；
/// 私钥属于硬规则不可确认；确认绑定配置内容，改动后再次被拦。
#[test]
fn mcp_server_blocked_before_upload_can_be_confirmed_not_sensitive() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let token_v1 = format!("ghp_{}", "FAKE".repeat(9));
    let token_v2 = format!("ghp_{}", "EKAf".repeat(9));
    let pem = "-----BEGIN PRIVATE KEY-----\nFAKEFAKE\n-----END PRIVATE KEY-----";
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers":{
            "sm26-tok":{"command":"tok-mcp","args":["serve",token_v1.clone()]},
            "sm26-pem":{"command":"pem-mcp","args":["serve",pem]}
        }}),
    );
    let report_a = sync_json(&iso_a, "A 首次同步");
    assert_eq!(report_a["status"], json!("needsReview"), "{report_a}");
    let blocked_names: Vec<String> = report_a["mcpBlocked"]
        .as_array()
        .unwrap_or_else(|| panic!("报告应有 mcpBlocked：{report_a}"))
        .iter()
        .filter_map(|item| item["server"].as_str().map(str::to_string))
        .collect();
    assert!(
        blocked_names.contains(&"sm26-tok".to_string())
            && blocked_names.contains(&"sm26-pem".to_string()),
        "两个服务都应被拦下：{report_a}"
    );

    let pem_decide = run(
        &[
            "library-sync-decide",
            "--mcp",
            "sm26-pem",
            "--not-sensitive",
            "--json",
        ],
        &iso_a,
    );
    assert!(
        !pem_decide.status.success(),
        "私钥不得可确认非敏感：{}",
        String::from_utf8_lossy(&pem_decide.stderr)
    );
    let exclude_decide = run(
        &[
            "library-sync-decide",
            "--mcp",
            "sm26-tok",
            "--exclude",
            "--json",
        ],
        &iso_a,
    );
    assert!(
        !exclude_decide.status.success(),
        "MCP 只支持 --not-sensitive：{}",
        String::from_utf8_lossy(&exclude_decide.stderr)
    );
    let missing_decide = run(
        &[
            "library-sync-decide",
            "--mcp",
            "no-such",
            "--not-sensitive",
            "--json",
        ],
        &iso_a,
    );
    assert!(
        !missing_decide.status.success(),
        "未知服务应被拒绝：{}",
        String::from_utf8_lossy(&missing_decide.stderr)
    );

    let decide = confirm::write(|| {
        run(
            &[
                "library-sync-decide",
                "--mcp",
                "sm26-tok",
                "--not-sensitive",
                "--json",
            ],
            &iso_a,
        )
    });
    assert!(
        decide.status.success(),
        "确认非敏感应成功：{}",
        String::from_utf8_lossy(&decide.stderr)
    );
    let status_a = sync_status(&iso_a, "A 状态");
    assert!(
        status_a["mcpDecisions"]
            .as_array()
            .is_some_and(|entries| entries
                .iter()
                .any(|entry| entry["server"] == json!("sm26-tok"))),
        "mcpDecisions 应含 sm26-tok：{status_a}"
    );

    let report_a2 = sync_json(&iso_a, "A 确认后同步");
    let blocked2: Vec<String> = report_a2["mcpBlocked"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["server"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        blocked2,
        vec!["sm26-pem".to_string()],
        "只剩私钥服务被拦：{report_a2}"
    );
    sync_json(&iso_b, "B 同步");
    let servers_b = {
        let output = run(&["list-library-mcp", "--json"], &iso_b);
        json_stdout(&output, "B list-library-mcp")
    };
    let tok_b = servers_b
        .as_array()
        .expect("数组")
        .iter()
        .find(|server| server["name"] == json!("sm26-tok"))
        .unwrap_or_else(|| panic!("B 应列出 sm26-tok：{servers_b}"));
    assert_eq!(
        tok_b["args"][1],
        json!(token_v1),
        "B 应拿到已确认的值：{tok_b}"
    );
    sync_json(&iso_b, "B 再同步");
    sync_json(&iso_a, "A 再同步");

    let removed = confirm::write(|| run(&["remove-library-mcp", "sm26-tok", "--json"], &iso_a));
    assert!(removed.status.success(), "remove 应成功");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers":{"sm26-tok":{"command":"tok-mcp","args":["serve",token_v2.clone()]}}}),
    );
    let report_a3 = sync_json(&iso_a, "A 改动后同步");
    let blocked3: Vec<String> = report_a3["mcpBlocked"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item["server"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert!(
        blocked3.contains(&"sm26-tok".to_string()),
        "确认绑定配置内容，改动后应再次被拦：{report_a3}"
    );
    let servers_b2 = {
        let output = run(&["list-library-mcp", "--json"], &iso_b);
        json_stdout(&output, "B list-library-mcp 2")
    };
    let tok_b2 = servers_b2
        .as_array()
        .expect("数组")
        .iter()
        .find(|server| server["name"] == json!("sm26-tok"))
        .expect("B 仍应有 sm26-tok");
    assert_eq!(
        tok_b2["args"][1],
        json!(token_v1),
        "B 应保留此前上传的值：{tok_b2}"
    );
}
