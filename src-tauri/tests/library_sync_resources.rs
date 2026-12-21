//! #27 多类型资源同步验收：变体与目标、推荐、分类与锁定、验证结果、可分享 MCP 随新版同步到对端。
//!
//! 只通过真实程序子进程和进程内回环 S3（127.0.0.1）验收；子进程 PATH 不含任何真实 Harness CLI，凭据均为假值。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

#[path = "support/mcp_launch.rs"]
mod mcp_launch;

use local_s3::{LocalS3, Policy};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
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

fn variant<'a>(show: &'a Value, name: &str) -> &'a Value {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .find(|variant| variant["name"] == name)
        .unwrap_or_else(|| panic!("应有变体 {name}：{show}"))
}

fn variant_summary(show: &Value) -> Vec<Value> {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .map(|variant| {
            json!({
                "name": variant["name"],
                "targets": variant["targets"],
                "recommended": variant["recommended"],
            })
        })
        .collect()
}

fn verification_for<'a>(revision: &'a Value, target: &str) -> Option<&'a Value> {
    revision["verifications"]
        .as_array()
        .expect("verifications 应为数组")
        .iter()
        .find(|record| record["target"] == target)
}

fn create_dedicated_variant(
    iso: &Path,
    base_revision: &str,
    variant_name: &str,
    target: &str,
    marker: &str,
) -> String {
    let output = run(&["draft-create", "--from", base_revision, "--json"], iso);
    let draft = json_stdout(&output, "draft-create");
    let draft_id = draft["id"].as_str().expect("草稿 id").to_string();
    let draft_path = PathBuf::from(draft["path"].as_str().expect("草稿路径"));
    let mut skill_md = fs::read_to_string(draft_path.join("SKILL.md")).unwrap();
    skill_md.push_str(marker);
    skill_md.push('\n');
    fs::write(draft_path.join("SKILL.md"), skill_md).unwrap();
    draft_verify_manual(iso, &draft_id, target);
    let output = confirm::write(|| {
        run(
            &[
                "draft-promote",
                &draft_id,
                "--variant",
                variant_name,
                "--target",
                target,
                "--json",
            ],
            iso,
        )
    });
    let promoted = json_stdout(&output, "draft-promote 专用变体");
    promoted["revision"]
        .as_str()
        .expect("专用变体修订")
        .to_string()
}

fn verify_manual(iso: &Path, revision: &str, target: &str) {
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                revision,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ],
            iso,
        )
    });
    let verified = json_stdout(&output, "library-verify 人工通过");
    assert_eq!(verified["status"], "passed", "library-verify：{verified}");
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

fn add_library_mcp(iso: &Path, config: &Value) {
    let text = config.to_string();
    let output = confirm::write(|| run(&["add-library-mcp", "--config", &text, "--json"], iso));
    json_stdout(&output, "add-library-mcp");
}

fn library_mcp_list(iso: &Path, label: &str) -> Vec<Value> {
    let output = run(&["list-library-mcp", "--json"], iso);
    json_stdout(&output, label)
        .as_array()
        .unwrap_or_else(|| panic!("{label} 应为数组"))
        .clone()
}

fn tree_contains(root: &Path, needle: &str) -> Vec<PathBuf> {
    files_under(root)
        .into_iter()
        .filter(|path| {
            fs::read(path).is_ok_and(|bytes| {
                bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes())
            })
        })
        .collect()
}

/// TDD 入口（#27）：甲创建专用变体、设置锁定分类、通过一个目标验证、添加含密钥的 MCP 服务；
/// 同步后乙看到相同的变体、锁定、验证结果和占位符密钥。
#[test]
fn variant_lock_verification_and_mcp_placeholder_reach_the_other_instance() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24-tools";
    let base_revision = add_skill(&iso_a, "sm24-tools", skill, "1.0.0", &token("sm24-base"));
    let dedicated_revision = create_dedicated_variant(
        &iso_a,
        &base_revision,
        "cursor-only",
        "cursor",
        &token("sm24-cursor-only"),
    );
    let category = token("sm24-category");
    add_category_locked(&iso_a, skill, &category);
    verify_manual(&iso_a, &base_revision, "cursor");

    let fake_secret = token("fake-mcp-token-sm24");
    add_library_mcp(
        &iso_a,
        &json!({
            "mcpServers": {
                "sm24-github": {
                    "command": "npx",
                    "args": ["-y", "@modelcontextprotocol/server-github"],
                    "env": {"GITHUB_PERSONAL_ACCESS_TOKEN": fake_secret, "LOG_LEVEL": "info"}
                }
            }
        }),
    );
    let show_a = show_json(&iso_a, skill, "A library-show");
    assert_eq!(
        variant(&show_a, "cursor-only")["targets"],
        json!(["cursor"])
    );

    let report_a = sync_json(&iso_a, "A library-sync");
    assert_eq!(report_a["status"], "ok", "A 同步报告：{report_a}");
    let report_b = sync_json(&iso_b, "B library-sync");
    assert_eq!(report_b["status"], "ok", "B 同步报告：{report_b}");

    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        variant(&show_b, "cursor-only")["targets"],
        json!(["cursor"]),
        "B 应看到专用变体及其目标：{show_b}"
    );
    assert_eq!(
        variant_summary(&show_b),
        variant_summary(&show_a),
        "两端变体（名称、目标、推荐）应一致"
    );
    assert_eq!(
        show_b["categories"],
        json!([{"name": category, "locked": true}]),
        "B 应看到锁定分类：{show_b}"
    );
    assert_eq!(
        show_b["categoriesLocked"], true,
        "B 上分类应为锁定：{show_b}"
    );

    for revision in [&base_revision, &dedicated_revision] {
        let entry = revision_entry(&show_b, revision);
        let record = verification_for(entry, "cursor")
            .unwrap_or_else(|| panic!("B 应看到 {revision} 的 cursor 验证：{entry}"));
        assert_eq!(record["status"], "passed", "{entry}");
        assert!(
            entry["distributableTo"]
                .as_array()
                .expect("distributableTo 应为数组")
                .iter()
                .any(|target| target == "cursor"),
            "同步来的通过记录应使 {revision} 可分发到 cursor：{entry}"
        );
        assert!(
            !entry["pendingTargets"]
                .as_array()
                .expect("pendingTargets 应为数组")
                .iter()
                .any(|pending| pending["target"] == "cursor"),
            "已通过的 cursor 不应再待补验：{entry}"
        );
    }

    let servers_b = library_mcp_list(&iso_b, "B list-library-mcp");
    let server = servers_b
        .iter()
        .find(|server| server["name"] == "sm24-github")
        .unwrap_or_else(|| panic!("B 应看到可分享的 MCP 服务：{servers_b:?}"));
    assert_eq!(server["command"], "npx");
    assert_eq!(
        server["args"],
        json!(["-y", "@modelcontextprotocol/server-github"])
    );
    assert_eq!(
        server["env"]["GITHUB_PERSONAL_ACCESS_TOKEN"], "<secret:env.GITHUB_PERSONAL_ACCESS_TOKEN>",
        "B 上密钥应为占位符：{server}"
    );
    assert_eq!(server["env"]["LOG_LEVEL"], "info");
    assert_eq!(
        server["secrets"],
        json!(["env.GITHUB_PERSONAL_ACCESS_TOKEN"])
    );

    let leaked_b = tree_contains(&iso_b, &fake_secret);
    assert!(leaked_b.is_empty(), "B 不得出现 A 的密钥值：{leaked_b:?}");
    let corpus = bucket_corpus(&s3.bucket_dir("nas-skills").join("skills-manager-v2"));
    assert_corpus_lacks(&corpus, &fake_secret);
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

