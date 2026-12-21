//! 集成 12（Win2）：两台设备首次同时初始化新版资源库同步时，必须收敛到同一份 format.json。
//! 驱动两个真实程序子进程；服务是测试进程内的 127.0.0.1 S3，由它固定两端请求的先后。

#[path = "support/confirm.rs"]
mod confirm;
use confirm::Entry;

#[path = "support/local_s3.rs"]
mod local_s3;

use local_s3::{Conditions, LocalS3, Policy, RecordedRequest};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

const BIN: &str = env!("CARGO_BIN_EXE_skill-sync-manager");
const BUCKET: &str = "nas-skills";
const SECRET: &str = "fake-secret-sm-int12-init-do-not-use";
const KEY_A: &str = "FAKEAKIDINITA";
const KEY_B: &str = "FAKEAKIDINITB";
const KEY_C: &str = "FAKEAKIDINITC";
const PASSWORD: &str = "fake-pass-sm-int12-init";
const FORMAT_KEY: &str = "skills-manager-v2/format.json";
const REVISIONS: &str = "skills-manager-v2/revisions/";
const ORDERED: Duration = Duration::from_secs(20);

struct Device {
    iso: PathBuf,
}

impl Device {
    fn new(root: &Path, name: &str, s3: &LocalS3, access_key: &str, encrypt: bool) -> Self {
        let iso = root.join(name);
        fs::create_dir_all(&iso).unwrap();
        fs::write(iso.join(".skills-manager-isolation"), "").unwrap();
        let device = Self { iso };
        let mut args = vec![
            "library-sync-config",
            "--endpoint",
            &s3.endpoint,
            "--bucket",
            BUCKET,
            "--access-key-id-env",
            "SM12_AK",
            "--secret-access-key-env",
            "SM12_SK",
        ];
        if encrypt {
            args.extend(["--encrypt", "on", "--password-env", "SM12_PW"]);
        }
        args.push("--json");
        let output = confirm::write(|| {
            device
                .command(&args)
                .env("SM12_AK", access_key)
                .env("SM12_SK", SECRET)
                .env("SM12_PW", PASSWORD)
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

    fn add_skill(&self, name: &str) {
        let source = self.iso.join("inbox").join(name);
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: 合成技能\nversion: \"1.0.0\"\n---\n\nbody-{name}\n"),
        )
        .unwrap();
        let args = ["library-add", &source.to_string_lossy(), "--json"];
        let output = confirm::write(|| self.command(&args).entry_output()).unwrap();
        json(&output, "library-add");
    }

    fn start_sync(&self) -> Child {
        self.command(&["library-sync", "--json"]).spawn().unwrap()
    }

    fn sync(&self) -> Value {
        let output = self.start_sync().wait_with_output().unwrap();
        json(&output, "library-sync")
    }

    fn skills(&self) -> Vec<String> {
        let output = self
            .command(&["library-list", "--json"])
            .entry_output()
            .unwrap();
        let list = json(&output, "library-list");
        let mut names: Vec<String> = list["skills"]
            .as_array()
            .expect("skills 应为数组")
            .iter()
            .map(|skill| skill["name"].as_str().unwrap().to_string())
            .collect();
        names.sort();
        names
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

fn is(request: &RecordedRequest, access_key: &str, op: &str, key: &str) -> bool {
    request.access_key.as_deref() == Some(access_key)
        && request.op == op
        && request.key.as_deref().unwrap_or_default().starts_with(key)
}

fn seen(requests: &[RecordedRequest], access_key: &str, op: &str, key: &str) -> bool {
    requests
        .iter()
        .any(|request| is(request, access_key, op, key))
}

fn start(root: &Path) -> LocalS3 {
    LocalS3::start(
        &root.join("s3"),
        &[BUCKET],
        &[(KEY_A, SECRET), (KEY_B, SECRET), (KEY_C, SECRET)],
        Policy::default(),
    )
}

/// 双方都读到「没有 format.json」之后才继续。
fn both_read_before_anyone_writes(s3: &LocalS3) {
    s3.hold(
        |request| request.op == "GetObject" && request.key.as_deref() == Some(FORMAT_KEY),
        |requests| {
            seen(requests, KEY_A, "GetObject", FORMAT_KEY)
                && seen(requests, KEY_B, "GetObject", FORMAT_KEY)
        },
        ORDERED,
    );
}

/// A 等 B 也走到写入这一步；B 的写入再等 A 写完并开始上传修订。
fn b_writes_after_a(s3: &LocalS3) {
    s3.hold(
        |request| is(request, KEY_A, "PutObject", FORMAT_KEY),
        |requests| seen(requests, KEY_B, "PutObject", FORMAT_KEY),
        ORDERED,
    );
    s3.hold(
        |request| is(request, KEY_B, "PutObject", FORMAT_KEY),
        |requests| seen(requests, KEY_A, "PutObject", REVISIONS),
        ORDERED,
    );
}

fn objects(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| (entry.path().to_path_buf(), fs::read(entry.path()).unwrap()))
        .collect()
}

/// 并发首轮之后各再同步一次；双方与新加入的第三台都要读到两台设备的技能。
fn assert_converged(root: &Path, s3: &LocalS3, a: &Device, b: &Device) {
    let format_path = s3.bucket_dir(BUCKET).join(FORMAT_KEY);
    let format = fs::read(&format_path).unwrap();
    for device in [a, b, a] {
        device.sync();
    }
    let c = Device::new(root, "c", s3, KEY_C, true);
    c.sync();
    for (name, device) in [("A", a), ("B", b), ("C", &c)] {
        assert_eq!(
            device.skills(),
            ["from-a", "from-b"],
            "设备 {name} 应读到全部技能"
        );
    }
    assert_eq!(
        fs::read(&format_path).unwrap(),
        format,
        "format.json 确定后不得再变"
    );
    // 对象名由密钥派生：用被盖掉的盐加密过的修订会变成谁也解不开的残留。
    let revisions = objects(&s3.bucket_dir(BUCKET).join(REVISIONS));
    assert_eq!(
        revisions.len(),
        2,
        "两个修订应恰好两个远端对象，不得残留解不开的对象：{:?}",
        revisions.keys()
    );
}

fn race(root: &Path, s3: &LocalS3) -> (Device, Device, [Output; 2]) {
    let a = Device::new(root, "a", s3, KEY_A, true);
    let b = Device::new(root, "b", s3, KEY_B, true);
    a.add_skill("from-a");
    b.add_skill("from-b");
    let (first, second) = (a.start_sync(), b.start_sync());
    let outputs = [
        first.wait_with_output().unwrap(),
        second.wait_with_output().unwrap(),
    ];
    s3.clear_holds();
    (a, b, outputs)
}

#[test]
fn simultaneous_first_encrypted_sync_converges() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    both_read_before_anyone_writes(&s3);
    b_writes_after_a(&s3);
    let (a, b, outputs) = race(temp.path(), &s3);
    for output in &outputs {
        json(output, "并发首次同步");
    }
    assert_converged(temp.path(), &s3, &a, &b);
}

/// 不能保证只有一方写成时必须拒绝新建：说清原因、远端零残留，也不改成未加密。
fn assert_refused_without_residue(s3: &LocalS3, output: &Output) {
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "应拒绝新建");
    for expected in ["If-None-Match", "未创建", "未上传", "不会改为未加密"] {
        assert!(stderr.contains(expected), "提示应包含 {expected}：{stderr}");
    }
    let left = objects(&s3.bucket_dir(BUCKET));
    assert!(left.is_empty(), "远端不得留下任何对象：{:?}", left.keys());
}

