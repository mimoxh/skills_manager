//! 夹具：让业务用例在调用点明确写出「这是一次预期成功的写入」。
//!
//! `entry_output()` 默认就是真实入口的原始结果；只有包在 [`write`] 里的那一次调用，才由夹具
//! 代表本人回传一次性确认码，或另起进程走桌面批准函数，并且要求最终成功。
//! 预览、报错、失败注入、审批、并发与重放用例都不包 `write`，自己取码、自己回传。
//! 确认码与申请的登记目录在整个用例期间保留，随临时隔离根一起删除。
#![allow(dead_code)]

use serde_json::{json, Value};
use std::{
    cell::Cell,
    collections::BTreeSet,
    fs,
    path::Path,
    process::{Command, Output},
};

const ISOLATION: &str = "SKILLS_MANAGER_ISOLATION_ROOT";
const REQUEST: &str = "TEST_CONFIRM_REQUEST";
const RESULT: &str = "TEST_CONFIRM_RESULT";

thread_local! {
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

/// 预期成功的业务写入：走完预览与确认，返回真正执行后的结果；任何一步失败都直接报错。
pub fn write<T>(run: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            WRITING.with(|cell| cell.set(false));
        }
    }
    assert!(!WRITING.with(|cell| cell.replace(true)), "write 不能嵌套");
    let _reset = Reset;
    run()
}

pub trait Entry {
    /// 真实入口的结果；只有在 [`write`] 里才接着完成确认。
    fn entry_output(&mut self) -> std::io::Result<Output>;
}

impl Entry for Command {
    fn entry_output(&mut self) -> std::io::Result<Output> {
        let first = self.output()?;
        if !WRITING.with(Cell::get) {
            return Ok(first);
        }
        assert_ok(&first, "预览");
        let text = String::from_utf8_lossy(&first.stdout).to_string();
        let done = if let Some(code) = word_after(&text, "--confirm-code ") {
            let mut again = same_place(self, self.get_program());
            again.args(self.get_args()).args(["--confirm-code", &code]);
            again.output()?
        } else if let Some(id) = word_after(&text, "批准申请 ") {
            let value = decide(same_place(self, std::env::current_exe()?.as_os_str()), &id);
            assert!(value["error"].is_null(), "桌面批准应成功：{value}");
            Output {
                stdout: serde_json::to_vec_pretty(&value["result"])?,
                ..first
            }
        } else {
            for unfinished in [
                "previewOnly",
                "needsApproval",
                "还不能执行",
                "--preview-id 再运行",
            ] {
                assert!(!text.contains(unfinished), "这次调用只是预览：{text}");
            }
            // 没有可写的改动时，第一次就是最终结果。
            first
        };
        assert_ok(&done, "确认后执行");
        Ok(done)
    }
}