/// 推荐版本与改选记录（mode、setAt）两端一致；对端新增版本不推进推荐。
#[test]
fn recommendation_and_reselection_record_match_on_both_instances() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24-recommend";
    let r1 = add_skill(&iso_a, "rec-r1", skill, "1.0.0", &token("sm24-rec-r1"));
    let r2 = add_skill_with_override(
        &iso_a,
        "rec-r2",
        skill,
        "1.1.0",
        &token("sm24-rec-r2"),
        Some(skill),
    );
    let dedicated = create_dedicated_variant(&iso_a, &r1, "trae-only", "trae", &token("sm24-trae"));
    recommend(&iso_a, skill, "general", &r2);

    sync_json(&iso_a, "A 第一次同步");
    sync_json(&iso_b, "B 第一次同步");
    let show_a = show_json(&iso_a, skill, "A library-show");
    let show_b = show_json(&iso_b, skill, "B library-show");
    let general_b = &variant(&show_b, "general")["recommended"];
    assert_eq!(general_b["revision"], r2, "B 应看到改选后的推荐：{show_b}");
    assert_eq!(general_b["mode"], "manual", "B 应看到改选记录：{show_b}");
    assert_eq!(
        variant_summary(&show_b),
        variant_summary(&show_a),
        "两端推荐与改选记录应一致"
    );
    assert_eq!(
        variant(&show_b, "trae-only")["recommended"]["revision"],
        dedicated
    );

    recommend(&iso_a, skill, "general", &r1);
    sync_json(&iso_a, "A 改回后同步");
    sync_json(&iso_b, "B 第二次同步");
    let show_a = show_json(&iso_a, skill, "A 改回后 library-show");
    let show_b = show_json(&iso_b, skill, "B 第二次 library-show");
    assert_eq!(variant(&show_b, "general")["recommended"]["revision"], r1);
    assert_eq!(
        variant_summary(&show_b),
        variant_summary(&show_a),
        "再次改选后两端仍一致（含 setAt）"
    );

    let r3 = add_skill_with_override(
        &iso_b,
        "rec-r3",
        skill,
        "1.2.0",
        &token("sm24-rec-r3"),
        Some(skill),
    );
    sync_json(&iso_b, "B 新增版本后同步");
    sync_json(&iso_a, "A 拉取新版本");
    let show_a = show_json(&iso_a, skill, "A 拉取后 library-show");
    let show_b = show_json(&iso_b, skill, "B 新增后 library-show");
    revision_entry(&show_a, &r3);
    for show in [&show_a, &show_b] {
        let recommended = &variant(show, "general")["recommended"];
        assert_eq!(recommended["revision"], r1, "新增版本不得推进推荐：{show}");
        assert_eq!(recommended["mode"], "manual", "{show}");
    }
    assert_eq!(variant_summary(&show_a), variant_summary(&show_b));
}

fn category_names(iso: &Path, label: &str) -> BTreeSet<String> {
    let output = run(&["library-categories", "--json"], iso);
    let listing = json_stdout(&output, label);
    listing["categories"]
        .as_array()
        .unwrap_or_else(|| panic!("{label} categories 应为数组：{listing}"))
        .iter()
        .map(|category| category["name"].as_str().unwrap().to_string())
        .collect()
}

fn category_command(iso: &Path, args: &[&str], label: &str) -> Value {
    let mut full = args.to_vec();
    full.push("--json");
    let output = confirm::write(|| run(&full, iso));
    json_stdout(&output, label)
}

