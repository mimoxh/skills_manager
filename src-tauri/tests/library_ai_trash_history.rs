//! 集成 11：#21 AI 自动分类 × #30 回收站/历史/同步 的语义衔接。只通过真实程序子进程、进程内 127.0.0.1 本地 S3 与本地 OpenAI 兼容接口验收。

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
    path::{Path, PathBuf},
    process::{Command, Output},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const MARKER: &str = ".skills-manager-isolation";
const ACCESS_KEY: &str = "FAKEAKIDINT11TEST";
const SECRET_KEY: &str = "fake-secret-int11-do-not-use";
const API_KEY: &str = "sk-FAKE-int11-test-key-0000";
const MODEL: &str = "fake-model-int11";
const BUCKET: &str = "nas-skills";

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
        .env_remove("SKILLS_MANAGER_TEST_NOW")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .env_remove("INT11_AK")
        .env_remove("INT11_SK")
        .env_remove("INT11_AI_KEY");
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
        "{label} 退出码应成功：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&String::from_utf8_lossy(&output.stdout))
        .unwrap_or_else(|error| panic!("{label} stdout 应为 JSON：{error}"))
}

fn assert_failed(output: &Output, label: &str) {
    assert!(
        !output.status.success(),
        "{label} 应失败：stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn initialize_library(iso: &Path) {
    let output = run(&["library-list", "--json"], iso);
    let listing = json_stdout(&output, "library-list 初始化");
    assert_eq!(listing["initialized"], true);
}

fn configure_sync(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                BUCKET,
                "--access-key-id-env",
                "INT11_AK",
                "--secret-access-key-env",
                "INT11_SK",
                "--encrypt",
                "off",
                "--json",
            ],
            iso,
            &[("INT11_AK", ACCESS_KEY), ("INT11_SK", SECRET_KEY)],
        )
    });
    json_stdout(&output, "library-sync-config");
}

fn configure_ai(iso: &Path, endpoint: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-ai-config",
                "--endpoint",
                endpoint,
                "--model",
                MODEL,
                "--api-key-env",
                "INT11_AI_KEY",
                "--json",
            ],
            iso,
            &[("INT11_AI_KEY", API_KEY)],
        )
    });
    let view = json_stdout(&output, "library-ai-config");
    assert_eq!(view["configured"], true);
}

fn sync_ok(iso: &Path, label: &str) {
    let output = run(&["library-sync", "--json"], iso);
    let report = json_stdout(&output, label);
    assert_eq!(report["status"], "ok", "{label} 报告：{report}");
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

fn add_skill(iso: &Path, skill: &str, version: &str, marker: &str, existing: bool) -> Value {
    let source = iso.join("inbox").join(format!("{skill}-{marker}"));
    write_skill(&source, skill, version, marker);
    let source_arg = source.to_string_lossy().to_string();
    let mut args = vec!["library-add".to_string(), source_arg];
    if existing {
        args.push("--skill".to_string());
        args.push(skill.to_string());
    }
    args.push("--json".to_string());
    let output = confirm::write(|| run_owned(&args, iso));
    let added = json_stdout(&output, "library-add");
    assert_eq!(added["status"], "added", "library-add 结果：{added}");
    added
}

fn show_json(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-show", skill, "--json"], iso);
    json_stdout(&output, "library-show")
}

fn category_names(show: &Value) -> Vec<String> {
    show["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|entry| entry["name"].as_str().expect("name").to_string())
        .collect()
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

fn history_json(iso: &Path, skill: &str) -> Value {
    let output = run(&["library-state-history", "--skill", skill, "--json"], iso);
    json_stdout(&output, "library-state-history")
}

fn entry_categories_locked(entry: &Value) -> Vec<(String, bool)> {
    entry["value"]["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|category| {
            (
                category["name"].as_str().expect("name").to_string(),
                category["locked"].as_bool().expect("locked"),
            )
        })
        .collect()
}

fn find_history_entry(entries: &[Value], categories: &[(&str, bool)]) -> Value {
    let wanted: Vec<(String, bool)> = categories
        .iter()
        .map(|(name, locked)| (name.to_string(), *locked))
        .collect();
    entries
        .iter()
        .find(|entry| entry_categories_locked(entry) == wanted)
        .unwrap_or_else(|| panic!("缺少分类为 {wanted:?} 的历史条目：{entries:?}"))
        .clone()
}

fn trash_json(iso: &Path, label: &str) -> Value {
    let output = run(&["library-trash", "--json"], iso);
    json_stdout(&output, label)
}

fn trash_item<'a>(trash: &'a Value, id: &str) -> &'a Value {
    trash["items"]
        .as_array()
        .expect("items 应为数组")
        .iter()
        .find(|entry| entry["id"] == id)
        .unwrap_or_else(|| panic!("回收站缺少 {id}：{trash}"))
}

