//! 改写工具配置文件时的安全保证：加密备份与恢复、工具自己的锁、软链接和权限、预览的有效范围、
//! 明文写入要本人明确同意、没装的工具不新建文件。
//!
//! 只通过真实程序的命令行验收，配置都在隔离用户目录里合成。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_s3.rs"]
mod local_s3;
#[path = "support/mcp_cli.rs"]
mod mcp_cli;
#[path = "support/native_path.rs"]
mod native_path;

use mcp_cli::{
    add_agent, add_library_mcp, app_config_dir, confirm_preview, distribute, item, json_stdout,
    preview, read_json, ready_instance, run, run_with_env, stderr_text, stdout_text, write_file,
};
use native_path::native;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const FILES: [&str; 2] = ["--target", "files=claudeCode"];

/// 把资源库里的 `files` 服务换成这个版本。
fn library(iso: &Path, version: u8) {
    if iso.join("data/library/mcp/servers/files.json").exists() {
        let output = confirm::write(|| run(&["remove-library-mcp", "files", "--json"], iso));
        json_stdout(&output, "remove-library-mcp");
    }
    let args = ["-y".to_string(), format!("files-mcp@{version}")];
    add_library_mcp(
        iso,
        &json!({"mcpServers": {"files": {"command": "npx", "args": args}}}),
    );
}

/// 装了 Claude Code，`~/.claude.json` 是给定内容。
fn claude_code(iso: &Path, text: &str) -> PathBuf {
    let config = iso.join("home/.claude.json");
    write_file(&config, text);
    add_agent(iso, &["claudeCode"]);
    config
}

/// 预览并确认默认勾选的项，返回其中一项的结果。
fn write(iso: &Path, args: &[&str], id: &str) -> Value {
    let done = confirm_preview(iso, args, &preview(iso, args), &[]);
    item(&done, id).clone()
}

/// 带环境变量运行分发命令；`confirmed` 时走完确认。
fn with_env(iso: &Path, args: &[&str], envs: &[(&str, &str)], confirmed: bool) -> Value {
    let all = [&["library-mcp-distribute"], args, &["--json"]].concat();
    let call = || run_with_env(&all, iso, envs);
    let output = if confirmed {
        confirm::write(call)
    } else {
        call()
    };
    json_stdout(&output, "library-mcp-distribute")
}

fn backups(iso: &Path) -> Vec<Value> {
    let output = run(&["library-mcp-backups", "--json"], iso);
    let list = json_stdout(&output, "library-mcp-backups");
    list.as_array().unwrap().clone()
}

/// 目录下全部文件的路径和内容。
fn files_under(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(files_under(&path));
        } else {
            files.push((path.clone(), fs::read(path).unwrap()));
        }
    }
    files
}

