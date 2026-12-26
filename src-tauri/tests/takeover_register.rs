//! 全部登记：一次列出所有接管待确认的副本，勾选确认后登记为本程序管理。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_copy.rs"]
mod local_copy;
#[path = "support/native_path.rs"]
mod native_path;

use local_copy::{link_dir, snapshot, Iso};
use serde_json::Value;
use std::{collections::BTreeMap, fs};

const REGISTER: &str = "library-takeover-register";

/// alpha、beta 与共享目录里的 linked 可登记；renamed 目录名不同，changed 接管后改过。
/// Claude Code 里指向 linked 的链接只读显示，不在待登记之列。
fn mixed() -> Iso {
    let iso = Iso::new();
    iso.write_skill(&iso.claude("alpha"), "alpha", "甲");
    iso.write_skill(&iso.cursor("beta"), "beta", "乙");
    let original = iso.home(".agents/skills/linked");
    iso.write_skill(&original, "linked", "链接的原件");
    link_dir(&original, &iso.claude("linked"));
    iso.write_skill(&iso.claude("other-dir"), "renamed", "目录名不同");
    iso.write_skill(&iso.cursor("changed"), "changed", "接管时");
    iso.take_over_all();
    fs::write(iso.cursor("changed").join("extra.md"), "接管后加的\n").unwrap();
    iso
}

fn preview(iso: &Iso) -> Value {
    iso.json(&[REGISTER, "--json"])
}

fn by_skill(preview: &Value) -> BTreeMap<String, Value> {
    preview["items"]
        .as_array()
        .unwrap_or_else(|| panic!("缺少 items：{preview}"))
        .iter()
        .map(|item| (item["skill"].as_str().unwrap().to_string(), item.clone()))
        .collect()
}

fn register(iso: &Iso, extra: &[&str], envs: &[(&str, &str)]) -> Value {
    let preview = preview(iso);
    let id = preview["previewId"].as_str().unwrap();
    let args = [&[REGISTER, "--preview-id", id], extra, &["--json"]].concat();
    iso.write_json(&args, envs)
}

