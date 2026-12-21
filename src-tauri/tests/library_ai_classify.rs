//! 工单 #21：AI 自动分类。只通过真实程序子进程和进程内 127.0.0.1 测试接口验收。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_openai.rs"]
mod local_openai;
#[path = "support/local_s3.rs"]
mod local_s3;

use local_openai::LocalOpenAi;
use local_s3::{LocalS3, Policy};
use serde_json::Value;
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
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
    command.entry_output().expect("启动程序失败")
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

fn fresh_opencode_fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    let skills = iso.join("home/.config/opencode/skills");
    fs::create_dir_all(&skills).unwrap();
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "agents": [{
                "id": format!("opencode:{}", skills.display()),
                "name": "OpenCode",
                "type": "opencode",
                "skillsPath": skills.to_string_lossy(),
            }]
        }))
        .unwrap(),
    )
    .unwrap();
    let output = run(&["migration-preview", "--json"], &iso);
    let preview = json_stdout(&output, "migration-preview");
    let preview_id = preview["previewId"].as_str().expect("previewId");
    let output = confirm::write(|| {
        run(
            &["migration-confirm", "--preview-id", preview_id, "--json"],
            &iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "migration-confirm")["status"],
        "migrated"
    );
    Fixture { iso, _temp: temp }
}

fn configure_ai(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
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
        )
    });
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

    let output =
        confirm::write(|| add_rich_skill(&fix.iso, "pdf-tools", "正文唯一标记 BODY-MARKER-SM18"));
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

fn make_iso(root: &Path, name: &str) -> PathBuf {
    let iso = root.join(name);
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    iso
}

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    let listing = json_stdout(&output, "library-list 初始化");
    assert_eq!(listing["initialized"], true);
}

fn configure_sync(iso: &Path, endpoint: &str, bucket: &str) {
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
            &[
                ("SM23_AK", "FAKEAKIDSM23TEST"),
                ("SM23_SK", "fake-secret-sm23-do-not-use"),
            ],
        )
    });
    json_stdout(&output, "library-sync-config");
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
            if fs::symlink_metadata(&path).unwrap().is_dir() {
                stack.push(path);
            } else {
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

fn assert_failed(output: &Output, label: &str) {
    assert!(
        !output.status.success(),
        "{label} 应失败：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn s2_config_storage_secret_and_clear_api_key_stay_local() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    let endpoint = server.endpoint();

    let output = run(
        &[
            "library-ai-config",
            "--endpoint",
            "not-a-url",
            "--model",
            "fake-model",
            "--json",
        ],
        &fix.iso,
    );
    assert_failed(&output, "非法 endpoint");
    assert!(
        !fix.iso.join("data/library-ai.json").exists(),
        "非法 endpoint 不得写配置"
    );

    let output = run(
        &[
            "library-ai-config",
            "--endpoint",
            &endpoint,
            "--model",
            "fake-model",
            "--api-key-env",
            "SM18_AI_KEY",
            "--json",
        ],
        &fix.iso,
    );
    assert_failed(&output, "空 api-key-env");
    assert!(
        !fix.iso.join("data/library-ai.json").exists(),
        "空密钥环境变量不得写配置"
    );
    assert!(
        !fix.iso.join("secrets/secrets.json").exists(),
        "空密钥环境变量不得写机密存储"
    );

    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-ai-config",
                "--endpoint",
                &endpoint,
                "--model",
                "fake-model",
                "--api-key-env",
                "SM18_AI_KEY",
                "--json",
            ],
            &fix.iso,
            &[("SM18_AI_KEY", API_KEY)],
        )
    });
    assert!(
        !String::from_utf8_lossy(&output.stdout).contains(API_KEY),
        "配置输出不得含密钥"
    );
    let view = json_stdout(&output, "library-ai-config");
    assert_eq!(view["configured"], true);
    assert_eq!(view["hasApiKey"], true);

    let state_text = fs::read_to_string(fix.iso.join("data/library-ai.json")).unwrap();
    assert!(state_text.contains(&endpoint), "配置应含 endpoint");
    assert!(state_text.contains("fake-model"), "配置应含 model");
    assert!(!state_text.contains(API_KEY), "library-ai.json 不得含密钥");
    let secrets_text = fs::read_to_string(fix.iso.join("secrets/secrets.json")).unwrap();
    let secrets: Value = serde_json::from_str(&secrets_text).unwrap();
    assert_eq!(secrets["library-ai:api-key"], API_KEY);

    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    let output = confirm::write(|| add_rich_skill(&fix.iso, "secret-first", "正文"));
    json_stdout(&output, "library-add secret-first");
    let first = server.requests();
    assert_eq!(
        header(&first[0], "authorization"),
        Some(format!("Bearer {API_KEY}").as_str())
    );

    let output = confirm::write(|| {
        run(
            &["library-ai-config", "--clear-api-key", "--json"],
            &fix.iso,
        )
    });
    let view = json_stdout(&output, "library-ai-config --clear-api-key");
    assert_eq!(view["configured"], true);
    assert_eq!(view["hasApiKey"], false);
    let secrets_text = fs::read_to_string(fix.iso.join("secrets/secrets.json")).unwrap();
    assert!(
        !secrets_text.contains("library-ai:api-key"),
        "清除后机密存储不得保留该键"
    );

    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    let before = server.requests().len();
    let output = confirm::write(|| add_rich_skill(&fix.iso, "secret-second", "正文"));
    json_stdout(&output, "library-add secret-second");
    let requests = server.requests();
    assert_eq!(requests.len(), before + 1);
    assert_eq!(header(requests.last().unwrap(), "authorization"), None);
}

