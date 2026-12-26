//! 界面会反复读取的几处：内容没变就不再重读，改了一个文件只重算那一个目录；
//! 写入前（上传、分发、登记）仍现场核对，不受显示用的缓存影响。
//!
//! 每个用例都在只看得到隔离根目录的子进程里运行：不碰真实目录与系统钥匙串，进程内缓存也从空的开始。

use crate::{
    distribution::{
        confirm_distribution, confirm_registrations, preview_distribution, preview_registrations,
        DistributionRequest,
    },
    error::AppResult,
    harness_category_links::{
        confirm_link_distribution, link_categories, preview_link_distribution,
        LinkDistributionRequest,
    },
    legacy_migration::LegacyLocations,
    library_install::{install_records, list_installs, revision_content_dir},
    library_revisions::{
        library_skill_detail, list_library, read_index, revision_file_list, show_library_skill,
    },
    library_sync::{library_sync_status, run_library_sync, save_library_sync_config},
    local_edits::list_local_edits,
    work_log::{watch, Work},
};
use local_s3::{LocalS3, Policy};
use native_path::native;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "../tests/support/local_s3.rs"]
mod local_s3;
#[path = "../tests/support/native_path.rs"]
mod native_path;

const CHILD: &str = "SKILLS_MANAGER_TEST_ISOLATED_CHILD";

fn isolated(name: &str, body: impl FnOnce(&Machine)) {
    if std::env::var_os(CHILD).is_some() {
        return body(&Machine::new());
    }
    let temp = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("repeat_reads::{name}"), "--nocapture"])
        .env(CHILD, "1")
        .env(
            crate::isolation::ISOLATION_ROOT_ENV,
            native(temp.path().join("iso")),
        )
        .env_remove("SKILLS_MANAGER_DATA_DIR")
        .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "子进程里没有跑到 {name}：{text}");
}

/// 共享目录 3 个、Claude Code 自己 2 个，另有 3 个链接指向共享目录；全部接管入库，还没登记，配置了同步。
struct Machine {
    root: PathBuf,
    loc: LegacyLocations,
}

const SKILLS: usize = 5;

impl Machine {
    fn new() -> Self {
        let root = crate::isolation::enter_from_env()
            .unwrap()
            .expect("应在隔离环境里运行");
        let loc = LegacyLocations::from_env().unwrap();
        assert!(loc.data_dir.starts_with(&root), "数据目录必须在隔离根里");
        assert!(crate::library::service_gate(&loc).unwrap() == crate::library::ServiceGate::Ready);
        let machine = Self { root, loc };
        for name in ["alpha", "beta", "gamma"] {
            machine.write_skill(&format!(".agents/skills/{name}"), name);
        }
        for name in ["delta", "epsilon"] {
            machine.write_skill(&format!(".claude/skills/{name}"), name);
        }
        for link in [
            ".claude/skills/alpha",
            ".gemini/config/skills/alpha",
            ".gemini/config/skills/beta",
        ] {
            let link = machine.home(link);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            let shared = machine.home(&format!(
                ".agents/skills/{}",
                link.file_name().unwrap().to_string_lossy()
            ));
            crate::hash::create_dir_symlink(&shared, &link)
                .or_else(|_| crate::hash::create_dir_junction(&shared, &link))
                .unwrap();
        }
        let ids: Vec<String> = crate::harness_takeover::scan_harness(&machine.loc)
            .unwrap()
            .skills
            .iter()
            .map(|skill| skill.id.clone())
            .collect();
        let outcome = crate::harness_takeover::take_over(&machine.loc, &ids, &[]).unwrap();
        assert_eq!(outcome.imported.len(), SKILLS);
        machine.sync_to("http://127.0.0.1:9");
        machine
    }

    fn home(&self, relative: &str) -> PathBuf {
        native(self.root.join("home").join(relative))
    }