#[test]
fn every_write_is_backed_up_encrypted_and_can_be_restored() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let config = native(iso.join("home/.config/opencode/opencode.jsonc"));
    let original = "{\n  // 标记 SM156-MARKER\n  \"theme\": \"system\",\n  \"mcp\": {\n    \"mine\": { \"type\": \"remote\", \"url\": \"https://mine.example.invalid/mcp\", \"headers\": { \"Authorization\": \"Bearer FAKE-sm156-other\" } }\n  }\n}\n";
    write_file(&config, original);
    add_agent(&iso, &["opencode"]);
    library(&iso, 1);
    let args = ["--target", "files=opencode"];
    let restore = |id: &str| {
        let output = confirm::write(|| run(&["library-mcp-restore", id, "--json"], &iso));
        json_stdout(&output, "library-mcp-restore")
    };

    let done = write(&iso, &args, "files@opencode");
    assert_eq!(done["result"], "succeeded", "{done}");
    let first = done["backup"].as_str().expect("应有备份编号").to_string();
    let installed = fs::read_to_string(&config).unwrap();
    assert_ne!(installed, original);
    let listed = backups(&iso);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["id"], json!(first));
    assert_eq!(listed[0]["configPath"], json!(config.to_string_lossy()));
    for (path, bytes) in files_under(&iso) {
        let text = String::from_utf8_lossy(&bytes);
        let inside = path.starts_with(iso.join("home"));
        assert!(
            inside || !text.contains("SM156-MARKER") && !text.contains("FAKE-sm156-other"),
            "{} 里有配置原文",
            path.display()
        );
    }

    // 恢复前先看会动什么；恢复本身也留备份。
    let asked = json_stdout(
        &run(&["library-mcp-restore", &first, "--json"], &iso),
        "library-mcp-restore 预览",
    );
    assert_eq!(asked["servers"]["removed"], json!(["files"]), "{asked}");
    assert_eq!(asked["servers"]["added"], json!([]), "{asked}");
    let reason = asked["approval"]["reasons"][0].as_str().unwrap();
    assert!(reason.contains("之后的其他改动也会撤销"), "{reason}");
    assert_eq!(fs::read_to_string(&config).unwrap(), installed);
    let restored = restore(&first);
    assert_eq!(restored["restored"], true, "{restored}");
    assert_eq!(fs::read_to_string(&config).unwrap(), original);
    assert_eq!(backups(&iso).len(), 2);
    let planned = preview(&iso, &args);
    let fresh = item(&planned, "files@opencode");
    assert_eq!(
        (&fresh["action"], &fresh["status"]),
        (&json!("install"), &json!("ready"))
    );

    // 恢复到上一版之后，本程序的条目仍然认得，可以再更新和移除。
    write(&iso, &args, "files@opencode");
    library(&iso, 2);
    let updated = write(&iso, &args, "files@opencode");
    restore(updated["backup"].as_str().unwrap());
    assert_eq!(fs::read_to_string(&config).unwrap(), installed);
    let planned = preview(&iso, &args);
    let again = item(&planned, "files@opencode");
    assert_eq!(
        (&again["action"], &again["status"]),
        (&json!("update"), &json!("ready"))
    );

    let newest = backups(&iso)[0]["id"].as_str().unwrap().to_string();
    for id in ["../x", "20260101T000000000Z-00000000", ""] {
        let refused = run(&["library-mcp-restore", id, "--json"], &iso);
        assert!(!refused.status.success(), "{id}");
        assert!(
            stderr_text(&refused).contains("没有编号为"),
            "{}",
            stderr_text(&refused)
        );
    }
    assert_eq!(backups(&iso)[0]["id"], json!(newest));
}

#[test]
fn a_failed_backup_means_nothing_is_written() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let config = claude_code(&iso, "{\"numStartups\": 1}\n");
    library(&iso, 1);
    let id = preview(&iso, &FILES)["previewId"]
        .as_str()
        .unwrap()
        .to_string();
    let args = [&FILES[..], &["--preview-id", &id]].concat();
    let failing = [("SKILLS_MANAGER_TEST_FAIL_POINT", "mcp-distribution:backup")];
    let done = with_env(&iso, &args, &failing, true);
    let result = item(&done, "files@claudeCode");
    assert_eq!(result["result"], "failed", "{done}");
    let reason = result["resultReason"].as_str().unwrap();
    assert!(reason.starts_with("备份失败，未写入"), "{reason}");
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\"numStartups\": 1}\n"
    );
}

#[test]
fn waits_for_claude_code_to_finish_writing() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let config = claude_code(&iso, "{}\n");
    let lock = iso.join("home/.claude.json.lock");
    library(&iso, 1);

    // Claude Code 写完就放开锁：等到了再写。
    fs::create_dir(&lock).unwrap();
    let started = Instant::now();
    let release = std::thread::spawn({
        let lock = lock.clone();
        move || {
            std::thread::sleep(Duration::from_millis(1500));
            let _ = fs::remove_dir(lock);
        }
    });
    let done = write(&iso, &FILES, "files@claudeCode");
    assert_eq!(done["result"], "succeeded", "{done}");
    assert!(started.elapsed() > Duration::from_millis(1400), "没有等锁");
    release.join().unwrap();
    assert!(!lock.exists(), "写完应放开锁");

    // 一直占着：不写，也不动别人的锁。
    library(&iso, 2);
    let before = fs::read_to_string(&config).unwrap();
    fs::create_dir(&lock).unwrap();
    let id = preview(&iso, &FILES)["previewId"]
        .as_str()
        .unwrap()
        .to_string();
    let args = [&FILES[..], &["--preview-id", &id]].concat();
    let done = with_env(
        &iso,
        &args,
        &[("SKILLS_MANAGER_TEST_LOCK_WAIT_MS", "300")],
        true,
    );
    let result = item(&done, "files@claudeCode");
    assert_eq!(result["result"], "failed", "{done}");
    let reason = result["resultReason"].as_str().unwrap();
    assert!(
        reason.contains("Claude Code 正在写 .claude.json"),
        "{reason}"
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), before);
    assert!(lock.is_dir());

    // 退出时没清掉的旧锁不挡路。
    #[cfg(unix)]
    {
        let minute_ago = std::time::SystemTime::now() - Duration::from_secs(60);
        fs::File::open(&lock)
            .unwrap()
            .set_modified(minute_ago)
            .unwrap();
        let done = write(&iso, &FILES, "files@claudeCode");
        assert_eq!(done["result"], "succeeded", "{done}");
        assert!(!lock.exists());
    }
}