/// 分类清单（含预设的重命名、删除与新增）在两端一致，双向编辑都不被回退。
#[test]
fn category_list_and_preset_edits_match_on_both_instances() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let presets_b = category_names(&iso_b, "B 初始分类");
    assert!(
        presets_b.contains("开发") && presets_b.contains("文档"),
        "{presets_b:?}"
    );

    let skill = "sm24-categories";
    add_skill(
        &iso_a,
        "cat-skill",
        skill,
        "1.0.0",
        &token("sm24-cat-skill"),
    );
    let extra = token("sm24-extra");
    category_command(
        &iso_a,
        &["library-category-rename", "开发", "开发工具"],
        "A 重命名预设",
    );
    category_command(
        &iso_a,
        &["library-category-delete", "文档", "--yes"],
        "A 删除预设",
    );
    category_command(&iso_a, &["library-category-add", &extra], "A 新增分类");
    category_command(
        &iso_a,
        &["library-category-set", skill, "--category", "开发工具"],
        "A 设置分类",
    );

    sync_json(&iso_a, "A 第一次同步");
    sync_json(&iso_b, "B 第一次同步");
    let names_a = category_names(&iso_a, "A 分类");
    let names_b = category_names(&iso_b, "B 分类");
    assert!(
        names_b.contains("开发工具") && names_b.contains(&extra),
        "{names_b:?}"
    );
    assert!(
        !names_b.contains("开发") && !names_b.contains("文档"),
        "{names_b:?}"
    );
    assert_eq!(names_b, names_a, "两端分类清单应一致");
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        show_b["categories"],
        json!([{"name": "开发工具", "locked": true}])
    );

    let b_only = token("sm24-b-only");
    category_command(&iso_b, &["library-category-add", &b_only], "B 新增分类");
    category_command(
        &iso_b,
        &["library-category-delete", "效率", "--yes"],
        "B 删除预设",
    );
    sync_json(&iso_b, "B 第二次同步");
    sync_json(&iso_a, "A 第二次同步");
    let names_a = category_names(&iso_a, "A 第二次分类");
    let names_b = category_names(&iso_b, "B 第二次分类");
    assert!(
        names_a.contains(&b_only) && !names_a.contains("效率"),
        "{names_a:?}"
    );
    assert!(
        names_a.contains("开发工具") && !names_a.contains("文档"),
        "{names_a:?}"
    );
    assert_eq!(names_a, names_b, "双向编辑后两端分类清单应一致");
}

fn apply_auto_categories(
    iso: &Path,
    skill: &str,
    category: &str,
) -> skill_sync_manager_lib::library_categories::SuggestionOutcome {
    let locations = skill_sync_manager_lib::legacy_migration::LegacyLocations {
        data_dir: iso.join("data"),
        hub_dir: iso.join("hub"),
    };
    let suggestions = vec![
        skill_sync_manager_lib::library_categories::CategorySuggestion {
            skill: skill.to_string(),
            categories: vec![category.to_string()],
        },
    ];
    skill_sync_manager_lib::library_categories::apply_category_suggestions(&locations, &suggestions)
        .expect("apply_category_suggestions 应成功")
}

/// 同步来的锁定阻止对端自动分类；解锁同步后对端才允许自动分类。
/// 自动分类目前只有库 API 入口（#21 尚无 CLI/MCP），沿用 #20 S7 的接缝。
#[test]
fn synced_lock_blocks_auto_classification_until_unlocked() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24-locked";
    add_skill(
        &iso_a,
        "locked-skill",
        skill,
        "1.0.0",
        &token("sm24-locked"),
    );
    category_command(
        &iso_a,
        &["library-category-set", skill, "--category", "开发"],
        "A 手动设置分类",
    );
    sync_json(&iso_a, "A 同步锁定");
    sync_json(&iso_b, "B 拉取锁定");

    let outcome = apply_auto_categories(&iso_b, skill, "效率");
    assert!(outcome.applied.is_empty(), "锁定的 Skill 不得被自动分类");
    assert_eq!(outcome.skipped_locked, [skill.to_string()]);
    let show_b = show_json(&iso_b, skill, "B 自动分类后");
    assert_eq!(
        show_b["categories"],
        json!([{"name": "开发", "locked": true}])
    );

    category_command(&iso_a, &["library-category-unlock", skill], "A 解锁");
    sync_json(&iso_a, "A 同步解锁");
    sync_json(&iso_b, "B 拉取解锁");
    let show_b = show_json(&iso_b, skill, "B 解锁后");
    assert_eq!(
        show_b["categoriesLocked"], false,
        "解锁应同步到 B：{show_b}"
    );
    let outcome = apply_auto_categories(&iso_b, skill, "效率");
    assert_eq!(outcome.applied, [skill.to_string()], "解锁后允许自动分类");
    let show_b = show_json(&iso_b, skill, "B 解锁后自动分类");
    assert_eq!(
        show_b["categories"],
        json!([{"name": "效率", "locked": false}])
    );
}

fn pending_target_keys(entry: &Value) -> BTreeSet<String> {
    entry["pendingTargets"]
        .as_array()
        .expect("pendingTargets 应为数组")
        .iter()
        .map(|pending| pending["target"].as_str().unwrap().to_string())
        .collect()
}