#[test]
fn s2_ai_config_and_secret_do_not_sync_between_instances() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[("FAKEAKIDSM23TEST", "fake-secret-sm23-do-not-use")],
        Policy::default(),
    );
    let iso_a = make_iso(temp.path(), "iso-a");
    let iso_b = make_iso(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }

    let ai = LocalOpenAi::start();
    let ai_endpoint = ai.endpoint();
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-ai-config",
                "--endpoint",
                &ai_endpoint,
                "--model",
                "fake-model",
                "--api-key-env",
                "SM18_AI_KEY",
                "--json",
            ],
            &iso_a,
            &[("SM18_AI_KEY", API_KEY)],
        )
    });
    json_stdout(&output, "A library-ai-config");

    let output = run(&["library-sync", "--json"], &iso_a);
    let report = json_stdout(&output, "A library-sync");
    assert_eq!(report["status"], "ok", "{report}");
    let output = run(&["library-sync", "--json"], &iso_b);
    let report = json_stdout(&output, "B library-sync");
    assert_eq!(report["status"], "ok", "{report}");

    let corpus = bucket_corpus(&s3.bucket_dir("nas-skills").join("skills-manager-v2"));
    for needle in [&ai_endpoint, "fake-model", API_KEY] {
        assert!(
            !corpus_contains(&corpus, needle),
            "同步对象不得包含 {needle}"
        );
    }

    let output = run(&["library-ai-config", "--json"], &iso_b);
    let view = json_stdout(&output, "B library-ai-config");
    assert_eq!(view["configured"], false);
    assert_eq!(view["endpoint"], Value::Null);
    assert_eq!(view["model"], Value::Null);
    assert_eq!(view["hasApiKey"], false);
    let secrets = iso_b.join("secrets/secrets.json");
    if secrets.exists() {
        let text = fs::read_to_string(secrets).unwrap();
        assert!(
            !text.contains("library-ai:api-key") && !text.contains(API_KEY),
            "B 不得同步到 A 的 AI 密钥"
        );
    }
}

fn legacy_sandbox(root: &Path) {
    fs::create_dir_all(root).unwrap();
    fs::write(root.join(MARKER), "").unwrap();
    let pdf = root.join("hub/pdf-tools");
    fs::create_dir_all(&pdf).unwrap();
    fs::write(
        pdf.join("SKILL.md"),
        "---\nname: pdf-tools\ndescription: PDF 工具\n---\n\n正文。\n",
    )
    .unwrap();
    let codex_skills = root.join("home/.codex/skills");
    fs::create_dir_all(&codex_skills).unwrap();
    let state = serde_json::json!({
        "agents": [{
            "id": format!("custom:{}", codex_skills.display()),
            "name": "Codex Custom",
            "type": "custom",
            "skillsPath": codex_skills.to_string_lossy(),
        }],
        "skillTags": {},
        "agentTags": {},
    });
    fs::create_dir_all(root.join("data")).unwrap();
    fs::write(
        root.join("data/state.json"),
        serde_json::to_vec_pretty(&state).unwrap(),
    )
    .unwrap();
}

fn preview_json(root: &Path) -> Value {
    let output = run(&["migration-preview", "--json"], root);
    assert!(
        output.status.success(),
        "migration-preview 失败：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout)).unwrap()
}

#[test]
fn s2_library_ai_config_is_excluded_from_legacy_backup() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("iso");
    legacy_sandbox(&root);

    let first = preview_json(&root);
    let preview_id = first["previewId"].as_str().unwrap().to_string();
    assert_eq!(first["backup"]["reused"], false);

    fs::write(
        root.join("data/library-ai.json"),
        "{\"formatVersion\":1,\"endpoint\":\"http://127.0.0.1:1/v1\",\"model\":\"fake-model\",\"reviews\":[]}",
    )
    .unwrap();

    let second = preview_json(&root);
    assert_eq!(
        second["previewId"].as_str().unwrap(),
        preview_id,
        "AI 本机配置不得改变 legacyFingerprint"
    );
    assert_eq!(second["backup"]["reused"], true, "指纹未变应复用备份");
    let backup = PathBuf::from(second["backup"]["path"].as_str().unwrap());
    assert!(
        !backup.join("data/library-ai.json").exists(),
        "备份不得包含 library-ai.json"
    );
    let manifest_text = fs::read_to_string(backup.join("manifest.json")).unwrap();
    let manifest: Value = serde_json::from_str(&manifest_text).unwrap();
    assert!(
        !manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .any(|file| { file["path"].as_str().unwrap() == "data/library-ai.json" }),
        "manifest 文件清单不得包含 data/library-ai.json"
    );
    assert!(
        manifest["excluded"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry.as_str() == Some("library-ai.json")),
        "manifest excluded 应列出 library-ai.json"
    );
}