fn assert_ok(output: &Output, step: &str) {
    assert!(
        output.status.success(),
        "{step}应成功：{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// 预览给出的确认码；没有就报错。
pub fn code_of(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stdout);
    word_after(&text, "--confirm-code ").unwrap_or_else(|| {
        panic!(
            "应返回确认码：{text}{}",
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// 原参数加上确认码，由用例自己再调用一次真实入口。
pub fn with_code<'a>(args: &[&'a str], code: &'a str) -> Vec<&'a str> {
    [args, &["--confirm-code", code]].concat()
}

fn word_after(text: &str, marker: &str) -> Option<String> {
    let rest = &text[text.find(marker)? + marker.len()..];
    let word: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    (!word.is_empty()).then_some(word)
}

/// 同样的环境与工作目录，换一个程序。
fn same_place(command: &Command, program: &std::ffi::OsStr) -> Command {
    let mut other = Command::new(program);
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => other.env(key, value),
            None => other.env_remove(key),
        };
    }
    if let Some(dir) = command.get_current_dir() {
        other.current_dir(dir);
    }
    other
}

/// 申请只能在桌面批准：另起本测试程序，以相同环境调用桌面命令所用的批准函数。
fn decide(mut desktop: Command, id: &str) -> Value {
    let result = tempfile::NamedTempFile::new().unwrap();
    let run = desktop
        .args(["--exact", "confirm::desktop_approval_process"])
        .env(REQUEST, id)
        .env(RESULT, result.path())
        .output()
        .unwrap();
    serde_json::from_slice(&fs::read(result.path()).unwrap())
        .unwrap_or_else(|_| panic!("桌面批准没有结果：{}", String::from_utf8_lossy(&run.stdout)))
}

#[test]
fn desktop_approval_process() {
    let (Ok(id), Ok(result)) = (std::env::var(REQUEST), std::env::var(RESULT)) else {
        return;
    };
    use skill_sync_manager_lib::{change_gate, isolation, legacy_migration::LegacyLocations};
    isolation::enter_from_env().unwrap();
    let loc = LegacyLocations::from_env().unwrap();
    let value = change_gate::approve(&change_gate::Ctx::new(&loc, None), &id)
        .unwrap_or_else(|error| json!({"error": error.to_string()}));
    fs::write(result, value.to_string()).unwrap();
}

/// 本人在桌面批准一个申请；出错时结果里只有 `error`。
pub fn approve(root: &Path, id: &str) -> Value {
    let mut desktop = Command::new(std::env::current_exe().unwrap());
    desktop
        .env(ISOLATION, root)
        .env_remove("SKILLS_MANAGER_DATA_DIR");
    decide(desktop, id)
}

/// 本人在桌面批准 MCP 工具登记的申请，返回执行结果。
pub fn approve_mcp(root: &Path, result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    let pending: Value = serde_json::from_str(text).unwrap_or_default();
    assert_eq!(pending["status"], "pendingApproval", "{result}");
    assert!(pending.get("confirmation").is_none(), "{result}");
    let value = approve(root, pending["approval"]["id"].as_str().unwrap());
    let text = serde_json::to_string_pretty(&value["result"]).unwrap();
    json!({
        "isError": value["error"].is_string(),
        "content": [{"type": "text", "text": text}],
    })
}

/// 登记目录里只有这些文件；影子目录等任何其他残留仍然算作改动。
pub fn is_registry(path: &Path) -> bool {
    let parts: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_string())
        .collect();
    let Some(at) = parts
        .windows(2)
        .rposition(|pair| pair[0] == "data" && pair[1] == "change-gate")
    else {
        return false;
    };
    match parts[at + 2..]
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()[..]
    {
        [] | ["gate.lock"] | ["sync-wait.lock"] | ["codes.json"] | ["requests"] => true,
        ["requests", file] => file.strip_suffix(".json").is_some_and(|id| id.len() == 12),
        _ => false,
    }
}

/// CLI 预览比只读的 MCP 预览多出的内容：先逐项核对含义，再去掉后比较其余全部字段。
pub fn plain_preview(cli: &Value) -> Value {
    let ids = |value: &Value| -> BTreeSet<String> {
        value
            .as_array()
            .unwrap_or_else(|| panic!("应为数组：{cli}"))
            .iter()
            .map(|id| id.as_str().unwrap().to_string())
            .collect()
    };
    let defaults: BTreeSet<String> = cli["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["defaultSelected"] == true)
        .map(|item| item["id"].as_str().unwrap().to_string())
        .collect();
    let selected = ids(&cli["selected"]);
    match cli["status"].as_str() {
        // 不能执行：说明原因，不给确认码也不登记申请，没有任何会执行的项。
        Some("previewOnly") => {
            assert!(!cli["blocked"].as_str().unwrap().is_empty(), "{cli}");
            assert!(selected.is_empty(), "{cli}");
            assert!(cli["confirmation"].is_null() && cli["approval"].is_null());
        }
        // 可以执行：会执行的正是默认勾选的那些项。
        Some("needsConfirmation") => {
            assert_eq!(selected, defaults, "{cli}");
            assert!(!selected.is_empty() && cli["blocked"].is_null(), "{cli}");
            assert!(cli["confirmation"]["code"].is_string() && cli["approval"].is_null());
        }
        Some("needsApproval") => {
            assert_eq!(selected, defaults, "{cli}");
            assert!(!selected.is_empty() && cli["blocked"].is_null(), "{cli}");
            assert!(cli["confirmation"].is_null());
            assert!(!cli["approval"]["reasons"].as_array().unwrap().is_empty());
        }
        _ => panic!("未知的预览状态：{cli}"),
    }
    let mut value = cli.clone();
    for key in ["status", "confirmation", "approval", "blocked", "selected"] {
        value.as_object_mut().unwrap().remove(key);
    }
    value
}

/// 写工具要声明确认码参数；实际行为由各用例和 `change_approval.rs` 验证。
pub fn assert_gated(tools: &Value, name: &str) {
    let tool = tools["result"]["tools"]
        .as_array()
        .and_then(|tools| tools.iter().find(|tool| tool["name"] == name))
        .unwrap_or_else(|| panic!("tools/list 缺少 {name}"));
    assert!(
        tool["inputSchema"]["properties"]["confirm_code"].is_object(),
        "{name} 必须先预览再回传确认码：{tool}"
    );
}