    fn write_skill(&self, dir: &str, name: &str) {
        let dir = self.home(dir);
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: {name} 描述\nversion: \"1.0.0\"\n---\n\n正文\n"
            ),
        )
        .unwrap();
        // 只有 beta 带一行像密钥的内容：上传前要由本人决定。
        let secret = if name == "beta" {
            "password = \"Tr0ub4dor-horse\"\n"
        } else {
            ""
        };
        fs::write(dir.join("docs/a.md"), format!("{secret}notes of {name}\n")).unwrap();
    }

    fn sync_to(&self, endpoint: &str) {
        let input = serde_json::from_value(json!({
            "endpoint": endpoint, "bucket": "skills", "region": "us-east-1",
            "accessKeyId": "test-access", "secretAccessKey": "test-secret",
        }))
        .unwrap();
        save_library_sync_config(&self.loc, input).unwrap();
    }

    fn revision(&self, skill: &str) -> String {
        let index = read_index(&self.loc).unwrap();
        let skill = index
            .skills
            .iter()
            .find(|entry| entry.name == skill)
            .unwrap();
        skill.variants[0].versions[0].revisions[0].revision.clone()
    }

    fn content(&self, skill: &str) -> PathBuf {
        revision_content_dir(&self.loc, &self.revision(skill))
    }

    /// 资源库里的修订是只读的：先放开保护，再用 `change` 改里面的一个文件。
    fn change_library(&self, skill: &str, change: impl FnOnce(&Path)) {
        let content = self.content(skill);
        crate::revision_guard::unprotect_tree(&content);
        change(&content.join("docs/a.md"));
    }

    fn library_integrity(&self, skill: &str) -> String {
        let listing = json_of(list_library(&self.loc));
        find(&listing["skills"], "name", skill)["variants"][0]["versions"][0]["revisions"][0]
            ["integrity"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn passed_verification(&self, skill: &str, target: &str) {
        let record = serde_json::from_value(json!({
            "revision": self.revision(skill), "target": target, "targetName": target,
            "status": "passed", "method": "manual", "structure": {"ok": true, "reasons": []},
            "content": {"previousRevision": null, "flags": []},
            "load": {"status": "manual", "harness": null, "harnessVersion": null, "skills": [], "reason": null},
            "note": null, "recordedAt": "2026-01-01T00:00:00.000Z",
        }))
        .unwrap();
        crate::variant_verification::record_verification(&self.loc, &record).unwrap();
    }

    /// gamma 对 Claude Code 验证通过，并按分类关联到它：预览里正好有一项可以安装。
    fn link_gamma(&self) {
        self.passed_verification("gamma", "claudeCode");
        let category = ["文档".to_string()];
        crate::library_categories::set_skill_categories(&self.loc, "gamma", &category).unwrap();
        link_categories(&self.loc, "claudeCode", &category).unwrap();
    }

    fn link_preview(&self) -> Value {
        preview_link_distribution(&self.loc, &link_request(None)).unwrap()
    }

    /// 登记 Claude Code 自己目录里的两个副本。
    fn register_own_copies(&self) {
        let preview = preview_registrations(&self.loc).unwrap();
        let own: Vec<String> = preview
            .items
            .iter()
            .filter(|row| row.item.install.target == "claudeCode")
            .map(|row| row.item.id.clone())
            .collect();
        assert_eq!(own.len(), 2);
        confirm_registrations(&self.loc, &preview.preview_id, &own, &[]).unwrap();
        assert_eq!(install_records(&self.loc).unwrap().len(), 2);
    }
}

fn link_request(preview_id: Option<String>) -> LinkDistributionRequest {
    LinkDistributionRequest {
        targets: Vec::new(),
        preview_id,
        select: Vec::new(),
        deselect: Vec::new(),
    }
}

fn json_of<T: serde::Serialize>(value: AppResult<T>) -> Value {
    serde_json::to_value(value.unwrap()).unwrap()
}

fn find<'a>(list: &'a Value, key: &str, wanted: &str) -> &'a Value {
    list.as_array()
        .unwrap()
        .iter()
        .find(|entry| entry[key] == wanted)
        .unwrap_or_else(|| panic!("没有 {key} = {wanted}：{list:#}"))
}

fn dirs(log: &[(Work, PathBuf)], work: Work) -> Vec<PathBuf> {
    log.iter()
        .filter(|(kind, _)| *kind == work)
        .map(|(_, dir)| dir.clone())
        .collect()
}

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap()
}