#[test]
fn s3_low_confidence_retries_once_with_sanitized_body() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    server.push(local_openai::classify_reply(&[], &[], 0.3));
    server.push(local_openai::classify_reply(&["文档"], &[], 0.9));
    configure_ai(&fix.iso, &server.endpoint());

    let github_token = format!("ghp_{}", "a1b2c3d4e5f6a7b8c9d0e1f6a7b8c9d0e1f6a7b8c9d0");
    let bearer_token = "Bearer abcdef1234567890ABCDEF1234567890";
    let body = format!(
        "联系 alice@example.com。\nUnix /Users/alice/secret-notes/plan.md\nWindows C:\\Users\\bob\\keys\\id.txt\nHome ~/private/x.txt\n钥匙 sk-FAKE-sm18-body-secret-000000\napi_key=FAKEVALUE12345678\ngithub {github_token}\n授权 {bearer_token}\n```bash\necho EMBEDDED-SCRIPT-MARKER\n```\n结尾。"
    );
    let output = confirm::write(|| add_rich_skill(&fix.iso, "sensitive-skill", &body));
    let added = json_stdout(&output, "library-add sensitive-skill");
    assert_eq!(added["status"], "added");
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "classified"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 2);

    let requests = server.requests();
    assert_eq!(requests.len(), 2, "低把握时应再发一次脱敏正文请求");
    let first_payload = user_payload(&requests[0]);
    assert!(
        first_payload["skill"].get("body").is_none(),
        "第一次请求不得带 body：{first_payload}"
    );
    let second_payload = user_payload(&requests[1]);
    let sanitized = second_payload["skill"]["body"]
        .as_str()
        .expect("第二次请求应带 body");
    for placeholder in ["[邮箱]", "[路径]", "[密钥]", "[代码块已省略]"] {
        assert!(
            sanitized.contains(placeholder),
            "脱敏正文应含 {placeholder}：{sanitized}"
        );
    }
    for original in [
        "alice@example.com",
        "/Users/alice/secret-notes/plan.md",
        "C:\\Users\\bob\\keys\\id.txt",
        "~/private/x.txt",
        "sk-FAKE-sm18-body-secret-000000",
        "FAKEVALUE12345678",
        &github_token,
        bearer_token,
        "abcdef1234567890ABCDEF1234567890",
        "EMBEDDED-SCRIPT-MARKER",
        "SCRIPT-MARKER-SM18",
        "ASSET-MARKER-SM18",
        "REFERENCE-MARKER-SM18",
    ] {
        assert!(
            !requests[1].body.contains(original),
            "第二次请求原文不得包含 {original}：{}",
            requests[1].body
        );
    }

    let output = run(&["library-show", "sensitive-skill", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show sensitive-skill");
    assert_eq!(
        show["categories"],
        serde_json::json!([{"name":"文档","locked":false}])
    );
    assert_eq!(show["categoriesLocked"], false);
}

fn categories_json(iso: &Path) -> Value {
    let output = run(&["library-categories", "--json"], iso);
    json_stdout(&output, "library-categories")
}

fn category_exists(listing: &Value, name: &str) -> bool {
    listing["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .any(|category| category["name"] == name)
}

fn review_json(iso: &Path) -> Value {
    let output = run(&["library-ai-review", "--json"], iso);
    json_stdout(&output, "library-ai-review")
}

#[test]
fn s4_new_category_goes_to_review_until_approved_or_dismissed() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    server.push(local_openai::classify_reply(&[], &["写作"], 0.9));
    server.push(local_openai::classify_reply(&[], &["写作"], 0.9));
    configure_ai(&fix.iso, &server.endpoint());

    let output = confirm::write(|| add_rich_skill(&fix.iso, "writing-alpha", "正文"));
    let added = json_stdout(&output, "library-add writing-alpha");
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "review"
    );
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"],
        "newCategory"
    );

    let output = confirm::write(|| add_rich_skill(&fix.iso, "writing-beta", "正文"));
    json_stdout(&output, "library-add writing-beta");
    assert_eq!(server.requests().len(), 2, "提议新分类时不应再发正文");

    let categories = categories_json(&fix.iso);
    assert!(
        !category_exists(&categories, "写作"),
        "批准前不得创建写作：{categories}"
    );
    for skill in ["writing-alpha", "writing-beta"] {
        let output = run(&["library-show", skill, "--json"], &fix.iso);
        let show = json_stdout(&output, "library-show");
        assert_eq!(show["categories"], serde_json::json!([]));
    }

    let review = review_json(&fix.iso);
    assert_eq!(review["items"].as_array().unwrap().len(), 2);
    let item = review["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["skill"] == "writing-alpha")
        .expect("alpha 待审项");
    assert_eq!(item["kind"], "newCategory");
    assert_eq!(item["stage"], "name");
    assert_eq!(item["proposedCategories"], serde_json::json!(["写作"]));
    assert_eq!(item["confidence"], 0.9);
    assert_eq!(item["attempts"], 1);
    assert!(
        item["reason"]
            .as_str()
            .unwrap()
            .contains("AI 提议新分类：写作，批准后才创建"),
        "{item}"
    );

    let output =
        confirm::write(|| run(&["library-ai-dismiss", "writing-beta", "--json"], &fix.iso));
    let dismissed = json_stdout(&output, "library-ai-dismiss writing-beta");
    assert_eq!(dismissed["status"], "dismissed");
    assert_eq!(dismissed["skill"], "writing-beta");
    let review = review_json(&fix.iso);
    assert_eq!(review["items"].as_array().unwrap().len(), 1);
    assert_eq!(review["items"][0]["skill"], "writing-alpha");
    let output = run(&["library-show", "writing-beta", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show writing-beta");
    assert_eq!(show["categories"], serde_json::json!([]));

    let output =
        confirm::write(|| run(&["library-ai-approve", "writing-alpha", "--json"], &fix.iso));
    let approved = json_stdout(&output, "library-ai-approve writing-alpha");
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["skill"], "writing-alpha");
    assert_eq!(approved["categories"], serde_json::json!(["写作"]));
    assert_eq!(approved["createdCategories"], serde_json::json!(["写作"]));
    assert_eq!(approved["locked"], true);
    assert_eq!(review_json(&fix.iso)["items"], serde_json::json!([]));
    let output = run(&["library-show", "writing-alpha", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show writing-alpha");
    assert_eq!(
        show["categories"],
        serde_json::json!([{"name":"写作","locked":true}])
    );
    assert_eq!(show["categoriesLocked"], true);

    let before = fs::read(fix.iso.join("data/library-ai.json")).unwrap();
    let output = run(&["library-ai-approve", "writing-beta", "--json"], &fix.iso);
    assert_failed(&output, "approve 不存在的待审项");
    let after = fs::read(fix.iso.join("data/library-ai.json")).unwrap();
    assert_eq!(before, after, "approve 失败应零写入");
}

#[test]
fn s5_low_confidence_goes_to_review_and_approve_applies_locked() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    server.push(local_openai::classify_reply(&["数据"], &[], 0.4));
    server.push(local_openai::classify_reply(&["数据"], &[], 0.4));
    configure_ai(&fix.iso, &server.endpoint());

    let output = confirm::write(|| add_rich_skill(&fix.iso, "data-low", "正文"));
    let added = json_stdout(&output, "library-add data-low");
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "review"
    );
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"],
        "lowConfidence"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 2);
    assert_eq!(server.requests().len(), 2);

    let output = run(&["library-show", "data-low", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show data-low");
    assert_eq!(show["categories"], serde_json::json!([]));

    let review = review_json(&fix.iso);
    assert_eq!(review["items"].as_array().unwrap().len(), 1);
    let item = &review["items"][0];
    assert_eq!(item["skill"], "data-low");
    assert_eq!(item["kind"], "lowConfidence");
    assert_eq!(item["stage"], "body");
    assert_eq!(item["suggestedCategories"], serde_json::json!(["数据"]));
    assert_eq!(item["proposedCategories"], serde_json::json!([]));
    assert_eq!(item["confidence"], 0.4);
    assert_eq!(item["attempts"], 2);
    assert!(
        item["reason"]
            .as_str()
            .unwrap()
            .contains("AI 把握不足（0.40 < 0.70），已使用脱敏正文"),
        "{item}"
    );

    let output = confirm::write(|| run(&["library-ai-approve", "data-low", "--json"], &fix.iso));
    let approved = json_stdout(&output, "library-ai-approve data-low");
    assert_eq!(approved["status"], "approved");
    assert_eq!(approved["categories"], serde_json::json!(["数据"]));
    assert_eq!(approved["createdCategories"], serde_json::json!([]));
    assert_eq!(approved["locked"], true);
    assert_eq!(review_json(&fix.iso)["items"], serde_json::json!([]));

    let output = run(&["library-show", "data-low", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show data-low");
    assert_eq!(
        show["categories"],
        serde_json::json!([{"name":"数据","locked":true}])
    );
    assert_eq!(show["categoriesLocked"], true);
}

fn error_reply(status: u16, message: &str) -> local_openai::Scripted {
    local_openai::Scripted {
        status,
        body: format!("{{\"error\":{{\"message\":\"{message}\"}}}}"),
    }
}

fn push_repeated(server: &LocalOpenAi, scripted: local_openai::Scripted, count: usize) {
    for _ in 0..count {
        server.push(scripted.clone());
    }
}

#[test]
fn s6_retryable_503_uses_backoff_and_then_classifies() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    push_repeated(&server, error_reply(503, "busy"), 2);
    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    configure_ai(&fix.iso, &server.endpoint());

    let output = confirm::write(|| add_rich_skill(&fix.iso, "retry-success", "正文"));
    let added = json_stdout(&output, "library-add retry-success");
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "classified"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 3);

    let requests = server.requests();
    assert_eq!(requests.len(), 3);
    let first_gap = requests[1].at.duration_since(requests[0].at);
    let second_gap = requests[2].at.duration_since(requests[1].at);
    assert!(
        first_gap.as_millis() >= 450,
        "第一次退避应至少约 500ms，实际 {first_gap:?}"
    );
    assert!(
        second_gap.as_millis() >= 900,
        "第二次退避应至少约 1000ms，实际 {second_gap:?}"
    );
}

#[test]
fn s6_persistent_500_becomes_failed_review_without_failing_ingest_then_manual_reclassifies() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    configure_ai(&fix.iso, &server.endpoint());
    push_repeated(&server, error_reply(500, "broken"), 3);

    let output = confirm::write(|| add_rich_skill(&fix.iso, "flaky-500", "正文"));
    let added = json_stdout(&output, "library-add 500 不应失败");
    assert_eq!(added["status"], "added");
    let revision = added["revision"].as_str().unwrap().to_string();
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "review"
    );
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"],
        "failed"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 3);
    assert_eq!(server.requests().len(), 3);

    let output = run(&["library-show", "flaky-500", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show flaky-500");
    assert_eq!(show["name"], "flaky-500", "修订应已入库：{show}");
    assert!(!revision.is_empty());

    let review = review_json(&fix.iso);
    assert_eq!(review["items"].as_array().unwrap().len(), 1);
    let item = &review["items"][0];
    assert_eq!(item["kind"], "failed");
    assert_eq!(item["stage"], "name");
    assert_eq!(item["attempts"], 3);
    let reason = item["reason"].as_str().unwrap();
    assert!(
        reason.contains("接口调用失败（已尝试 3 次）：HTTP 500"),
        "{reason}"
    );
    assert!(reason.contains("broken"), "{reason}");
    assert!(!reason.contains(API_KEY), "reason 不得含密钥：{reason}");
    let state_text = fs::read_to_string(fix.iso.join("data/library-ai.json")).unwrap();
    assert!(!state_text.contains(API_KEY), "library-ai.json 不得含密钥");

    let before = fs::read(fix.iso.join("data/library-ai.json")).unwrap();
    let output = run(&["library-ai-approve", "flaky-500", "--json"], &fix.iso);
    assert_failed(&output, "approve failed 待审项");
    let after = fs::read(fix.iso.join("data/library-ai.json")).unwrap();
    assert_eq!(before, after, "approve failed 应零写入");

    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    let output = confirm::write(|| run(&["library-ai-classify", "flaky-500", "--json"], &fix.iso));
    let manual = json_stdout(&output, "library-ai-classify flaky-500");
    assert_eq!(manual["results"][0]["outcome"], "classified");
    assert_eq!(
        manual["results"][0]["categories"],
        serde_json::json!(["开发"])
    );
    assert_eq!(manual["results"][0]["requests"], 1);
    assert_eq!(server.requests().len(), 4);
    assert_eq!(review_json(&fix.iso)["items"], serde_json::json!([]));

    let output = run(&["library-show", "flaky-500", "--json"], &fix.iso);
    let show = json_stdout(&output, "library-show flaky-500");
    assert_eq!(
        show["categories"],
        serde_json::json!([{"name":"开发","locked":false}])
    );
}

#[test]
fn s6_nonretryable_401_and_invalid_model_json_make_one_request_only() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    configure_ai(&fix.iso, &server.endpoint());
    server.push(error_reply(401, "bad key"));

    let output = confirm::write(|| add_rich_skill(&fix.iso, "unauthorized-skill", "正文"));
    let added = json_stdout(&output, "library-add unauthorized-skill");
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"],
        "failed"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 1);
    assert_eq!(server.requests().len(), 1, "401 不得重试");
    let review = review_json(&fix.iso);
    let item = &review["items"][0];
    assert_eq!(item["kind"], "failed");
    assert_eq!(item["attempts"], 1);
    assert!(
        item["reason"].as_str().unwrap().contains("HTTP 401"),
        "{item}"
    );

    server.push(local_openai::chat_completion("这不是 JSON"));
    let output = confirm::write(|| add_rich_skill(&fix.iso, "invalid-reply", "正文"));
    let added = json_stdout(&output, "library-add invalid-reply");
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"],
        "failed"
    );
    assert_eq!(added["autoClassification"]["results"][0]["requests"], 1);
    assert_eq!(server.requests().len(), 2, "2xx 格式无效不得重试");
    let review = review_json(&fix.iso);
    let item = review["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["skill"] == "invalid-reply")
        .expect("invalid-reply 待审");
    assert!(
        item["reason"]
            .as_str()
            .unwrap()
            .contains("模型回复格式无效"),
        "{item}"
    );
}