fn review_json(iso: &Path) -> Value {
    let output = run(&["library-ai-review", "--json"], iso);
    json_stdout(&output, "library-ai-review")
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

fn conflicts_count(iso: &Path, label: &str) -> u64 {
    let output = run(&["library-sync-conflicts", "--json"], iso);
    let list = json_stdout(&output, label);
    list["conflictCount"].as_u64().expect("conflictCount")
}

fn linked_categories(iso: &Path) -> Vec<(String, bool)> {
    let output = run(&["harness-category-links", "--json"], iso);
    let links = json_stdout(&output, "harness-category-links");
    let entry = links["links"]
        .as_array()
        .expect("links")
        .iter()
        .find(|entry| entry["target"] == "opencode")
        .unwrap_or_else(|| panic!("应存在 opencode 关联：{links}"));
    entry["categories"]
        .as_array()
        .expect("categories")
        .iter()
        .map(|category| {
            (
                category["name"].as_str().expect("name").to_string(),
                category["exists"].as_bool().expect("exists"),
            )
        })
        .collect()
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

fn general_versions(show: &Value) -> Vec<String> {
    show["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")["versions"]
        .as_array()
        .expect("versions")
        .iter()
        .filter_map(|version| version["version"].as_str().map(str::to_string))
        .collect()
}

#[test]
fn ai_auto_and_approved_categories_enter_history_and_restore_without_requests() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    initialize_library(&iso);
    let server = LocalOpenAi::start();
    let endpoint = server.endpoint();
    configure_ai(&iso, &endpoint);

    server.push(local_openai::classify_reply(&["开发"], &[], 0.9));
    let added = add_skill(&iso, "ai-auto", "1.0.0", "ai-auto 正文", false);
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"], "classified",
        "{added}"
    );
    assert_eq!(server.requests().len(), 1, "ai-auto 入库应 1 请求");

    server.push(local_openai::classify_reply(&[], &["写作"], 0.9));
    let added = add_skill(&iso, "ai-review", "1.0.0", "ai-review 正文", false);
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"], "review",
        "{added}"
    );
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"], "newCategory",
        "{added}"
    );
    assert_eq!(server.requests().len(), 2, "ai-review 入库应累计 2 请求");

    let output = confirm::write(|| run(&["library-ai-approve", "ai-review", "--json"], &iso));
    let approved = json_stdout(&output, "library-ai-approve ai-review");
    assert_eq!(approved["status"], "approved", "{approved}");
    assert_eq!(approved["locked"], true, "{approved}");

    // ai-auto：应存在 [开发(locked:false)] 条目与更早的 [] 条目。
    let history = history_json(&iso, "ai-auto");
    let entries = history["entries"].as_array().expect("entries");
    let classified_entry = find_history_entry(entries, &[("开发", false)]);
    let classified_index = entries
        .iter()
        .position(|entry| entry["id"] == classified_entry["id"])
        .expect("classified 条目位置");
    let empty_entry = entries
        .iter()
        .skip(classified_index + 1)
        .find(|entry| entry_categories_locked(entry).is_empty())
        .unwrap_or_else(|| panic!("应有更早的空分类条目：{entries:?}"))
        .clone();
    let empty_id = empty_entry["id"].as_str().expect("entry id").to_string();
    let output = confirm::write(|| run(&["library-state-restore", &empty_id, "--json"], &iso));
    json_stdout(&output, "恢复 ai-auto 空分类");
    let shown = show_json(&iso, "ai-auto");
    assert_eq!(
        shown["categories"],
        serde_json::json!([]),
        "恢复后 ai-auto 应无分类：{shown}"
    );

    // ai-review：应存在 [写作(locked:true)] 条目与更早的 [] 条目。
    let history = history_json(&iso, "ai-review");
    let entries = history["entries"].as_array().expect("entries");
    let locked_entry = find_history_entry(entries, &[("写作", true)]);
    let locked_index = entries
        .iter()
        .position(|entry| entry["id"] == locked_entry["id"])
        .expect("locked 条目位置");
    let empty_entry = entries
        .iter()
        .skip(locked_index + 1)
        .find(|entry| entry_categories_locked(entry).is_empty())
        .unwrap_or_else(|| panic!("应有更早的空分类条目：{entries:?}"))
        .clone();
    let empty_id = empty_entry["id"].as_str().expect("entry id").to_string();
    let locked_id = locked_entry["id"].as_str().expect("entry id").to_string();

    let output = confirm::write(|| run(&["library-state-restore", &empty_id, "--json"], &iso));
    json_stdout(&output, "恢复 ai-review 空分类");
    let shown = show_json(&iso, "ai-review");
    assert_eq!(
        shown["categories"],
        serde_json::json!([]),
        "恢复后 ai-review 应无分类：{shown}"
    );
    assert_eq!(shown["categoriesLocked"], false, "{shown}");

    let output = confirm::write(|| run(&["library-state-restore", &locked_id, "--json"], &iso));
    json_stdout(&output, "恢复 ai-review 锁定分类");
    let shown = show_json(&iso, "ai-review");
    assert_eq!(
        shown["categories"],
        serde_json::json!([{"name": "写作", "locked": true}]),
        "恢复后 ai-review 应回到锁定写作：{shown}"
    );
    assert_eq!(shown["categoriesLocked"], true, "{shown}");

    assert_eq!(server.requests().len(), 2, "所有恢复不得触发任何 AI 请求");

    let history_text = fs::read_to_string(iso.join("data/library/history.json"))
        .expect("data/library/history.json 应存在");
    for needle in [
        endpoint.as_str(),
        MODEL,
        API_KEY,
        "AI 提议新分类",
        "proposedCategories",
    ] {
        assert!(
            !history_text.contains(needle),
            "history.json 不得包含 {needle}"
        );
    }
}