#[cfg(unix)]
#[test]
fn links_stay_links_and_new_files_are_private() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let real = iso.join("home/dotfiles/claude.json");
    write_file(&real, "{\"numStartups\": 1}\n");
    fs::set_permissions(&real, fs::Permissions::from_mode(0o644)).unwrap();
    let link = iso.join("home/.claude.json");
    symlink("dotfiles/claude.json", &link).unwrap();
    add_agent(&iso, &["claudeCode"]);
    fs::create_dir_all(iso.join("home/.config/opencode")).unwrap();
    add_agent(&iso, &["opencode"]);
    library(&iso, 1);

    let args = [&FILES[..], &["--target", "files=opencode"]].concat();
    let done = confirm_preview(&iso, &args, &preview(&iso, &args), &[]);
    assert_eq!(
        item(&done, "files@claudeCode")["result"],
        "succeeded",
        "{done}"
    );
    assert_eq!(
        fs::read_link(&link).unwrap(),
        Path::new("dotfiles/claude.json")
    );
    assert_eq!(read_json(&real)["mcpServers"]["files"]["command"], "npx");
    assert_eq!(mode(&real), 0o644);
    let created = iso.join("home/.config/opencode/opencode.json");
    assert_eq!(mode(&created), 0o600, "新建的配置可能带密钥，只给本人读写");
}

#[test]
fn opencode_is_written_where_it_actually_reads() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let ignored = iso.join("home/.opencode.json");
    write_file(&ignored, "{\"theme\": \"x\"}\n");
    add_agent(&iso, &["opencode"]);
    library(&iso, 1);
    let args = ["--target", "files=opencode"];
    let planned = preview(&iso, &args);
    let target = native(iso.join("home/.config/opencode/opencode.json"));
    let shown = item(&planned, "files@opencode");
    assert_eq!(shown["configPath"], json!(target.to_string_lossy()));
    assert_eq!(
        shown["notes"],
        json!([format!("会新建 {}", target.display())])
    );
    confirm_preview(&iso, &args, &planned, &[]);
    assert_eq!(read_json(&target)["mcp"]["files"]["command"][0], "npx");
    assert_eq!(
        fs::read_to_string(&ignored).unwrap(),
        "{\"theme\": \"x\"}\n"
    );
}

#[test]
fn unrelated_edits_do_not_void_a_preview() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let config = claude_code(&iso, "{\"numStartups\": 1, \"mcpServers\": {}}\n");
    library(&iso, 1);

    // Claude Code 自己一直在写这个文件：别处变了，预览仍然有效。
    let planned = preview(&iso, &FILES);
    fs::write(&config, "{\"numStartups\": 2, \"mcpServers\": {}}\n").unwrap();
    let done = confirm_preview(&iso, &FILES, &planned, &[]);
    assert_eq!(
        item(&done, "files@claudeCode")["result"],
        "succeeded",
        "{done}"
    );
    assert_eq!(read_json(&config)["numStartups"], 2);

    // 等待批准期间也一样。
    library(&iso, 2);
    let submit = |iso: &Path| {
        let id = preview(iso, &FILES)["previewId"]
            .as_str()
            .unwrap()
            .to_string();
        let args = [&FILES[..], &["--preview-id", &id]].concat();
        let pending = json_stdout(&distribute(iso, &args), "登记申请");
        assert_eq!(pending["status"], "pendingApproval", "{pending}");
        pending["approval"]["id"].as_str().unwrap().to_string()
    };
    let request = submit(&iso);
    let text = fs::read_to_string(&config).unwrap();
    fs::write(
        &config,
        text.replace("\"numStartups\": 2", "\"numStartups\": 3"),
    )
    .unwrap();
    let approved = confirm::approve(&iso, &request);
    let done = &approved["result"];
    assert_eq!(
        item(done, "files@claudeCode")["result"],
        "succeeded",
        "{approved}"
    );
    assert_eq!(read_json(&config)["numStartups"], 3);

    // MCP 段变了：要重新确认，一个字节都不写。
    library(&iso, 1);
    let request = submit(&iso);
    let text = fs::read_to_string(&config).unwrap();
    let edited = text.replace(
        "\"mcpServers\": {",
        "\"mcpServers\": {\"late\": {\"command\": \"x\"},",
    );
    assert_ne!(edited, text);
    fs::write(&config, &edited).unwrap();
    let refused = confirm::approve(&iso, &request);
    let error = refused["error"].as_str().unwrap_or_default();
    assert!(error.contains("变化"), "{refused}");
    assert_eq!(fs::read_to_string(&config).unwrap(), edited);
}