/// 第一次读取里每个目录最多哈希一遍；内容没变时，第二次既不哈希也不扫描，结果相同。
fn assert_second_read_is_free<T: serde::Serialize>(what: &str, read: impl Fn() -> AppResult<T>) {
    let (first, log) = watch(|| json_of(read()));
    let mut hashed = dirs(&log, Work::Hash);
    let reads = hashed.len();
    hashed.sort();
    hashed.dedup();
    assert!(
        reads > 0,
        "{what}：第一次应读过内容，否则下面的检查没有意义"
    );
    assert_eq!(
        reads,
        hashed.len(),
        "{what}：第一次读取里有目录被哈希了不止一遍：{log:#?}"
    );
    let (second, log) = watch(|| json_of(read()));
    assert_eq!(
        dirs(&log, Work::Hash),
        Vec::<PathBuf>::new(),
        "{what}：内容没变，第二次又哈希了"
    );
    assert_eq!(
        dirs(&log, Work::Scan),
        Vec::<PathBuf>::new(),
        "{what}：内容没变，第二次又扫描了"
    );
    assert_eq!(first, second, "{what}：两次结果应相同");
}

/// 改掉内容，但大小和修改时间都和原来一样：显示用的缓存发现不了，写入前的核对必须发现。
fn tamper(file: &Path) {
    let before = fs::metadata(file).unwrap();
    let mut bytes = fs::read(file).unwrap();
    let at = bytes.len() - 2;
    bytes[at] = if bytes[at] == b'x' { b'y' } else { b'x' };
    fs::write(file, &bytes).unwrap();
    fs::File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_modified(before.modified().unwrap())
        .unwrap();
    let after = fs::metadata(file).unwrap();
    assert_eq!(after.len(), before.len());
    assert_eq!(after.modified().unwrap(), before.modified().unwrap());
}

// ── 内容没变 ──────────────────────────────────────────────────────────

#[test]
fn unchanged_library_is_not_hashed_again() {
    isolated("unchanged_library_is_not_hashed_again", |machine| {
        assert_second_read_is_free("资源库列表", || list_library(&machine.loc));
    });
}

#[test]
fn unchanged_local_edits_are_not_hashed_again() {
    isolated("unchanged_local_edits_are_not_hashed_again", |machine| {
        // 已登记且没动过的、已登记又改过的、资源库里被直接改过的，三种都要有。
        // 改过的每次仍会逐个文件比出差异，那一步不在这里计数。
        machine.register_own_copies();
        fs::write(
            machine.home(".claude/skills/delta/docs/a.md"),
            "登记后改过
",
        )
        .unwrap();
        machine.change_library("beta", |file| {
            fs::write(
                file,
                "直接改了资源库
",
            )
            .unwrap()
        });
        assert_second_read_is_free("本机修改", || list_local_edits(&machine.loc, None));
        let listing = json_of(list_local_edits(&machine.loc, None));
        assert_eq!(
            listing["installs"].as_array().unwrap().len(),
            1,
            "{listing:#}"
        );
        assert_eq!(
            find(&listing["installs"], "skill", "delta")["state"],
            "localModified"
        );
        assert_eq!(
            find(&listing["revisions"], "skill", "beta")["state"],
            "libraryModified"
        );
    });
}

#[test]
fn unchanged_sync_status_is_not_scanned_again() {
    isolated("unchanged_sync_status_is_not_scanned_again", |machine| {
        let (_, log) = watch(|| library_sync_status(&machine.loc).unwrap());
        assert_eq!(dirs(&log, Work::Scan).len(), SKILLS, "每个修订只扫描一遍");
        let (status, log) = watch(|| json_of(library_sync_status(&machine.loc)));
        assert_eq!(
            dirs(&log, Work::Hash),
            Vec::<PathBuf>::new(),
            "内容没变，又哈希了"
        );
        assert_eq!(
            dirs(&log, Work::Scan),
            Vec::<PathBuf>::new(),
            "内容没变，又扫描了"
        );
        assert_eq!(
            find(&status["pendingReview"], "skill", "beta")["findings"][0]["rule"],
            "secretAssignment"
        );
        assert_eq!(
            status["pendingUploadCount"],
            SKILLS - 1,
            "beta 等本人决定，其余等上传"
        );
    });
}

/// 指纹不含 `.git`，敏感内容扫描却要看它：只认修订号会漏掉后来放进去的。
#[test]
fn secrets_added_outside_the_fingerprint_are_still_found() {
    isolated(
        "secrets_added_outside_the_fingerprint_are_still_found",
        |machine| {
            let waiting = |skill: &str| {
                let status = json_of(library_sync_status(&machine.loc));
                let items = status["pendingReview"].as_array().unwrap();
                items.iter().any(|item| item["skill"] == skill)
            };
            assert!(!waiting("gamma"));
            machine.change_library("gamma", |file| {
                let git = file.parent().unwrap().with_file_name(".git");
                fs::create_dir(&git).unwrap();
                fs::write(
                    git.join("config"),
                    "password = \"Tr0ub4dor-horse\"
",
                )
                .unwrap();
            });
            assert_eq!(machine.library_integrity("gamma"), "ok");
            assert!(waiting("gamma"));
        },
    );
}

