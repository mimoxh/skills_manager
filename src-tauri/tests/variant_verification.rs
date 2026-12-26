//! 工单 10：资源库修订按目标隔离加载验证。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/harness_program.rs"]
mod harness_program;
use harness_program::on_path;

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

use serde_json::{json, Value};
use skill_sync_manager_lib::harness::{preset_locations, PlatformRoots};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";

const PDF_SKILL_MD: &str =
    "---\nname: pdf-tools\ndescription: PDF 工具\nversion: \"1.2.0\"\n---\n\n正文。\n";
const PDF_RUN_TXT: &str = "run-script-bytes\n";
const NOTE_SKILL_MD: &str = "---\nname: note-taker\ndescription: 笔记\n---\n\n# Note\n";
const EXEC_SKILL_MD: &str = "---\nname: exec-skill\ndescription: Synthetic skill with a bundled script.\n---\n\n# Exec skill\n\nContext: !`sh scripts/run.sh`\n";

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

#[allow(dead_code)]
#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Symlink(String),
}

/// 不跟随符号链接的完整快照：文件 → 字节，符号链接 → 链接目标，目录 → 标记。
#[allow(dead_code)]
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

    let codex_skills = iso.join("home/.codex/skills");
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

/// 按 npm 在 Windows 上的布局放一个假 Codex：无扩展名的 sh 脚本旁边是 codex.cmd，
/// 输出里除了本次隔离目录，还有一个用户目录下的技能根。返回要放进 PATH 的目录。
#[cfg(windows)]
fn fake_npm_codex(iso: &Path) -> String {
    let bin = iso.join("npm-bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("codex"), "#!/bin/sh\nexec node codex.js\n").unwrap();
    let user_root = iso.join("person/.agents/skills");
    write_skill(
        &user_root.join("private-notes"),
        "---\nname: private-notes\ndescription: Private.\n---\n\nP\n",
        &[],
    );
    fs::write(
        bin.join("codex.cmd"),
        "@echo off\r\nif \"%~1\"==\"--version\" (echo codex-cli 0.0.0-fake& exit /b 0)\r\n\"%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -NoProfile -ExecutionPolicy Bypass -File \"%~dp0out.ps1\"\r\n",
    )
    .unwrap();
    fs::write(
        bin.join("out.ps1"),
        format!(
            "$t = \"<skills_instructions>`n- ``r0`` = ``$env:CODEX_HOME\\skills```n- ``r1`` = ``{}```n\"\r\nforeach ($d in Get-ChildItem \"$env:CODEX_HOME\\skills\" -Directory) {{ $t += \"- $($d.Name): Demo (file: r0/$($d.Name)/SKILL.md)`n\" }}\r\n$t += \"- private-notes: Private (file: r1/private-notes/SKILL.md)`n\"\r\nConvertTo-Json -Depth 5 @(@{{ content = @(@{{ text = $t }}) }})\r\n",
            user_root.display()
        ),
    )
    .unwrap();
    bin.to_string_lossy().to_string()
}

/// npm 装的 Codex 在同一目录里既有 sh 脚本又有 codex.cmd，Windows 上只有后者能运行。
/// Codex 在 Windows 上不认改写的用户目录，会把本人其他技能一并列出；这些名称
/// 不属于本次验证，不能写进验证结果（验证结果会同步到其他设备）。
#[cfg(windows)]
#[test]
fn codex_verification_runs_the_windows_launcher_and_records_only_the_isolated_skill() {
    let fix = fixture();
    migrate(&fix.iso);
    let path = fake_npm_codex(&fix.iso);
    let dir = fix.iso.join("inbox/lonely-skill");
    write_skill(
        &dir,
        "---\nname: lonely-skill\ndescription: Lonely.\n---\n\nL\n",
        &[],
    );
    let revision = add_skill(&fix.iso, &dir, None)["revision"]
        .as_str()
        .expect("revision")
        .to_string();

    let out = verify_revision_with_env(&fix.iso, &revision, "codex", &[("PATH", path.as_str())]);

    assert_eq!(
        out["load"]["harnessVersion"], "codex-cli 0.0.0-fake",
        "{out}"
    );
    assert_eq!(out["load"]["status"], "recognized", "{out}");
    assert_eq!(out["status"], "passed", "{out}");
    assert_eq!(out["load"]["skills"], json!(["lonely-skill"]));
    let mut stored = Vec::new();
    for (path, _) in full_snapshot(&fix.iso.join("data"), &[]) {
        if let Ok(text) = fs::read_to_string(fix.iso.join("data").join(&path)) {
            if text.contains("private-notes") {
                stored.push(path);
            }
        }
    }
    assert!(
        stored.is_empty(),
        "本人其他技能的名称不应留在数据目录：{stored:?}"
    );
}

/// Claude Code 会从工作目录逐级向上找项目技能，而验证目录就在用户主目录下面：
/// 不限定来源时，本人已有的同名技能会让没被加载的修订误判为通过。
/// 假 Claude 照这个规则行事：只有限定为用户来源时才不看上级目录。
#[cfg(windows)]
#[test]
fn claude_verification_ignores_skills_found_above_the_isolated_run() {
    let fix = fixture();
    migrate(&fix.iso);
    let bin = fix.iso.join("claude-bin");
    fs::create_dir_all(&bin).unwrap();
    let line = |skills: &str| {
        format!(
            r#"echo {{"type":"system","subtype":"init","claude_code_version":"0.0.0-fake","skills":[{skills}]}}"#
        )
    };
    let script = format!(
        "@echo off\r\nif \"%~1\"==\"--version\" (echo 0.0.0-fake& exit /b 0)\r\necho %* | \"%SystemRoot%\\System32\\findstr.exe\" /c:\"--setting-sources user\" >nul && ({}) || ({})\r\n",
        line(""),
        line("\"lonely-skill\""),
    );
    fs::write(bin.join("claude.cmd"), script).unwrap();
    let dir = fix.iso.join("inbox/lonely-skill");
    write_skill(
        &dir,
        "---\nname: lonely-skill\ndescription: Lonely.\n---\n\nL\n",
        &[],
    );
    let revision = add_skill(&fix.iso, &dir, None)["revision"]
        .as_str()
        .expect("revision")
        .to_string();

    let path = bin.to_string_lossy().to_string();
    let out = verify_revision_with_env(&fix.iso, &revision, "claudeCode", &[("PATH", &path)]);

    assert_eq!(out["load"]["status"], "notRecognized", "{out}");
    assert_eq!(out["status"], "failed", "{out}");
}

/// 只检查 PATH 项中是否存在这个文件，绝不执行它。
#[test]
fn codex_verification_flags_executable_does_not_run_script_and_records_result() {
    let fix = fixture();
    migrate(&fix.iso);
    let skill_dir = fix.iso.join("inbox/exec-skill");
    write_skill(&skill_dir, EXEC_SKILL_MD, &[]);
    let script = skill_dir.join("scripts/run.sh");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(
        &script,
        format!(
            "#!/bin/sh\ntouch '{}'\n",
            fix.iso.join("SCRIPT_RAN").display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }

    let source = skill_dir.to_string_lossy().to_string();
    let add_output = confirm::write(|| run(&["library-add", &source, "--json"], &fix.iso));
    let add = json_stdout(&add_output, "library-add exec-skill");
    assert_eq!(add["status"], "added");
    let revision = add["revision"].as_str().expect("revision").to_string();

    let verify_output = confirm::write(|| {
        run(
            &["library-verify", &revision, "--target", "codex", "--json"],
            &fix.iso,
        )
    });
    let out = json_stdout(&verify_output, "library-verify codex");

    assert!(!fix.iso.join("SCRIPT_RAN").exists(), "附带脚本不应执行");
    assert_eq!(out["revision"], json!(revision));
    assert_eq!(out["target"], "codex");
    assert_eq!(out["targetName"], "Codex");
    assert_eq!(out["method"], "automatic");
    assert_eq!(out["recorded"], true);
    assert_eq!(out["structure"], json!({"ok":true,"reasons":[]}));
    assert!(out["content"]["previousRevision"].is_null());
    assert_eq!(
        out["content"]["flags"],
        json!([{"path":"scripts/run.sh","kinds":["executable"],"change":"added"}])
    );

    let codex_available = on_path("codex");
    if codex_available {
        assert_eq!(out["status"], "passed");
        assert_eq!(out["load"]["status"], "recognized");
        assert_eq!(out["load"]["harness"], "codex");
        assert_eq!(out["load"]["skills"], json!(["exec-skill"]));
        let version = out["load"]["harnessVersion"]
            .as_str()
            .expect("Codex harnessVersion");
        assert!(
            version.starts_with("codex-cli"),
            "Codex 版本应以 codex-cli 开头：{version}"
        );
    } else {
        eprintln!("T4 未验证：本机没有 codex");
        assert_eq!(out["status"], "unverified");
        assert_eq!(out["load"]["status"], "unverified");
    }

    let show_output = run(&["library-show", "exec-skill", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show exec-skill");
    let revisions = show["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("revisions");
    let entry = revisions
        .iter()
        .find(|entry| entry["revision"] == json!(revision))
        .expect("详情应含验证过的修订");
    let verifications = entry["verifications"].as_array().expect("verifications");
    assert_eq!(verifications.len(), 1);
    assert_eq!(verifications[0]["target"], "codex");
    assert_eq!(verifications[0]["status"], out["status"]);
    assert_eq!(verifications[0]["method"], "automatic");
    assert_eq!(verifications[0]["targetConfigured"], true);
    assert!(
        verifications[0]["recordedAt"]
            .as_str()
            .is_some_and(|value| !value.is_empty()),
        "recordedAt 应为非空字符串"
    );

    let runs = fix.iso.join("data/verification/runs");
    assert!(
        !runs.exists() || fs::read_dir(&runs).unwrap().next().is_none(),
        "运行目录应删除或为空：{}",
        runs.display()
    );
    assert!(
        !fix.iso.join("SCRIPT_RAN").exists(),
        "结束时附带脚本也不应执行"
    );
}

fn add_skill(iso: &Path, dir: &Path, skill: Option<&str>) -> Value {
    let source = dir.to_string_lossy().to_string();
    let mut args = vec!["library-add", source.as_str()];
    if let Some(skill) = skill {
        args.extend(["--skill", skill]);
    }
    args.push("--json");
    let output = confirm::write(|| run(&args, iso));
    json_stdout(&output, "library-add")
}

fn verify_revision(iso: &Path, revision: &str, target: &str) -> Value {
    let output = confirm::write(|| {
        run(
            &["library-verify", revision, "--target", target, "--json"],
            iso,
        )
    });
    json_stdout(&output, "library-verify")
}

fn assert_failed_structure_verification(
    iso: &Path,
    revision: &str,
    skill: &str,
    expected: Value,
) -> Value {
    let out = verify_revision(iso, revision, "codex");
    assert_eq!(out["status"], "failed");
    if expected["reasons"]
        .as_array()
        .is_some_and(|reasons| reasons.is_empty())
    {
        assert_eq!(out["structure"]["ok"], false);
    } else {
        assert_eq!(out["structure"], expected);
    }
    assert_eq!(out["load"]["status"], "skipped");
    assert_eq!(out["recorded"], true);

    let show_output = run(&["library-show", skill, "--json"], iso);
    let show = json_stdout(&show_output, "library-show");
    let revisions = show["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("revisions");
    let entry = revisions
        .iter()
        .find(|entry| entry["revision"] == json!(revision))
        .expect("详情应含验证过的修订");
    let verifications = entry["verifications"].as_array().expect("verifications");
    assert!(verifications.iter().any(
        |verification| verification["target"] == "codex" && verification["status"] == "failed"
    ));
    out
}

#[test]
fn structure_check_fails_and_lists_reasons() {
    let fix = fixture();
    migrate(&fix.iso);

    let no_doc = fix.iso.join("inbox/no-doc");
    fs::create_dir_all(&no_doc).unwrap();
    fs::write(
        no_doc.join("skill.json"),
        "{\"name\":\"no-doc\",\"description\":\"x\"}",
    )
    .unwrap();
    let add = add_skill(&fix.iso, &no_doc, None);
    assert_failed_structure_verification(
        &fix.iso,
        add["revision"].as_str().unwrap(),
        add["skill"].as_str().unwrap(),
        json!({"ok":false,"reasons":["缺少技能说明 SKILL.md"]}),
    );

    let no_meta = fix.iso.join("inbox/no-meta");
    write_skill(&no_meta, "# No metadata\n\nBody.\n", &[]);
    let add = add_skill(&fix.iso, &no_meta, None);
    assert_failed_structure_verification(
        &fix.iso,
        add["revision"].as_str().unwrap(),
        add["skill"].as_str().unwrap(),
        json!({"ok":false,"reasons":["SKILL.md 缺少元数据（YAML frontmatter）"]}),
    );

    let bad_yaml = fix.iso.join("inbox/bad-yaml");
    write_skill(
        &bad_yaml,
        "---\nname: [unclosed\ndescription: x\n---\n\nBody.\n",
        &[],
    );
    let add = add_skill(&fix.iso, &bad_yaml, None);
    let out = assert_failed_structure_verification(
        &fix.iso,
        add["revision"].as_str().unwrap(),
        add["skill"].as_str().unwrap(),
        json!({"ok":false,"reasons":[]}),
    );
    let reasons = out["structure"]["reasons"].as_array().expect("reasons");
    assert_eq!(reasons.len(), 1);
    assert!(
        reasons[0]
            .as_str()
            .is_some_and(|reason| reason.starts_with("元数据格式错误：")),
        "bad-yaml 原因应以元数据格式错误开头：{reasons:?}"
    );

    let no_fields = fix.iso.join("inbox/no-fields");
    write_skill(&no_fields, "---\nversion: \"1.0.0\"\n---\n\nBody.\n", &[]);
    let add = add_skill(&fix.iso, &no_fields, None);
    let revision = add["revision"].as_str().unwrap().to_string();
    let skill = add["skill"].as_str().unwrap().to_string();
    assert_failed_structure_verification(
        &fix.iso,
        &revision,
        &skill,
        json!({"ok":false,"reasons":["元数据缺少 name","元数据缺少 description"]}),
    );

    let human_output = confirm::write(|| {
        run(
            &["library-verify", &revision, "--target", "codex"],
            &fix.iso,
        )
    });
    assert!(
        human_output.status.success(),
        "人类输出 library-verify 应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let stdout = String::from_utf8_lossy(&human_output.stdout);
    assert!(stdout.contains("结构检查：未通过"), "stdout: {stdout}");
    assert!(stdout.contains("  - 元数据缺少 name"), "stdout: {stdout}");
    assert!(
        stdout.contains("加载：跳过（结构检查未通过）"),
        "stdout: {stdout}"
    );
}

fn tool_kit_skill_md(description: &str, version: &str) -> String {
    format!("---\nname: tool-kit\ndescription: {description}\nversion: \"{version}\"\n---\n\nv1\n")
}

fn write_tool_kit(root: &Path, skill_md: &str, script: &str, notes: &str, include_sensitive: bool) {
    write_skill(
        root,
        skill_md,
        &[("scripts/run.sh", script), ("notes.txt", notes)],
    );
    if include_sensitive {
        fs::write(root.join(".env"), "API_TOKEN=placeholder-not-a-secret\n").unwrap();
        let pem = root.join("certs/server.pem");
        fs::create_dir_all(pem.parent().unwrap()).unwrap();
        fs::write(
            pem,
            "-----BEGIN CERTIFICATE-----\nplaceholder\n-----END CERTIFICATE-----\n",
        )
        .unwrap();
        let tool = root.join("bin/tool");
        fs::create_dir_all(tool.parent().unwrap()).unwrap();
        fs::write(tool, b"\x7fELF\x02\x01\x01\x00placeholder").unwrap();
    }
}

fn assert_cursor_pending(out: &Value) {
    assert_eq!(out["status"], "pending");
    assert_eq!(out["recorded"], false);
    assert_eq!(out["load"]["status"], "manual");
}

#[test]
fn content_check_flags_new_or_changed_sensitive_and_executable_files() {
    let fix = fixture();
    migrate(&fix.iso);

    let rev1_dir = fix.iso.join("inbox/tool-kit-1");
    write_tool_kit(
        &rev1_dir,
        &tool_kit_skill_md("Tool kit v1.", "1.0.0"),
        "#!/bin/sh\necho v1\n",
        "notes\n",
        false,
    );
    let add1 = add_skill(&fix.iso, &rev1_dir, None);
    assert_eq!(add1["skill"], "tool-kit");
    let r1 = add1["revision"].as_str().expect("R1").to_string();
    let out1 = verify_revision(&fix.iso, &r1, "cursor");
    assert_cursor_pending(&out1);
    assert!(out1["content"]["previousRevision"].is_null());
    assert_eq!(
        out1["content"]["flags"],
        json!([{"path":"scripts/run.sh","kinds":["executable"],"change":"added"}])
    );

    let rev2_dir = fix.iso.join("inbox/tool-kit-2");
    write_tool_kit(
        &rev2_dir,
        &tool_kit_skill_md("Tool kit v2.", "1.1.0"),
        "#!/bin/sh\necho v2\n",
        "notes\n",
        true,
    );
    let add2 = add_skill(&fix.iso, &rev2_dir, Some("tool-kit"));
    let r2 = add2["revision"].as_str().expect("R2").to_string();
    let out2 = verify_revision(&fix.iso, &r2, "cursor");
    assert_cursor_pending(&out2);
    assert_eq!(out2["content"]["previousRevision"], json!(r1));
    assert_eq!(
        out2["content"]["flags"],
        json!([
            {"path":".env","kinds":["sensitive"],"change":"added"},
            {"path":"bin/tool","kinds":["executable"],"change":"added"},
            {"path":"certs/server.pem","kinds":["sensitive"],"change":"added"},
            {"path":"scripts/run.sh","kinds":["executable"],"change":"changed"}
        ])
    );

    let rev3_dir = fix.iso.join("inbox/tool-kit-3");
    write_tool_kit(
        &rev3_dir,
        &tool_kit_skill_md("Tool kit v2.", "1.2.0"),
        "#!/bin/sh\necho v2\n",
        "notes v3\n",
        true,
    );
    let add3 = add_skill(&fix.iso, &rev3_dir, Some("tool-kit"));
    let r3 = add3["revision"].as_str().expect("R3").to_string();
    let out3 = verify_revision(&fix.iso, &r3, "cursor");
    assert_cursor_pending(&out3);
    assert_eq!(out3["content"]["previousRevision"], json!(r2));
    assert_eq!(out3["content"]["flags"], json!([]));

    let human_output = run(&["library-verify", &r2, "--target", "cursor"], &fix.iso);
    assert!(
        human_output.status.success(),
        "人类输出 library-verify 应成功：{}",
        String::from_utf8_lossy(&human_output.stderr)
    );
    let stdout = String::from_utf8_lossy(&human_output.stdout);
    assert!(
        stdout.contains("  - [新增] .env  敏感文件"),
        "stdout: {stdout}"
    );
    assert!(
        stdout.contains("  - [变化] scripts/run.sh  可执行文件"),
        "stdout: {stdout}"
    );
}

fn write_exec_skill_with_script(iso: &Path) -> PathBuf {
    let skill_dir = iso.join("inbox/exec-skill");
    write_skill(&skill_dir, EXEC_SKILL_MD, &[]);
    let script = skill_dir.join("scripts/run.sh");
    fs::create_dir_all(script.parent().unwrap()).unwrap();
    fs::write(
        &script,
        format!("#!/bin/sh\ntouch '{}'\n", iso.join("SCRIPT_RAN").display()),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    skill_dir
}

#[test]
fn claude_code_verification_recognizes_skill_without_running_scripts() {
    let fix = fixture();
    migrate(&fix.iso);
    let skill_dir = write_exec_skill_with_script(&fix.iso);

    let add = add_skill(&fix.iso, &skill_dir, None);
    assert_eq!(add["status"], "added");
    let revision = add["revision"].as_str().expect("revision").to_string();
    let out = verify_revision(&fix.iso, &revision, "claudeCode");

    assert!(!fix.iso.join("SCRIPT_RAN").exists(), "附带脚本不应执行");
    assert_eq!(out["revision"], json!(revision));
    assert_eq!(out["target"], "claudeCode");
    assert_eq!(out["targetName"], "Claude Code");
    assert_eq!(out["method"], "automatic");
    assert_eq!(out["recorded"], true);
    assert_eq!(out["structure"], json!({"ok":true,"reasons":[]}));
    assert!(out["content"]["previousRevision"].is_null());
    assert_eq!(
        out["content"]["flags"],
        json!([{"path":"scripts/run.sh","kinds":["executable"],"change":"added"}])
    );

    if on_path("claude") {
        assert_eq!(out["status"], "passed");
        assert_eq!(out["load"]["status"], "recognized");
        assert_eq!(out["load"]["harness"], "claudeCode");
        assert_eq!(out["load"]["skills"], json!(["exec-skill"]));
        let version = out["load"]["harnessVersion"]
            .as_str()
            .expect("Claude Code harnessVersion");
        assert!(
            !version.is_empty() && version.contains("Claude Code"),
            "Claude Code 版本应为非空且含 Claude Code：{version}"
        );
    } else {
        eprintln!("T4 未验证：本机没有 claude");
        assert_eq!(out["status"], "unverified");
        assert_eq!(out["load"]["status"], "unverified");
    }

    let show_output = run(&["library-show", "exec-skill", "--json"], &fix.iso);
    let show = json_stdout(&show_output, "library-show exec-skill");
    let revisions = show["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("revisions");
    let entry = revisions
        .iter()
        .find(|entry| entry["revision"] == json!(revision))
        .expect("详情应含验证过的修订");
    let verifications = entry["verifications"].as_array().expect("verifications");
    assert!(verifications
        .iter()
        .any(|verification| verification["target"] == "claudeCode"
            && verification["status"] == out["status"]));

    let runs = fix.iso.join("data/verification/runs");
    assert!(
        !runs.exists() || fs::read_dir(&runs).unwrap().next().is_none(),
        "运行目录应删除或为空：{}",
        runs.display()
    );
    assert!(
        !fix.iso.join("SCRIPT_RAN").exists(),
        "结束时附带脚本也不应执行"
    );
}

fn spawn_product(args: &[&str], iso: &Path) -> std::process::Child {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT");
    // 先原样调用取得确认码，真正的验证仍然并行运行。
    let code = confirm::code_of(&command.output().expect("启动程序失败"));
    command
        .args(["--confirm-code", &code])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    command.spawn().expect("启动程序失败")
}

fn revision_verification_targets(iso: &Path, skill: &str, revision: &str) -> Vec<String> {
    let show_output = run(&["library-show", skill, "--json"], iso);
    let show = json_stdout(&show_output, "library-show");
    let revisions = show["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("revisions");
    let entry = revisions
        .iter()
        .find(|entry| entry["revision"] == json!(revision))
        .expect("详情应含验证过的修订");
    entry["verifications"]
        .as_array()
        .expect("verifications")
        .iter()
        .map(|verification| verification["target"].as_str().expect("target").to_string())
        .collect()
}

#[test]
fn isolated_loads_do_not_interfere_across_revisions_and_targets() {
    let fix = fixture();
    migrate(&fix.iso);

    let alpha_dir = fix.iso.join("inbox/alpha-skill");
    write_skill(
        &alpha_dir,
        "---\nname: alpha-skill\ndescription: Alpha.\n---\n\nA\n",
        &[],
    );
    let beta_dir = fix.iso.join("inbox/beta-skill");
    write_skill(
        &beta_dir,
        "---\nname: beta-skill\ndescription: Beta.\n---\n\nB\n",
        &[],
    );
    let alpha = add_skill(&fix.iso, &alpha_dir, None);
    let beta = add_skill(&fix.iso, &beta_dir, None);
    let ra = alpha["revision"].as_str().expect("RA").to_string();
    let rb = beta["revision"].as_str().expect("RB").to_string();

    let jobs = [
        ("alpha-codex", ra.as_str(), "codex"),
        ("beta-codex", rb.as_str(), "codex"),
        ("alpha-claude", ra.as_str(), "claudeCode"),
    ];
    let children: Vec<_> = jobs
        .iter()
        .map(|(label, revision, target)| {
            (
                *label,
                spawn_product(
                    &["library-verify", revision, "--target", target, "--json"],
                    &fix.iso,
                ),
            )
        })
        .collect();
    let mut outputs = BTreeMap::new();
    for (label, child) in children {
        let output = child.wait_with_output().expect("等待验证程序失败");
        outputs.insert(
            label,
            json_stdout(&output, &format!("library-verify {label}")),
        );
    }

    if on_path("codex") {
        assert_eq!(outputs["alpha-codex"]["status"], "passed");
        assert_eq!(
            outputs["alpha-codex"]["load"]["skills"],
            json!(["alpha-skill"])
        );
        assert_eq!(outputs["beta-codex"]["status"], "passed");
        assert_eq!(
            outputs["beta-codex"]["load"]["skills"],
            json!(["beta-skill"])
        );
    } else {
        eprintln!("T4 未验证：本机没有 codex");
        assert_eq!(outputs["alpha-codex"]["status"], "unverified");
        assert_eq!(outputs["beta-codex"]["status"], "unverified");
    }

    if on_path("claude") {
        assert_eq!(outputs["alpha-claude"]["status"], "passed");
        assert_eq!(
            outputs["alpha-claude"]["load"]["skills"],
            json!(["alpha-skill"])
        );
        assert_eq!(outputs["alpha-claude"]["load"]["harness"], "claudeCode");
    } else {
        eprintln!("T4 未验证：本机没有 claude");
        assert_eq!(outputs["alpha-claude"]["status"], "unverified");
    }

    assert_eq!(
        revision_verification_targets(&fix.iso, "alpha-skill", &ra),
        vec!["claudeCode".to_string(), "codex".to_string()]
    );
    assert_eq!(
        revision_verification_targets(&fix.iso, "beta-skill", &rb),
        vec!["codex".to_string()]
    );

    let runs = fix.iso.join("data/verification/runs");
    assert!(
        !runs.exists() || fs::read_dir(&runs).unwrap().next().is_none(),
        "运行目录应删除或为空：{}",
        runs.display()
    );
    assert!(
        !fix.iso.join("data/library/.verifications.lock").exists(),
        "不应留下验证记录锁"
    );
}

fn verification_entries(iso: &Path, skill: &str, revision: &str) -> Vec<Value> {
    let show_output = run(&["library-show", skill, "--json"], iso);
    let show = json_stdout(&show_output, "library-show");
    let revisions = show["variants"][0]["versions"][0]["revisions"]
        .as_array()
        .expect("revisions");
    let entry = revisions
        .iter()
        .find(|entry| entry["revision"] == json!(revision))
        .expect("详情应含修订");
    entry["verifications"]
        .as_array()
        .expect("verifications")
        .clone()
}

#[test]
fn custom_harness_shows_manual_steps_and_records_manual_pass() {
    let fix = fixture();
    migrate(&fix.iso);

    let manual_dir = fix.iso.join("inbox/manual-skill");
    write_skill(
        &manual_dir,
        "---\nname: manual-skill\ndescription: Manual.\n---\n\nM\n",
        &[],
    );
    let add = add_skill(&fix.iso, &manual_dir, None);
    let revision = add["revision"].as_str().expect("revision").to_string();
    let broken_dir = fix.iso.join("inbox/broken-manual");
    write_skill(&broken_dir, "# x\n", &[]);
    let broken_add = add_skill(&fix.iso, &broken_dir, None);
    let broken_revision = broken_add["revision"].as_str().expect("RB").to_string();
    let broken_skill = broken_add["skill"]
        .as_str()
        .expect("broken skill")
        .to_string();

    let skills_path = fix.iso.join("home/mytool/skills");
    let skills_path_text = skills_path.to_string_lossy().to_string();
    let add_agent_output = confirm::write(|| {
        run(
            &[
                "add-agent",
                "custom",
                "--name",
                "MyTool",
                "--path",
                &skills_path_text,
                "--json",
            ],
            &fix.iso,
        )
    });
    let add_agent = json_stdout(&add_agent_output, "add-agent custom");
    let id = add_agent["id"]
        .as_str()
        .map(str::to_string)
        .unwrap_or_else(|| {
            let agents_output = run(&["list-agents", "--json"], &fix.iso);
            let agents = json_stdout(&agents_output, "list-agents");
            agents
                .as_array()
                .expect("agents")
                .iter()
                .find(|agent| agent["name"] == "MyTool")
                .expect("MyTool")["id"]
                .as_str()
                .expect("id")
                .to_string()
        });

    let pending = verify_revision(&fix.iso, &revision, &id);
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["method"], "manual");
    assert_eq!(pending["recorded"], false);
    assert_eq!(pending["target"], json!(format!("custom:{id}")));
    assert_eq!(pending["targetName"], "MyTool");
    assert_eq!(pending["structure"]["ok"], true);
    assert_eq!(pending["load"]["status"], "manual");
    let steps = pending["steps"].as_array().expect("steps");
    assert_eq!(steps.len(), 4);
    assert!(steps
        .iter()
        .all(|step| step.as_str().is_some_and(|s| !s.is_empty())));
    assert!(
        steps[3]
            .as_str()
            .unwrap()
            .contains(&format!("--target {id} --manual passed|failed")),
        "步骤 4：{}",
        steps[3]
    );
    assert!(
        steps[1].as_str().unwrap().contains(&format!(
            "{}/manual-skill",
            skills_path_text.trim_end_matches('/')
        )),
        "步骤 2：{}",
        steps[1]
    );
    assert!(verification_entries(&fix.iso, "manual-skill", &revision).is_empty());

    let target_key = format!("custom:{id}");
    let passed_output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                &target_key,
                "--manual",
                "passed",
                "--note",
                "已在 MyTool 中确认",
                "--json",
            ],
            &fix.iso,
        )
    });
    let passed = json_stdout(&passed_output, "manual passed");
    assert_eq!(passed["status"], "passed");
    assert_eq!(passed["method"], "manual");
    assert_eq!(passed["recorded"], true);
    assert_eq!(passed["note"], "已在 MyTool 中确认");
    assert!(passed.get("steps").is_none(), "passed 不应带 steps");
    let entries = verification_entries(&fix.iso, "manual-skill", &revision);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["target"], json!(target_key));
    assert_eq!(entries[0]["targetName"], "MyTool");
    assert_eq!(entries[0]["status"], "passed");
    assert_eq!(entries[0]["method"], "manual");
    assert_eq!(entries[0]["targetConfigured"], true);
    assert!(
        skills_path.is_dir() && fs::read_dir(&skills_path).unwrap().next().is_none(),
        "add-agent 创建的空技能目录应保持为空，验证不得写入"
    );

    let broken_output = run(
        &[
            "library-verify",
            &broken_revision,
            "--target",
            &id,
            "--manual",
            "passed",
        ],
        &fix.iso,
    );
    assert!(!broken_output.status.success());
    assert!(
        String::from_utf8_lossy(&broken_output.stderr).contains("结构检查未通过，不能记录人工通过")
    );
    assert!(verification_entries(&fix.iso, &broken_skill, &broken_revision).is_empty());

    let preset_output = run(
        &[
            "library-verify",
            &revision,
            "--target",
            "codex",
            "--manual",
            "passed",
        ],
        &fix.iso,
    );
    assert!(!preset_output.status.success());
    assert!(String::from_utf8_lossy(&preset_output.stderr).contains("人工验收只用于自定义 Harness"));

    let hide_output = confirm::write(|| run(&["hide-agent", &id], &fix.iso));
    assert!(
        hide_output.status.success(),
        "hide-agent 应成功：{}",
        String::from_utf8_lossy(&hide_output.stderr)
    );
    let entries = verification_entries(&fix.iso, "manual-skill", &revision);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["targetConfigured"], false);
    let human_output = run(&["library-show", "manual-skill"], &fix.iso);
    assert!(human_output.status.success());
    let human = String::from_utf8_lossy(&human_output.stdout);
    let expected = format!("验证 custom:{id}（MyTool）：通过（人工，");
    assert!(
        human
            .lines()
            .any(|line| line.contains(&expected) && line.contains("（本机未配置）")),
        "人类详情应含未配置人工验证行：\n{human}"
    );
}

struct McpSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("启动 MCP 失败");
        let stdin = child.stdin.take().expect("MCP stdin");
        let stdout = BufReader::new(child.stdout.take().expect("MCP stdout"));
        let mut session = Self {
            child,
            stdin,
            stdout,
            next_id: 1,
        };
        session.call(json!({
            "jsonrpc":"2.0",
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"variant-verification-test","version":"0"}}
        }));
        session
    }

    fn call(&mut self, mut request: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        request["jsonrpc"] = json!("2.0");
        request["id"] = json!(id);
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.call(json!({
            "method":"tools/call",
            "params":{"name":name,"arguments":arguments}
        }))
    }
}

