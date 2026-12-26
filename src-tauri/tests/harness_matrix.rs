//! 声明式 Harness 矩阵：目录与工具分开，每个目录只扫一次，各工具按优先级合并计数。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_copy.rs"]
mod local_copy;
#[path = "support/native_path.rs"]
mod native_path;
#[path = "support/owner_machine.rs"]
mod owner_machine;

use local_copy::{link_dir, snapshot, Iso};
use owner_machine::harness;
#[cfg(windows)]
use owner_machine::{Owner, ONLY_SHARED, TWICE};
use serde_json::{json, Value};
use std::{collections::BTreeSet, fs};

fn counts(listing: &Value, target: &str) -> Value {
    harness(listing, target)["counts"].clone()
}

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("应是文字：{value}"))
}

fn names(rows: &[Value]) -> BTreeSet<String> {
    rows.iter()
        .map(|row| text(&row["skill"]).to_string())
        .collect()
}

fn affected(item: &Value) -> Vec<String> {
    item["affected"]
        .as_array()
        .unwrap_or_else(|| panic!("缺少 affected：{item:#}"))
        .iter()
        .map(|row| text(&row["targetName"]).to_string())
        .collect()
}

/// 资源库里有 notes，并已对给出的目标记录人工通过。
fn library_with_notes(iso: &Iso, verified: &[&str]) {
    let source = iso.path("tmp/source/notes");
    iso.write_skill(&source, "notes", "正文");
    let added = iso.write_json(&["library-add", source.to_str().unwrap(), "--json"], &[]);
    let revision = text(&added["revision"]).to_string();
    for target in verified {
        iso.write_json(
            &[
                "library-verify",
                &revision,
                "--target",
                target,
                "--manual",
                "passed",
                "--json",
            ],
            &[],
        );
    }
}

fn distribute(iso: &Iso, args: &[&str]) -> (Value, Value) {
    let preview = iso.json(&[&["library-distribute", "notes"], args, &["--json"]].concat());
    let id = text(&preview["previewId"]).to_string();
    let mut confirm = [&["library-distribute", "notes"], args].concat();
    confirm.extend(["--preview-id", &id]);
    // 移除不默认勾选。
    let ids: Vec<String> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["selectable"] == true && item["defaultSelected"] == false)
        .map(|item| text(&item["id"]).to_string())
        .collect();
    for id in &ids {
        confirm.extend(["--select", id]);
    }
    confirm.push("--json");
    let done = iso.write_json(&confirm, &[]);
    (preview, done)
}

/// Codex、OpenCode、Cursor 都读共享目录；Claude Code 只读自己的。
fn shared_tools() -> Iso {
    let iso = Iso::new();
    fs::create_dir_all(iso.home(".codex")).unwrap();
    fs::create_dir_all(iso.home(".config/opencode")).unwrap();
    iso
}

// ── 负责人本机布局 ────────────────────────────────────────────────────

#[cfg(windows)]
#[test]
fn the_owner_machine_is_counted_exactly() {
    let owner = Owner::new().with_old_link_takeovers().with_old_state();
    let iso = &owner.iso;
    let before = snapshot(&iso.path("home"));
    let listing = iso.installs();
    assert_eq!(
        snapshot(&iso.path("home")),
        before,
        "列出时不得写入任何 Harness 目录"
    );

    let expect =
        |direct: u64, shared: u64, foreign: u64, unmanaged: u64, system: u64, builtin: u64| {
            json!({
                "total": direct + shared + foreign,
                "direct": direct, "shared": shared, "foreign": foreign,
                "unmanaged": unmanaged, "system": system, "builtin": builtin,
            })
        };
    for (target, expected) in [
        ("codex", expect(1, 40, 0, 9, 7, 0)),
        ("claudeCode", expect(36, 0, 0, 4, 0, 0)),
        ("opencode", expect(1, 5, 35, 9, 0, 0)),
        ("antigravity", expect(31, 11, 0, 10, 0, 0)),
        ("devin", expect(0, 40, 0, 8, 0, 0)),
        ("mimocode", expect(1, 40, 0, 9, 0, 0)),
        ("dsh", expect(0, 40, 0, 8, 0, 0)),
        ("alma", expect(0, 0, 36, 4, 0, 0)),
        ("qoder", expect(1, 0, 0, 1, 0, 0)),
        ("qoderCn", expect(2, 0, 0, 2, 0, 0)),
        ("trae", expect(0, 0, 0, 0, 0, 0)),
        ("xiaomiMimo", expect(0, 0, 0, 0, 0, 15)),
    ] {
        assert_eq!(counts(&listing, target), expected, "{target}");
        // 数量和清单是同一份：界面按清单列出，按数量汇总，不会对不上。
        let row = harness(&listing, target);
        let skills: BTreeSet<&str> = row["skills"].as_array().unwrap().iter().map(text).collect();
        assert_eq!(json!(skills.len()), expected["total"], "{target}");
    }
}