fn installed(iso: &Iso) -> Vec<String> {
    iso.installs()["installs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|record| record["skill"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn the_preview_lists_every_pending_copy_and_why_some_cannot_be_registered() {
    let iso = mixed();
    let before = snapshot(iso.root());
    let preview = preview(&iso);
    assert_eq!(snapshot(iso.root()), before, "预览不得写入");

    assert!(preview["previewId"].as_str().unwrap().starts_with("tr-"));
    let items = by_skill(&preview);
    assert_eq!(items.len(), 5);
    for skill in ["alpha", "beta", "linked"] {
        assert_eq!(items[skill]["action"], "register");
        assert_eq!(items[skill]["selectable"], true, "{}", items[skill]);
    }
    assert_eq!(items["linked"]["target"], "shared", "列的是原件，不是链接");
    for (skill, reason) in [("renamed", "目录名"), ("changed", "已变化")] {
        assert_eq!(items[skill]["selectable"], false, "{}", items[skill]);
        assert!(
            items[skill]["reason"].as_str().unwrap().contains(reason),
            "{}",
            items[skill]
        );
    }
    assert!(
        items.values().all(|item| item["defaultSelected"] == false),
        "登记要由人勾选：{preview}"
    );
}

#[test]
fn registering_all_records_the_ready_ones_and_touches_no_skill_folder() {
    let iso = mixed();
    let before = snapshot(&iso.path("home"));
    let done = register(&iso, &["--all"], &[]);
    assert_eq!(done["summary"]["succeeded"], 3, "{done}");
    assert_eq!(done["summary"]["skipped"], 2);
    assert_eq!(done["summary"]["failed"], 0);

    assert_eq!(installed(&iso), ["alpha", "beta", "linked"]);
    assert_eq!(snapshot(&iso.path("home")), before, "登记不得改动 Harness 目录、链接或原件");
    let states = iso.takeover_states();
    assert_eq!(states["alpha"], "registered");
    assert_eq!(states["beta"], "registered");
    for dir in ["other-dir", "changed"] {
        assert_eq!(states[dir], "pending");
    }

    // 登记过的不再算未登记的副本；被拦的仍如实列出。
    let listing = iso.installs();
    let left: Vec<_> = iso
        .copies(&listing)
        .iter()
        .map(|copy| (copy["skill"].as_str().unwrap().to_string(), copy["state"].as_str().unwrap().to_string()))
        .collect();
    let expected = [("changed", "modified"), ("linked", "linked"), ("renamed", "renamed")]
        .map(|(skill, state)| (skill.to_string(), state.to_string()));
    assert_eq!(left, expected);
    assert_eq!(by_skill(&preview(&iso)).len(), 2);
}

#[test]
fn only_the_selected_copies_are_registered_and_blocked_ones_are_refused() {
    let iso = mixed();
    let items = by_skill(&preview(&iso));
    let id = |skill: &str| items[skill]["id"].as_str().unwrap().to_string();
    let before = snapshot(iso.root());
    let token = preview(&iso)["previewId"].as_str().unwrap().to_string();
    let error = iso.refused(&[REGISTER, "--preview-id", &token, "--select", &id("renamed"), "--json"]);
    assert!(error.contains("不可执行"), "{error}");
    assert_eq!(snapshot(iso.root()), before);

    let done = register(&iso, &["--select", &id("beta")], &[]);
    assert_eq!(done["summary"]["succeeded"], 1, "{done}");
    assert_eq!(installed(&iso), ["beta"]);
    assert_eq!(iso.takeover_states()["alpha"], "pending");
}

#[test]
fn a_failed_record_write_leaves_everything_pending_and_can_be_retried() {
    let iso = mixed();
    let failed = register(
        &iso,
        &["--all"],
        &[("SKILLS_MANAGER_TEST_FAIL_POINT", "library-installs:write")],
    );
    assert_eq!(failed["summary"]["failed"], 3, "{failed}");
    assert_eq!(failed["summary"]["succeeded"], 0);
    assert!(installed(&iso).is_empty());
    let states = iso.takeover_states();
    for dir in ["alpha", "beta", "other-dir", "changed"] {
        assert_eq!(states[dir], "pending");
    }

    let done = register(&iso, &["--all"], &[]);
    assert_eq!(done["summary"]["succeeded"], 3, "{done}");
    assert_eq!(installed(&iso), ["alpha", "beta", "linked"]);
}

#[test]
fn one_failure_does_not_stop_the_others() {
    let iso = mixed();
    let done = register(
        &iso,
        &["--all"],
        &[("SKILLS_MANAGER_TEST_FAIL_POINT", "takeover-register:alpha")],
    );
    let items = by_skill(&done);
    assert_eq!(items["alpha"]["result"], "failed", "{done}");
    assert!(items["alpha"]["reason"].as_str().unwrap().contains("登记失败"));
    assert_eq!(items["beta"]["result"], "succeeded");
    assert_eq!(installed(&iso), ["beta", "linked"]);
    let states = iso.takeover_states();
    assert_eq!((states["alpha"].as_str(), states["beta"].as_str()), ("pending", "registered"));
}

#[test]
fn a_copy_changed_after_the_preview_invalidates_it() {
    let iso = mixed();
    let token = preview(&iso)["previewId"].as_str().unwrap().to_string();
    fs::write(iso.claude("alpha").join("later.md"), "预览后加的\n").unwrap();
    let before = snapshot(iso.root());
    let error = iso.refused(&[REGISTER, "--preview-id", &token, "--all", "--json"]);
    assert!(error.contains("预览编号已失效"), "{error}");
    assert_eq!(snapshot(iso.root()), before);
    assert_eq!(by_skill(&preview(&iso))["alpha"]["selectable"], false);
}

#[test]
fn hidden_harnesses_are_left_out() {
    let iso = mixed();
    iso.hide("claudeCode");
    let items = by_skill(&preview(&iso));
    assert_eq!(items.keys().collect::<Vec<_>>(), ["beta", "changed", "linked"]);
}

#[test]
fn a_copy_of_a_deleted_skill_cannot_be_registered() {
    let iso = mixed();
    iso.write_json(&["library-delete", "alpha", "--json"], &[]);
    let items = by_skill(&preview(&iso));
    assert_eq!(items["alpha"]["selectable"], false);
    assert!(items["alpha"]["reason"].as_str().unwrap().contains("资源库"));
    assert_eq!(items["beta"]["selectable"], true);
}

#[test]
fn nothing_pending_gives_an_empty_preview() {
    let iso = Iso::new();
    iso.write_skill(&iso.claude("alpha"), "alpha", "甲");
    iso.take_over_all();
    register(&iso, &["--all"], &[]);
    assert_eq!(preview(&iso)["items"].as_array().unwrap().len(), 0);
    assert!(iso.text(&[REGISTER]).contains("没有待登记的副本"));
}