/// 网关忽略条件写入，且 B 的写入在 A 定论并开始上传之后才到（超过任何固定等待时间）：
/// 谁先写都可能被盖掉，双方都不得新建；换成支持条件写入的网关后照常收敛。
#[test]
fn late_writer_cannot_split_devices_when_gateway_ignores_conditions() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    s3.set_conditions(Conditions::Ignore);
    both_read_before_anyone_writes(&s3);
    b_writes_after_a(&s3);
    let (a, b, outputs) = race(temp.path(), &s3);
    for output in &outputs {
        assert_refused_without_residue(&s3, output);
    }
    assert!(
        !s3.requests().iter().any(|request| request.op == "PutObject"
            && !request.key.as_deref().unwrap_or("").contains("/.probe/")),
        "拒绝前不得写过正式对象"
    );
    for (device, skill) in [(&a, "from-a"), (&b, "from-b")] {
        assert_eq!(device.skills(), [skill], "本机内容不受影响");
        let output = device
            .command(&["library-sync-status", "--json"])
            .entry_output()
            .unwrap();
        let status = json(&output, "library-sync-status");
        assert_eq!(status["encrypt"], true, "加密设置不得被关闭：{status}");
        assert!(
            status["lastError"]
                .as_str()
                .unwrap_or("")
                .contains("If-None-Match"),
            "状态里应保留原因：{status}"
        );
    }

    s3.set_conditions(Conditions::Honour);
    a.sync();
    b.sync();
    assert_converged(temp.path(), &s3, &a, &b);
}

/// 未加密的新建同样要拒绝：它可能盖掉另一台设备同时创建的加密目录。
#[test]
fn gateway_rejecting_conditions_refuses_encrypted_and_plain_creation() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    for (mode, name) in [
        (Conditions::Reject, "reject"),
        (Conditions::Ignore, "ignore"),
    ] {
        s3.set_conditions(mode);
        for encrypt in [true, false] {
            let device = Device::new(
                temp.path(),
                &format!("{name}-{encrypt}"),
                &s3,
                KEY_A,
                encrypt,
            );
            device.add_skill("from-a");
            let output = device.start_sync().wait_with_output().unwrap();
            assert_refused_without_residue(&s3, &output);
        }
    }
}

