//! Harness 目录里已有、但没有安装记录的副本：`library-installs` 如实列出，全程只读。
//!
//! 只通过真实程序调用；子进程只设置隔离根目录。

#[path = "support/confirm.rs"]
mod confirm;
#[path = "support/local_copy.rs"]
mod local_copy;
#[path = "support/native_path.rs"]
mod native_path;

use local_copy::{link_dir, snapshot, Iso};
use std::fs;

#[test]
fn a_linked_copy_is_listed_as_linked_even_though_nothing_is_recorded() {
    let iso = Iso::new();
    let original = iso.home(".agents/skills/notes");
    iso.write_skill(&original, "notes", "正文");
    let copy = iso.claude("notes");
    link_dir(&original, &copy);
    iso.take_over_all();

    let listing = iso.installs();
    assert_eq!(listing["installs"].as_array().unwrap().len(), 0);
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["skill"], "notes");
    assert_eq!(entry["target"], "claudeCode");
    assert_eq!(entry["state"], "linked");
    assert_eq!(entry["sameContent"], true);
    assert!(entry["link"].as_str().unwrap().contains("notes"));
    assert!(entry["reason"].as_str().unwrap().contains("链接"));
    let harness = listing["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|harness| harness["target"] == "claudeCode")
        .unwrap();
    assert_eq!(entry["agentId"], harness["agentId"]);

    // 原件之后被改过：仍是链接，但不能再说内容相同。
    fs::write(original.join("SKILL.md"), "---\nname: notes\n---\n改过\n").unwrap();
    let listing = iso.installs();
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["state"], "linked");
    assert_eq!(entry["sameContent"], false);
}

#[test]
fn a_taken_over_folder_is_registrable_until_its_content_changes() {
    let iso = Iso::new();
    let copy = iso.claude("notes");
    iso.write_skill(&copy, "notes", "正文");
    iso.take_over_all();

    let listing = iso.installs();
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["state"], "registrable");
    assert_eq!(entry["sameContent"], true);
    assert_eq!(entry["takenOver"], true);
    assert!(entry["link"].is_null());

    fs::write(copy.join("extra.md"), "接管后加的\n").unwrap();
    let listing = iso.installs();
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["state"], "modified");
    assert_eq!(entry["sameContent"], false);
    assert_eq!(entry["takenOver"], false, "现在的内容没有接管过");
}

#[test]
fn a_folder_with_another_name_is_renamed() {
    let iso = Iso::new();
    let copy = iso.claude("my-notes");
    iso.write_skill(&copy, "notes", "正文");
    iso.take_over_all();

    let listing = iso.installs();
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["skill"], "notes");
    assert_eq!(entry["state"], "renamed");
    assert!(entry["reason"].as_str().unwrap().contains("my-notes"));
}

#[test]
fn the_takeover_record_decides_which_skill_a_copy_belongs_to() {
    let iso = Iso::new();
    iso.write_skill(&iso.claude("notes"), "notes", "资源库里的正文");
    iso.take_over_all();
    let other = iso.cursor("notes");
    iso.write_skill(&other, "notes", "同名但不同");

    // 没接管过：只有名字相同，不能说内容相同。
    let listing = iso.installs();
    let entry = iso.copy(&listing, &other);
    assert_eq!(entry["skill"], "notes");
    assert_eq!(entry["state"], "modified");
    assert_eq!(entry["sameContent"], false);

    // 接管成另一个 Skill 后，以登记为准，不再按名字算到 notes 头上。
    iso.take_over_as(&other, "notes-lab");
    let listing = iso.installs();
    let entry = iso.copy(&listing, &other);
    assert_eq!(entry["skill"], "notes-lab");
    assert_eq!(entry["state"], "renamed");
    assert_eq!(iso.copies(&listing).len(), 2);
}

#[test]
fn identical_content_is_recognised_without_a_takeover() {
    let iso = Iso::new();
    iso.write_skill(&iso.claude("notes"), "notes", "正文");
    iso.take_over_all();
    let other = iso.cursor("notes");
    iso.write_skill(&other, "notes", "正文");

    let listing = iso.installs();
    let entry = iso.copy(&listing, &other);
    assert_eq!(entry["state"], "registrable");
    assert_eq!(entry["sameContent"], true);
    assert_eq!(entry["takenOver"], false);
    assert!(
        entry["reason"].as_str().unwrap().contains("接管"),
        "还没接管，要写明先接管：{entry}"
    );
}

#[test]
fn a_link_to_the_old_hub_is_listed_after_migration() {
    let iso = Iso::new();
    let hub = iso.path("hub/notes");
    iso.write_skill(&hub, "notes", "中枢里的正文");
    let copy = iso.claude("notes");
    link_dir(&hub, &copy);
    iso.migrate();

    let listing = iso.installs();
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["skill"], "notes");
    assert_eq!(entry["state"], "linked");
    assert_eq!(entry["sameContent"], true);
}