/// 验证结果按「修订 × 目标」同步：对端看到已通过、未通过和待补验的目标，对端补验后回传。
#[test]
fn verification_results_sync_per_revision_and_target() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24-verify";
    let base = add_skill(
        &iso_a,
        "verify-base",
        skill,
        "1.0.0",
        &token("sm24-verify-base"),
    );
    let output = run(&["draft-create", "--from", &base, "--json"], &iso_a);
    let draft = json_stdout(&output, "draft-create");
    let draft_id = draft["id"].as_str().unwrap().to_string();
    let draft_path = PathBuf::from(draft["path"].as_str().unwrap());
    let mut skill_md = fs::read_to_string(draft_path.join("SKILL.md")).unwrap();
    skill_md.push_str(&token("sm24-two-targets"));
    fs::write(draft_path.join("SKILL.md"), skill_md).unwrap();
    draft_verify_manual(&iso_a, &draft_id, "cursor");
    let output = confirm::write(|| {
        run(
            &[
                "draft-promote",
                &draft_id,
                "--variant",
                "editors",
                "--target",
                "cursor",
                "--target",
                "trae",
                "--json",
            ],
            &iso_a,
        )
    });
    let dedicated = json_stdout(&output, "draft-promote 双目标")["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &base,
                "--target",
                "opencode",
                "--manual",
                "failed",
                "--json",
            ],
            &iso_a,
        )
    });
    assert_eq!(
        json_stdout(&output, "library-verify failed")["status"],
        "failed"
    );

    sync_json(&iso_a, "A 同步");
    sync_json(&iso_b, "B 同步");
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        variant(&show_b, "editors")["targets"],
        json!(["cursor", "trae"])
    );
    let dedicated_b = revision_entry(&show_b, &dedicated);
    assert_eq!(
        verification_for(dedicated_b, "cursor").map(|record| &record["status"]),
        Some(&json!("passed")),
        "{dedicated_b}"
    );
    assert_eq!(
        pending_target_keys(dedicated_b),
        BTreeSet::from(["trae".to_string()]),
        "B 应看到 trae 待补验：{dedicated_b}"
    );
    assert_eq!(dedicated_b["distributableTo"], json!(["cursor"]));
    let base_b = revision_entry(&show_b, &base);
    assert_eq!(
        verification_for(base_b, "opencode").map(|record| &record["status"]),
        Some(&json!("failed")),
        "未通过结果也按修订 × 目标同步：{base_b}"
    );
    assert_eq!(base_b["distributableTo"], json!([]), "{base_b}");

    verify_manual(&iso_b, &dedicated, "trae");
    sync_json(&iso_b, "B 补验后同步");
    sync_json(&iso_a, "A 拉取补验");
    let show_a = show_json(&iso_a, skill, "A 拉取补验后");
    let dedicated_a = revision_entry(&show_a, &dedicated);
    assert_eq!(
        verification_for(dedicated_a, "trae").map(|record| &record["status"]),
        Some(&json!("passed")),
        "B 的补验应回传到 A：{dedicated_a}"
    );
    assert!(pending_target_keys(dedicated_a).is_empty(), "{dedicated_a}");
    assert_eq!(dedicated_a["distributableTo"], json!(["cursor", "trae"]));
}

fn server_named<'a>(servers: &'a [Value], name: &str) -> &'a Value {
    servers
        .iter()
        .find(|server| server["name"] == name)
        .unwrap_or_else(|| panic!("应有 MCP 服务 {name}：{servers:?}"))
}

/// 同步来的 MCP 服务只有占位符：对端填写密钥与本机路径前不可写入，填写后才可写入，
/// 填写的值只留在对端本机。
#[test]
fn synced_mcp_server_becomes_writable_only_after_local_fill() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let secret_a = token("fake-mcp-secret-a");
    let command_a = iso_a.join("home/bin/sm24-local-tool");
    add_library_mcp(
        &iso_a,
        &json!({
            "mcpServers": {
                "sm24-local": {
                    "command": command_a.to_string_lossy(),
                    "args": ["--verbose"],
                    "env": {"SERVICE_API_KEY": secret_a}
                }
            }
        }),
    );
    let servers_a = library_mcp_list(&iso_a, "A list-library-mcp");
    assert_eq!(server_named(&servers_a, "sm24-local")["writable"], true);

    sync_json(&iso_a, "A 同步");
    sync_json(&iso_b, "B 同步");
    let servers_b = library_mcp_list(&iso_b, "B list-library-mcp");
    let server_b = server_named(&servers_b, "sm24-local");
    assert_eq!(server_b["command"], "<local:command>");
    assert_eq!(
        server_b["env"]["SERVICE_API_KEY"],
        "<secret:env.SERVICE_API_KEY>"
    );
    assert_eq!(server_b["missingSecrets"], json!(["env.SERVICE_API_KEY"]));
    assert_eq!(server_b["missingLocalPaths"], json!(["command"]));
    assert_eq!(server_b["writable"], false, "未填写前不可写入：{server_b}");

    let output = run(
        &[
            "library-mcp-fill",
            "sm24-local",
            "--local",
            "args[0]=/tmp/x",
            "--json",
        ],
        &iso_b,
    );
    assert!(!output.status.success(), "不在 localPaths 中的字段应拒绝");

    let secret_b = token("fake-mcp-secret-b");
    let command_b = iso_b.join("home/opt/sm24-local-tool-b");
    let local_arg = format!("command={}", command_b.to_string_lossy());
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-mcp-fill",
                "sm24-local",
                "--secret",
                "env.SERVICE_API_KEY=SM24_MCP_SECRET",
                "--local",
                &local_arg,
                "--json",
            ],
            &iso_b,
            &[("SM24_MCP_SECRET", secret_b.as_str())],
        )
    });
    let filled = json_stdout(&output, "library-mcp-fill");
    assert_eq!(filled["writable"], true, "{filled}");
    assert_eq!(filled["missingSecrets"], json!([]));
    assert_eq!(filled["missingLocalPaths"], json!([]));
    let servers_b = library_mcp_list(&iso_b, "B 填写后 list-library-mcp");
    let server_b = server_named(&servers_b, "sm24-local");
    assert_eq!(server_b["writable"], true, "{server_b}");
    assert_eq!(
        server_b["env"]["SERVICE_API_KEY"],
        "<secret:env.SERVICE_API_KEY>"
    );

    let secret_files = tree_contains(&iso_b, &secret_b);
    assert_eq!(
        secret_files,
        vec![iso_b.join("secrets/secrets.json")],
        "填写的密钥只应在 B 的机密存储"
    );

    sync_json(&iso_b, "B 填写后同步");
    sync_json(&iso_a, "A 再同步");
    let corpus = bucket_corpus(&s3.bucket_dir("nas-skills").join("skills-manager-v2"));
    for needle in [
        secret_a.as_str(),
        secret_b.as_str(),
        "sm24-local-tool",
        "sm24-local-tool-b",
    ] {
        assert_corpus_lacks(&corpus, needle);
    }
    let servers_a = library_mcp_list(&iso_a, "A 再同步后 list-library-mcp");
    let server_a = server_named(&servers_a, "sm24-local");
    assert_eq!(
        server_a["writable"], true,
        "A 本机的值不受 B 填写影响：{server_a}"
    );
    assert!(
        tree_contains(&iso_a, &secret_b).is_empty(),
        "B 的密钥不得出现在 A"
    );
}