fn link_distribution_text(iso: &Path) -> String {
    let output = run(&["library-link-distribute", "--json"], iso);
    let preview = json_stdout(&output, "library-link-distribute");
    serde_json::to_string(&preview).unwrap()
}

#[test]
fn s7_pending_reviews_are_not_suggested_for_link_distribution_until_approved() {
    let fix = fresh_opencode_fixture();
    for category in ["写作"] {
        let output =
            confirm::write(|| run(&["library-category-add", category, "--json"], &fix.iso));
        json_stdout(&output, "library-category-add");
    }
    let output = confirm::write(|| {
        run(
            &[
                "harness-category-link",
                "opencode",
                "写作",
                "数据",
                "--json",
            ],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link opencode 写作 数据");

    let server = LocalOpenAi::start();
    configure_ai(&fix.iso, &server.endpoint());
    server.push(local_openai::classify_reply(&[], &["写作辅助"], 0.9));
    let output = confirm::write(|| add_rich_skill(&fix.iso, "pending-new", "正文"));
    let added_new = json_stdout(&output, "library-add pending-new");
    assert_eq!(
        added_new["autoClassification"]["results"][0]["reviewKind"],
        "newCategory"
    );
    let new_revision = added_new["revision"].as_str().unwrap().to_string();

    server.push(local_openai::classify_reply(&["数据"], &[], 0.4));
    server.push(local_openai::classify_reply(&["数据"], &[], 0.4));
    let output = confirm::write(|| add_rich_skill(&fix.iso, "pending-low", "正文"));
    let added_low = json_stdout(&output, "library-add pending-low");
    assert_eq!(
        added_low["autoClassification"]["results"][0]["reviewKind"],
        "lowConfidence"
    );

    push_repeated(&server, error_reply(500, "down"), 3);
    let output = confirm::write(|| add_rich_skill(&fix.iso, "pending-failed", "正文"));
    let added_failed = json_stdout(&output, "library-add pending-failed");
    assert_eq!(
        added_failed["autoClassification"]["results"][0]["reviewKind"],
        "failed"
    );

    let before = link_distribution_text(&fix.iso);
    for skill in ["pending-new", "pending-low", "pending-failed"] {
        assert!(
            !before.contains(skill),
            "{skill} 待审期间不得进入关联分发建议：{before}"
        );
    }

    let output = confirm::write(|| run(&["library-ai-approve", "pending-new", "--json"], &fix.iso));
    let approved = json_stdout(&output, "library-ai-approve pending-new");
    assert_eq!(approved["status"], "approved");
    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "写作辅助", "--json"],
            &fix.iso,
        )
    });
    json_stdout(&output, "harness-category-link opencode 写作辅助");
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &new_revision,
                "--target",
                "opencode",
                "--manual",
                "passed",
                "--json",
            ],
            &fix.iso,
        )
    });
    assert_eq!(json_stdout(&output, "library-verify")["status"], "passed");

    let after = link_distribution_text(&fix.iso);
    assert!(
        after.contains("pending-new"),
        "批准并验证后应进入关联分发建议：{after}"
    );
    for skill in ["pending-low", "pending-failed"] {
        assert!(
            !after.contains(skill),
            "{skill} 仍在待审，不得进入关联分发建议：{after}"
        );
    }
}