/// 已有加密目录不需要新建：网关不支持条件写入也照常读写，原对象逐字节不变。
#[test]
fn existing_encrypted_library_stays_usable_without_conditional_writes() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    let a = Device::new(temp.path(), "a", &s3, KEY_A, true);
    a.add_skill("from-a");
    a.sync();
    let format_path = s3.bucket_dir(BUCKET).join(FORMAT_KEY);
    let format = fs::read(&format_path).unwrap();
    let revisions = objects(&s3.bucket_dir(BUCKET).join(REVISIONS));

    for (mode, name, key) in [
        (Conditions::Ignore, "b", KEY_B),
        (Conditions::Reject, "c", KEY_C),
    ] {
        s3.set_conditions(mode);
        let device = Device::new(temp.path(), name, &s3, key, true);
        device.add_skill(&format!("from-{name}"));
        device.sync();
        a.sync();
        assert!(device.skills().contains(&"from-a".to_string()));
        assert!(a.skills().contains(&format!("from-{name}")));
    }
    assert_eq!(fs::read(&format_path).unwrap(), format);
    let after = objects(&s3.bucket_dir(BUCKET).join(REVISIONS));
    for (path, bytes) in &revisions {
        assert_eq!(after.get(path), Some(bytes), "{} 被改动", path.display());
    }
}

/// B 读到「没有 format.json」后 A 已经写完：B 应采用 A 的结果，而不是报目录损坏。
#[test]
fn format_created_between_read_and_list_is_adopted() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    both_read_before_anyone_writes(&s3);
    s3.hold(
        |request| is(request, KEY_B, "ListObjectsV2", ""),
        |requests| seen(requests, KEY_A, "PutObject", REVISIONS),
        ORDERED,
    );
    let (a, b, outputs) = race(temp.path(), &s3);
    for output in &outputs {
        json(output, "并发首次同步");
    }
    assert_converged(temp.path(), &s3, &a, &b);
}

/// 一台开加密、一台没开：没开的一方必须停下，不得把目录改成未加密或上传明文。
#[test]
fn plaintext_device_never_downgrades_an_encrypted_first_init() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    both_read_before_anyone_writes(&s3);
    b_writes_after_a(&s3);
    let a = Device::new(temp.path(), "a", &s3, KEY_A, true);
    let b = Device::new(temp.path(), "b", &s3, KEY_B, false);
    a.add_skill("from-a");
    b.add_skill("from-b");
    let (first, second) = (a.start_sync(), b.start_sync());
    json(&first.wait_with_output().unwrap(), "加密设备首次同步");
    let plain = second.wait_with_output().unwrap();
    s3.clear_holds();

    let format: Value =
        serde_json::from_slice(&fs::read(s3.bucket_dir(BUCKET).join(FORMAT_KEY)).unwrap()).unwrap();
    assert_eq!(
        format["encryption"]["cipher"], "chacha20poly1305",
        "{format}"
    );
    assert!(!plain.status.success(), "未加密的设备应停止同步");
    assert!(
        String::from_utf8_lossy(&plain.stderr).contains("已加密"),
        "{}",
        String::from_utf8_lossy(&plain.stderr)
    );
    let uploaded = s3
        .requests()
        .iter()
        .filter(|request| request.access_key.as_deref() == Some(KEY_B) && request.op == "PutObject")
        .filter(|request| {
            // 空的能力探测对象不含任何内容。
            let key = request.key.as_deref().unwrap_or_default();
            key != FORMAT_KEY && !key.contains("/.probe/")
        })
        .count();
    assert_eq!(uploaded, 0, "未加密的设备不得上传任何内容");
    a.sync();
}

/// 已有数据的桶：两台新设备同时加入，原有对象逐字节不变且都能读到。
#[test]
fn existing_encrypted_library_stays_byte_identical_and_readable() {
    let temp = tempfile::tempdir().unwrap();
    let s3 = start(temp.path());
    let owner = Device::new(temp.path(), "owner", &s3, KEY_C, true);
    owner.add_skill("old-skill");
    owner.sync();
    let before = objects(&s3.bucket_dir(BUCKET));
    assert!(!before.is_empty());

    let a = Device::new(temp.path(), "a", &s3, KEY_A, true);
    let b = Device::new(temp.path(), "b", &s3, KEY_B, true);
    let (first, second) = (a.start_sync(), b.start_sync());
    json(&first.wait_with_output().unwrap(), "A 加入");
    json(&second.wait_with_output().unwrap(), "B 加入");
    let after = objects(&s3.bucket_dir(BUCKET));
    for (path, bytes) in &before {
        assert_eq!(after.get(path), Some(bytes), "{} 被改动", path.display());
    }
    assert_eq!(a.skills(), ["old-skill"]);
    assert_eq!(b.skills(), ["old-skill"]);
}