impl Drop for McpSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn mcp_result_json(response: &Value) -> Value {
    let text = response["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP 文本结果");
    serde_json::from_str(text).expect("MCP 文本应为 JSON")
}

#[test]
fn verification_results_visible_in_cli_and_mcp_details() {
    let fix = fixture();
    migrate(&fix.iso);
    let skill_dir = fix.iso.join("inbox/mcp-skill");
    write_skill(
        &skill_dir,
        "---\nname: mcp-skill\ndescription: MCP.\n---\n\nM\n",
        &[],
    );
    let add = add_skill(&fix.iso, &skill_dir, None);
    let revision = add["revision"].as_str().expect("revision").to_string();
    let cli_verify = verify_revision(&fix.iso, &revision, "cursor");
    assert_eq!(cli_verify["status"], "pending");
    let manual_output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                "cursor",
                "--manual",
                "passed",
                "--note",
                "人工确认",
                "--json",
            ],
            &fix.iso,
        )
    });
    let manual = json_stdout(&manual_output, "library-verify cursor manual");
    assert_eq!(manual["recorded"], true);

    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(json!({"method":"tools/list"}));
    let tool_names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(
        tool_names.contains(&"verify_library_revision"),
        "tools/list 缺少 verify_library_revision：{tool_names:?}"
    );

    let response = mcp.call_tool(
        "verify_library_revision",
        json!({"revision": revision, "target": "cursor"}),
    );
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let mut mcp_verify = mcp_result_json(&response);
    let mut cli_compare = cli_verify.clone();
    mcp_verify.as_object_mut().unwrap().remove("recordedAt");
    cli_compare.as_object_mut().unwrap().remove("recordedAt");
    assert_eq!(mcp_verify["status"], "pending");
    assert_eq!(mcp_verify, cli_compare, "MCP 验证结果应与 CLI 一致");

    let missing = mcp.call_tool("verify_library_revision", json!({"revision": revision}));
    assert_eq!(missing["error"]["code"], -32602, "{missing}");

    let detail_response = mcp.call_tool("get_library_skill", json!({"name":"mcp-skill"}));
    let mcp_detail = mcp_result_json(&detail_response);
    drop(mcp);

    let show_output = run(&["library-show", "mcp-skill", "--json"], &fix.iso);
    let cli_detail = json_stdout(&show_output, "library-show mcp-skill");
    assert_eq!(mcp_detail, cli_detail, "MCP 详情应与 CLI 详情一致");

    let human_output = run(&["library-show", "mcp-skill"], &fix.iso);
    assert!(human_output.status.success());
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(
        human.contains("验证 cursor（Cursor）：通过（人工，"),
        "人类详情应含验证行：\n{human}"
    );
}