/// 上传前扫描可分享的 MCP 服务（args、env、headers、url）：疑似密钥的服务被拦下并说明原因，
/// 不进入桶，其他服务照常同步。
#[test]
fn suspicious_mcp_server_is_held_back_before_upload() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let leaked = format!("ghp_{}", "FAKE".repeat(9));
    add_library_mcp(
        &iso_a,
        &json!({
            "mcpServers": {
                "sm24-leaky": {"command": "leaky-mcp", "args": ["serve", leaked]},
                "sm24-clean": {"command": "clean-mcp", "args": ["--port", "8080"]}
            }
        }),
    );
    mcp_launch::assert_listed_masked(&iso_a, "sm24-leaky", 1, &leaked);
    assert_eq!(
        mcp_launch::launched_args(&iso_a, "sm24-leaky")[1],
        leaked,
        "前置：#24 规则不会把裸参数改成占位符"
    );

    let report_a = sync_json(&iso_a, "A 同步");
    assert_eq!(report_a["status"], "needsReview", "{report_a}");
    let blocked = report_a["mcpBlocked"]
        .as_array()
        .unwrap_or_else(|| panic!("报告应有 mcpBlocked：{report_a}"));
    assert_eq!(blocked.len(), 1, "{report_a}");
    assert_eq!(blocked[0]["server"], "sm24-leaky");
    assert!(
        blocked[0]["findings"]
            .as_array()
            .expect("findings 应为数组")
            .iter()
            .any(|finding| finding["path"] == "args[1]" && finding["rule"] == "githubToken"),
        "应指出 args[1] 疑似 GitHub 令牌：{report_a}"
    );
    assert!(
        !report_a.to_string().contains(&leaked),
        "报告不得包含完整令牌：{report_a}"
    );

    let corpus = bucket_corpus(&s3.bucket_dir("nas-skills").join("skills-manager-v2"));
    assert_corpus_lacks(&corpus, &leaked);
    assert_corpus_lacks(&corpus, "sm24-leaky");
    assert!(
        corpus_contains(&corpus, "sm24-clean"),
        "正控：干净服务应上传"
    );

    sync_json(&iso_b, "B 同步");
    let servers_b = library_mcp_list(&iso_b, "B list-library-mcp");
    assert!(
        servers_b
            .iter()
            .all(|server| server["name"] != "sm24-leaky"),
        "被拦下的服务不应到达 B：{servers_b:?}"
    );
    server_named(&servers_b, "sm24-clean");
}