fn set_locked_category(iso: &Path, skill: &str, category: &str) {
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
    assert_eq!(
        json_stdout(&output, "library-category-set")["status"],
        "updated"
    );
}

fn add_revision_to_existing(iso: &Path, name: &str, body: &str) -> Value {
    let folder = iso.join("inbox").join(format!("{name}-next"));
    write_rich_skill(&folder, name, body);
    let arg = folder.to_string_lossy().to_string();
    let output = confirm::write(|| run(&["library-add", &arg, "--skill", name, "--json"], iso));
    json_stdout(&output, "library-add existing")
}

#[test]
fn s8_locked_skill_gets_zero_requests_for_manual_and_ingest() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    configure_ai(&fix.iso, &server.endpoint());
    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    let output = confirm::write(|| add_rich_skill(&fix.iso, "locked-local", "第一版"));
    json_stdout(&output, "library-add locked-local");
    assert_eq!(server.requests().len(), 1);
    set_locked_category(&fix.iso, "locked-local", "开发");

    let before = server.requests().len();
    let output = run(&["library-ai-classify", "locked-local", "--json"], &fix.iso);
    let manual = json_stdout(&output, "library-ai-classify locked-local");
    assert_eq!(manual["results"][0]["outcome"], "skippedLocked");
    assert_eq!(manual["results"][0]["requests"], 0);
    let output = run(&["library-ai-classify", "--json"], &fix.iso);
    json_stdout(&output, "library-ai-classify no-arg");
    assert_eq!(server.requests().len(), before, "锁定后手动分类应零请求");

    let added = add_revision_to_existing(&fix.iso, "locked-local", "第二版");
    assert_eq!(added["status"], "added");
    assert_eq!(
        server.requests().len(),
        before,
        "锁定 Skill 入库新修订应零请求"
    );
}