#[test]
fn trashed_skills_get_no_ai_requests_and_restored_skills_follow_ai_rules() {
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    initialize_library(&iso);

    // 配置 AI 之前：trash-locked 手动锁定分类；trash-plain 保持无分类。
    add_skill(&iso, "trash-locked", "1.0.0", "trash-locked 正文", false);
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "trash-locked",
                "--category",
                "开发",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "category-set trash-locked");
    add_skill(&iso, "trash-plain", "1.0.0", "trash-plain 正文", false);

    let server = LocalOpenAi::start();
    configure_ai(&iso, &server.endpoint());
    server.push(local_openai::classify_reply(&[], &["写作"], 0.9));
    let added = add_skill(&iso, "trash-review", "1.0.0", "trash-review 正文", false);
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"], "newCategory",
        "{added}"
    );
    assert_eq!(server.requests().len(), 1, "trash-review 入库应 1 请求");

    for skill in ["trash-review", "trash-locked", "trash-plain"] {
        let output = confirm::write(|| run(&["library-delete", skill, "--json"], &iso));
        json_stdout(&output, "library-delete");
    }
    let trash = trash_json(&iso, "library-trash");
    let skill_items: Vec<&Value> = trash["items"]
        .as_array()
        .expect("items")
        .iter()
        .filter(|entry| entry["kind"] == "skill")
        .collect();
    assert_eq!(skill_items.len(), 3, "回收站应有 3 个 skill 项：{trash}");

    let review = review_json(&iso);
    assert_eq!(
        review["items"],
        serde_json::json!([]),
        "回收站中的技能不得出现在待审：{review}"
    );
    let output = run(&["library-ai-approve", "trash-review", "--json"], &iso);
    assert_failed(&output, "approve 回收站中的技能");

    let output = run(
        &[
            "library-ai-classify",
            "trash-review",
            "trash-locked",
            "trash-plain",
            "--json",
        ],
        &iso,
    );
    let manual = json_stdout(&output, "library-ai-classify 三个回收站技能");
    let results = manual["results"].as_array().expect("results");
    assert_eq!(results.len(), 3, "{manual}");
    for result in results {
        assert_eq!(result["outcome"], "skippedMissing", "{result}");
    }
    let output = run(&["library-ai-classify", "--json"], &iso);
    let all = json_stdout(&output, "library-ai-classify no-arg");
    assert_eq!(
        all["results"],
        serde_json::json!([]),
        "无参数分类应无任何结果：{all}"
    );
    assert_eq!(server.requests().len(), 1, "回收站技能不得触发 AI 请求");

    for id in [
        "skill:trash-review",
        "skill:trash-locked",
        "skill:trash-plain",
    ] {
        let output = confirm::write(|| run(&["library-trash-restore", id, "--json"], &iso));
        let restored = json_stdout(&output, "library-trash-restore");
        assert_eq!(restored["restored"], true, "{restored}");
    }
    assert_eq!(server.requests().len(), 1, "恢复不得触发 AI 请求");

    let shown = show_json(&iso, "trash-locked");
    assert_eq!(
        shown["categories"],
        serde_json::json!([{"name": "开发", "locked": true}]),
        "{shown}"
    );
    let output = run(&["library-ai-classify", "trash-locked", "--json"], &iso);
    let manual = json_stdout(&output, "library-ai-classify trash-locked");
    assert_eq!(manual["results"][0]["outcome"], "skippedLocked", "{manual}");
    add_skill(&iso, "trash-locked", "1.1.0", "trash-locked 第二版", true);
    assert_eq!(
        server.requests().len(),
        1,
        "锁定技能入库新版本不得触发 AI 请求"
    );

    let review = review_json(&iso);
    let item = review["items"]
        .as_array()
        .expect("items")
        .iter()
        .find(|item| item["skill"] == "trash-review")
        .unwrap_or_else(|| panic!("trash-review 待审应重新有效：{review}"));
    assert_eq!(item["kind"], "newCategory", "{item}");
    assert_eq!(
        item["proposedCategories"],
        serde_json::json!(["写作"]),
        "{item}"
    );

    server.push(local_openai::classify_reply(&["开发"], &[], 0.9));
    let output = confirm::write(|| run(&["library-ai-classify", "--json"], &iso));
    let all = json_stdout(&output, "library-ai-classify no-arg after restore");
    let results = all["results"].as_array().expect("results");
    assert_eq!(results.len(), 1, "应只有 trash-plain 一个结果：{all}");
    assert_eq!(results[0]["skill"], "trash-plain", "{all}");
    assert_eq!(results[0]["outcome"], "classified", "{all}");
    assert_eq!(server.requests().len(), 2, "无参数分类应再发 1 请求");
    let requests = server.requests();
    let payload = user_payload(requests.last().expect("最后一次请求"));
    assert_eq!(
        payload["skill"]["name"], "trash-plain",
        "最后一次请求应为 trash-plain：{payload}"
    );

    let output = confirm::write(|| run(&["library-ai-approve", "trash-review", "--json"], &iso));
    let approved = json_stdout(&output, "library-ai-approve trash-review");
    assert_eq!(approved["status"], "approved", "{approved}");
    assert_eq!(
        approved["categories"],
        serde_json::json!(["写作"]),
        "{approved}"
    );
    assert_eq!(approved["locked"], true, "{approved}");
}