/// 元数据同步内容不含草稿、分发关系、Harness 设置与本机路径：自定义 Harness 的验证、
/// 带本机路径的验证备注、草稿和 MCP 本机路径都不进入桶。
#[test]
fn metadata_documents_exclude_drafts_harness_settings_and_local_paths() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24-local-only";
    let base = add_skill(
        &iso_a,
        "local-only",
        skill,
        "1.0.0",
        &token("sm24-local-only"),
    );

    let harness_name = token("SM24Harness");
    let harness_skills = iso_a.join("home/tools/sm24/skills");
    let custom_id = add_custom_harness(&iso_a, &harness_name, &harness_skills);
    let custom_target = format!("custom:{custom_id}");
    verify_manual(&iso_a, &base, &custom_target);

    let path_note = format!("checked in {}", iso_a.join("home/notes").to_string_lossy());
    let output = confirm::write(|| {
        run(
            &[
                "library-verify",
                &base,
                "--target",
                "cursor",
                "--manual",
                "passed",
                "--note",
                &path_note,
                "--json",
            ],
            &iso_a,
        )
    });
    json_stdout(&output, "library-verify 带路径备注");

    let draft_marker = token("sm24-draft-only");
    let draft_folder = iso_a.join("inbox/sm24-draft");
    write_skill(&draft_folder, "sm24-draft", "1.0.0", &draft_marker);
    let folder_arg = draft_folder.to_string_lossy().to_string();
    let output = run(&["draft-import", &folder_arg, "--json"], &iso_a);
    json_stdout(&output, "draft-import");

    let mcp_path = iso_a.join("home/bin").join(token("sm24-mcp-bin"));
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {"sm24-pathy": {"command": mcp_path.to_string_lossy()}}}),
    );
    fs::write(
        iso_a.join("data/harness-tags.json"),
        format!("{{\"{harness_name}\":[\"demo\"]}}\n"),
    )
    .unwrap();

    let report = sync_json(&iso_a, "A 同步");
    assert_eq!(report["status"], "ok", "{report}");
    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");
    let meta_files = files_under(&prefix_dir.join("meta"));
    assert_eq!(meta_files.len(), 1, "应有一份 meta 文档：{meta_files:?}");
    let meta: Value = serde_json::from_slice(&fs::read(&meta_files[0]).unwrap()).unwrap();
    let items = meta["items"].as_object().expect("items 应为对象");
    for key in items.keys() {
        assert!(
            ["variant/", "skill/", "category/", "verification/", "mcp/"]
                .iter()
                .any(|prefix| key.starts_with(prefix)),
            "meta 只能含资源库条目：{key}"
        );
    }
    let cursor_key = format!("verification/{base}/cursor");
    let cursor_record = &items
        .get(&cursor_key)
        .unwrap_or_else(|| panic!("正控：应同步 cursor 验证：{meta}"))["value"];
    assert_eq!(cursor_record["note"], Value::Null, "带本机路径的备注应置空");
    assert!(
        !items.contains_key(&format!("verification/{base}/{custom_target}")),
        "自定义 Harness 的验证不同步"
    );
    assert_eq!(
        items["mcp/sm24-pathy"]["value"]["command"], "<local:command>",
        "MCP 本机路径只以占位符同步"
    );

    let corpus = bucket_corpus(&prefix_dir);
    let iso_text = iso_a.to_string_lossy().to_string();
    let iso_canonical = fs::canonicalize(&iso_a)
        .unwrap()
        .to_string_lossy()
        .to_string();
    for needle in [
        harness_name.as_str(),
        custom_id.as_str(),
        draft_marker.as_str(),
        "sm24-draft",
        "sm24-mcp-bin",
        iso_text.as_str(),
        iso_canonical.as_str(),
        "harnessTags",
        "skillsPath",
        "installed",
    ] {
        assert_corpus_lacks(&corpus, needle);
    }

    sync_json(&iso_b, "B 同步");
    let output = run(&["draft-list", "--json"], &iso_b);
    assert_eq!(json_stdout(&output, "B draft-list")["drafts"], json!([]));
    let show_b = show_json(&iso_b, skill, "B library-show");
    let base_b = revision_entry(&show_b, &base);
    assert!(
        verification_for(base_b, &custom_target).is_none(),
        "{base_b}"
    );
    assert_eq!(
        verification_for(base_b, "cursor").map(|record| &record["note"]),
        Some(&Value::Null)
    );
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

fn revision_object(prefix_dir: &Path, revision: &str) -> PathBuf {
    prefix_dir
        .join("revisions")
        .join(format!("{}.zip", revision_hex(revision)))
}

fn has_revision(show: &Value, revision: &str) -> bool {
    show["variants"]
        .as_array()
        .expect("variants 应为数组")
        .iter()
        .flat_map(|variant| variant["versions"].as_array().unwrap().iter())
        .flat_map(|version| version["revisions"].as_array().unwrap().iter())
        .any(|entry| entry["revision"] == revision)
}

fn deferred_contains(report: &Value, key: &str) -> bool {
    report["metadataDeferred"]
        .as_array()
        .unwrap_or_else(|| panic!("报告应有 metadataDeferred：{report}"))
        .iter()
        .any(|item| item["key"] == key)
}

/// 失败保护：对端缺少某修订内容时，该修订不显示为可分发、推荐不指向它；补齐后恢复。
#[test]
fn missing_revision_content_is_not_distributable_until_restored() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());
    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");

    let skill = "sm24-missing";
    let r1 = add_skill(
        &iso_a,
        "missing-r1",
        skill,
        "1.0.0",
        &token("sm24-missing-r1"),
    );
    verify_manual(&iso_a, &r1, "cursor");
    sync_json(&iso_a, "A 第一次同步");
    sync_json(&iso_b, "B 第一次同步");

    let r2 = add_skill_with_override(
        &iso_a,
        "missing-r2",
        skill,
        "1.1.0",
        &token("sm24-missing-r2"),
        Some(skill),
    );
    verify_manual(&iso_a, &r2, "cursor");
    recommend(&iso_a, skill, "general", &r2);
    sync_json(&iso_a, "A 第二次同步");
    let object = revision_object(&prefix_dir, &r2);
    assert!(object.is_file(), "前置：r2 已上传 {}", object.display());
    fs::remove_file(&object).unwrap();

    let report_b = sync_json(&iso_b, "B 缺内容时同步");
    assert!(
        report_b["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["revision"] == r2),
        "缺内容的修订应列为跳过：{report_b}"
    );
    let normalized = skill.to_lowercase();
    assert!(
        deferred_contains(
            &report_b,
            &format!("variant/{normalized}/general/recommended")
        ),
        "推荐应推迟：{report_b}"
    );
    let show_b = show_json(&iso_b, skill, "B 缺内容时 library-show");
    assert!(
        !has_revision(&show_b, &r2),
        "缺内容的修订不应出现：{show_b}"
    );
    let recommended = &variant(&show_b, "general")["recommended"];
    assert_eq!(
        recommended["revision"], r1,
        "推荐不得指向缺内容的修订：{show_b}"
    );
    assert_eq!(
        revision_entry(&show_b, &r1)["distributableTo"],
        json!(["cursor"])
    );

    sync_json(&iso_a, "A 补传");
    assert!(object.is_file(), "A 再同步应补传 r2");
    sync_json(&iso_b, "B 补齐后同步");
    let show_a = show_json(&iso_a, skill, "A library-show");
    let show_b = show_json(&iso_b, skill, "B 补齐后 library-show");
    let r2_b = revision_entry(&show_b, &r2);
    assert_eq!(
        r2_b["distributableTo"],
        json!(["cursor"]),
        "补齐后恢复可分发：{r2_b}"
    );
    assert_eq!(variant(&show_b, "general")["recommended"]["revision"], r2);
    assert_eq!(variant_summary(&show_b), variant_summary(&show_a));
}