#[test]
fn s8_synced_locked_skill_gets_zero_requests_on_remote_instance() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[("FAKEAKIDSM23TEST", "fake-secret-sm23-do-not-use")],
        Policy::default(),
    );
    let iso_a = make_iso(temp.path(), "iso-a");
    let iso_b = make_iso(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint, "nas-skills");
    }

    let output = confirm::write(|| add_rich_skill(&iso_a, "locked-synced", "第一版"));
    let added = json_stdout(&output, "A library-add");
    assert_eq!(added["status"], "added");
    assert!(
        added.get("autoClassification").is_none(),
        "A 未配置 AI 不应分类：{added}"
    );
    set_locked_category(&iso_a, "locked-synced", "开发");
    let output = run(&["library-sync", "--json"], &iso_a);
    assert_eq!(json_stdout(&output, "A library-sync")["status"], "ok");

    let server = LocalOpenAi::start();
    configure_ai(&iso_b, &server.endpoint());
    let output = run(&["library-sync", "--json"], &iso_b);
    assert_eq!(json_stdout(&output, "B library-sync")["status"], "ok");
    let output = run(&["library-show", "locked-synced", "--json"], &iso_b);
    let show = json_stdout(&output, "B library-show");
    assert_eq!(
        show["categories"],
        serde_json::json!([{"name":"开发","locked":true}]),
        "{show}"
    );

    assert_eq!(server.requests().len(), 0, "同步本身不得触发 AI 请求");
    let output = run(&["library-ai-classify", "locked-synced", "--json"], &iso_b);
    let manual = json_stdout(&output, "B library-ai-classify locked-synced");
    assert_eq!(manual["results"][0]["outcome"], "skippedLocked");
    let output = run(&["library-ai-classify", "--json"], &iso_b);
    json_stdout(&output, "B library-ai-classify no-arg");
    assert_eq!(server.requests().len(), 0, "同步锁定后手动分类应零请求");

    let added = add_revision_to_existing(&iso_b, "locked-synced", "第二版");
    assert_eq!(added["status"], "added");
    assert_eq!(
        server.requests().len(),
        0,
        "同步锁定 Skill 入库新修订应零请求"
    );
}

#[derive(Debug, PartialEq, Eq)]
enum SnapEntry {
    Dir,
    File(Vec<u8>),
    Symlink(String),
}

fn full_snapshot(root: &Path, exclude: &[&str]) -> std::collections::BTreeMap<String, SnapEntry> {
    fn walk(
        dir: &Path,
        root: &Path,
        exclude: &[&str],
        out: &mut std::collections::BTreeMap<String, SnapEntry>,
    ) {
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
    let mut out = std::collections::BTreeMap::new();
    if root.exists() {
        walk(root, root, exclude, &mut out);
    }
    out
}

fn ai_test_snapshot(iso: &Path) -> std::collections::BTreeMap<String, SnapEntry> {
    full_snapshot(
        iso,
        &[
            "data/catalog-index.sqlite",
            "data/catalog-index.sqlite-wal",
            "data/catalog-index.sqlite-shm",
        ],
    )
}

#[test]
fn s9_unconfigured_sends_zero_requests_and_writes_nothing() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();

    for name in ["unconfigured-one", "unconfigured-two"] {
        let output = confirm::write(|| add_rich_skill(&fix.iso, name, "正文"));
        let added = json_stdout(&output, "library-add unconfigured");
        assert_eq!(added["status"], "added");
        assert!(
            added.get("autoClassification").is_none(),
            "未配置时 JSON 不得新增 autoClassification：{added}"
        );
        let output = run(&["library-show", name, "--json"], &fix.iso);
        let show = json_stdout(&output, "library-show unconfigured");
        assert_eq!(show["categories"], serde_json::json!([]), "{show}");
    }
    assert_eq!(server.requests().len(), 0, "未配置时入库应零请求");
    assert!(
        !fix.iso.join("data/library-ai.json").exists(),
        "未配置入库不得创建 data/library-ai.json"
    );

    let before = ai_test_snapshot(&fix.iso);
    let output = run(&["library-ai-classify", "--json"], &fix.iso);
    assert_failed(&output, "library-ai-classify 未配置");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("未配置 AI 自动分类接口"),
        "stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(server.requests().len(), 0, "未配置手动分类应零请求");
    assert_eq!(
        ai_test_snapshot(&fix.iso),
        before,
        "未配置 library-ai-classify 应零写入"
    );
    assert!(
        !fix.iso.join("data/library-ai.json").exists(),
        "未配置手动分类不得创建 data/library-ai.json"
    );

    configure_ai(&fix.iso, &server.endpoint());
    let output = confirm::write(|| run(&["library-ai-config", "--clear", "--json"], &fix.iso));
    let cleared = json_stdout(&output, "library-ai-config --clear");
    assert_eq!(cleared["configured"], false);
    let before = server.requests().len();
    let output = confirm::write(|| add_rich_skill(&fix.iso, "after-clear", "正文"));
    let added = json_stdout(&output, "library-add after-clear");
    assert!(added.get("autoClassification").is_none(), "{added}");
    assert_eq!(server.requests().len(), before, "清空配置后入库应零请求");
}