#[test]
fn ai_local_state_stays_out_of_sync_history_usage_and_backup_scope() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    initialize_library(&iso_a);
    initialize_library(&iso_b);

    let data_entries_at_init: Vec<String> = {
        let mut names: Vec<String> = fs::read_dir(iso_a.join("data"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        names
    };

    for iso in [&iso_a, &iso_b] {
        configure_sync(iso, &s3.endpoint);
    }

    let server = LocalOpenAi::start();
    let endpoint = server.endpoint();
    configure_ai(&iso_a, &endpoint);

    server.push(local_openai::classify_reply(&["开发"], &[], 0.9));
    let added = add_skill(&iso_a, "sync-auto", "1.0.0", "sync-auto 正文", false);
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"], "classified",
        "{added}"
    );
    server.push(local_openai::classify_reply(&[], &["写作"], 0.9));
    let added = add_skill(&iso_a, "sync-review", "1.0.0", "sync-review 正文", false);
    assert_eq!(
        added["autoClassification"]["results"][0]["reviewKind"], "newCategory",
        "{added}"
    );

    server.push(local_openai::classify_reply(&["文档"], &[], 0.9));
    let added = add_skill(&iso_a, "pdf-tools", "1.0.0", "pdf-tools v1 正文", false);
    assert_eq!(
        added["autoClassification"]["results"][0]["outcome"], "classified",
        "{added}"
    );
    let requests_before = server.requests().len();
    let added = add_skill(&iso_a, "pdf-tools", "1.1.0", "pdf-tools v2 正文", true);
    let r2 = added["revision"].as_str().expect("r2").to_string();
    assert_eq!(
        server.requests().len(),
        requests_before,
        "已分类技能入库新版本不得触发 AI 请求"
    );
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "library-recommend r2");
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "library-delete pdf-tools 1.0.0");

    sync_ok(&iso_a, "A 同步");
    sync_ok(&iso_b, "B 同步");
    sync_ok(&iso_a, "A 再同步");

    let corpus = bucket_corpus(&s3.bucket_dir(BUCKET));
    for needle in [
        endpoint.as_str(),
        MODEL,
        API_KEY,
        "library-ai",
        "AI 提议新分类",
        "proposedCategories",
        "reviews",
    ] {
        assert!(
            !corpus_contains(&corpus, needle),
            "同步对象不得包含 {needle}"
        );
    }
    let history_dir = s3.bucket_dir(BUCKET).join("skills-manager-v2/history");
    assert!(
        history_dir.exists() && fs::read_dir(&history_dir).unwrap().next().is_some(),
        "桶内应有 history/ 对象（检查才覆盖 #30 历史）"
    );
    let usage_dir = s3.bucket_dir(BUCKET).join("skills-manager-v2/usage");
    assert!(
        usage_dir.exists() && fs::read_dir(&usage_dir).unwrap().next().is_some(),
        "桶内应有 usage/ 对象（检查才覆盖 #30 使用记录）"
    );

    let output = run(&["library-ai-config", "--json"], &iso_b);
    let view = json_stdout(&output, "B library-ai-config");
    assert_eq!(view["configured"], false, "{view}");
    assert_eq!(view["hasApiKey"], false, "{view}");
    assert!(
        !iso_b.join("data/library-ai.json").exists(),
        "B 不得出现 data/library-ai.json"
    );
    let shown = show_json(&iso_b, "sync-auto");
    assert_eq!(
        shown["categories"],
        serde_json::json!([{"name": "开发", "locked": false}]),
        "{shown}"
    );
    let trash = trash_json(&iso_b, "B library-trash");
    let entry = trash_item(&trash, "version:pdf-tools/general/1.0.0");
    assert_eq!(entry["source"], "sync", "{entry}");

    assert!(
        iso_a.join("data/library-ai.json").exists(),
        "A 应存在 data/library-ai.json（检查才有意义）"
    );
    let excluded: [&str; 18] = [
        "migration",
        "webview",
        "catalog-repositories",
        "library",
        "harness-tags.json",
        "catalog-index.sqlite",
        "catalog-index.sqlite-wal",
        "catalog-index.sqlite-shm",
        "harness-verifications.json",
        "library-mcp-local.json",
        "verification",
        "drafts",
        "harness-takeovers.json",
        "library-sync.json",
        "library-sync.lock",
        "library-sync-queue.json",
        "library-ai.json",
        "library-installs.json",
    ];
    let mut final_entries: Vec<String> = fs::read_dir(iso_a.join("data"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        // 确认登记不进备份由 change_approval.rs 用真实备份验证。
        .filter(|path| !confirm::is_registry(path))
        .map(|path| path.file_name().unwrap().to_string_lossy().to_string())
        .collect();
    final_entries.sort();
    for name in &final_entries {
        if data_entries_at_init.contains(name) {
            continue;
        }
        assert!(
            excluded.contains(&name.as_str()),
            "data/ 新顶层条目 {name} 必须在备份排除清单内（init 时：{data_entries_at_init:?}，最终：{final_entries:?}）"
        );
    }
}

#[test]
fn category_rename_and_trash_tombstones_converge_between_instances() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint);
    }

    let added = add_skill(&iso_a, "pdf-tools", "1.0.0", "pdf v1 正文", false);
    let _r1 = added["revision"].as_str().expect("r1").to_string();
    let added = add_skill(&iso_a, "pdf-tools", "1.1.0", "pdf v2 正文", true);
    let r2 = added["revision"].as_str().expect("r2").to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "A recommend r2");
    add_skill(&iso_a, "doc-tools", "1.0.0", "doc 正文", false);
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "doc-tools",
                "--category",
                "开发",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "A category-set doc-tools");
    add_skill(&iso_a, "old-tools", "1.0.0", "old 正文", false);
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");

    let output = confirm::write(|| {
        run(
            &["harness-category-link", "opencode", "开发", "--json"],
            &iso_b,
        )
    });
    json_stdout(&output, "B harness-category-link 开发");

    // 并发编辑（期间无同步）。
    let output = confirm::write(|| {
        run(
            &["library-category-rename", "开发", "开发工具", "--json"],
            &iso_a,
        )
    });
    json_stdout(&output, "A rename 开发→开发工具");
    let output = confirm::write(|| {
        run(
            &[
                "library-delete",
                "pdf-tools",
                "--variant",
                "general",
                "--version",
                "1.0.0",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "A delete pdf-tools 1.0.0");
    let output = confirm::write(|| run(&["library-delete", "old-tools", "--json"], &iso_b));
    json_stdout(&output, "B delete old-tools");
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "文档",
                "--json",
            ],
            &iso_b,
        )
    });
    json_stdout(&output, "B category-set pdf-tools");

    sync_ok(&iso_a, "A 同步 1");
    sync_ok(&iso_b, "B 同步 1");
    sync_ok(&iso_a, "A 同步 2");
    sync_ok(&iso_b, "B 同步 2");

    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B")] {
        let listing = categories_json(iso);
        assert!(
            category_exists(&listing, "开发工具"),
            "{name} 应有开发工具：{listing}"
        );
        assert!(
            !category_exists(&listing, "开发"),
            "{name} 不得保留开发：{listing}"
        );
        let shown = show_json(iso, "doc-tools");
        assert_eq!(
            category_names(&shown),
            vec!["开发工具".to_string()],
            "{name} doc-tools 分类：{shown}"
        );
        let shown = show_json(iso, "pdf-tools");
        assert_eq!(
            general_versions(&shown),
            vec!["1.1.0".to_string()],
            "{name} pdf-tools 应只剩 1.1.0：{shown}"
        );
        assert_eq!(
            shown["categories"],
            serde_json::json!([{"name": "文档", "locked": true}]),
            "{name} pdf-tools 分类：{shown}"
        );
        let output = run(&["library-list", "--json"], iso);
        let list = json_stdout(&output, "library-list");
        assert!(
            !list["skills"]
                .as_array()
                .expect("skills")
                .iter()
                .any(|skill| skill["name"] == "old-tools"),
            "{name} old-tools 应不可见：{list}"
        );
        assert_eq!(
            conflicts_count(iso, "library-sync-conflicts"),
            0,
            "{name} 不应有冲突"
        );
    }

    assert_eq!(
        linked_categories(&iso_b),
        vec![("开发工具".to_string(), true)],
        "B 关联应跟随为开发工具"
    );
    let trash = trash_json(&iso_b, "B library-trash");
    let entry = trash_item(&trash, "version:pdf-tools/general/1.0.0");
    assert_eq!(entry["source"], "sync", "{entry}");
    let trash = trash_json(&iso_a, "A library-trash");
    let entry = trash_item(&trash, "skill:old-tools");
    assert_eq!(entry["kind"], "skill", "{entry}");
    assert_eq!(entry["source"], "sync", "{entry}");

    let history = history_json(&iso_b, "doc-tools");
    find_history_entry(
        history["entries"].as_array().expect("entries"),
        &[("开发工具", true)],
    );
    let history = history_json(&iso_a, "pdf-tools");
    find_history_entry(
        history["entries"].as_array().expect("entries"),
        &[("文档", true)],
    );

    let output = run(&["library-sync-status", "--json"], &iso_a);
    let device_a = json_stdout(&output, "A sync-status")["deviceId"]
        .as_str()
        .expect("A deviceId")
        .to_string();
    let output = run(&["library-sync-status", "--json"], &iso_b);
    let device_b = json_stdout(&output, "B sync-status")["deviceId"]
        .as_str()
        .expect("B deviceId")
        .to_string();
    let usage_dir = s3.bucket_dir(BUCKET).join("skills-manager-v2/usage");
    for device in [&device_a, &device_b] {
        assert!(
            usage_dir.join(format!("{device}.json")).exists(),
            "usage/ 应有设备 {device} 的对象"
        );
    }

    // B 恢复 pdf-tools 1.0.0；同步后两端收敛。
    let output = confirm::write(|| {
        run(
            &[
                "library-trash-restore",
                "version:pdf-tools/general/1.0.0",
                "--json",
            ],
            &iso_b,
        )
    });
    let restored = json_stdout(&output, "B 恢复 pdf-tools 1.0.0");
    assert_eq!(restored["restored"], true, "{restored}");
    sync_ok(&iso_b, "B 恢复后同步");
    sync_ok(&iso_a, "A 恢复后同步");
    sync_ok(&iso_b, "B 恢复后再同步");

    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B")] {
        let shown = show_json(iso, "pdf-tools");
        let mut versions = general_versions(&shown);
        versions.sort();
        assert_eq!(
            versions,
            vec!["1.0.0".to_string(), "1.1.0".to_string()],
            "{name} pdf-tools 应恢复两个版本：{shown}"
        );
        assert_eq!(
            shown["categories"],
            serde_json::json!([{"name": "文档", "locked": true}]),
            "{name} pdf-tools 分类应保持：{shown}"
        );
        let general = shown["variants"]
            .as_array()
            .expect("variants")
            .iter()
            .find(|variant| variant["name"] == "general")
            .expect("general 变体");
        assert_eq!(
            general["recommended"]["revision"],
            serde_json::json!(r2),
            "{name} 推荐应保持 r2：{shown}"
        );
    }
    assert_eq!(
        linked_categories(&iso_b),
        vec![("开发工具".to_string(), true)],
        "恢复后 B 关联应保持开发工具"
    );
    let trash = trash_json(&iso_a, "A 恢复后 library-trash");
    assert!(
        trash["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|entry| entry["id"] != "version:pdf-tools/general/1.0.0"),
        "A 回收站不得再有 pdf-tools 版本项：{trash}"
    );

    // 链式改名：开发工具 → 工程。
    let output = confirm::write(|| {
        run(
            &["library-category-rename", "开发工具", "工程", "--json"],
            &iso_b,
        )
    });
    json_stdout(&output, "B rename 开发工具→工程");
    sync_ok(&iso_b, "B 链式改名同步");
    sync_ok(&iso_a, "A 链式改名同步");
    sync_ok(&iso_b, "B 链式改名再同步");

    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B")] {
        let shown = show_json(iso, "doc-tools");
        assert_eq!(
            category_names(&shown),
            vec!["工程".to_string()],
            "{name} doc-tools 分类应为工程：{shown}"
        );
        let listing = categories_json(iso);
        assert!(
            category_exists(&listing, "工程"),
            "{name} 应有工程：{listing}"
        );
        assert!(
            !category_exists(&listing, "开发"),
            "{name} 不得有开发：{listing}"
        );
        assert!(
            !category_exists(&listing, "开发工具"),
            "{name} 不得有开发工具：{listing}"
        );
        assert_eq!(
            conflicts_count(iso, "library-sync-conflicts"),
            0,
            "{name} 链式改名后不应有冲突"
        );
    }
    assert_eq!(
        linked_categories(&iso_b),
        vec![("工程".to_string(), true)],
        "链式改名后 B 关联应收敛到工程"
    );
}