#[test]
fn unchanged_registration_preview_is_not_hashed_again() {
    isolated(
        "unchanged_registration_preview_is_not_hashed_again",
        |machine| {
            assert_second_read_is_free("登记预览", || preview_registrations(&machine.loc));
            let preview = preview_registrations(&machine.loc).unwrap();
            assert_eq!(preview.items.len(), SKILLS);
            assert!(preview.items.iter().all(|row| row.item.selectable));
        },
    );
}

#[test]
fn unchanged_link_preview_is_not_hashed_again() {
    isolated("unchanged_link_preview_is_not_hashed_again", |machine| {
        machine.link_gamma();
        assert_second_read_is_free("分类关联预览", || {
            preview_link_distribution(&machine.loc, &link_request(None))
        });
        let preview = machine.link_preview();
        assert_eq!(
            find(&preview["items"], "id", "gamma@claudeCode")["selectable"],
            true
        );
    });
}

#[test]
fn linked_copies_of_one_folder_are_walked_once() {
    isolated("linked_copies_of_one_folder_are_walked_once", |machine| {
        let (listing, log) = watch(|| json_of(list_installs(&machine.loc, None)));
        let mut walked = dirs(&log, Work::Walk);
        let walks = walked.len();
        walked.sort();
        walked.dedup();
        assert_eq!(
            walks, SKILLS,
            "8 个副本其实只有 {SKILLS} 个真实目录：{log:#?}"
        );
        assert_eq!(walked.len(), SKILLS);
        let copies = listing["localCopies"].as_array().unwrap();
        assert_eq!(copies.len(), SKILLS + 3, "链接仍要逐个列出：{listing:#}");
        assert!(
            copies.iter().all(|copy| copy["sameContent"] == true),
            "{listing:#}"
        );
    });
}

// ── 改了一个文件 ──────────────────────────────────────────────────────

#[test]
fn changing_one_file_rereads_only_its_folder() {
    isolated("changing_one_file_rereads_only_its_folder", |machine| {
        let read_all = || {
            list_library(&machine.loc).unwrap();
            list_local_edits(&machine.loc, None).unwrap();
            library_sync_status(&machine.loc).unwrap();
            preview_registrations(&machine.loc).unwrap();
        };
        read_all();

        let copy = machine.home(".agents/skills/alpha");
        fs::write(
            copy.join("docs/a.md"),
            "工具目录里改过
",
        )
        .unwrap();
        let (_, log) = watch(read_all);
        assert_eq!(dirs(&log, Work::Hash), [real(&copy)]);
        assert_eq!(dirs(&log, Work::Scan), Vec::<PathBuf>::new());

        let content = real(&machine.content("gamma"));
        machine.change_library("gamma", |file| {
            fs::write(
                file,
                "资源库里改过
",
            )
            .unwrap()
        });
        let (_, log) = watch(read_all);
        assert_eq!(dirs(&log, Work::Hash), [content]);
        assert_eq!(
            machine.library_integrity("gamma"),
            "mismatch",
            "改动要如实显示"
        );
        assert_eq!(machine.library_integrity("alpha"), "ok");
    });
}

// ── 详情 ──────────────────────────────────────────────────────────────