struct McpSession {
    child: std::process::Child,
    stdin: std::process::ChildStdin,
    stdout: BufReader<std::process::ChildStdout>,
    next_id: u64,
}

impl McpSession {
    fn start(iso: &Path) -> Self {
        let mut child = Command::new(BIN)
            .arg("mcp")
            .env("SKILLS_MANAGER_ISOLATION_ROOT", iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SM18_AI_KEY")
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
        session.call(serde_json::json!({
            "method":"initialize",
            "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0"}}
        }));
        session
    }

    fn call(&mut self, mut request: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        request["jsonrpc"] = serde_json::json!("2.0");
        request["id"] = serde_json::json!(id);
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        let mut line = String::new();
        self.stdout.read_line(&mut line).unwrap();
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("MCP 响应不是 JSON：{error}：{line}"))
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        self.call(serde_json::json!({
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
fn s10_mcp_ai_status_and_reviews_match_cli_and_write_nothing() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    configure_ai(&fix.iso, &server.endpoint());
    server.push(local_openai::classify_reply(&["数据"], &[], 0.4));
    server.push(local_openai::classify_reply(&["数据"], &[], 0.4));
    let output = confirm::write(|| add_rich_skill(&fix.iso, "mcp-review-skill", "正文"));
    let added = json_stdout(&output, "library-add mcp-review-skill");
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"],
        "lowConfidence"
    );

    let output = run(&["library-ai-config", "--json"], &fix.iso);
    let cli_status = json_stdout(&output, "library-ai-config");
    let output = run(&["library-ai-review", "--json"], &fix.iso);
    let cli_reviews = json_stdout(&output, "library-ai-review");

    let before = ai_test_snapshot(&fix.iso);
    let mut mcp = McpSession::start(&fix.iso);
    let tools = mcp.call(serde_json::json!({"method":"tools/list"}));
    let names: Vec<&str> = tools["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    let mut ai_tools: Vec<&str> = names
        .iter()
        .copied()
        .filter(|name| name.contains("ai_classify"))
        .collect();
    ai_tools.sort_unstable();
    assert_eq!(
        ai_tools,
        ["get_ai_classify_status", "list_ai_classify_reviews"],
        "ai_classify 工具应只有这两个只读工具：{names:?}"
    );

    let response = mcp.call_tool("get_ai_classify_status", serde_json::json!({}));
    assert_ne!(
        response["result"]["isError"],
        serde_json::json!(true),
        "{response}"
    );
    assert_eq!(mcp_result_json(&response), cli_status);
    assert!(
        !response.to_string().contains(API_KEY),
        "MCP 状态不得含密钥"
    );

    let response = mcp.call_tool("list_ai_classify_reviews", serde_json::json!({}));
    assert_ne!(
        response["result"]["isError"],
        serde_json::json!(true),
        "{response}"
    );
    assert_eq!(mcp_result_json(&response), cli_reviews);
    assert!(
        !response.to_string().contains(API_KEY),
        "MCP 待审不得含密钥"
    );
    drop(mcp);
    assert_eq!(
        ai_test_snapshot(&fix.iso),
        before,
        "MCP 只读工具不得写入任何内容"
    );
}

#[test]
fn s10_mcp_ai_tools_are_refused_before_migration() {
    let temp = tempfile::tempdir().unwrap();
    let iso = temp.path().join("iso");
    fs::create_dir_all(&iso).unwrap();
    fs::write(iso.join(MARKER), "").unwrap();
    isolation_scaffold(&iso);
    let skills = iso.join("home/.config/opencode/skills");
    fs::create_dir_all(&skills).unwrap();
    fs::write(
        iso.join("data/state.json"),
        serde_json::to_vec_pretty(&serde_json::json!({
            "agents": [{
                "id": format!("opencode:{}", skills.display()),
                "name": "OpenCode",
                "type": "opencode",
                "skillsPath": skills.to_string_lossy(),
            }]
        }))
        .unwrap(),
    )
    .unwrap();

    let before = ai_test_snapshot(&iso);
    let mut mcp = McpSession::start(&iso);
    for tool in ["get_ai_classify_status", "list_ai_classify_reviews"] {
        let response = mcp.call_tool(tool, serde_json::json!({}));
        assert_eq!(
            response["result"]["isError"],
            serde_json::json!(true),
            "迁移前 {tool} 应拒绝：{response}"
        );
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("错误文本");
        assert!(text.contains("请先完成迁移"), "{text}");
    }
    drop(mcp);
    assert_eq!(ai_test_snapshot(&iso), before, "迁移前拒绝不得写入");
}

fn write_plain_skill(root: &Path, name: &str, body: &str) {
    fs::create_dir_all(root).unwrap();
    fs::write(
        root.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} 描述\nversion: \"1.0.0\"\n---\n\n{body}\n"),
    )
    .unwrap();
}

