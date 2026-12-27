//! #158：同步联网期间，本机保存的分类、入库与历史不能被同步的写回覆盖。
//! 驱动真实程序子进程；服务是测试进程内的 127.0.0.1 S3，由它把同步停在指定请求上，
//! 本机改动全部完成后才放行，先后顺序不依赖等待时间。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{LocalS3, Policy, RecordedRequest};
use serde_json::{json, Value};
use skill_sync_manager_lib::{
    change_gate, legacy_migration::LegacyLocations, library_categories::set_skill_categories,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const BUCKET: &str = "nas-skills";
const SECRET: &str = "fake-secret-sm158-do-not-use";
const OTHER: &str = "FAKEAKIDSM158OTHER";
const LOCAL: &str = "FAKEAKIDSM158LOCAL";
/// 只是兜底，正常由用例放行。要长于维护锁的 60 秒等待，短于程序单次请求的 120 秒超时。
const PATIENCE: Duration = Duration::from_secs(100);

/// Skill → (分类, 是否锁定)。
type Library = BTreeMap<String, (Vec<String>, bool)>;

struct Device {
    iso: PathBuf,
}

impl Device {
    fn new(root: &Path, name: &str, access_key: &str, s3: &LocalS3) -> Self {
        let iso = root.join(name);
        fs::create_dir_all(&iso).unwrap();
        fs::write(iso.join(".skills-manager-isolation"), "").unwrap();
        let device = Self { iso };
        let output = confirm::write(|| {
            device
                .command(&[
                    "library-sync-config",
                    "--endpoint",
                    &s3.endpoint,
                    "--bucket",
                    BUCKET,
                    "--access-key-id-env",
                    "SM158_AK",
                    "--secret-access-key-env",
                    "SM158_SK",
                    "--json",
                ])
                .env("SM158_AK", access_key)
                .env("SM158_SK", SECRET)
                .entry_output()
        })
        .unwrap();
        json(&output, "library-sync-config");
        device
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BIN);
        command
            .args(args)
            .env("SKILLS_MANAGER_ISOLATION_ROOT", &self.iso)
            .env_remove("SKILLS_MANAGER_DATA_DIR")
            .env_remove("SKILLS_MANAGER_TEST_FAIL_POINT")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    }

    fn read(&self, args: &[&str]) -> Value {
        let args = [args, &["--json"]].concat();
        json(&self.command(&args).output().unwrap(), args[0])
    }

    /// 一次预期成功的本机写入：走完预览与确认。
    fn write(&self, args: &[&str]) -> Value {
        let args = [args, &["--json"]].concat();
        let output = confirm::write(|| self.command(&args).entry_output()).unwrap();
        json(&output, args[0])
    }

    fn add_skill(&self, name: &str, body: &str) -> String {
        let source = self.iso.join("inbox").join(name);
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("SKILL.md"),
            format!(
                "---\nname: {name}\ndescription: 合成技能\nversion: \"1.0.0\"\n---\n\n{body}\n"
            ),
        )
        .unwrap();
        self.write(&["library-add", &source.to_string_lossy()])["revision"]
            .as_str()
            .unwrap()
            .to_string()
    }

    fn set_category(&self, skill: &str, category: &str) {
        self.write(&["library-category-set", skill, "--category", category]);
    }

    fn sync(&self) {
        let report = self.read(&["library-sync"]);
        assert_eq!(report["status"], "ok", "{report}");
    }

    fn library(&self) -> Library {
        self.read(&["library-list"])["skills"]
            .as_array()
            .unwrap()
            .iter()
            .map(|skill| {
                (
                    skill["name"].as_str().unwrap().to_string(),
                    (
                        names(&skill["categories"]),
                        skill["categoriesLocked"] == true,
                    ),
                )
            })
            .collect()
    }

    fn category_names(&self) -> BTreeSet<String> {
        names(&self.read(&["library-categories"])["categories"])
            .into_iter()
            .collect()
    }

    fn conflicts(&self) -> Vec<Value> {
        self.read(&["library-sync-conflicts"])["conflicts"]
            .as_array()
            .unwrap()
            .clone()
    }

    fn revisions(&self, skill: &str) -> Vec<String> {
        self.read(&["library-show", skill])["variants"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|variant| variant["versions"].as_array().unwrap())
            .flat_map(|version| version["revisions"].as_array().unwrap())
            .map(|revision| revision["revision"].as_str().unwrap().to_string())
            .collect()
    }
}

fn json(output: &Output, label: &str) -> Value {
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{label} 应成功：{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{label}：{error}\n{stdout}"))
}

fn names(list: &Value) -> Vec<String> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap().to_string())
        .collect()
}

fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !ready() {
        assert!(Instant::now() < deadline, "等待超时");
        thread::sleep(Duration::from_millis(5));
    }
}

struct Fixture {
    s3: LocalS3,
    other: Device,
    local: Device,
    _temp: tempfile::TempDir,
}