#[test]
fn trash_restore_keeps_local_categories_lock_and_recommendation_with_and_without_sync() {
    // Part 1：单实例、无同步、无 AI。
    let temp = tempfile::tempdir().unwrap();
    let iso = isolated_instance(temp.path(), "iso");
    initialize_library(&iso);

    let added = add_skill(&iso, "pdf-tools", "1.0.0", "keep-v1 正文", false);
    let r1 = added["revision"].as_str().expect("r1").to_string();
    let added = add_skill(&iso, "pdf-tools", "1.1.0", "keep-v2 正文", true);
    let r2 = added["revision"].as_str().expect("r2").to_string();
    let shown = show_json(&iso, "pdf-tools");
    let _recorded_recommended = shown["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体")["recommended"]
        .clone();
    // 自动推荐停留在首个版本 r1 且同修订推荐是 no-op（status unchanged），
    // 因此先手动改选 r2 再手动回到 r1，才能形成 manual 推荐。
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r2[..20],
                "--json",
            ],
            &iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "library-recommend r2")["status"],
        "changed"
    );
    let output = confirm::write(|| {
        run(
            &[
                "library-recommend",
                "pdf-tools",
                "--revision",
                &r1[..20],
                "--json",
            ],
            &iso,
        )
    });
    assert_eq!(
        json_stdout(&output, "library-recommend r1")["status"],
        "changed"
    );
    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "pdf-tools",
                "--category",
                "开发",
                "--json",
            ],
            &iso,
        )
    });
    json_stdout(&output, "category-set pdf-tools");
    let output = confirm::write(|| run(&["library-delete", "pdf-tools", "--json"], &iso));
    json_stdout(&output, "library-delete pdf-tools");
    let output = confirm::write(|| {
        run(
            &["library-trash-restore", "skill:pdf-tools", "--json"],
            &iso,
        )
    });
    let restored = json_stdout(&output, "library-trash-restore pdf-tools");
    assert_eq!(restored["restored"], true, "{restored}");

    let shown = show_json(&iso, "pdf-tools");
    assert_eq!(
        shown["categories"],
        serde_json::json!([{"name": "开发", "locked": true}]),
        "恢复后分类应保留：{shown}"
    );
    assert_eq!(shown["categoriesLocked"], true, "{shown}");
    let mut versions = general_versions(&shown);
    versions.sort();
    assert_eq!(
        versions,
        vec!["1.0.0".to_string(), "1.1.0".to_string()],
        "恢复后两个版本都应在：{shown}"
    );
    let general = shown["variants"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|variant| variant["name"] == "general")
        .expect("general 变体");
    assert_eq!(
        general["recommended"]["revision"],
        serde_json::json!(r1),
        "恢复后推荐应回到手动 r1：{shown}"
    );
    assert_eq!(
        general["recommended"]["mode"],
        serde_json::json!("manual"),
        "恢复后推荐 mode 应为 manual：{shown}"
    );

    // Part 2：双实例同步。
    let temp2 = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp2.path().join("s3"),
        &[BUCKET],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp2.path(), "iso-a");
    let iso_b = isolated_instance(temp2.path(), "iso-b");
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_sync(iso, &s3.endpoint);
    }

    add_skill(&iso_a, "sync-keep", "1.0.0", "sync-keep 正文", false);
    sync_ok(&iso_a, "A 初始同步");
    sync_ok(&iso_b, "B 初始同步");
    let shown = show_json(&iso_b, "sync-keep");
    assert_eq!(
        shown["categories"],
        serde_json::json!([]),
        "B 初始应无分类：{shown}"
    );

    let output = confirm::write(|| {
        run(
            &[
                "library-category-set",
                "sync-keep",
                "--category",
                "文档",
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "A category-set sync-keep");
    let output = confirm::write(|| run(&["library-delete", "sync-keep", "--json"], &iso_a));
    json_stdout(&output, "A library-delete sync-keep");
    let output = confirm::write(|| {
        run(
            &["library-trash-restore", "skill:sync-keep", "--json"],
            &iso_a,
        )
    });
    let restored = json_stdout(&output, "A library-trash-restore sync-keep");
    assert_eq!(restored["restored"], true, "{restored}");
    let shown = show_json(&iso_a, "sync-keep");
    assert_eq!(
        shown["categories"],
        serde_json::json!([{"name": "文档", "locked": true}]),
        "A 恢复后分类应保留：{shown}"
    );

    sync_ok(&iso_a, "A 恢复后同步");
    sync_ok(&iso_b, "B 同步");
    sync_ok(&iso_a, "A 再同步");
    let shown = show_json(&iso_b, "sync-keep");
    assert_eq!(
        shown["categories"],
        serde_json::json!([{"name": "文档", "locked": true}]),
        "B 同步后分类应为文档：{shown}"
    );
    for (iso, name) in [(&iso_a, "A"), (&iso_b, "B")] {
        assert_eq!(
            conflicts_count(iso, "library-sync-conflicts"),
            0,
            "{name} 不应有冲突"
        );
    }
    let trash = trash_json(&iso_a, "A library-trash");
    assert!(
        trash["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|entry| entry["id"] != "skill:sync-keep"),
        "A 回收站不得再有 sync-keep 项：{trash}"
    );
}