#[test]
fn s12_library_import_and_draft_promote_trigger_classification() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    configure_ai(&fix.iso, &server.endpoint());

    let import_root = fix.iso.join("import-src");
    write_plain_skill(&import_root.join("alpha"), "alpha", "alpha 正文");
    write_plain_skill(&import_root.join("gamma"), "gamma", "gamma 正文");
    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    server.push(local_openai::classify_reply(&["文档"], &[], 0.95));
    let source = import_root.to_string_lossy().to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-import",
                &source,
                "--select",
                "alpha",
                "--select",
                "gamma",
                "--json",
            ],
            &fix.iso,
        )
    });
    let imported = json_stdout(&output, "library-import alpha gamma");
    assert_eq!(imported["imported"].as_array().unwrap().len(), 2);
    let report = &imported["autoClassification"];
    assert_eq!(report["results"].as_array().unwrap().len(), 2, "{imported}");
    assert_eq!(report["results"][0]["skill"], "alpha");
    assert_eq!(report["results"][0]["outcome"], "classified");
    assert_eq!(
        report["results"][0]["categories"],
        serde_json::json!(["开发"])
    );
    assert_eq!(report["results"][1]["skill"], "gamma");
    assert_eq!(report["results"][1]["outcome"], "classified");
    assert_eq!(
        report["results"][1]["categories"],
        serde_json::json!(["文档"])
    );
    assert_eq!(server.requests().len(), 2, "两个导入技能应各自分类");

    let draft_source = fix.iso.join("draft-src");
    write_plain_skill(&draft_source, "drafted", "草稿正文");
    let draft_arg = draft_source.to_string_lossy().to_string();
    let output = run(&["draft-import", &draft_arg, "--json"], &fix.iso);
    let draft = json_stdout(&output, "draft-import");
    let draft_id = draft["id"].as_str().unwrap().to_string();
    let output = run(
        &[
            "draft-verify",
            &draft_id,
            "--target",
            "cursor",
            "--manual",
            "passed",
            "--json",
        ],
        &fix.iso,
    );
    assert_eq!(json_stdout(&output, "draft-verify")["status"], "passed");
    server.push(local_openai::classify_reply(&["数据"], &[], 0.95));
    let output = confirm::write(|| run(&["draft-promote", &draft_id, "--json"], &fix.iso));
    let promoted = json_stdout(&output, "draft-promote");
    assert_eq!(promoted["status"], "added");
    assert_eq!(promoted["skill"], "drafted");
    assert_eq!(
        promoted["autoClassification"]["results"][0]["outcome"], "classified",
        "{promoted}"
    );
    assert_eq!(
        promoted["autoClassification"]["results"][0]["categories"],
        serde_json::json!(["数据"])
    );
    assert_eq!(server.requests().len(), 3, "draft-promote 应触发一次分类");

    let alpha_folder = import_root.join("alpha").to_string_lossy().to_string();
    let output = run(
        &["library-add", &alpha_folder, "--skill", "alpha", "--json"],
        &fix.iso,
    );
    let duplicate = json_stdout(&output, "library-add duplicate alpha");
    assert_eq!(duplicate["status"], "duplicate");
    assert_eq!(
        server.requests().len(),
        3,
        "同内容 duplicate 且已分类应零请求"
    );
}

#[test]
fn r1_manual_named_categorized_unlocked_skill_is_skipped_without_request_or_writes() {
    let fix = fresh_fixture();
    let server = LocalOpenAi::start();
    server.push(local_openai::classify_reply(&["开发"], &[], 0.95));
    configure_ai(&fix.iso, &server.endpoint());
    let output = confirm::write(|| add_rich_skill(&fix.iso, "already-categorized", "正文"));
    let added = json_stdout(&output, "library-add already-categorized");
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"],
        "classified"
    );
    assert_eq!(server.requests().len(), 1);

    let ai_before = fs::read(fix.iso.join("data/library-ai.json")).unwrap();
    let library_before = fs::read(fix.iso.join("data/library/library.json")).unwrap();
    let output = run(
        &["library-ai-classify", "already-categorized", "--json"],
        &fix.iso,
    );
    let manual = json_stdout(&output, "library-ai-classify already-categorized");
    assert_eq!(manual["results"][0]["outcome"], "skippedCategorized");
    assert_eq!(manual["results"][0]["requests"], 0);
    assert_eq!(
        server.requests().len(),
        1,
        "已有分类的 Skill 手动重分类应零请求"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/library-ai.json")).unwrap(),
        ai_before,
        "skippedCategorized 不得写 library-ai.json"
    );
    assert_eq!(
        fs::read(fix.iso.join("data/library/library.json")).unwrap(),
        library_before,
        "skippedCategorized 不得写 library.json"
    );

    let output = run(&["library-ai-classify", "already-categorized"], &fix.iso);
    assert!(
        output.status.success(),
        "人读 manual classify 应成功：{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("已有分类，未重新分类；如需重新分类请先 library-category-set already-categorized --none"),
        "stdout={stdout}"
    );
}