/// 两台设备先同步到同一份内容；之后另一台设备删除、新增、改分类并同步，等本机来取。
/// 三种改动分别对应同步的三次写回：合并删除记录、下载修订、合并元数据。
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let s3 = LocalS3::start(
        &temp.path().join("s3"),
        &[BUCKET],
        &[(OTHER, SECRET), (LOCAL, SECRET)],
        Policy::default(),
    );
    let other = Device::new(temp.path(), "other", OTHER, &s3);
    let local = Device::new(temp.path(), "local", LOCAL, &s3);
    for name in ["gone", "mine", "renamed", "theirs", "unlocked"] {
        other.add_skill(name, name);
    }
    other.set_category("renamed", "文档");
    other.set_category("unlocked", "开发");
    other.sync();
    local.sync();

    other.write(&["library-delete", "gone"]);
    other.add_skill("incoming", "另一台设备的内容");
    other.set_category("theirs", "数据");
    other.sync();
    Fixture {
        s3,
        other,
        local,
        _temp: temp,
    }
}

/// 停在某个网络请求上的本机同步。
struct Paused {
    sync: Child,
    release: Arc<AtomicBool>,
}

fn is_local(request: &RecordedRequest, op: &str, area: &str) -> bool {
    // 列举请求没有对象键，前缀在查询串里。
    let target = request.key.as_deref().unwrap_or(&request.query);
    request.access_key.as_deref() == Some(LOCAL) && request.op == op && target.contains(area)
}

/// 启动本机同步，等它的 `op` 请求到达 `area` 后返回；响应一直扣着，直到 `finish`。
fn pause_sync(fix: &Fixture, op: &'static str, area: &'static str) -> Paused {
    let release = Arc::new(AtomicBool::new(false));
    let released = Arc::clone(&release);
    let earlier = fix.s3.requests().len();
    fix.s3.hold(
        move |request| is_local(request, op, area),
        move |_| released.load(Ordering::SeqCst),
        PATIENCE,
    );
    let mut sync = fix
        .local
        .command(&["library-sync", "--json"])
        .spawn()
        .unwrap();
    wait_until(|| {
        let ended = sync.try_wait().unwrap();
        assert!(ended.is_none(), "同步没走到 {op} {area} 就结束了");
        fix.s3.requests()[earlier..]
            .iter()
            .any(|request| is_local(request, op, area))
    });
    Paused { sync, release }
}

impl Paused {
    /// 放行并等同步成功结束。调用前的本机写入都是在同步仍卡在网络上时完成的。
    fn finish(mut self) -> Value {
        let ended = self.sync.try_wait().unwrap();
        assert!(ended.is_none(), "放行之前同步应一直停在网络请求上");
        self.release.store(true, Ordering::SeqCst);
        json(&self.sync.wait_with_output().unwrap(), "暂停过的同步")
    }
}

/// 在暂停期间改名、删除、锁定和解锁分类：都立即完成，写回后一项不少，并随这次同步发布。
fn category_edits_survive_sync_paused_at(op: &'static str, area: &'static str) {
    let fix = fixture();
    let paused = pause_sync(&fix, op, area);
    fix.local.set_category("mine", "效率");
    fix.local
        .write(&["library-category-rename", "文档", "资料"]);
    fix.local.write(&["library-category-unlock", "unlocked"]);
    fix.local.write(&["library-category-delete", "设计"]);
    paused.finish();

    let expected: Library = [
        ("incoming", None, false),
        ("mine", Some("效率"), true),
        ("renamed", Some("资料"), true),
        ("theirs", Some("数据"), true),
        ("unlocked", Some("开发"), false),
    ]
    .into_iter()
    .map(|(skill, category, locked)| {
        let categories = category.into_iter().map(str::to_string).collect();
        (skill.to_string(), (categories, locked))
    })
    .collect();
    let categories = BTreeSet::from(["开发", "效率", "数据", "资料"].map(str::to_string));
    assert_eq!(fix.local.library(), expected, "本机改动或远端改动丢失");
    assert_eq!(fix.local.category_names(), categories);

    fix.other.sync();
    fix.local.sync();
    for device in [&fix.other, &fix.local] {
        assert_eq!(device.library(), expected, "两端应收敛到同一份内容");
        assert_eq!(device.category_names(), categories);
        assert_eq!(device.conflicts(), Vec::<Value>::new());
    }
}

#[test]
fn category_edits_survive_while_remote_metadata_is_read() {
    category_edits_survive_sync_paused_at("ListObjectsV2", "meta");
}

#[test]
fn category_edits_survive_while_a_revision_downloads() {
    category_edits_survive_sync_paused_at("GetObject", "revisions");
}

#[test]
fn category_edits_survive_while_uploads_are_prepared() {
    category_edits_survive_sync_paused_at("ListObjectsV2", "revisions");
}

