//! 工单 #21：AI 自动分类。只通过真实程序子进程和进程内 127.0.0.1 测试接口验收。

#[path = "support/local_openai.rs"]
mod local_openai;

use local_openai::LocalOpenAi;
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const API_KEY: &str = "sk-FAKE-sm18-test-key-0000";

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

fn run_with_env(args: &[&str], iso: &Path, envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SM18_AI_KEY");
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
        "{label} 退出码应成功：{}\nstdout={}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

struct Fixture {
    _temp: tempfile::TempDir,
    iso: PathBuf,
}

fn fresh_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    let output = run(&["library-list", "--json"], &iso);
    let listing = json_stdout(&output, "library-list 初始化");
    assert_eq!(listing["initialized"], true);
    Fixture { iso, _temp: temp }
}

fn configure_ai(iso: &Path, endpoint: &str) {
    let output = run_with_env(
        &[
            "library-ai-config",
            "--endpoint",
            endpoint,
            "--model",
            "fake-model",
            "--api-key-env",
            "SM18_AI_KEY",
            "--json",
        ],
        iso,
        &[("SM18_AI_KEY", API_KEY)],
    );
    let view = json_stdout(&output, "library-ai-config");
    assert_eq!(view["configured"], true);
}

fn write_rich_skill(root: &Path, name: &str, body: &str) {
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::create_dir_all(root.join("references")).unwrap();
    fs::write(
        root.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: 整理 PDF 的开发工具\n---\n\n{body}\n"),
    )
    .unwrap();
    fs::write(root.join("scripts/run.sh"), "echo SCRIPT-MARKER-SM18\n").unwrap();
    fs::write(root.join("assets/data.bin"), b"ASSET-MARKER-SM18\n").unwrap();
    fs::write(root.join("references/notes.txt"), "REFERENCE-MARKER-SM18\n").unwrap();
}

fn add_rich_skill(iso: &Path, name: &str, body: &str) -> Output {
    let folder = iso.join("inbox").join(name);
    write_rich_skill(&folder, name, body);
    let arg = folder.to_string_lossy().to_string();
    run(&["library-add", &arg, "--json"], iso)
}

fn user_payload(request: &local_openai::RecordedRequest) -> Value {
    let outer: Value = serde_json::from_str(&request.body).expect("请求 body 应为 JSON");
    let content = outer["messages"]
        .as_array()
        .and_then(|messages| messages.get(1))
        .and_then(|message| message["content"].as_str())
        .expect("第二条消息应有字符串 content");
    serde_json::from_str(content).expect("user content 应为 JSON 字符串")
}

fn header<'a>(request: &'a local_openai::RecordedRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

#[test]
fn s1_library_add_classifies_with_name_and_description_only() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    configure_ai(&fix.iso, &server.endpoint());

    let output = add_rich_skill(&fix.iso, "pdf-tools", "正文唯一标记 BODY-MARKER-SM18");
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added");

    let requests = server.requests();
    assert_eq!(requests.len(), 1, "把握充分时应恰好 1 个请求");
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/chat/completions");
    assert_eq!(
        header(request, "authorization"),
        Some(format!("Bearer {API_KEY}").as_str())
    );
    let outer: Value = serde_json::from_str(&request.body).unwrap();
    assert_eq!(outer["model"], "fake-model");
    assert_eq!(outer["temperature"], 0);

    let payload = user_payload(request);
    let skill = payload["skill"].as_object().expect("skill 应为对象");
    let mut keys: Vec<&str> = skill.keys().map(String::as_str).collect();
    keys.sort();
    assert_eq!(keys, ["description", "name"]);
    assert_eq!(payload["skill"]["name"], "pdf-tools");
    assert_eq!(payload["skill"]["description"], "整理 PDF 的开发工具");
    assert!(
        payload["existingCategories"]
            .as_array()
            .expect("existingCategories")
            .iter()
            .any(|value| value == "开发"),
        "existingCategories 应含有效分类：{payload}"
    );
    for marker in [
        "SCRIPT-MARKER-SM18",
        "ASSET-MARKER-SM18",
        "REFERENCE-MARKER-SM18",
        "BODY-MARKER-SM18",
    ] {
        assert!(
            !request.body.contains(marker),
            "第一次请求不得包含标记 {marker}：{}",
            request.body
        );
    }

    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "classified"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 1);

    let output = run(&["library-show", "pdf-tools", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show pdf-tools");
    let categories: Vec<&str> = show["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|entry| entry["name"].as_str().unwrap())
        .collect();
    assert_eq!(categories, ["开发"]);
    assert_eq!(show["categories"][0]["locked"], false);
    assert_eq!(show["categoriesLocked"], false);
}