#[test]
fn desktop_detail_leaves_the_file_list_for_later() {
    isolated("desktop_detail_leaves_the_file_list_for_later", |machine| {
        let revision_of =
            |skill: Value| skill["variants"][0]["versions"][0]["revisions"][0].clone();
        let detail = revision_of(json_of(library_skill_detail(&machine.loc, "alpha")));
        assert_eq!(detail["integrity"], "ok");
        assert_eq!(detail["verifications"], json!([]));
        assert!(detail.get("files").is_none(), "{detail:#}");
        assert!(detail.get("writeProtected").is_none(), "{detail:#}");

        let list = json_of(revision_file_list(&machine.loc, &machine.revision("alpha")));
        let mut paths: Vec<&str> = list["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| file["path"].as_str().unwrap())
            .collect();
        paths.sort();
        assert_eq!(paths, ["SKILL.md", "docs/a.md"]);
        assert_eq!(list["writeProtected"], true);

        let full = revision_of(json_of(show_library_skill(&machine.loc, "alpha")));
        assert_eq!(full["files"], list["files"], "命令行与 MCP 的详情照旧");
        assert_eq!(full["writeProtected"], true);
    });
}

// ── 写入前仍现场核对 ──────────────────────────────────────────────────

#[test]
fn tampered_revision_is_never_uploaded() {
    isolated("tampered_revision_is_never_uploaded", |machine| {
        let store = machine.root.join("tmp/s3");
        let s3 = LocalS3::start(
            &store,
            &["skills"],
            &[("test-access", "test-secret")],
            Policy::default(),
        );
        machine.sync_to(&s3.endpoint);
        library_sync_status(&machine.loc).unwrap();
        machine.change_library("gamma", tamper);
        assert_eq!(
            machine.library_integrity("gamma"),
            "ok",
            "大小和时间都没变，列表发现不了；下面验证上传自己会核对"
        );

        let report = run_library_sync(&machine.loc).unwrap();
        assert!(
            report
                .skipped
                .iter()
                .any(|item| item.skill == "gamma" && item.reason == "integrity"),
            "被改过的修订应跳过"
        );
        let uploaded: Vec<&str> = report
            .uploaded
            .iter()
            .map(|item| item.skill.as_str())
            .collect();
        assert!(uploaded.contains(&"alpha"), "其余照常上传：{uploaded:?}");
        assert!(!uploaded.contains(&"gamma"), "{uploaded:?}");
        let revision = machine.revision("gamma");
        let hex = revision.strip_prefix("sha256:").unwrap();
        let objects: Vec<String> = walkdir::WalkDir::new(&store)
            .into_iter()
            .map(|entry| entry.unwrap().path().to_string_lossy().into_owned())
            .collect();
        assert!(
            !objects.iter().any(|path| path.contains(hex)),
            "桶里不应有它：{objects:#?}"
        );
    });
}

#[test]
fn tampered_revision_is_never_distributed() {
    isolated("tampered_revision_is_never_distributed", |machine| {
        machine.link_gamma();
        let request = |preview_id| DistributionRequest {
            skill: "gamma".to_string(),
            targets: vec!["claudeCode".to_string()],
            removes: Vec::new(),
            replaces: Vec::new(),
            choices: Vec::new(),
            preview_id,
            select: Vec::new(),
            deselect: Vec::new(),
        };
        let direct = preview_distribution(&machine.loc, &request(None)).unwrap();
        let linked = machine.link_preview();
        assert_eq!(
            find(&linked["items"], "id", "gamma@claudeCode")["selectable"],
            true
        );
        machine.change_library("gamma", tamper);
        assert_eq!(
            machine.link_preview()["previewId"],
            linked["previewId"],
            "大小和时间都没变，预览发现不了；下面验证执行前会核对"
        );

        let id = linked["previewId"].as_str().unwrap().to_string();
        let error = confirm_link_distribution(&machine.loc, &link_request(Some(id))).unwrap_err();
        assert!(error.to_string().contains("预览编号已失效"), "{error}");
        let error = confirm_distribution(&machine.loc, &request(Some(direct.preview_id)))
            .err()
            .expect("被改过的修订不能分发");
        assert!(error.to_string().contains("预览编号已失效"), "{error}");
        assert!(fs::symlink_metadata(machine.home(".claude/skills/gamma")).is_err());
        assert!(install_records(&machine.loc).unwrap().is_empty());
    });
}

#[test]
fn tampered_copy_is_never_registered() {
    isolated("tampered_copy_is_never_registered", |machine| {
        let shown = preview_registrations(&machine.loc).unwrap();
        tamper(&machine.home(".claude/skills/delta/docs/a.md"));
        assert_eq!(
            preview_registrations(&machine.loc).unwrap().preview_id,
            shown.preview_id,
            "大小和时间都没变，预览发现不了；下面验证登记前会核对"
        );
        let delta = shown
            .items
            .iter()
            .find(|row| row.skill == "delta")
            .unwrap()
            .item
            .id
            .clone();
        let error = confirm_registrations(&machine.loc, &shown.preview_id, &[delta], &[])
            .err()
            .expect("被改过的副本不能登记");
        assert!(error.to_string().contains("预览编号已失效"), "{error}");
        assert!(install_records(&machine.loc).unwrap().is_empty());
        let records = crate::harness_takeover::list_takeovers(&machine.loc).unwrap();
        assert!(records.iter().all(|record| record.status != "registered"));
    });
}