/// 暂停期间改的正是远端也改过的 Skill：判为冲突并保留本机选择，其余远端改动照常合并。
#[test]
fn same_skill_changed_on_both_sides_is_reported_as_a_conflict() {
    let fix = fixture();
    let paused = pause_sync(&fix, "ListObjectsV2", "revisions");
    fix.local.set_category("theirs", "效率");
    paused.finish();

    let conflicts = fix.local.conflicts();
    assert_eq!(conflicts.len(), 1, "{conflicts:?}");
    assert_eq!(conflicts[0]["key"], "skill/theirs/categories");
    assert_eq!(conflicts[0]["category"], "modify");
    assert_eq!(
        conflicts[0]["local"]["value"],
        json!({"categories": ["效率"], "locked": true})
    );
    assert_eq!(
        conflicts[0]["remote"][0]["value"],
        json!({"categories": ["数据"], "locked": true})
    );
    let library = fix.local.library();
    assert_eq!(library["theirs"], (vec!["效率".to_string()], true));
    assert!(library.contains_key("incoming") && !library.contains_key("gone"));
}

/// 下载期间本机入库了同名但内容无关的 Skill：两份都不丢，按同名冲突处理，不自动归并。
#[test]
fn skill_added_while_its_remote_namesake_downloads_is_not_merged() {
    let fix = fixture();
    let paused = pause_sync(&fix, "GetObject", "revisions");
    let own = fix.local.add_skill("incoming", "本机自己的内容");
    let report = paused.finish();

    assert_eq!(fix.local.revisions("incoming"), [own]);
    let conflicts = fix.local.conflicts();
    assert_eq!(conflicts.len(), 1, "{report}");
    assert_eq!(conflicts[0]["category"], "sameName");
    assert_eq!(conflicts[0]["skill"], "incoming");
    assert_eq!(fix.local.library()["theirs"].0, ["数据"]);
}

/// 交换历史期间记下的本机历史不能被同步整份写回时盖掉，其他设备的历史照常并入。
#[test]
fn history_recorded_while_histories_are_exchanged_is_kept() {
    let fix = fixture();
    let paused = pause_sync(&fix, "ListObjectsV2", "history");
    fix.local.set_category("mine", "效率");
    paused.finish();

    let history = |skill| {
        fix.local.read(&["library-state-history", "--skill", skill])["entries"]
            .as_array()
            .unwrap()
            .clone()
    };
    // 其他设备的条目排在后并入的位置，这里只看本机这一条还在不在。
    let mine = history("mine");
    let saved = json!([{"name": "效率", "locked": true}]);
    assert!(
        mine.iter().any(|entry| entry["origin"] == "local"
            && entry["current"] == true
            && entry["value"]["categories"] == saved),
        "{mine:#?}"
    );
    let theirs = history("theirs");
    assert!(
        theirs.iter().any(|entry| entry["origin"] == "remote"),
        "{theirs:?}"
    );
}

/// 本机写入正占着维护锁时，同步的写回要等它写完再重读合并，不能插在读写之间。
#[test]
fn write_back_waits_for_a_local_write_in_progress() {
    let fix = fixture();
    let loc = LegacyLocations {
        data_dir: fix.local.iso.join("data"),
        hub_dir: fix.local.iso.join("hub"),
    };
    let index = loc.data_dir.join("library/library.json");
    // 同步发现维护锁被占时才会打开这个文件，用它确认同步已经等在锁上。
    let waiting = loc.data_dir.join("change-gate/sync-wait.lock");
    let mut paused = pause_sync(&fix, "ListObjectsV2", "revisions");
    let before = fs::read(&index).unwrap();
    assert!(!waiting.exists());
    change_gate::exclusive(&loc, || {
        paused.release.store(true, Ordering::SeqCst);
        wait_until(|| {
            let ended = paused.sync.try_wait().unwrap();
            assert!(ended.is_none(), "同步没等本机写完就结束了");
            waiting.exists()
        });
        assert_eq!(fs::read(&index).unwrap(), before, "占着锁时索引被改");
        set_skill_categories(&loc, "mine", &["效率".to_string()])
    })
    .unwrap();
    json(&paused.sync.wait_with_output().unwrap(), "等过锁的同步");

    let library = fix.local.library();
    assert_eq!(library["mine"].0, ["效率"]);
    assert_eq!(library["theirs"].0, ["数据"]);
}

/// 删除先占住维护锁、再等同步结束；同步写回时也要维护锁，两边不能互相等死。
#[test]
fn delete_waiting_for_the_running_sync_does_not_deadlock() {
    let fix = fixture();
    let args = ["library-delete", "unlocked", "--json"];
    let code = confirm::code_of(&fix.local.command(&args).output().unwrap());
    let paused = pause_sync(&fix, "ListObjectsV2", "meta");
    let delete = fix
        .local
        .command(&confirm::with_code(&args, &code))
        .spawn()
        .unwrap();
    let gate = fix.local.iso.join("data/change-gate/gate.lock");
    wait_until(|| {
        let file = fs::File::open(&gate).unwrap();
        matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
    });
    paused.finish();
    json(&delete.wait_with_output().unwrap(), "library-delete");

    let left: Vec<String> = fix.local.library().into_keys().collect();
    assert_eq!(left, ["incoming", "mine", "renamed", "theirs"]);
}