#[cfg(windows)]
#[test]
fn the_owner_machine_scans_every_folder_once_and_leaves_out_what_is_not_a_harness() {
    let owner = Owner::new().with_old_state();
    let iso = &owner.iso;
    let listing = iso.installs();
    let roots = listing["roots"].as_array().unwrap();
    let paths: Vec<String> = roots
        .iter()
        .map(|root| text(&root["path"]).to_lowercase())
        .collect();
    assert_eq!(
        paths.iter().collect::<BTreeSet<_>>().len(),
        paths.len(),
        "每个目录只出现一次"
    );
    let ids: BTreeSet<_> = roots.iter().map(|root| text(&root["id"])).collect();
    assert_eq!(ids.len(), roots.len());

    let kind = |path: &str| {
        let path = iso.home(path).to_string_lossy().to_string();
        roots
            .iter()
            .find(|root| root["path"] == path)
            .unwrap_or_else(|| panic!("缺少目录 {path}：{listing:#}"))
            .clone()
    };
    for (path, expected, writable) in [
        (".agents/skills", "shared", true),
        (".codex/skills", "own", true),
        (".codex/skills/.system", "system", false),
        (".claude/skills", "own", true),
        (
            "AppData/Roaming/Xiaomi MiMo/engine-config/skills",
            "builtin",
            false,
        ),
        (".orca/bots/bot/skills", "own", false),
    ] {
        let root = kind(path);
        assert_eq!(root["kind"], expected, "{path}");
        assert_eq!(root["writable"], writable, "{path}");
    }
    let whole = listing.to_string();
    assert!(!whole.contains("cc-switch"), "切换工具的仓库不是 Harness");
    assert!(
        !whole.contains("not-a-skill"),
        "没有 SKILL.md 的目录不是 Skill"
    );
    assert!(!whole.contains("cherry-1"), "隐藏的 Cherry Studio 保持隐藏");

    // 读取目录按优先级排列，别家的目录在自己那里仍是「别家」。
    let alma = harness(&listing, "alma");
    let read = alma["readRoots"].as_array().unwrap();
    assert_eq!(
        read.iter()
            .map(|r| r["priority"].clone())
            .collect::<Vec<_>>(),
        [json!(1), json!(2)]
    );
    assert_eq!(read[1]["kind"], "foreign");
    assert!(ids.contains(text(&read[1]["rootId"])));
    assert_eq!(alma["installStrategy"], "own");
    let codex = harness(&listing, "codex");
    assert_eq!(codex["installStrategy"], "shared");
    assert_eq!(
        codex["installRoot"],
        iso.home(".agents/skills").to_string_lossy().as_ref()
    );
}

#[cfg(windows)]
#[test]
fn skills_outside_the_library_are_shown_as_unmanaged_and_never_imported() {
    let owner = Owner::new().with_old_link_takeovers().with_old_state();
    let iso = &owner.iso;
    let listing = iso.installs();
    let copies = iso.copies(&listing);
    let unmanaged: Vec<Value> = copies
        .iter()
        .filter(|copy| copy["state"] == "unmanaged")
        .cloned()
        .collect();
    let expected: BTreeSet<String> = ONLY_SHARED
        .iter()
        .chain(&TWICE)
        .chain(&[
            "alma-swarm",
            "news-explainer",
            "qoder-one",
            "cn-one",
            "cn-two",
            "agy-one",
            "agy-two",
        ])
        .map(|name| name.to_string())
        .collect();
    assert_eq!(names(&unmanaged), expected);
    assert!(unmanaged.iter().all(|copy| copy["takenOver"] == false));
    let swarm = iso.copy(&listing, &iso.home(".codex/skills/alma-swarm"));
    assert_eq!(swarm["state"], "unmanaged");
    assert!(text(&swarm["reason"]).contains("未接管"), "{swarm}");

    let library = iso.json(&["library-list", "--json"]);
    assert_eq!(
        library["skills"].as_array().unwrap().len(),
        32,
        "只看不收：{library}"
    );
}

