//! 旧版本机状态里目标已不存在的记录：标成「记录已失效」，预览后一键清理，先备份，绝不自动删除。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_copy.rs"]
mod local_copy;
#[path = "support/native_path.rs"]
mod native_path;
#[path = "support/owner_machine.rs"]
mod owner_machine;

use local_copy::{snapshot, Iso};
use owner_machine::Owner;
use serde_json::Value;
use std::fs;

const COMMAND: &str = "stale-records-clean";

fn state(iso: &Iso) -> Value {
    serde_json::from_slice(&fs::read(iso.path("data/state.json")).unwrap()).unwrap()
}

fn lengths(iso: &Iso) -> (usize, usize) {
    let state = state(iso);
    let of = |key: &str| state[key].as_array().unwrap().len();
    (of("managedTargets"), of("installs"))
}

#[cfg(windows)]
#[test]
fn the_18_stale_records_are_labelled_but_never_removed_on_their_own() {
    let owner = Owner::new().with_old_state();
    let iso = &owner.iso;
    let preview = iso.json(&[COMMAND, "--json"]);
    let items = preview["items"].as_array().unwrap();
    assert_eq!(items.len(), 18, "{preview:#}");
    for item in items {
        assert_eq!(item["label"], "记录已失效");
        assert_eq!(item["selectable"], true);
        assert_eq!(item["defaultSelected"], false);
        assert_eq!(item["harnessName"], "Codex");
        assert!(item["path"].as_str().unwrap().contains("gone-"));
    }
    // 其他操作都不会顺手清掉它们。
    iso.installs();
    iso.scan();
    iso.json(&["list-agents", "--json"]);
    assert_eq!(lengths(iso), (13, 7));
}

#[cfg(windows)]
#[test]
fn cleaning_backs_up_first_then_removes_only_the_stale_ones() {
    let owner = Owner::new().with_old_state();
    let iso = &owner.iso;
    let original = fs::read(iso.path("data/state.json")).unwrap();
    let home = snapshot(&iso.path("home"));
    let preview = iso.json(&[COMMAND, "--json"]);
    let id = preview["previewId"].as_str().unwrap();
    let done = iso.write_json(&[COMMAND, "--preview-id", id, "--all", "--json"], &[]);
    assert_eq!(done["executed"], true);
    assert_eq!(done["removed"], 18);

    let backup = done["backup"].as_str().unwrap();
    assert!(std::path::Path::new(backup).starts_with(iso.path("data/backups")));
    assert_eq!(fs::read(backup).unwrap(), original, "备份是清理前的原文件");
    assert_eq!(lengths(iso), (1, 1), "目标还在的记录保留");
    let left = state(iso);
    assert_eq!(left["managedTargets"][0]["skillKey"], "alma-swarm");
    assert_eq!(
        left["hiddenAgentIds"].as_array().unwrap().len(),
        1,
        "其他设置不动"
    );
    assert_eq!(snapshot(&iso.path("home")), home, "不碰任何 Harness 目录");
    assert_eq!(
        iso.json(&[COMMAND, "--json"])["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
}

#[cfg(windows)]
#[test]
fn a_failed_backup_leaves_every_record_in_place() {
    let owner = Owner::new().with_old_state();
    let iso = &owner.iso;
    // 备份目录的位置被一个文件占住。
    fs::write(iso.path("data/backups"), "占位").unwrap();
    let preview = iso.json(&[COMMAND, "--json"]);
    let id = preview["previewId"].as_str().unwrap();
    let args = [COMMAND, "--preview-id", id, "--all", "--json"];
    let code = confirm::code_of(&iso.run_with(&args, &[]));
    let error = iso.refused(&confirm::with_code(&args, &code));
    assert!(error.contains("备份"), "{error}");
    assert_eq!(lengths(iso), (13, 7));
}

#[cfg(windows)]
#[test]
fn a_record_whose_folder_came_back_invalidates_the_preview() {
    let owner = Owner::new().with_old_state();
    let iso = &owner.iso;
    let preview = iso.json(&[COMMAND, "--json"]);
    let id = preview["previewId"].as_str().unwrap();
    iso.write_skill(&iso.home(".codex/skills/gone-01"), "gone-01", "又装回来了");
    let error = iso.refused(&[COMMAND, "--preview-id", id, "--all", "--json"]);
    assert!(error.contains("预览编号已失效"), "{error}");
    assert_eq!(lengths(iso), (13, 7));
}

#[test]
fn nothing_stale_gives_an_empty_preview() {
    let iso = Iso::new();
    assert_eq!(
        iso.json(&[COMMAND, "--json"])["items"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(iso.text(&[COMMAND]).contains("没有失效的记录"));
}