fn verify_revision_with_env(
    iso: &Path,
    revision: &str,
    target: &str,
    env: &[(&str, &str)],
) -> Value {
    let output = confirm::write(|| {
        run_with_env(
            &["library-verify", revision, "--target", target, "--json"],
            iso,
            env,
        )
    });
    json_stdout(&output, "library-verify")
}

#[test]
fn missing_harness_or_unavailable_isolation_records_unverified() {
    let fix = fixture();
    migrate(&fix.iso);
    let empty_path = fix.iso.join("empty-path");
    fs::create_dir_all(&empty_path).unwrap();
    let empty_path_text = empty_path.to_string_lossy().to_string();
    let empty_env = [("PATH", empty_path_text.as_str())];

    let lonely_dir = fix.iso.join("inbox/lonely-skill");
    write_skill(
        &lonely_dir,
        "---\nname: lonely-skill\ndescription: Lonely.\n---\n\nL\n",
        &[],
    );
    let add = add_skill(&fix.iso, &lonely_dir, None);
    let revision = add["revision"].as_str().expect("R").to_string();

    let codex_missing = verify_revision_with_env(&fix.iso, &revision, "codex", &empty_env);
    assert_eq!(codex_missing["status"], "unverified");
    assert_eq!(codex_missing["load"]["status"], "unverified");
    assert_eq!(
        codex_missing["load"]["reason"],
        json!("未找到 Codex 可执行文件（codex），记为未验证")
    );
    let claude_missing = verify_revision_with_env(&fix.iso, &revision, "claudeCode", &empty_env);
    assert_eq!(claude_missing["status"], "unverified");
    assert_eq!(claude_missing["load"]["status"], "unverified");
    assert_eq!(
        claude_missing["load"]["reason"],
        json!("未找到 Claude Code 可执行文件（claude），记为未验证")
    );
    let entries = verification_entries(&fix.iso, "lonely-skill", &revision);
    assert!(entries
        .iter()
        .any(|entry| entry["target"] == "codex" && entry["status"] == "unverified"));
    assert!(entries
        .iter()
        .any(|entry| entry["target"] == "claudeCode" && entry["status"] == "unverified"));

    let blocked_dir = fix.iso.join("inbox/blocked-skill");
    write_skill(
        &blocked_dir,
        "---\nname: blocked-skill\ndescription: Blocked.\n---\n\nB\n",
        &[],
    );
    let add = add_skill(&fix.iso, &blocked_dir, None);
    let blocked_revision = add["revision"].as_str().expect("RC").to_string();
    let verification_path = fix.iso.join("data/verification");
    if verification_path.is_dir() {
        fs::remove_dir_all(&verification_path).unwrap();
    } else if verification_path.exists() {
        fs::remove_file(&verification_path).unwrap();
    }
    fs::write(&verification_path, "blocking file\n").unwrap();
    let blocked = verify_revision(&fix.iso, &blocked_revision, "codex");
    assert_eq!(blocked["status"], "unverified");
    assert_eq!(blocked["load"]["status"], "unverified");
    assert!(
        blocked["load"]["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("隔离环境不可用：")),
        "隔离不可用原因：{}",
        blocked["load"]["reason"]
    );
    fs::remove_file(&verification_path).unwrap();

    if on_path("codex") {
        let passed = verify_revision(&fix.iso, &revision, "codex");
        assert_eq!(passed["status"], "passed");
        let missing_again = verify_revision_with_env(&fix.iso, &revision, "codex", &empty_env);
        assert_eq!(missing_again["status"], "unverified");
        assert_eq!(missing_again["recorded"], false);
        let entries = verification_entries(&fix.iso, "lonely-skill", &revision);
        let codex_entry = entries
            .iter()
            .find(|entry| entry["target"] == "codex")
            .expect("codex entry");
        assert_eq!(codex_entry["status"], "passed");
    } else {
        eprintln!("T8 未验证：本机没有 codex，跳过确定结果不被未验证覆盖检查");
    }
}

fn host_home() -> PathBuf {
    #[cfg(unix)]
    {
        let output = Command::new("sh")
            .arg("-c")
            .arg("eval echo ~$(id -un)")
            .output()
            .expect("解析宿主 home 失败");
        assert!(output.status.success());
        return PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    }
    #[cfg(not(unix))]
    {
        PathBuf::from(
            env::var_os("USERPROFILE")
                .or_else(|| env::var_os("HOME"))
                .expect("USERPROFILE"),
        )
    }
}

#[test]
fn verification_does_not_touch_real_harness_dirs_or_home() {
    let fix = fixture();
    migrate(&fix.iso);

    write_skill(
        &fix.iso.join("home/.codex/skills/existing"),
        "---\nname: existing\ndescription: Existing.\n---\n\nE\n",
        &[],
    );
    fs::write(
        fix.iso.join("home/.codex/config.toml"),
        "model = \"placeholder\"\n",
    )
    .unwrap();
    write_skill(
        &fix.iso.join("home/.claude/skills/existing"),
        "---\nname: existing\ndescription: Existing.\n---\n\nE\n",
        &[],
    );
    fs::write(fix.iso.join("home/.claude/settings.json"), "{}\n").unwrap();
    fs::write(fix.iso.join("home/.claude.json"), "{}\n").unwrap();
    write_skill(
        &fix.iso.join("home/.agents/skills/existing"),
        "---\nname: existing\ndescription: Existing.\n---\n\nE\n",
        &[],
    );

    let unique = uuid::Uuid::new_v4().simple().to_string();
    let skill_name = format!("safe-skill-{}", &unique[..12]);
    let skill_dir = fix.iso.join("inbox").join(&skill_name);
    write_skill(
        &skill_dir,
        &format!("---\nname: {skill_name}\ndescription: Safe.\n---\n\nS\n"),
        &[],
    );
    let add = add_skill(&fix.iso, &skill_dir, None);
    let revision = add["revision"].as_str().expect("R").to_string();

    let home = host_home();
    let before = full_snapshot(
        &fix.iso,
        &["data/library/verifications.json", "data/verification"],
    );

    let codex = verify_revision(&fix.iso, &revision, "codex");
    let claude = verify_revision(&fix.iso, &revision, "claudeCode");
    if on_path("codex") {
        assert_eq!(codex["status"], "passed");
        assert_eq!(codex["load"]["status"], "recognized");
    } else {
        eprintln!("T9 未验证：本机没有 codex");
        assert_eq!(codex["status"], "unverified");
    }
    if on_path("claude") {
        assert_eq!(claude["status"], "passed");
        assert_eq!(claude["load"]["status"], "recognized");
    } else {
        eprintln!("T9 未验证：本机没有 claude");
        assert_eq!(claude["status"], "unverified");
    }

    let after = full_snapshot(
        &fix.iso,
        &["data/library/verifications.json", "data/verification"],
    );
    assert_eq!(after, before, "除验证记录/运行目录外隔离树应逐字节不变");

    let os = std::env::consts::OS;
    let roots = PlatformRoots {
        home: home.clone(),
        roaming_app_data: if os == "windows" {
            env::var_os("APPDATA").map(PathBuf::from)
        } else {
            None
        },
        local_app_data: if os == "windows" {
            env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            None
        },
        app_support: if os == "macos" {
            Some(home.join("Library").join("Application Support"))
        } else {
            None
        },
        xdg_config_home: None,
        ..PlatformRoots::default()
    };
    let mut checked_skill_dirs: Vec<PathBuf> = preset_locations(os, &roots)
        .into_iter()
        .filter_map(|location| location.skills_path)
        .collect();
    checked_skill_dirs.push(home.join(".agents").join("skills"));
    checked_skill_dirs.sort();
    checked_skill_dirs.dedup();
    assert!(
        checked_skill_dirs
            .iter()
            .any(|path| path == &home.join(".codex").join("skills")),
        "检查列表必须包含 Codex 真实技能目录"
    );
    assert!(
        checked_skill_dirs
            .iter()
            .any(|path| path == &home.join(".claude").join("skills")),
        "检查列表必须包含 Claude Code 真实技能目录"
    );
    eprintln!("S9 检查真实技能目录（只检查唯一技能路径是否存在）：");
    for skills_dir in &checked_skill_dirs {
        eprintln!("  {}", skills_dir.display());
    }
    for skills_dir in &checked_skill_dirs {
        let candidate = skills_dir.join(&skill_name);
        assert!(
            fs::symlink_metadata(&candidate).is_err(),
            "验证不得在真实技能目录创建 {}",
            candidate.display()
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn harness_sandbox_denies_writes_outside_run_dir() {
    let run_temp = tempfile::tempdir().unwrap();
    let outside_temp = tempfile::tempdir().unwrap();
    let run_dir = run_temp.path().join("run");
    for dir in [
        run_dir.clone(),
        run_dir.join("home"),
        run_dir.join("tmp"),
        run_dir.join("work"),
        run_dir.join("home/.config"),
        run_dir.join("home/.local/share"),
        run_dir.join("home/.cache"),
        run_dir.join("home/.codex"),
        run_dir.join("home/.claude"),
        run_dir.join("home/AppData/Roaming"),
        run_dir.join("home/AppData/Local"),
    ] {
        fs::create_dir_all(dir).unwrap();
    }

    let outside_marker = outside_temp.path().join("outside-marker");
    let outside_command = format!("touch '{}'", outside_marker.display());
    let output = skill_sync_manager_lib::variant_verification::isolated_command(
        Path::new("/bin/sh"),
        &["-c", &outside_command],
        &run_dir,
    )
    .expect("构造 sandbox 命令")
    .output()
    .expect("运行 sandbox 外部写入探针");
    assert!(
        !output.status.success(),
        "sandbox 应拒绝写运行目录外：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        fs::symlink_metadata(&outside_marker).is_err(),
        "运行目录外 marker 不应存在"
    );

    let inside_marker = run_dir.join("work/inside-marker");
    let inside_command = format!("touch '{}'", inside_marker.display());
    let output = skill_sync_manager_lib::variant_verification::isolated_command(
        Path::new("/bin/sh"),
        &["-c", &inside_command],
        &run_dir,
    )
    .expect("构造 sandbox 命令")
    .output()
    .expect("运行 sandbox 内部写入对照");
    assert!(
        output.status.success(),
        "sandbox 内写入应成功：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(inside_marker.is_file(), "运行目录内对照 marker 应存在");
}

#[test]
fn library_verify_refuses_before_migration_without_writes() {
    let fix = fixture();
    let revision = format!("sha256:{}", "a".repeat(64));
    let before = full_snapshot(&fix.iso, &[]);

    for args in [
        vec!["library-verify", revision.as_str(), "--target", "codex"],
        vec![
            "library-verify",
            revision.as_str(),
            "--target",
            "codex",
            "--json",
        ],
    ] {
        let output = run(&args, &fix.iso);
        assert!(!output.status.success(), "迁移前 library-verify 应失败");
        assert_eq!(output.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("请先完成迁移"),
            "stderr：{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let after = full_snapshot(&fix.iso, &[]);
        assert_eq!(after, before, "迁移前拒绝不得写入任何文件");
    }

    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool(
        "verify_library_revision",
        json!({"revision": revision, "target": "codex"}),
    );
    assert_eq!(response["result"]["isError"], true, "MCP 响应：{response}");
    assert!(
        response["result"]["content"][0]["text"]
            .as_str()
            .is_some_and(|text| text.contains("请先完成迁移")),
        "MCP 响应：{response}"
    );
    drop(mcp);
    assert!(
        !fix.iso.join("data/library").exists(),
        "MCP 迁移前拒绝不得创建 data/library"
    );
}

#[test]
fn manual_presets_show_steps_and_record_manual_result() {
    let fix = fixture();
    migrate(&fix.iso);
    let skill_dir = fix.iso.join("inbox/preset-skill");
    write_skill(
        &skill_dir,
        "---\nname: preset-skill\ndescription: Preset.\n---\n\nP\n",
        &[],
    );
    let add = add_skill(&fix.iso, &skill_dir, None);
    assert_eq!(add["skill"], "preset-skill");
    let revision = add["revision"].as_str().expect("revision").to_string();

    let broken_dir = fix.iso.join("inbox/broken-preset");
    write_skill(&broken_dir, "# x\n", &[]);
    let broken_add = add_skill(&fix.iso, &broken_dir, None);
    let broken_skill = broken_add["skill"]
        .as_str()
        .expect("broken skill")
        .to_string();
    let broken_revision = broken_add["revision"]
        .as_str()
        .expect("broken revision")
        .to_string();

    for (target, target_name) in [
        ("claude", "Claude"),
        ("claudeCowork", "Claude Desktop Cowork"),
        ("cursor", "Cursor"),
        ("trae", "Trae"),
        ("opencode", "OpenCode"),
        ("cherryStudio", "Cherry Studio"),
    ] {
        let output = run(
            &["library-verify", &revision, "--target", target, "--json"],
            &fix.iso,
        );
        let out = json_stdout(&output, "library-verify preset");
        assert_eq!(out["status"], "pending", "{target}: {out}");
        assert_eq!(out["method"], "manual", "{target}: {out}");
        assert_eq!(out["recorded"], false, "{target}: {out}");
        assert_eq!(out["targetName"], target_name, "{target}: {out}");
        assert_eq!(out["structure"]["ok"], true, "{target}: {out}");
        assert_eq!(out["load"]["status"], "manual", "{target}: {out}");
        let steps = out["steps"].as_array().expect("steps");
        assert_eq!(steps.len(), 4, "{target}: {steps:?}");
        assert!(
            steps[2].as_str().expect("step 3").contains(target_name)
                && steps[2].as_str().expect("step 3").contains("preset-skill"),
            "{target} step 3: {}",
            steps[2]
        );
        assert!(
            steps[3]
                .as_str()
                .expect("step 4")
                .contains(&format!("--target {target} --manual passed|failed")),
            "{target} step 4: {}",
            steps[3]
        );
    }
    assert!(
        verification_entries(&fix.iso, "preset-skill", &revision).is_empty(),
        "待人工验收不应记录"
    );

    let passed_output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                "cursor",
                "--manual",
                "passed",
                "--note",
                "已在 Cursor 中确认",
                "--json",
            ],
            &fix.iso,
        )
    });
    let passed = json_stdout(&passed_output, "library-verify cursor manual");
    assert_eq!(passed["status"], "passed");
    assert_eq!(passed["method"], "manual");
    assert_eq!(passed["recorded"], true);
    assert_eq!(passed["note"], "已在 Cursor 中确认");

    let failed_output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &revision,
                "--target",
                "trae",
                "--manual",
                "failed",
                "--json",
            ],
            &fix.iso,
        )
    });
    let failed = json_stdout(&failed_output, "library-verify trae manual");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["method"], "manual");
    assert_eq!(failed["recorded"], true);

    let entries = verification_entries(&fix.iso, "preset-skill", &revision);
    let summary: Vec<(&str, &str, &str)> = entries
        .iter()
        .map(|entry| {
            (
                entry["target"].as_str().expect("target"),
                entry["status"].as_str().expect("status"),
                entry["method"].as_str().expect("method"),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![("cursor", "passed", "manual"), ("trae", "failed", "manual")]
    );

    let human_output = run(&["library-show", "preset-skill"], &fix.iso);
    assert!(human_output.status.success());
    let human = String::from_utf8_lossy(&human_output.stdout);
    assert!(
        human.contains("验证 cursor（Cursor）：通过（人工，"),
        "human detail:\n{human}"
    );
    assert!(
        human.contains("验证 trae（Trae）：未通过（人工，"),
        "human detail:\n{human}"
    );

    let broken_output = run(
        &[
            "library-verify",
            &broken_revision,
            "--target",
            "cursor",
            "--manual",
            "passed",
        ],
        &fix.iso,
    );
    assert_eq!(broken_output.status.code(), Some(1));
    let broken_stderr = String::from_utf8_lossy(&broken_output.stderr);
    assert!(
        broken_stderr.contains("结构检查未通过，不能记录人工通过"),
        "stderr: {broken_stderr}"
    );
    assert!(
        verification_entries(&fix.iso, &broken_skill, &broken_revision).is_empty(),
        "结构失败的人工通过不应记录"
    );

    for target in ["codex", "claudeCode"] {
        let output = run(
            &[
                "library-verify",
                &revision,
                "--target",
                target,
                "--manual",
                "passed",
            ],
            &fix.iso,
        );
        assert_eq!(output.status.code(), Some(1), "{target}");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("不提供人工验收"),
            "{target} stderr: {stderr}"
        );
    }

    let mut mcp = McpSession::start(&fix.iso);
    let response = mcp.call_tool(
        "verify_library_revision",
        json!({"revision": revision, "target": "opencode"}),
    );
    assert_ne!(response["result"]["isError"], json!(true), "{response}");
    let outcome = mcp_result_json(&response);
    assert_eq!(outcome["status"], "pending", "{outcome}");
    assert_eq!(
        outcome["steps"].as_array().expect("steps").len(),
        4,
        "{outcome}"
    );
    drop(mcp);
    assert!(
        verification_entries(&fix.iso, "preset-skill", &revision)
            .iter()
            .all(|entry| entry["target"] != "opencode"),
        "MCP 待人工验收不应记录 opencode"
    );
}