#[cfg(windows)]
#[test]
fn the_33_old_link_records_are_read_only_and_no_longer_pending() {
    let owner = Owner::new().with_old_link_takeovers();
    let iso = &owner.iso;
    let before = snapshot(iso.root());
    let listing = iso.installs();
    let old: Vec<Value> = iso
        .copies(&listing)
        .into_iter()
        .filter(|copy| copy["takenOver"] == true)
        .collect();
    assert_eq!(old.len(), 33);
    for copy in &old {
        assert_eq!(copy["state"], "linked", "{copy}");
        assert!(
            text(&copy["reason"]).contains("外部链接，只读显示"),
            "{copy}"
        );
    }
    let preview = iso.json(&["library-takeover-register", "--json"]);
    assert_eq!(
        preview["items"].as_array().unwrap().len(),
        0,
        "链接不再是待登记：{preview}"
    );
    let scan = iso.scan();
    let pending = scan["skills"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|skill| skill["copies"].as_array().unwrap())
        .filter(|copy| copy["status"] == "pendingConfirmation")
        .count();
    assert_eq!(pending, 0);
    assert_eq!(snapshot(iso.root()), before, "旧记录与原件都不改");
}

#[cfg(windows)]
#[test]
fn builtin_isolated_and_desktop_only_tools_are_read_only() {
    let owner = Owner::new().with_old_state();
    let iso = &owner.iso;
    let listing = iso.installs();

    let devin = harness(&listing, "devin");
    let warning = &devin["warnings"].as_array().unwrap()[0];
    assert_eq!(warning["kind"], "misplacedDir");
    assert_eq!(
        warning["path"],
        iso.home(".config/devin/skills").to_string_lossy().as_ref()
    );
    assert!(text(&warning["message"]).contains("不在 Devin 实际扫描路径"));

    let mimo = harness(&listing, "xiaomiMimo");
    assert_eq!(
        (&mimo["supported"], &mimo["writable"]),
        (&json!(false), &json!(false))
    );
    assert!(mimo["installRoot"].is_null());

    let bots: Vec<&Value> = listing["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["target"] == "orcaBots")
        .collect();
    let bots: Vec<(String, Value, Value, Value)> = bots
        .iter()
        .map(|row| {
            (
                text(&row["targetName"]).to_string(),
                row["counts"]["direct"].clone(),
                row["isolated"].clone(),
                row["writable"].clone(),
            )
        })
        .collect();
    let expected = [("bot", 1), ("mimo", 0), ("release-notes", 1)].map(|(name, count)| {
        (
            format!("Orca Bot: {name}"),
            json!(count),
            json!(true),
            json!(false),
        )
    });
    assert_eq!(bots, expected);

    let notices: Vec<(String, String)> = listing["notices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                text(&row["target"]).to_string(),
                text(&row["message"]).to_string(),
            )
        })
        .collect();
    let message = "已检测到桌面端，未发现本地 Skills 目录".to_string();
    assert_eq!(
        notices,
        [("hermes".into(), message.clone()), ("kiro".into(), message)]
    );

    let shown = listing["readonlyCopies"].as_array().unwrap();
    let of = |state: &str| shown.iter().filter(|copy| copy["state"] == state).count();
    assert_eq!((of("system"), of("builtin"), of("isolated")), (7, 15, 2));

    // 不进接管扫描，也不能写入。
    let scan = iso.scan().to_string();
    for name in [
        "engine-01",
        "system-1",
        "bot-skill",
        "notes-skill",
        "should-not-appear",
    ] {
        assert!(!scan.contains(name), "{name} 不该可接管");
    }
    library_with_notes(iso, &[]);
    let before = snapshot(&iso.path("home"));
    for target in ["xiaomiMimo", "orcaBots", "hermes", "kiro"] {
        let preview = iso.json(&["library-distribute", "notes", "--target", target, "--json"]);
        assert_eq!(preview["items"][0]["selectable"], false, "{preview:#}");
    }
    for target in ["xiaomiMimo", "orcaBots", "hermes", "kiro"] {
        iso.refused(&["add-agent", target]);
    }
    assert_eq!(snapshot(&iso.path("home")), before, "不得创建目录或写入");
}