#[test]
fn a_tool_that_does_not_expand_references_needs_an_explicit_yes() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let config = native(app_config_dir(&iso).join("Trae/User/mcp.json"));
    write_file(&config, "{\n  \"mcpServers\": {}\n}\n");
    add_agent(&iso, &["trae"]);
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"web": {
            "type": "http",
            "url": "https://web.example.invalid/mcp",
            "headers": {"X-Team": "docs", "Authorization": "Bearer ${SM156_T}"}
        }}}),
    );
    let args = ["--target", "web=trae"];
    let secret = "FAKE-sm156-real-value";
    let set = [("SM156_T", secret)];
    let mut shown = Vec::new();

    // 没有设置变量：拦住，说清是哪个变量。
    let planned = with_env(&iso, &args, &[], false);
    let unset = item(&planned, "web@trae");
    assert_eq!(unset["status"], "blocked", "{planned}");
    assert_eq!(
        unset["reason"],
        "Trae 不会展开 headers.Authorization 里的环境变量引用，本机又没有设置 SM156_T，没法写入真实值"
    );

    // 设置了：说明会明文写入，默认不勾选。
    let planned = with_env(&iso, &args, &set, false);
    let ask = item(&planned, "web@trae");
    assert_eq!(
        (&ask["status"], &ask["selectable"]),
        (&json!("ready"), &json!(true))
    );
    assert_eq!(ask["defaultSelected"], false, "{planned}");
    assert_eq!(ask["plaintextFields"], json!(["headers.Authorization"]));
    assert_eq!(
        ask["warning"],
        "将明文写入密钥到配置文件：Trae 不会展开 headers.Authorization 里的环境变量引用，勾选后会写入 SM156_T 的真实值"
    );
    let id = planned["previewId"].as_str().unwrap().to_string();
    shown.push(planned.clone());

    // 不勾选就不写。
    let args_with_id = [&args[..], &["--preview-id", &id]].concat();
    let done = with_env(&iso, &args_with_id, &set, true);
    assert_eq!(item(&done, "web@trae")["result"], "skipped", "{done}");
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        "{\n  \"mcpServers\": {}\n}\n"
    );

    // 勾选了也还要本人批准，理由里写明明文。
    let chosen = [&args_with_id[..], &["--select", "web@trae"]].concat();
    let pending = with_env(&iso, &chosen, &set, false);
    let reasons = pending["approval"]["reasons"].to_string();
    assert!(
        reasons.contains("Trae 的配置文件会明文写入 MCP 服务「web」的 headers.Authorization"),
        "{pending}"
    );
    shown.push(pending);
    let requests = run_with_env(&["change-requests", "--json"], &iso, &set);
    shown.push(json_stdout(&requests, "change-requests"));
    let done = with_env(&iso, &chosen, &set, true);
    assert_eq!(item(&done, "web@trae")["result"], "succeeded", "{done}");
    shown.push(done);
    let entry = &read_json(&config)["mcpServers"]["web"];
    assert_eq!(
        entry["headers"]["Authorization"],
        json!(format!("Bearer {secret}"))
    );

    // 再看一次已是最新；换了密钥就提示重写，仍然不默认勾选。
    let same = with_env(&iso, &args, &set, false);
    assert_eq!(item(&same, "web@trae")["status"], "unchanged", "{same}");
    shown.push(same);
    let rotated = with_env(&iso, &args, &[("SM156_T", "FAKE-sm156-rotated")], false);
    let again = item(&rotated, "web@trae");
    assert_eq!(
        (&again["action"], &again["status"]),
        (&json!("update"), &json!("ready"))
    );
    assert_eq!(again["defaultSelected"], false, "{rotated}");
    shown.push(rotated);

    for value in shown {
        let text = value.to_string();
        assert!(
            !text.contains(secret) && !text.contains("FAKE-sm156-rotated"),
            "{text}"
        );
    }
    let kept = files_under(&iso)
        .into_iter()
        .filter(|(path, _)| *path != config);
    for (path, bytes) in kept {
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains(secret), "{} 里有密钥", path.display());
    }
}