#[test]
fn hidden_harnesses_are_left_out_and_skills_outside_the_library_are_unmanaged() {
    let iso = Iso::new();
    iso.write_skill(&iso.claude("notes"), "notes", "正文");
    iso.write_skill(&iso.cursor("notes"), "notes", "正文");
    iso.take_over_all();
    iso.write_skill(&iso.cursor("stranger"), "stranger", "资源库里没有");
    fs::create_dir_all(iso.cursor("not-a-skill")).unwrap();

    let listing = iso.installs();
    assert_eq!(iso.copies(&listing).len(), 3, "没有 SKILL.md 的目录不算：{listing}");
    let stranger = iso.copy(&listing, &iso.cursor("stranger"));
    assert_eq!(stranger["state"], "unmanaged");
    assert_eq!(stranger["inLibrary"], false);
    assert_eq!(stranger["takenOver"], false);
    assert!(stranger["reason"].as_str().unwrap().starts_with("未接管"), "{stranger}");

    iso.hide("claudeCode");
    let listing = iso.installs();
    let copies = iso.copies(&listing);
    assert_eq!(copies.len(), 2, "{listing}");
    assert!(copies.iter().all(|copy| copy["target"] == "cursor"), "{listing}");
}

#[test]
fn an_unreadable_folder_only_affects_itself() {
    let iso = Iso::new();
    let gone = iso.home("elsewhere/notes");
    iso.write_skill(&gone, "notes", "正文");
    let broken = iso.claude("notes");
    link_dir(&gone, &broken);
    let fine = iso.cursor("notes");
    iso.write_skill(&fine, "notes", "正文");
    iso.take_over_all();
    fs::remove_dir_all(&gone).unwrap();

    let listing = iso.installs();
    let entry = iso.copy(&listing, &broken);
    assert_eq!(entry["skill"], "notes");
    assert_eq!(entry["state"], "unreadable");
    assert!(entry["sameContent"].is_null(), "没读到就不能下结论：{entry}");
    assert!(!entry["reason"].as_str().unwrap().is_empty());
    assert_eq!(iso.copy(&listing, &fine)["state"], "registrable");
}

#[test]
fn an_unreadable_harness_reports_why_and_keeps_the_others() {
    let iso = Iso::new();
    let fine = iso.cursor("notes");
    iso.write_skill(&fine, "notes", "正文");
    iso.take_over_all();
    let blocked = iso.path("home/blocked");
    fs::write(&blocked, "不是目录").unwrap();
    iso.add_custom_harness("team", "团队终端", &blocked);

    let listing = iso.installs();
    let of = |target: &str| {
        listing["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .find(|harness| harness["target"] == target)
            .unwrap_or_else(|| panic!("缺少 {target}：{listing}"))
            .clone()
    };
    assert!(of("custom:team")["readError"].as_str().is_some());
    assert!(of("cursor")["readError"].is_null());
    assert_eq!(iso.copy(&listing, &fine)["state"], "registrable");
}

#[test]
fn links_leaving_the_isolation_root_are_never_read() {
    let iso = Iso::new();
    iso.write_skill(&iso.cursor("notes"), "notes", "正文");
    iso.take_over_all();
    let outside = tempfile::tempdir().unwrap();
    let original = outside.path().join("notes");
    iso.write_skill(&original, "notes", "正文");
    let copy = iso.claude("notes");
    link_dir(&original, &copy);

    let listing = iso.installs();
    let entry = iso.copy(&listing, &copy);
    assert_eq!(entry["state"], "linked");
    assert!(entry["sameContent"].is_null(), "没有读取就不能下结论：{entry}");
    assert!(entry["reason"].as_str().unwrap().contains("隔离"));
}

#[test]
fn listing_never_writes_and_the_skill_filter_applies_to_copies() {
    let iso = Iso::new();
    let original = iso.home(".agents/skills/linked");
    iso.write_skill(&original, "linked", "正文");
    link_dir(&original, &iso.claude("linked"));
    iso.write_skill(&iso.claude("notes"), "notes", "正文");
    iso.write_skill(&iso.cursor("other-name"), "named", "正文");
    iso.take_over_all();
    iso.installs();

    let before = snapshot(iso.root());
    let listing = iso.installs();
    // 三处接管的，加上共享目录里那份原件。
    assert_eq!(iso.copies(&listing).len(), 4);
    assert_eq!(iso.copy(&listing, &original)["target"], "shared");
    let only = iso.json(&["library-installs", "--skill", "notes", "--json"]);
    assert_eq!(iso.copies(&only).len(), 1);
    assert_eq!(only["localCopies"][0]["skill"], "notes");
    let text = iso.text(&["library-installs"]);
    assert!(text.contains("未登记的本地副本（共 4 个）"), "{text}");
    assert_eq!(snapshot(iso.root()), before, "只读列表不得写入任何文件");
}