// ── 按读取方式分流安装 ────────────────────────────────────────────────

#[test]
fn a_tool_that_reads_the_shared_folder_gets_it_there_and_everyone_affected_is_listed() {
    let iso = shared_tools();
    library_with_notes(&iso, &["opencode"]);
    let (preview, done) = distribute(&iso, &["--target", "opencode"]);
    let path = iso.home(".agents/skills/notes");
    let item = &preview["items"][0];
    assert_eq!(item["path"], path.to_string_lossy().as_ref());
    assert_eq!(item["sharedRoot"], true);
    assert_eq!(affected(item), ["Codex", "Cursor", "OpenCode"]);
    assert_eq!(done["summary"]["succeeded"], 1, "{done:#}");
    assert!(path.join("SKILL.md").is_file());
    assert!(!iso.home(".config/opencode/skills/notes").exists());

    let listing = iso.installs();
    assert_eq!(listing["installs"].as_array().unwrap().len(), 1);
    let record = &listing["installs"][0];
    let shared_root = listing["roots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|root| root["kind"] == "shared")
        .unwrap();
    assert_eq!(
        record["rootId"], shared_root["id"],
        "记录要能对上它所在的目录"
    );
    assert_eq!(
        harness(&listing, "codex")["skills"],
        json!([record["path"]])
    );
    for target in ["codex", "cursor", "opencode"] {
        assert_eq!(counts(&listing, target)["shared"], 1, "{target}");
        assert_eq!(counts(&listing, target)["unmanaged"], 0, "{target}");
    }
    assert_eq!(counts(&listing, "claudeCode")["total"], 0);

    // 从另一个共享工具再装一次：已经在了。
    let again = iso.json(&[
        "library-distribute",
        "notes",
        "--target",
        "cursor",
        "--json",
    ]);
    assert_eq!(again["items"][0]["status"], "alreadyInstalled", "{again:#}");
}

#[test]
fn several_shared_tools_in_one_request_change_the_folder_once() {
    let iso = shared_tools();
    library_with_notes(&iso, &["opencode", "cursor"]);
    let (preview, done) = distribute(&iso, &["--target", "opencode", "--target", "cursor"]);
    let ready: Vec<&Value> = preview["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|item| item["selectable"] == true)
        .collect();
    assert_eq!(ready.len(), 1, "同一目录只执行一次：{preview:#}");
    assert_eq!(preview["conflicts"].as_array().unwrap().len(), 0);
    let other = &preview["items"][1];
    assert!(text(&other["reason"]).contains("共享目录"), "{other}");
    assert_eq!(done["summary"]["succeeded"], 1);
    assert_eq!(iso.installs()["installs"].as_array().unwrap().len(), 1);
}

#[test]
fn removing_from_one_shared_tool_names_all_of_them_and_removes_once() {
    let iso = shared_tools();
    library_with_notes(&iso, &["opencode"]);
    distribute(&iso, &["--target", "opencode"]);
    let (preview, done) = distribute(&iso, &["--remove", "codex", "--remove", "cursor"]);
    let items = preview["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .filter(|item| item["selectable"] == true)
            .count(),
        1,
        "{preview:#}"
    );
    assert_eq!(affected(&items[0]), ["Codex", "Cursor", "OpenCode"]);
    assert_eq!(done["summary"]["succeeded"], 1, "{done:#}");
    assert!(fs::symlink_metadata(iso.home(".agents/skills/notes")).is_err());
    assert_eq!(iso.installs()["installs"].as_array().unwrap().len(), 0);
}

#[test]
fn a_shared_install_can_be_pinned_updated_and_kept_through_any_of_its_tools() {
    let iso = shared_tools();
    library_with_notes(&iso, &["opencode"]);
    distribute(&iso, &["--target", "opencode"]);
    let pin = iso.json(&["library-pin", "notes", "--target", "codex", "--json"]);
    assert_eq!(pin["items"][0]["selectable"], true, "{pin:#}");
    assert_eq!(affected(&pin["items"][0]), ["Codex", "Cursor", "OpenCode"]);
    let update = iso.json(&["library-update", "--target", "cursor", "--json"]);
    assert_eq!(update["items"].as_array().unwrap().len(), 1, "{update:#}");
}

#[test]
fn a_hidden_reader_is_still_listed_as_affected() {
    let iso = shared_tools();
    library_with_notes(&iso, &["opencode"]);
    iso.hide("codex");
    let preview = iso.json(&[
        "library-distribute",
        "notes",
        "--target",
        "opencode",
        "--json",
    ]);
    let rows = preview["items"][0]["affected"].as_array().unwrap();
    let codex = rows.iter().find(|row| row["target"] == "codex").unwrap();
    assert_eq!(codex["hidden"], true, "隐藏不代表它不读这个目录");
}

#[test]
fn the_shared_folder_is_left_out_once_every_tool_reading_it_is_hidden() {
    let iso = shared_tools();
    library_with_notes(&iso, &["cursor"]);
    distribute(&iso, &["--target", "cursor"]);
    for target in ["codex", "cursor", "opencode"] {
        iso.hide(target);
    }
    let before = snapshot(iso.root());
    let listing = iso.installs();
    assert!(!listing["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["target"] == "shared"));
    let preview = iso.json(&[
        "library-distribute",
        "notes",
        "--remove",
        "shared",
        "--json",
    ]);
    assert_eq!(preview["items"][0]["selectable"], false);
    assert!(
        text(&preview["items"][0]["reason"]).contains("已隐藏"),
        "{preview:#}"
    );
    assert!(!iso.scan().to_string().contains("notes"));
    assert_eq!(snapshot(iso.root()), before);
}

#[test]
fn a_private_folder_install_stays_private_and_names_the_tools_that_also_read_it() {
    let iso = shared_tools();
    fs::create_dir_all(iso.home(".qoder")).unwrap();
    library_with_notes(&iso, &["qoder"]);
    let (preview, _) = distribute(&iso, &["--target", "qoder"]);
    assert_eq!(
        preview["items"][0]["path"],
        iso.home(".qoder/skills/notes").to_string_lossy().as_ref()
    );
    assert_eq!(preview["items"][0]["sharedRoot"], false);
    assert!(preview["items"][0]["affected"].is_null(), "只有它自己读");
    // Claude Code 的目录 OpenCode 也读。
    let claude = iso.json(&[
        "library-distribute",
        "notes",
        "--target",
        "claudeCode",
        "--json",
    ]);
    assert_eq!(affected(&claude["items"][0]), ["Claude Code", "OpenCode"]);
}

#[test]
fn an_install_made_before_stays_in_the_tools_own_folder() {
    let iso = shared_tools();
    let own = iso.home(".codex/skills/notes");
    iso.write_skill(&own, "notes", "正文");
    iso.take_over_all();
    let preview = iso.json(&["library-takeover-register", "--json"]);
    let id = text(&preview["previewId"]).to_string();
    iso.write_json(
        &[
            "library-takeover-register",
            "--preview-id",
            &id,
            "--all",
            "--json",
        ],
        &[],
    );
    let again = iso.json(&["library-distribute", "notes", "--target", "codex", "--json"]);
    assert_eq!(again["items"][0]["status"], "alreadyInstalled");
    assert_eq!(again["items"][0]["path"], own.to_string_lossy().as_ref());
}

// ── 识别规则 ──────────────────────────────────────────────────────────

/// 工具自己目录里的同名内容优先生效；绕过它装到共享目录，这个工具也用不上。
#[test]
fn a_copy_in_the_tools_own_folder_is_never_bypassed() {
    let iso = shared_tools();
    library_with_notes(&iso, &["cursor", "opencode"]);
    iso.write_skill(&iso.cursor("notes"), "notes", "自己放的另一份");
    let before = snapshot(&iso.path("home"));
    let preview = iso.json(&[
        "library-distribute",
        "notes",
        "--target",
        "cursor",
        "--json",
    ]);
    let item = &preview["items"][0];
    assert_eq!(item["path"], iso.cursor("notes").to_string_lossy().as_ref());
    assert_ne!(item["defaultSelected"], true, "占用时不默认动它：{item:#}");
    assert_eq!(snapshot(&iso.path("home")), before);
    // 其他读取共享目录的工具不受影响。
    let (_, done) = distribute(&iso, &["--target", "opencode"]);
    assert_eq!(
        done["items"][0]["path"],
        iso.home(".agents/skills/notes").to_string_lossy().as_ref()
    );
}

/// 自己目录里只是一条指向共享目录的链接时，内容就是共享的那一份。
#[test]
fn a_link_to_the_shared_copy_does_not_count_as_a_separate_copy() {
    let iso = shared_tools();
    library_with_notes(&iso, &["cursor"]);
    let shared = iso.home(".agents/skills/notes");
    distribute(&iso, &["--target", "cursor"]);
    link_dir(&shared, &iso.cursor("notes"));
    let preview = iso.json(&[
        "library-distribute",
        "notes",
        "--target",
        "cursor",
        "--json",
    ]);
    assert_eq!(
        preview["items"][0]["status"], "alreadyInstalled",
        "{preview:#}"
    );
    assert_eq!(
        preview["items"][0]["path"],
        shared.to_string_lossy().as_ref()
    );
}

#[test]
fn an_alias_link_beside_its_original_counts_once() {
    let iso = shared_tools();
    let original = iso.home(".agents/skills/orca-linked-only");
    iso.write_skill(&original, "orca-linked-only", "正文");
    link_dir(&original, &iso.home(".agents/skills/linked-only"));
    assert_eq!(counts(&iso.installs(), "codex")["shared"], 1);
}

#[test]
fn a_shared_copy_can_be_taken_over_and_registered_for_every_reader() {
    let iso = shared_tools();
    let shared = iso.home(".agents/skills/notes");
    iso.write_skill(&shared, "notes", "正文");
    let listing = iso.installs();
    let copy = iso.copy(&listing, &shared);
    assert_eq!(
        (text(&copy["state"]), text(&copy["target"])),
        ("unmanaged", "shared")
    );
    iso.take_over_all();
    let preview = iso.json(&["library-takeover-register", "--json"]);
    assert_eq!(
        affected(&preview["items"][0]),
        ["Codex", "Cursor", "OpenCode"]
    );
    let id = text(&preview["previewId"]).to_string();
    let done = iso.write_json(
        &[
            "library-takeover-register",
            "--preview-id",
            &id,
            "--all",
            "--json",
        ],
        &[],
    );
    assert_eq!(done["summary"]["succeeded"], 1, "{done:#}");
    let listing = iso.installs();
    assert_eq!(listing["installs"][0]["target"], "shared");
    assert_eq!(counts(&listing, "opencode")["shared"], 1);
}

#[test]
fn taking_over_a_link_imports_it_without_leaving_anything_pending() {
    let iso = Iso::new();
    let original = iso.home("elsewhere/notes");
    iso.write_skill(&original, "notes", "正文");
    link_dir(&original, &iso.claude("notes"));
    let before = snapshot(&iso.path("home"));
    iso.take_over_all();
    assert_eq!(snapshot(&iso.path("home")), before);
    assert_eq!(iso.takeover_states()["notes"], "linked");
}

#[test]
fn the_shared_folder_can_never_become_a_custom_harness() {
    let iso = Iso::new();
    fs::create_dir_all(iso.home(".agents/skills")).unwrap();
    let shared = iso.home(".agents/skills");
    for path in [
        shared.to_string_lossy().to_string(),
        "~/.agents/skills".into(),
    ] {
        let error = iso.refused(&["add-agent", "custom", "--name", "共享", "--path", &path]);
        assert!(error.contains("已作为原生共享目录"), "{error}");
    }
    // 以前存进去的也一律不当成单独的工具。
    iso.add_custom_harness("old", "旧的共享", &shared);
    let listing = iso.installs().to_string();
    assert!(!listing.contains("custom:old"), "{listing}");
    assert!(!iso
        .json(&["list-agents", "--json"])
        .to_string()
        .contains("旧的共享"));
}

#[test]
fn a_folder_without_a_manifest_is_not_a_skill_anywhere() {
    let iso = Iso::new();
    iso.write_skill(&iso.cursor("real"), "real", "正文");
    fs::create_dir_all(iso.cursor("empty/docs")).unwrap();
    assert_eq!(counts(&iso.installs(), "cursor")["total"], 1);
    let skills = iso.text(&["list-skills"]);
    assert!(
        skills.contains("real") && !skills.contains("empty"),
        "{skills}"
    );
}