fn device_manifest_files(prefix_dir: &Path) -> Vec<PathBuf> {
    files_under(&prefix_dir.join("devices"))
}

/// 失败保护：同步中断（元数据已写、设备清单未更新；或对端写远端失败）时，
/// 推荐版本始终指向本机存在且完整的修订，完成同步后再收敛。
#[test]
fn interrupted_sync_never_leaves_recommendation_on_a_missing_revision() {
    let temp = tempfile::tempdir().unwrap();
    let (s3, iso_a, iso_b) = prepare_synced_instances(temp.path());
    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");

    let skill = "sm24-interrupt";
    let r1 = add_skill(
        &iso_a,
        "interrupt-r1",
        skill,
        "1.0.0",
        &token("sm24-int-r1"),
    );
    sync_json(&iso_a, "A 第一次同步");
    sync_json(&iso_b, "B 第一次同步");
    let manifests = device_manifest_files(&prefix_dir);
    assert_eq!(
        manifests.len(),
        2,
        "前置：两台设备各一份清单：{manifests:?}"
    );
    let saved: Vec<(PathBuf, Vec<u8>)> = manifests
        .iter()
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();

    let r2 = add_skill_with_override(
        &iso_a,
        "interrupt-r2",
        skill,
        "1.1.0",
        &token("sm24-int-r2"),
        Some(skill),
    );
    recommend(&iso_a, skill, "general", &r2);
    sync_json(&iso_a, "A 第二次同步");
    for (path, bytes) in &saved {
        fs::write(path, bytes).unwrap();
    }

    let report_b = sync_json(&iso_b, "B 在中断后的远端上同步");
    let normalized = skill.to_lowercase();
    let recommended_key = format!("variant/{normalized}/general/recommended");
    assert!(deferred_contains(&report_b, &recommended_key), "{report_b}");
    let show_b = show_json(&iso_b, skill, "B 中断后 library-show");
    assert!(!has_revision(&show_b, &r2), "{show_b}");
    assert_eq!(variant(&show_b, "general")["recommended"]["revision"], r1);

    sync_json(&iso_a, "A 完成同步");
    s3.set_read_only("nas-skills", true);
    let output = run(&["library-sync", "--json"], &iso_b);
    assert!(!output.status.success(), "只读桶上 B 的同步应失败");
    let show_b = show_json(&iso_b, skill, "B 写远端失败后 library-show");
    let recommended = variant(&show_b, "general")["recommended"]["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let entry = revision_entry(&show_b, &recommended);
    assert_eq!(
        entry["integrity"], "ok",
        "推荐必须指向完整的本机修订：{show_b}"
    );

    s3.set_read_only("nas-skills", false);
    let report_b = sync_json(&iso_b, "B 恢复后同步");
    assert_eq!(report_b["status"], "ok", "{report_b}");
    let show_a = show_json(&iso_a, skill, "A library-show");
    let show_b = show_json(&iso_b, skill, "B 恢复后 library-show");
    assert_eq!(variant(&show_b, "general")["recommended"]["revision"], r2);
    assert_eq!(revision_entry(&show_b, &r2)["integrity"], "ok");
    assert_eq!(variant_summary(&show_b), variant_summary(&show_a));
}

fn sync_status(iso: &Path, label: &str) -> Value {
    let output = run(&["library-sync-status", "--json"], iso);
    json_stdout(&output, label)
}

/// 两端都改了同一推荐（#29 范围）时的最小安全做法：保留本机、不覆盖对方、冲突在状态中持续可见，
/// 其他条目照常同步。
#[test]
fn concurrent_recommendation_changes_keep_local_and_stay_visible() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24-conflict";
    add_skill(
        &iso_a,
        "conflict-r1",
        skill,
        "1.0.0",
        &token("sm24-conf-r1"),
    );
    let r2 = add_skill_with_override(
        &iso_a,
        "conflict-r2",
        skill,
        "1.1.0",
        &token("sm24-conf-r2"),
        Some(skill),
    );
    sync_json(&iso_a, "A 第一次同步");
    sync_json(&iso_b, "B 第一次同步");

    recommend(&iso_a, skill, "general", &r2);
    let r3 = add_skill_with_override(
        &iso_b,
        "conflict-r3",
        skill,
        "1.2.0",
        &token("sm24-conf-r3"),
        Some(skill),
    );
    recommend(&iso_b, skill, "general", &r3);
    let category = token("sm24-conflict-cat");
    add_category_locked(&iso_a, skill, &category);

    sync_json(&iso_a, "A 改后同步");
    sync_json(&iso_b, "B 改后同步");
    let key = format!("variant/{}/general/recommended", skill.to_lowercase());
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        variant(&show_b, "general")["recommended"]["revision"],
        r3,
        "B 应保留本机的改选：{show_b}"
    );
    assert_eq!(
        show_b["categories"],
        json!([{"name": category, "locked": true}]),
        "其他条目照常同步：{show_b}"
    );
    let status_b = sync_status(&iso_b, "B 状态");
    assert_eq!(status_b["metadataConflictCount"], 1, "{status_b}");
    let conflict = &status_b["metadataConflicts"][0];
    assert_eq!(conflict["key"], key, "{status_b}");
    assert_eq!(conflict["kind"], "recommended");
    assert_eq!(conflict["localValue"]["revision"], r3);
    assert_eq!(conflict["remoteValue"]["revision"], r2);

    sync_json(&iso_a, "A 再同步");
    let show_a = show_json(&iso_a, skill, "A library-show");
    assert_eq!(
        variant(&show_a, "general")["recommended"]["revision"],
        r2,
        "A 的改选不得被 B 覆盖：{show_a}"
    );
    sync_json(&iso_b, "B 再同步");
    let status_b = sync_status(&iso_b, "B 再同步后状态");
    assert_eq!(
        status_b["metadataConflictCount"], 1,
        "冲突应持续可见：{status_b}"
    );
    let show_b = show_json(&iso_b, skill, "B 再同步后 library-show");
    assert_eq!(variant(&show_b, "general")["recommended"]["revision"], r3);
}