#[test]
fn writing_claude_code_names_the_tools_that_read_it_too() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    claude_code(&iso, "{}\n");
    library(&iso, 1);
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"events": {"type": "sse", "url": "https://events.example.invalid/sse"}}}),
    );
    let args = [&FILES[..], &["--target", "events=claudeCode"]].concat();
    let planned = preview(&iso, &args);
    assert!(
        item(&planned, "files@claudeCode")["notes"].is_null(),
        "{planned}"
    );

    let devin = if cfg!(windows) {
        app_config_dir(&iso).join("devin")
    } else {
        iso.join("home/.config/devin")
    };
    fs::create_dir_all(devin).unwrap();
    fs::create_dir_all(iso.join("home/.config/mimocode")).unwrap();
    let planned = preview(&iso, &args);
    assert_eq!(
        item(&planned, "files@claudeCode")["notes"],
        json!(["Devin CLI、MiMo Code 也会读这份配置，会一起变化"])
    );
    assert_eq!(
        item(&planned, "events@claudeCode")["notes"],
        json!(["Devin CLI 也会读这份配置，会一起变化"]),
        "MiMo Code 不支持 SSE"
    );
}

#[test]
fn some_targets_are_refused_with_a_reason() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    let home = iso.join("home");
    let commented = "{\n  // 我的注释\n  \"mcpServers\": {}\n}\n";
    let config = claude_code(&iso, commented);
    library(&iso, 1);
    add_library_mcp(
        &iso,
        &json!({"mcpServers": {"workspace": {"command": "x"}}}),
    );
    let reason = |args: &[&str], id: &str| {
        let planned = preview(&iso, args);
        let shown = item(&planned, id);
        assert_eq!(shown["status"], "blocked", "{planned}");
        assert_eq!(shown["selectable"], false, "{planned}");
        shown["reason"].as_str().unwrap().to_string()
    };

    assert_eq!(
        reason(&FILES, "files@claudeCode"),
        "Claude Code 只认标准 JSON，文件里有注释或多余的逗号，它自己也读不了；先改好再写入"
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), commented);
    fs::write(&config, "{}\n").unwrap();
    assert_eq!(
        reason(
            &["--target", "workspace=claudeCode"],
            "workspace@claudeCode"
        ),
        "workspace 是 Claude Code 的保留名，写了也不会加载；请换个名字"
    );

    // 工具没装：不替它新建配置。
    add_agent(&iso, &["codex"]);
    let codex = home.join(".codex");
    let _ = fs::remove_dir_all(&codex);
    assert_eq!(
        reason(&["--target", "files=codex"], "files@codex"),
        "没有检测到已安装的 Codex，不新建配置文件"
    );
    assert!(!codex.join("config.toml").exists());

    // OpenCode 会合并两个文件：另一个文件里已有同名服务。
    let dir = home.join(".config/opencode");
    write_file(
        &dir.join("opencode.json"),
        "{\"mcp\": {\"files\": {\"type\": \"local\", \"command\": [\"mine\"]}}}\n",
    );
    write_file(&dir.join("opencode.jsonc"), "{}\n");
    add_agent(&iso, &["opencode"]);
    assert_eq!(
        reason(&["--target", "files=opencode"], "files@opencode"),
        "OpenCode 会把 opencode.jsonc 和 opencode.json 合并着读，opencode.json 里已有同名条目"
    );
}

/// 人看的输出也要有这些提醒。
#[test]
fn the_text_output_shows_notes_and_backups() {
    let temp = tempfile::tempdir().unwrap();
    let iso = ready_instance(temp.path());
    claude_code(&iso, "{}\n");
    fs::create_dir_all(iso.join("home/.config/mimocode")).unwrap();
    library(&iso, 1);
    let all = [&["library-mcp-distribute"], &FILES[..]].concat();
    let text = stdout_text(&run(&all, &iso));
    assert!(
        text.contains("注意：MiMo Code 也会读这份配置，会一起变化"),
        "{text}"
    );
    write(&iso, &FILES, "files@claudeCode");
    let text = stdout_text(&run(&["library-mcp-backups"], &iso));
    assert!(text.contains(".claude.json"), "{text}");
}