/// 名称里带「/」的 Skill 与变体，其目标、推荐与分类同样同步到对端（元数据键不得因名称歧义错位）。
#[test]
fn metadata_for_names_with_slashes_reaches_the_other_instance() {
    let temp = tempfile::tempdir().unwrap();
    let (_s3, iso_a, iso_b) = prepare_synced_instances(temp.path());

    let skill = "sm24/slash tools";
    let base = add_skill(&iso_a, "slash-base", skill, "1.0.0", &token("sm24-slash"));
    let dedicated = create_dedicated_variant(
        &iso_a,
        &base,
        "cursor/beta",
        "cursor",
        &token("sm24-slash-variant"),
    );
    let category = token("sm24-slash-cat");
    add_category_locked(&iso_a, skill, &category);
    let report_a = sync_json(&iso_a, "A 同步");
    assert_eq!(report_a["status"], "ok", "{report_a}");
    let report_b = sync_json(&iso_b, "B 同步");
    assert_eq!(
        report_b["metadataDeferred"],
        json!([]),
        "不应有因名称解析失败而推迟的条目：{report_b}"
    );

    let show_a = show_json(&iso_a, skill, "A library-show");
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        variant(&show_b, "cursor/beta")["targets"],
        json!(["cursor"])
    );
    assert_eq!(
        variant(&show_b, "cursor/beta")["recommended"]["revision"],
        dedicated
    );
    assert_eq!(
        show_b["categories"],
        json!([{"name": category, "locked": true}])
    );
    assert_eq!(variant_summary(&show_b), variant_summary(&show_a));
}

fn configure_encrypted(iso: &Path, endpoint: &str, password: &str) {
    let output = confirm::write(|| {
        run_with_env(
            &[
                "library-sync-config",
                "--endpoint",
                endpoint,
                "--bucket",
                "nas-skills",
                "--access-key-id-env",
                "SM23_AK",
                "--secret-access-key-env",
                "SM23_SK",
                "--encrypt",
                "on",
                "--password-env",
                "SM23_PW",
                "--json",
            ],
            iso,
            &[
                ("SM23_AK", ACCESS_KEY),
                ("SM23_SK", SECRET_KEY),
                ("SM23_PW", password),
            ],
        )
    });
    json_stdout(&output, "library-sync-config 加密");
}

/// 开启客户端加密时，元数据文档同样加密，桶内看不到分类、MCP 服务名等明文；同口令的对端可解密。
#[test]
fn encrypted_bucket_hides_metadata_and_same_password_peer_reads_it() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &["nas-skills"],
        &[(ACCESS_KEY, SECRET_KEY)],
        Policy::default(),
    );
    let iso_a = isolated_instance(temp.path(), "iso-a");
    let iso_b = isolated_instance(temp.path(), "iso-b");
    let password = "fake-password-sm24-not-real";
    for iso in [&iso_a, &iso_b] {
        initialize_library(iso);
        configure_encrypted(iso, &s3.endpoint, password);
    }

    let skill = "sm24-encrypted";
    let base = add_skill(&iso_a, "encrypted", skill, "1.0.0", &token("sm24-enc"));
    let category = token("sm24-enc-category");
    add_category_locked(&iso_a, skill, &category);
    verify_manual(&iso_a, &base, "cursor");
    let server_name = token("sm24-enc-server");
    add_library_mcp(
        &iso_a,
        &json!({"mcpServers": {server_name.clone(): {"command": "enc-mcp"}}}),
    );
    let report_a = sync_json(&iso_a, "A 加密同步");
    assert_eq!(report_a["encrypted"], true, "{report_a}");

    let prefix_dir = s3.bucket_dir("nas-skills").join("skills-manager-v2");
    let meta_files = files_under(&prefix_dir.join("meta"));
    assert_eq!(meta_files.len(), 1, "{meta_files:?}");
    assert!(
        meta_files[0]
            .extension()
            .is_some_and(|extension| extension == "bin"),
        "加密 meta 应为 .bin：{meta_files:?}"
    );
    for path in files_under(&prefix_dir) {
        if path.ends_with("format.json") {
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        for needle in [
            category.as_str(),
            server_name.as_str(),
            "verification/",
            "categories",
            "recommended",
        ] {
            assert!(
                !bytes
                    .windows(needle.len())
                    .any(|window| window == needle.as_bytes()),
                "{} 不得包含明文 {needle}",
                path.display()
            );
        }
    }
    assert!(
        serde_json::from_slice::<Value>(&fs::read(&meta_files[0]).unwrap()).is_err(),
        "加密 meta 不得是可解析 JSON"
    );

    sync_json(&iso_b, "B 加密同步");
    let show_b = show_json(&iso_b, skill, "B library-show");
    assert_eq!(
        show_b["categories"],
        json!([{"name": category, "locked": true}])
    );
    let base_b = revision_entry(&show_b, &base);
    assert_eq!(base_b["distributableTo"], json!(["cursor"]), "{base_b}");
    let servers_b = library_mcp_list(&iso_b, "B list-library-mcp");
    server_named(&servers_b, &server_name);
}
