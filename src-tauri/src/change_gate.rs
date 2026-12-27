//! 统一维护操作的闸门（工单 28）：CLI、stdio MCP 与桌面批准共用同一套校验与执行。
//!
//! 每个写操作实现 [`ChangeOp`]。CLI 与 MCP 第一次调用只生成预览：普通变更发一次性确认码，
//! 涉及可执行文件、MCP 启动命令或权限的变更只登记待批准申请，必须由本人在桌面工作台批准。
//!
//! - 预览默认是「影子执行」：在资源库元数据的临时副本上跑同一个核心函数，拒绝原因与结果自然一致。
//! - 确认码只存哈希；它绑定入口、操作、参数和预览内容，任一不符都不执行。
//! - 校验、作废与执行在同一把跨进程锁内完成，并发回传同一确认码只有一次能执行。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::LegacyLocations,
    service::AppService,
    sync::secrets::{OverlaySecretStore, SecretStore},
};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use hmac::{Hmac, Mac};
use rand::Rng;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

/// 登记目录：确认码（只有哈希）、待批准申请、锁和影子副本。不备份、不同步。
pub(crate) const DIR: &str = "change-gate";
pub(crate) const CODE_MINUTES: i64 = 10;
/// 已用、作废或过期的确认码保留一段时间，才能说清拒绝原因。
const CODE_KEEP_HOURS: i64 = 24;
const REQUEST_KEEP_DAYS: i64 = 30;
const LOCK_WAIT_SECONDS: u64 = 60;
const SYNC_WAIT_LOCK: &str = "sync-wait.lock";

/// 变更从哪里发起。确认码只能回传到发起它的入口。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Entry {
    Cli,
    /// stdio MCP；带本次会话的随机标识，另一个会话不能使用这里的确认码。
    Mcp(String),
}

impl Entry {
    fn kind(&self) -> &'static str {
        match self {
            Self::Cli => "cli",
            Self::Mcp(_) => "mcp",
        }
    }

    fn stored(&self) -> String {
        match self {
            Self::Cli => "cli".to_string(),
            Self::Mcp(session) => format!("mcp:{session}"),
        }
    }

    fn refuse(&self, stored: &str) -> Option<String> {
        if stored == self.stored() {
            return None;
        }
        let owner = if stored == "cli" { "CLI" } else { "MCP" };
        Some(if stored.split(':').next() == Some(self.kind()) {
            format!("这个确认码属于另一个 {owner} 会话，不能在这里使用，未做任何改动；请重新预览")
        } else {
            format!("这个确认码由 {owner} 发起，只能在 {owner} 回传，未做任何改动")
        })
    }
}

/// 执行环境：影子执行时位置指向副本，且没有现成的服务实例。
pub struct Ctx<'a> {
    pub loc: &'a LegacyLocations,
    pub service: Option<&'a AppService>,
}

impl<'a> Ctx<'a> {
    pub fn new(loc: &'a LegacyLocations, service: Option<&'a AppService>) -> Self {
        Self { loc, service }
    }

    pub fn with_service<T>(&self, run: impl FnOnce(&AppService) -> AppResult<T>) -> AppResult<T> {
        match self.service {
            Some(service) => run(service),
            None => run(&AppService::with_data_dir(self.loc.data_dir.clone())?),
        }
    }
}

/// 一次写操作。`apply` 是三个入口共用的核心执行；`plan` 不产生副作用，且给出同样的拒绝原因。
pub(crate) trait ChangeOp: Serialize + DeserializeOwned {
    const NAME: &'static str;
    type Out: Serialize;

    /// 给用户看的一句话说明，不含机密。
    fn title(&self) -> String;

    /// `token` 是预览给出的编号；影子预览的操作为空。
    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out>;

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        shadow_plan(self, ctx)
    }

    /// 影子副本除资源库元数据外还需要的数据目录子路径。
    fn shadow_extra(&self) -> Vec<String> {
        Vec::new()
    }

    /// 执行成功并放开锁之后的收尾（例如需要联网的自动分类）。
    fn finish(&self, _ctx: &Ctx, _out: &mut Self::Out) -> AppResult<()> {
        Ok(())
    }
}

pub(crate) struct Plan<O> {
    /// 展示给用户的预览。
    pub preview: Value,
    /// 预览就是原有的预览 JSON：字段留在顶层，只追加确认信息。
    pub at_root: bool,
    /// 与确认码绑定的内容；任何影响结果的变化都要体现在这里。
    pub binding: Value,
    pub token: String,
    /// 必须由本人在桌面批准的原因；空表示普通变更。
    pub approval: Vec<String>,
    /// 操作不会改变任何东西：直接给出结果，不需要确认。
    pub unchanged: Option<O>,
    /// 还不能执行（例如冲突未选择）：只给预览，不发确认码。
    pub blocked: Option<String>,
    /// 只是查看预览：需要批准的变更先不登记申请。
    pub looking: bool,
    /// 导入内容的权限声明与文件对照；只随待批准申请保存，给本人看，不进预览输出。
    pub contents: Vec<Value>,
    /// 本次允许新写入资源库的修订；不在其中的内容一律拒绝。
    new_revisions: Option<BTreeSet<String>>,
}

impl<O> Plan<O> {
    /// 已有预览的操作：预览编号加勾选结果就是绑定内容。
    pub fn from_preview(preview: Value, token: String, binding: Value) -> Self {
        Self {
            preview,
            at_root: true,
            binding: json!({"token": token, "detail": binding}),
            token,
            approval: Vec::new(),
            unchanged: None,
            blocked: None,
            looking: false,
            contents: Vec::new(),
            new_revisions: None,
        }
    }

    pub fn nested(mut self) -> Self {
        self.at_root = false;
        self
    }

    pub fn needs_approval(mut self, reasons: Vec<String>) -> Self {
        self.approval = reasons;
        self
    }

    pub fn blocked(mut self, reason: Option<String>) -> Self {
        self.blocked = reason;
        self
    }

    pub fn looking(mut self, looking: bool) -> Self {
        self.looking = looking;
        self
    }

    pub fn unchanged(mut self, out: O) -> Self {
        self.unchanged = Some(out);
        self
    }
}

pub(crate) enum Outcome<O> {
    Done(O),
    /// 未执行：预览，以及确认码或待批准申请。
    Pending(Value),
}

// ── 线程内状态 ────────────────────────────────────────────────────────

thread_local! {
    static SHADOW_SECRETS: RefCell<Option<Arc<OverlaySecretStore>>> = const { RefCell::new(None) };
    static NEW_REVISIONS: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
    static HOLDING_LOCK: Cell<bool> = const { Cell::new(false) };
}

/// 是否正在影子副本上执行：此时不得联网、不注入失败点。
pub(crate) fn in_shadow() -> bool {
    SHADOW_SECRETS.with(|cell| cell.borrow().is_some())
}

pub(crate) fn shadow_secret_store() -> Option<Arc<dyn SecretStore>> {
    SHADOW_SECRETS.with(|cell| {
        cell.borrow()
            .clone()
            .map(|store| store as Arc<dyn SecretStore>)
    })
}

/// 新修订写入资源库前调用：执行期间来源被换成预览之外的内容时拒绝。
pub(crate) fn check_new_revision(revision: &str) -> AppResult<()> {
    let allowed = NEW_REVISIONS.with(|cell| {
        cell.borrow()
            .as_ref()
            .is_none_or(|allowed| allowed.contains(revision))
    });
    if allowed {
        Ok(())
    } else {
        Err(AppError::Message(
            "来源内容在预览之后发生了变化，未入库；请重新预览".to_string(),
        ))
    }
}

/// 离开作用域时还原线程内状态。
struct Restore<F: FnMut()>(F);

impl<F: FnMut()> Drop for Restore<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

// ── 跨进程锁 ──────────────────────────────────────────────────────────

fn root(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join(DIR)
}

pub(crate) struct GateLock {
    file: Option<fs::File>,
}

impl Drop for GateLock {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            HOLDING_LOCK.with(|cell| cell.set(false));
        }
    }
}

fn open_lock(loc: &LegacyLocations, name: &str) -> AppResult<fs::File> {
    fs::create_dir_all(root(loc))?;
    Ok(fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root(loc).join(name))?)
}

/// 所有维护写入共用的跨进程锁；同一线程重入时直接放行。进程退出由系统释放。
fn lock(loc: &LegacyLocations) -> AppResult<GateLock> {
    acquire(loc, "未做任何改动", || Ok(false))
}

/// 同步写回资源库前取得维护锁；调用方必须持有同步锁，占着维护锁时不得联网。
///
/// 删除、恢复等操作的取锁顺序相反：先占维护锁，再等同步结束。它们等待期间不读写资源库，
/// 同步不结束也不会继续，所以遇到这种占用时直接写回；否则两边会互相等死。
pub(crate) fn lock_for_sync(loc: &LegacyLocations) -> AppResult<GateLock> {
    acquire(loc, "本次同步没有完成", || waiting_for_sync(loc))
}

fn acquire(
    loc: &LegacyLocations,
    timed_out: &str,
    lent: impl Fn() -> AppResult<bool>,
) -> AppResult<GateLock> {
    if HOLDING_LOCK.with(Cell::get) {
        return Ok(GateLock { file: None });
    }
    let file = open_lock(loc, "gate.lock")?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(LOCK_WAIT_SECONDS);
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if lent()? => break,
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(fs::TryLockError::WouldBlock) => {
                return Err(AppError::Message(format!(
                    "另一处正在执行维护操作，等待超时，{timed_out}；请稍后重试"
                )))
            }
            Err(fs::TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    HOLDING_LOCK.with(|cell| cell.set(true));
    Ok(GateLock { file: Some(file) })
}

/// 占着维护锁等同步结束期间持有的标记，见 [`lock_for_sync`]；没占维护锁时不需要。
pub(crate) fn mark_waiting_for_sync(loc: &LegacyLocations) -> AppResult<Option<fs::File>> {
    if !HOLDING_LOCK.with(Cell::get) {
        return Ok(None);
    }
    let file = open_lock(loc, SYNC_WAIT_LOCK)?;
    file.lock()?;
    Ok(Some(file))
}

fn waiting_for_sync(loc: &LegacyLocations) -> AppResult<bool> {
    let file = open_lock(loc, SYNC_WAIT_LOCK)?;
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(fs::TryLockError::WouldBlock) => Ok(true),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// 桌面本人操作：不需要确认码，但与 CLI、MCP 的写入互斥。
pub fn exclusive<T>(loc: &LegacyLocations, run: impl FnOnce() -> AppResult<T>) -> AppResult<T> {
    let _lock = lock(loc)?;
    run()
}

// ── 影子执行 ──────────────────────────────────────────────────────────

struct Shadow {
    dir: PathBuf,
    loc: LegacyLocations,
    existing_revisions: BTreeSet<String>,
}

impl Drop for Shadow {
    fn drop(&mut self) {
        let _ = crate::revision_guard::remove_tree(&self.dir);
        // 被拒绝的操作不留下空目录；里面还有登记内容时这一步自然失败。
        if let Some(parent) = self.dir.parent() {
            let _ = fs::remove_dir(parent);
        }
    }
}

/// 复制元数据目录；其中的链接不复制，影子执行就不会经它写到副本之外。
fn copy_tree(from: &Path, to: &Path, skip: Option<&str>) -> AppResult<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip.is_some_and(|skip| name.to_string_lossy() == skip) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name), None)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), to.join(&name))?;
        }
    }
    Ok(())
}

/// 复制一个草稿。正文与建草稿、入库走同一个复制函数：链接要么原样保留，要么明确报错，
/// 不能悄悄丢掉，否则影子里重算的指纹会与验证时不同。
fn copy_draft(from: &Path, to: &Path) -> AppResult<()> {
    copy_tree(from, to, Some("content"))?;
    let content = from.join("content");
    if fs::symlink_metadata(&content).is_ok_and(|meta| meta.is_dir()) {
        crate::library::copy_content_tree(&content, &to.join("content"))?;
    }
    Ok(())
}

/// 影子里的修订只是指向真实修订的链接；做不到时退回复制。
fn link_revision(from: &Path, to: &Path) -> AppResult<()> {
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(from, to);
    #[cfg(not(unix))]
    let linked = crate::hash::create_dir_junction(from, to);
    linked.or_else(|_| copy_tree(from, to, None))
}

impl Shadow {
    fn create(real: &LegacyLocations, extra: &[String]) -> AppResult<Self> {
        remove_stale_shadows(real);
        let id = uuid::Uuid::new_v4().simple().to_string();
        let dir = root(real).join(format!("shadow-{}", &id[..12]));
        fs::create_dir_all(&dir)?;
        let mut shadow = Self {
            loc: LegacyLocations {
                data_dir: dir.clone(),
                hub_dir: real.hub_dir.clone(),
            },
            dir,
            existing_revisions: BTreeSet::new(),
        };
        for entry in fs::read_dir(&real.data_dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().to_string();
            if entry.file_type()?.is_file() && name.ends_with(".json") {
                fs::copy(entry.path(), shadow.dir.join(&name))?;
            }
        }
        let library = real.data_dir.join("library");
        if library.is_dir() {
            copy_tree(&library, &shadow.dir.join("library"), Some("revisions"))?;
        }
        let revisions = library.join("revisions");
        if revisions.is_dir() {
            let target = shadow.dir.join("library").join("revisions");
            fs::create_dir_all(&target)?;
            for entry in fs::read_dir(&revisions)? {
                let entry = entry?;
                let name = entry.file_name().to_string_lossy().to_string();
                link_revision(&entry.path(), &target.join(&name))?;
                shadow.existing_revisions.insert(name);
            }
        }
        for relative in extra {
            let from = real.data_dir.join(relative);
            let to = shadow.dir.join(relative);
            // 目前只有草稿是目录，其余都是单个文件。
            if from.is_dir() {
                copy_draft(&from, &to)?;
            } else if from.is_file() {
                fs::create_dir_all(to.parent().unwrap_or(&shadow.dir))?;
                fs::copy(&from, &to)?;
            }
        }
        Ok(shadow)
    }

    fn files(&self, extra: &[String]) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            // 待补传队列只是派生记录，不算变更内容。
            if name.ends_with(".json") && name != "library-sync-queue.json" {
                if let Ok(bytes) = fs::read(entry.path()) {
                    out.insert(name, bytes);
                }
            }
        }
        collect_files(&self.dir, "library", &mut out);
        for relative in extra {
            collect_files(&self.dir, relative, &mut out);
            if let Ok(bytes) = fs::read(self.dir.join(relative)) {
                out.insert(relative.clone(), bytes);
            }
        }
        out
    }

    fn new_revisions(&self) -> BTreeSet<String> {
        fs::read_dir(self.dir.join("library").join("revisions"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.len() == 64 && !self.existing_revisions.contains(name))
            .collect()
    }

    /// 错误与结果里不出现影子路径。
    fn redact(&self, text: &str, real: &LegacyLocations) -> String {
        let shadow = self.dir.to_string_lossy().to_string();
        let real = real.data_dir.to_string_lossy().to_string();
        let mut text = text.replace(&shadow, &real);
        text = text.replace(&shadow.replace('\\', "/"), &real.replace('\\', "/"));
        if let Ok(canonical) = fs::canonicalize(&self.dir) {
            text = text.replace(&canonical.to_string_lossy().to_string(), &real);
        }
        text
    }

    fn redact_value(&self, value: &mut Value, real: &LegacyLocations) {
        match value {
            Value::String(text) => *text = self.redact(text, real),
            Value::Array(items) => items
                .iter_mut()
                .for_each(|item| self.redact_value(item, real)),
            Value::Object(map) => map
                .values_mut()
                .for_each(|item| self.redact_value(item, real)),
            _ => {}
        }
    }
}

/// 上次异常退出留下的影子；一天以上才清，避免动到别的进程正在用的。
fn remove_stale_shadows(loc: &LegacyLocations) {
    for entry in fs::read_dir(root(loc)).into_iter().flatten().flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|time| time.elapsed().ok())
            .is_some_and(|age| age.as_secs() > 24 * 3600);
        if old && entry.file_name().to_string_lossy().starts_with("shadow-") {
            let _ = crate::revision_guard::remove_tree(&entry.path());
        }
    }
}

fn collect_files(base: &Path, relative: &str, out: &mut BTreeMap<String, Vec<u8>>) {
    for entry in fs::read_dir(base.join(relative))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().to_string();
        let child = format!("{relative}/{name}");
        if child == "library/revisions" {
            continue;
        }
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => collect_files(base, &child, out),
            Ok(kind) if kind.is_file() => {
                if let Ok(bytes) = fs::read(entry.path()) {
                    out.insert(child, bytes);
                }
            }
            _ => {}
        }
    }
}

/// 两次影子执行之间必然不同的部分（时间、随机 id）换成占位；原有内容里出现过的文字保持原样。
fn normalize(value: &Value, before: &str) -> Value {
    static VOLATILE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let volatile = VOLATILE.get_or_init(|| {
        regex::Regex::new(concat!(
            r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})",
            r"|\b\d{8}T\d{6,9}Z\b",
            r"|\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
            r"|\b[0-9a-f]{32}\b",
            r"|\b[0-9a-f]{12}\b",
            r"|\b[0-9a-f]{8}\b",
        ))
        .expect("固定表达式")
    });
    let text = |text: &str| -> String {
        if !text.is_empty() && before.contains(text) {
            return text.to_string();
        }
        volatile.replace_all(text, "<*>").into_owned()
    };
    match value {
        Value::String(item) => Value::String(text(item)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| normalize(item, before)).collect())
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                let mut name = text(key);
                while out.contains_key(&name) {
                    name.push('+');
                }
                out.insert(name, normalize(item, before));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
}

/// 只留下这次变更造成的差异（含变化前的值）。同一份状态文件里与它无关的内容，
/// 例如后台同步的进度或另一个 Skill 的记录，之后变了也不影响预览的结论。
fn difference(old: &Value, new: &Value, known: &str) -> Value {
    match (old, new) {
        (Value::Null, Value::Object(map)) if !map.is_empty() => difference(&json!({}), new, known),
        (Value::Null, Value::Array(items)) if !items.is_empty() => {
            difference(&json!([]), new, known)
        }
        (Value::Object(old), Value::Object(new)) => {
            let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
            // 新键名可能含随机编号，归一后会重名，所以列成清单而不是对象。
            keys.into_iter()
                .filter(|key| old.get(*key) != new.get(*key))
                .map(|key| {
                    let side = |map: &serde_json::Map<String, Value>| {
                        map.get(key).cloned().unwrap_or(Value::Null)
                    };
                    json!([
                        normalize(&json!(key), known),
                        difference(&side(old), &side(new), known),
                    ])
                })
                .collect()
        }
        (Value::Array(old), Value::Array(new)) => {
            // 按内容配对：剩下的就是被移走、改掉或新加的元素。
            let mut added: Vec<&Value> = new.iter().collect();
            let removed: Vec<&Value> = old
                .iter()
                .filter(|item| match added.iter().position(|other| other == item) {
                    Some(index) => {
                        added.remove(index);
                        false
                    }
                    None => true,
                })
                .collect();
            if removed.is_empty() && added.is_empty() {
                return json!({"before": old, "after": new});
            }
            let added: Vec<Value> = added.iter().map(|item| normalize(item, known)).collect();
            json!({"removed": removed, "added": added})
        }
        _ => json!({"before": old, "after": normalize(new, known)}),
    }
}

fn sha(bytes: &[u8]) -> String {
    crate::legacy_migration::sha256_bytes(bytes)
}

pub(crate) fn shadow_plan<T: ChangeOp>(op: &T, ctx: &Ctx) -> AppResult<Plan<T::Out>> {
    let extra = op.shadow_extra();
    let shadow = Shadow::create(ctx.loc, &extra)?;
    let before = shadow.files(&extra);
    let overlay = Arc::new(OverlaySecretStore::new(
        crate::sync::secrets::default_secret_store(),
    ));
    let result = {
        SHADOW_SECRETS.with(|cell| *cell.borrow_mut() = Some(overlay.clone()));
        let _restore = Restore(|| SHADOW_SECRETS.with(|cell| *cell.borrow_mut() = None));
        op.apply(&Ctx::new(&shadow.loc, None), "")
    };
    let out =
        result.map_err(|error| AppError::Message(shadow.redact(&error.to_string(), ctx.loc)))?;
    let after = shadow.files(&extra);
    let new_revisions = shadow.new_revisions();
    let secrets = overlay.changes();

    let mut changes = Vec::new();
    let mut bound = Vec::new();
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for name in names {
        let (old, new) = (before.get(name), after.get(name));
        if old == new {
            continue;
        }
        let change = match (old, new) {
            (None, _) => "added",
            (_, None) => "removed",
            _ => "modified",
        };
        changes.push(json!({"path": name, "change": change}));
        let known = old
            .map(|bytes| String::from_utf8_lossy(bytes).to_string())
            .unwrap_or_default();
        let parse = |bytes: Option<&Vec<u8>>| match bytes {
            Some(bytes) => serde_json::from_slice(bytes).unwrap_or_else(|_| json!(sha(bytes))),
            None => Value::Null,
        };
        let (mut old, new) = (parse(old), parse(new));
        if old.is_null() && new["formatVersion"].is_number() {
            // 状态文件第一次创建与后来追加，对这次变更来说是同一件事。
            old = json!({"formatVersion": new["formatVersion"]});
        }
        bound.push(json!({
            "path": normalize(&json!(name), ""),
            "effect": difference(&old, &new, &known),
        }));
    }
    for name in &new_revisions {
        changes.push(json!({"path": format!("library/revisions/{name}"), "change": "added"}));
    }
    for (key, value) in &secrets {
        changes.push(json!({
            "path": format!("机密存储：{key}"),
            "change": if value.is_some() { "modified" } else { "removed" },
        }));
        bound.push(json!({
            "secret": key,
            "value": value.as_ref().map(|value| sha(value.as_bytes())),
        }));
    }
    bound.push(json!({"newRevisions": new_revisions}));

    let approval = shadow_risks(&shadow, ctx.loc, &before, &after, &new_revisions)?;
    let contents = if approval.is_empty() {
        Vec::new()
    } else {
        crate::change_details::library_changes(&shadow.loc, ctx.loc, &new_revisions)?
    };
    let mut outcome = serde_json::to_value(&out)?;
    shadow.redact_value(&mut outcome, ctx.loc);
    let mut preview = json!({"outcome": outcome, "changes": changes});
    let servers = mcp_definition_changes(&before, &after);
    if !servers.is_empty() {
        preview["mcpServers"] = json!(servers);
    }
    let unchanged = changes.is_empty().then_some(out);
    Ok(Plan {
        binding: json!({"outcome": normalize(&outcome, ""), "changes": bound}),
        preview,
        at_root: false,
        token: String::new(),
        approval,
        unchanged,
        blocked: None,
        looking: false,
        contents,
        new_revisions: Some(
            new_revisions
                .iter()
                .map(|hex| format!("sha256:{hex}"))
                .collect(),
        ),
    })
}

// ── 需要本人批准的判定 ────────────────────────────────────────────────

fn shadow_risks(
    shadow: &Shadow,
    real: &LegacyLocations,
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
    new_revisions: &BTreeSet<String>,
) -> AppResult<Vec<String>> {
    let mut reasons = mcp_definition_risks(before, after);
    if new_revisions.is_empty() {
        return Ok(reasons);
    }
    let index = crate::library_revisions::read_index(&shadow.loc)?;
    for hex in new_revisions {
        let revision = format!("sha256:{hex}");
        // 同一个 Skill 已有修订里出现过的可执行文件和权限声明不算变化。
        let mut baselines = Vec::new();
        let mut owner = None;
        for skill in &index.skills {
            let all: Vec<&String> = skill
                .variants
                .iter()
                .flat_map(|variant| &variant.versions)
                .flat_map(|version| &version.revisions)
                .map(|entry| &entry.revision)
                .collect();
            if all.contains(&&revision) {
                owner = Some(skill.name.clone());
                baselines.extend(
                    all.into_iter()
                        .filter(|entry| {
                            !new_revisions.contains(entry.trim_start_matches("sha256:"))
                        })
                        .map(|entry| crate::library_install::revision_content_dir(real, entry)),
                );
            }
        }
        let content = crate::library_install::revision_content_dir(&shadow.loc, &revision);
        let label = format!("Skill「{}」的新修订", owner.unwrap_or_default());
        reasons.extend(content_risks(&label, &baselines, Some(&content), false)?);
    }
    Ok(reasons)
}

/// 本机填写的 MCP 路径：服务名到各字段的真实值。
fn local_paths(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Value> {
    files
        .get("library-mcp-local.json")
        .and_then(|bytes| serde_json::from_slice::<Value>(bytes).ok())
        .and_then(|value| value["servers"].as_object().cloned())
        .unwrap_or_default()
        .into_iter()
        .map(|(name, entry)| (name, entry["localPaths"].clone()))
        .filter(|(_, paths)| paths.as_object().is_some_and(|paths| !paths.is_empty()))
        .collect()
}

/// 资源库里 MCP 服务定义的前后对照，本机路径用真实值；密钥在入库时已换成占位，可以展示。
fn mcp_definition_changes(
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
) -> Vec<Value> {
    let definition = |files: &BTreeMap<String, Vec<u8>>, path: &str| -> Option<Value> {
        let mut value: Value = serde_json::from_slice(files.get(path)?).ok()?;
        if let Some(map) = value.as_object_mut() {
            for key in ["origin", "origins", "addedAt", "formatVersion"] {
                map.remove(key);
            }
        }
        let name = value["name"].as_str().unwrap_or_default().to_string();
        if let Some(values) = local_paths(files).get(&name) {
            crate::mcp_library::show_local_values(&mut value, values);
        }
        Some(value)
    };
    let paths: BTreeSet<&String> = before
        .keys()
        .chain(after.keys())
        .filter(|path| path.starts_with("library/mcp/servers/"))
        .collect();
    paths
        .into_iter()
        .filter_map(|path| {
            let (old, new) = (definition(before, path), definition(after, path));
            if old == new {
                return None;
            }
            let name = new
                .as_ref()
                .or(old.as_ref())
                .and_then(|value| value["name"].as_str())
                .unwrap_or(path)
                .to_string();
            Some(json!({"name": name, "before": old, "after": new}))
        })
        .collect()
}

/// MCP 服务定义与本机启动参数的任何增删改都算启动命令变化；只填密钥不算。
fn mcp_definition_risks(
    before: &BTreeMap<String, Vec<u8>>,
    after: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    let mut names: BTreeSet<String> = mcp_definition_changes(before, after)
        .iter()
        .filter_map(|change| change["name"].as_str().map(ToString::to_string))
        .collect();
    let (old, new) = (local_paths(before), local_paths(after));
    for name in old.keys().chain(new.keys()) {
        if old.get(name) != new.get(name) {
            names.insert(name.clone());
        }
    }
    names
        .into_iter()
        .map(|name| format!("MCP 服务「{name}」的启动命令、参数或连接信息会变化"))
        .collect()
}

/// 比较内容目录：可执行文件与 SKILL.md 权限声明的变化。
/// `old` 可以有多个（任一处已有相同文件就不算新增）；`count_removed` 时移除也算变化。
pub(crate) fn content_risks(
    label: &str,
    old: &[PathBuf],
    new: Option<&Path>,
    count_removed: bool,
) -> AppResult<Vec<String>> {
    use crate::variant_verification::{executable_files, permission_metadata};
    let mut known = BTreeSet::new();
    let mut permissions = Vec::new();
    for dir in old.iter().filter(|dir| dir.is_dir()) {
        known.extend(executable_files(dir)?);
        permissions.push(permission_metadata(dir));
    }
    let current = match new {
        Some(dir) => executable_files(dir)?,
        None => BTreeSet::new(),
    };
    let mut paths: BTreeSet<&str> = current
        .iter()
        .filter(|item| !known.contains(*item))
        .map(|(path, _)| path.as_str())
        .collect();
    if count_removed {
        paths.extend(
            known
                .iter()
                .filter(|item| !current.contains(*item))
                .map(|(path, _)| path.as_str()),
        );
    }
    let mut reasons = Vec::new();
    if !paths.is_empty() {
        let shown: Vec<&str> = paths.iter().take(8).copied().collect();
        let more = if paths.len() > shown.len() {
            format!(" 等 {} 个", paths.len())
        } else {
            String::new()
        };
        reasons.push(format!(
            "{label}涉及可执行文件变化：{}{more}",
            shown.join("、")
        ));
    }
    let wanted = new.map(permission_metadata).unwrap_or(Value::Null);
    let same = permissions.contains(&wanted) || (permissions.is_empty() && wanted.is_null());
    if !same {
        reasons.push(format!("{label}涉及权限声明变化（SKILL.md 元数据）"));
    }
    Ok(reasons)
}

/// 分发类预览里，勾选项写入或移除 Harness 内容带来的风险。
pub(crate) fn distribution_risks(
    loc: &LegacyLocations,
    items: &[Value],
    selected: &BTreeSet<String>,
) -> AppResult<Vec<String>> {
    let mut reasons = Vec::new();
    for item in items {
        if !item["id"].as_str().is_some_and(|id| selected.contains(id)) {
            continue;
        }
        let old: Vec<PathBuf> = item["path"]
            .as_str()
            .map(PathBuf::from)
            .filter(|path| path.is_dir())
            .into_iter()
            .collect();
        let new = if item["action"] == "remove" {
            None
        } else {
            match item["revision"].as_str() {
                Some(revision) => Some(crate::library_install::revision_content_dir(loc, revision)),
                None => continue,
            }
        };
        let label = format!(
            "{} 中的 Skill「{}」",
            item["targetName"]
                .as_str()
                .or(item["target"].as_str())
                .unwrap_or("Harness"),
            item["path"]
                .as_str()
                .and_then(|path| Path::new(path).file_name())
                .map(|name| name.to_string_lossy().to_string())
                .unwrap_or_default()
        );
        reasons.extend(content_risks(&label, &old, new.as_deref(), true)?);
    }
    Ok(reasons)
}

// ── 确认码 ────────────────────────────────────────────────────────────

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeFile {
    format_version: u32,
    codes: Vec<CodeRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodeRecord {
    /// 确认码本身不落盘。
    code_hash: String,
    entry: String,
    operation: String,
    /// 以确认码为密钥的摘要：操作参数与预览内容（可能含机密）都不以明文或可猜的哈希保存。
    request: String,
    content: String,
    expires_at: DateTime<Utc>,
    state: String,
}

fn now() -> DateTime<Utc> {
    crate::library_drafts::draft_now()
}

fn stamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn unhex(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .filter_map(|index| u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok())
        .collect()
}

fn codes_path(loc: &LegacyLocations) -> PathBuf {
    root(loc).join("codes.json")
}

fn read_codes(loc: &LegacyLocations) -> AppResult<CodeFile> {
    match fs::read_to_string(codes_path(loc)) {
        Ok(text) => serde_json::from_str(&text).map_err(|error| {
            AppError::Message(format!(
                "确认码登记无法解析，已停止写入，未做任何改动：{error}（{}）",
                codes_path(loc).display()
            ))
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CodeFile {
            format_version: 1,
            codes: Vec::new(),
        }),
        Err(error) => Err(error.into()),
    }
}

fn write_codes(loc: &LegacyLocations, file: &mut CodeFile) -> AppResult<()> {
    let keep_after = now() - Duration::hours(CODE_KEEP_HOURS);
    file.codes.retain(|record| record.expires_at > keep_after);
    crate::mcp_library::atomic_write_str(&codes_path(loc), &serde_json::to_string_pretty(file)?)
}

fn new_code() -> String {
    // 去掉易混淆字符；12 位约 59 比特。
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut rng = rand::thread_rng();
    let mut code = String::new();
    for index in 0..12 {
        if index > 0 && index % 4 == 0 {
            code.push('-');
        }
        code.push(ALPHABET[rng.gen_range(0..ALPHABET.len())] as char);
    }
    code
}

fn clean_code(code: &str) -> String {
    code.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

fn seal(key: &str, value: &Value) -> AppResult<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC 接受任意长度的密钥");
    mac.update(crate::hash::stable_fingerprint(value)?.as_bytes());
    Ok(hex(&mac.finalize().into_bytes()))
}

fn issue_code<T: ChangeOp>(
    loc: &LegacyLocations,
    entry: &Entry,
    request: &Value,
    content: &Value,
) -> AppResult<(String, DateTime<Utc>)> {
    let code = new_code();
    let key = clean_code(&code);
    let expires_at = now() + Duration::minutes(CODE_MINUTES);
    let mut file = read_codes(loc)?;
    file.codes.push(CodeRecord {
        code_hash: sha(key.as_bytes()),
        entry: entry.stored(),
        operation: T::NAME.to_string(),
        request: seal(&key, request)?,
        content: seal(&key, content)?,
        expires_at,
        state: "issued".to_string(),
    });
    write_codes(loc, &mut file)?;
    Ok((code, expires_at))
}

fn refuse<T>(message: &str) -> AppResult<T> {
    Err(AppError::Message(message.to_string()))
}

/// 核对确认码并在执行前作废它；调用方必须持有锁。
fn redeem<T: ChangeOp>(
    ctx: &Ctx,
    entry: &Entry,
    op: &T,
    request: &Value,
    code: &str,
) -> AppResult<Plan<T::Out>> {
    let key = clean_code(code);
    let mut file = read_codes(ctx.loc)?;
    let hash = sha(key.as_bytes());
    let Some(position) = file.codes.iter().position(|item| item.code_hash == hash) else {
        return refuse("确认码无效，未做任何改动；请重新预览获取新的确认码");
    };
    let record = &file.codes[position];
    if let Some(reason) = entry.refuse(&record.entry) {
        return Err(AppError::Message(reason));
    }
    match record.state.as_str() {
        "issued" => {}
        "used" => return refuse("确认码已使用过，不能重复使用，未做任何改动；请重新预览"),
        _ => return refuse("确认码已失效，未做任何改动；请重新预览"),
    }
    if record.expires_at <= now() {
        return refuse("确认码已过期，未做任何改动；请重新预览");
    }
    if record.operation != T::NAME || record.request != seal(&key, request)? {
        return refuse(
            "确认码只对预览时的操作和参数有效，这次的参数不同，未做任何改动；请按新的参数重新预览",
        );
    }
    let expected = record.content.clone();
    let checked = op.plan(ctx).and_then(|plan| {
        let ordinary = plan.approval.is_empty() && plan.blocked.is_none();
        if ordinary && seal(&key, &plan.binding)? == expected {
            Ok(plan)
        } else {
            refuse("预览之后内容或目标发生了变化，确认码已失效，未做任何改动；请重新预览")
        }
    });
    file.codes[position].state = if checked.is_ok() { "used" } else { "void" }.to_string();
    // 先落盘再执行：即使执行中途退出，同一确认码也不能再用。
    write_codes(ctx.loc, &mut file)?;
    checked
}

// ── 提交 ──────────────────────────────────────────────────────────────

fn run<T: ChangeOp>(ctx: &Ctx, op: &T, plan: &Plan<T::Out>) -> AppResult<T::Out> {
    NEW_REVISIONS.with(|cell| *cell.borrow_mut() = plan.new_revisions.clone());
    let _restore = Restore(|| NEW_REVISIONS.with(|cell| *cell.borrow_mut() = None));
    op.apply(ctx, &plan.token)
}

fn view<T: ChangeOp>(op: &T, plan: &Plan<T::Out>, status: &str) -> Value {
    let mut value = if plan.at_root {
        plan.preview.clone()
    } else {
        json!({
            "operation": T::NAME,
            "title": op.title(),
            "executed": false,
            "preview": plan.preview,
        })
    };
    value["status"] = json!(status);
    value
}

/// CLI 与 MCP 的唯一写入通道。没有确认码时只预览；有确认码时核对后执行一次。
pub(crate) fn submit<T: ChangeOp>(
    ctx: &Ctx,
    entry: &Entry,
    op: &T,
    code: Option<&str>,
) -> AppResult<Outcome<T::Out>> {
    let request = serde_json::to_value(op)?;
    if let Some(code) = code {
        let mut out = {
            let _lock = lock(ctx.loc)?;
            let plan = redeem(ctx, entry, op, &request, code)?;
            run(ctx, op, &plan)?
        };
        op.finish(ctx, &mut out)?;
        return Ok(Outcome::Done(out));
    }

    let plan = op.plan(ctx)?;
    if let Some(reason) = &plan.blocked {
        let mut value = view(op, &plan, "previewOnly");
        value["blocked"] = json!(reason);
        return Ok(Outcome::Pending(value));
    }
    if !plan.approval.is_empty() && plan.looking {
        let mut value = view(op, &plan, "needsApproval");
        value["approval"] = json!({
            "reasons": plan.approval,
            "next": "这个变更必须由本人在桌面工作台批准；带上 --preview-id 再运行一次即可提交申请",
        });
        return Ok(Outcome::Pending(value));
    }
    if !plan.approval.is_empty() {
        let approval = create_request(ctx.loc, entry, op, &request, &plan)?;
        let mut value = view(op, &plan, "pendingApproval");
        value["approval"] = approval;
        return Ok(Outcome::Pending(value));
    }
    let mut value = view(op, &plan, "needsConfirmation");
    if let Some(out) = plan.unchanged {
        return Ok(Outcome::Done(out));
    }
    let (code, expires_at) = {
        let _lock = lock(ctx.loc)?;
        issue_code::<T>(ctx.loc, entry, &request, &plan.binding)?
    };
    let next = match entry {
        Entry::Cli => format!("确认无误后，在原命令末尾加 --confirm-code {code} 再运行一次"),
        Entry::Mcp(_) => {
            "先把预览给用户看；用户明确同意后，用完全相同的参数加上 confirm_code 再调用一次本工具"
                .to_string()
        }
    };
    value["confirmation"] = json!({
        "code": code,
        "expiresAt": stamp(expires_at),
        "next": next,
    });
    Ok(Outcome::Pending(value))
}

// ── 待批准申请 ────────────────────────────────────────────────────────

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredRequest {
    id: String,
    operation: String,
    title: String,
    reasons: Vec<String>,
    entry: String,
    created_at: DateTime<Utc>,
    status: String,
    preview: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    decided_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    /// 参数可能含机密：密钥只在系统机密存储里，决定之后删除。
    #[serde(default)]
    sealed_request: String,
    #[serde(default)]
    binding: String,
}

impl StoredRequest {
    fn view(&self) -> Value {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        if let Some(map) = value.as_object_mut() {
            map.remove("sealedRequest");
            map.remove("binding");
        }
        value["entry"] = json!(self.entry.split(':').next());
        value["summary"] = json!(crate::change_details::summary(
            &self.operation,
            &self.title,
            &self.reasons,
            &self.preview,
        ));
        value
    }
}

fn requests_dir(loc: &LegacyLocations) -> PathBuf {
    root(loc).join("requests")
}

fn request_key(id: &str) -> String {
    format!("change-gate:{id}")
}

fn read_request(loc: &LegacyLocations, id: &str) -> AppResult<StoredRequest> {
    let missing = || AppError::Message(format!("没有这个待批准申请：{id}"));
    if id.len() != 12 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(missing());
    }
    let text = match fs::read_to_string(requests_dir(loc).join(format!("{id}.json"))) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
        Err(error) => return Err(error.into()),
    };
    serde_json::from_str(&text)
        .map_err(|error| AppError::Message(format!("待批准申请 {id} 无法解析：{error}")))
}

fn write_request(loc: &LegacyLocations, request: &StoredRequest) -> AppResult<()> {
    crate::mcp_library::atomic_write_str(
        &requests_dir(loc).join(format!("{}.json", request.id)),
        &serde_json::to_string_pretty(request)?,
    )
}

/// 读不出来的申请不影响其他申请；按时间从新到旧。
fn all_requests(loc: &LegacyLocations) -> Vec<StoredRequest> {
    let mut list: Vec<StoredRequest> = fs::read_dir(requests_dir(loc))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            read_request(loc, name.strip_suffix(".json")?).ok()
        })
        .collect();
    list.sort_by(|a, b| (b.created_at, &b.id).cmp(&(a.created_at, &a.id)));
    list
}

fn prune_requests(loc: &LegacyLocations) {
    let keep_after = now() - Duration::days(REQUEST_KEEP_DAYS);
    for request in all_requests(loc) {
        if request.created_at < keep_after {
            let _ = crate::sync::secrets::default_secret_store().delete(&request_key(&request.id));
            let _ = fs::remove_file(requests_dir(loc).join(format!("{}.json", request.id)));
        }
    }
}

fn cipher(key: &str) -> AppResult<chacha20poly1305::ChaCha20Poly1305> {
    use chacha20poly1305::KeyInit;
    chacha20poly1305::ChaCha20Poly1305::new_from_slice(&unhex(key))
        .map_err(|_| AppError::Message("待批准申请的密钥无效".to_string()))
}

fn seal_request(key: &str, request: &Value) -> AppResult<String> {
    use chacha20poly1305::aead::Aead;
    // 每个申请单独一把随机密钥且只加密一次，固定 nonce 不会重复。
    let bytes = cipher(key)?
        .encrypt(&Default::default(), serde_json::to_vec(request)?.as_slice())
        .map_err(|_| AppError::Message("待批准申请加密失败".to_string()))?;
    Ok(hex(&bytes))
}

fn open_request(key: &str, sealed: &str) -> AppResult<Value> {
    use chacha20poly1305::aead::Aead;
    let plain = cipher(key)?
        .decrypt(&Default::default(), unhex(sealed).as_slice())
        .map_err(|_| AppError::Message("待批准申请已损坏，请重新发起".to_string()))?;
    Ok(serde_json::from_slice(&plain)?)
}

fn request_binding(request: &Value, content: &Value) -> Value {
    json!({"request": request, "content": content})
}

fn create_request<T: ChangeOp>(
    loc: &LegacyLocations,
    entry: &Entry,
    op: &T,
    request: &Value,
    plan: &Plan<T::Out>,
) -> AppResult<Value> {
    let _lock = lock(loc)?;
    prune_requests(loc);
    let secrets = crate::sync::secrets::default_secret_store();
    let bound = request_binding(request, &plan.binding);
    // 完全相同且还没处理的申请不重复登记。
    let existing = all_requests(loc).into_iter().find(|item| {
        item.status == "pending"
            && item.operation == T::NAME
            && secrets
                .get(&request_key(&item.id))
                .ok()
                .flatten()
                .and_then(|key| seal(&key, &bound).ok())
                .is_some_and(|binding| binding == item.binding)
    });
    let stored = match existing {
        Some(stored) => stored,
        None => {
            let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
            let mut preview = plan.preview.clone();
            if !plan.contents.is_empty() {
                preview["contentChanges"] = json!(plan.contents);
            }
            let key = hex(&rand::random::<[u8; 32]>());
            let stored = StoredRequest {
                operation: T::NAME.to_string(),
                title: op.title(),
                reasons: plan.approval.clone(),
                entry: entry.stored(),
                created_at: now(),
                status: "pending".to_string(),
                preview,
                decided_at: None,
                result: None,
                error: None,
                sealed_request: seal_request(&key, request)?,
                binding: seal(&key, &bound)?,
                id,
            };
            secrets.set(&request_key(&stored.id), &key)?;
            if let Err(error) = write_request(loc, &stored) {
                let _ = secrets.delete(&request_key(&stored.id));
                return Err(error);
            }
            stored
        }
    };
    Ok(json!({
        "id": stored.id,
        "reasons": stored.reasons,
        "next": format!(
            "需要本人打开 Skills Manager 桌面工作台，在「待批准」里批准申请 {}；CLI 与 MCP 不能批准",
            stored.id
        ),
    }))
}

/// 只读列出申请；`pending_only` 时只列待批准的。
pub fn list_requests(loc: &LegacyLocations, pending_only: bool) -> AppResult<Value> {
    let requests: Vec<Value> = all_requests(loc)
        .iter()
        .filter(|request| !pending_only || request.status == "pending")
        .map(StoredRequest::view)
        .collect();
    Ok(json!({"requests": requests}))
}

pub fn get_request(loc: &LegacyLocations, id: &str) -> AppResult<Value> {
    Ok(read_request(loc, id)?.view())
}

fn close_request(
    loc: &LegacyLocations,
    mut request: StoredRequest,
    status: &str,
    result: Option<Value>,
    error: Option<String>,
) -> AppResult<StoredRequest> {
    request.status = status.to_string();
    request.decided_at = Some(now());
    request.result = result;
    request.error = error;
    request.sealed_request = String::new();
    request.binding = String::new();
    write_request(loc, &request)?;
    let _ = crate::sync::secrets::default_secret_store().delete(&request_key(&request.id));
    Ok(request)
}

fn pending_request(loc: &LegacyLocations, id: &str) -> AppResult<StoredRequest> {
    let request = read_request(loc, id)?;
    if request.status != "pending" {
        return Err(AppError::Message(format!(
            "申请 {id} 已经处理过（{}），未做任何改动",
            status_text(&request.status)
        )));
    }
    Ok(request)
}

pub fn status_text(status: &str) -> &str {
    match status {
        "pending" => "待批准",
        "approved" => "已批准并执行",
        "rejected" => "已拒绝",
        "invalid" => "已失效",
        "failed" => "已批准但执行失败",
        other => other,
    }
}

/// 桌面本人拒绝申请；不提供给 CLI 与 MCP。
pub fn reject(loc: &LegacyLocations, id: &str) -> AppResult<Value> {
    let _lock = lock(loc)?;
    let request = pending_request(loc, id)?;
    Ok(close_request(loc, request, "rejected", None, None)?.view())
}

/// 桌面本人批准申请：重新计算预览，与申请时一致才执行一次；不提供给 CLI 与 MCP。
pub fn approve(ctx: &Ctx, id: &str) -> AppResult<Value> {
    let guard = lock(ctx.loc)?;
    let request = pending_request(ctx.loc, id)?;
    let key = crate::sync::secrets::default_secret_store()
        .get(&request_key(id))?
        .ok_or_else(|| {
            AppError::Message(format!("申请 {id} 的密钥已不在本机，请拒绝后重新发起"))
        })?;
    let params = open_request(&key, &request.sealed_request)?;
    let job = crate::maintenance::replay(&request.operation, params.clone())?;
    let expected = request.binding.clone();
    let replayed = job(ctx, &|content| {
        Ok(seal(&key, &request_binding(&params, content))? == expected)
    });
    match replayed {
        Replayed::Changed => {
            let reason = "申请之后内容或目标发生了变化，这个申请已失效，未做任何改动；请重新发起";
            close_request(ctx.loc, request, "invalid", None, Some(reason.to_string()))?;
            refuse(reason)
        }
        Replayed::Refused(error) => {
            close_request(ctx.loc, request, "invalid", None, Some(error.to_string()))?;
            Err(error)
        }
        Replayed::Failed(error) => {
            close_request(ctx.loc, request, "failed", None, Some(error.to_string()))?;
            Err(error)
        }
        Replayed::Done(mut result, finish) => {
            let mut closed =
                close_request(ctx.loc, request, "approved", Some(result.clone()), None)?;
            drop(guard);
            if finish(ctx, &mut result)? {
                closed.result = Some(result);
                let _lock = lock(ctx.loc)?;
                write_request(ctx.loc, &closed)?;
            }
            Ok(closed.view())
        }
    }
}

type Finish = Box<dyn FnOnce(&Ctx, &mut Value) -> AppResult<bool>>;

pub(crate) enum Replayed {
    /// 重新计算后参数已不合法。
    Refused(AppError),
    Changed,
    Failed(AppError),
    Done(Value, Finish),
}

pub(crate) type Job = Box<dyn FnOnce(&Ctx, &dyn Fn(&Value) -> AppResult<bool>) -> Replayed>;

/// 把一个已登记的操作还原成可以核对并执行的任务。
pub(crate) fn job<T>(params: Value) -> AppResult<Job>
where
    T: ChangeOp + 'static,
    T::Out: 'static,
{
    let op: T = serde_json::from_value(params)?;
    Ok(Box::new(move |ctx, same| {
        let plan = match op.plan(ctx) {
            Ok(plan) => plan,
            Err(error) => return Replayed::Refused(error),
        };
        match same(&plan.binding) {
            Ok(true) => {}
            Ok(false) => return Replayed::Changed,
            Err(error) => return Replayed::Refused(error),
        }
        let mut out = match run(ctx, &op, &plan) {
            Ok(out) => out,
            Err(error) => return Replayed::Failed(error),
        };
        let value = match serde_json::to_value(&out) {
            Ok(value) => value,
            Err(error) => return Replayed::Failed(error.into()),
        };
        let finish: Finish = Box::new(move |ctx, value| {
            op.finish(ctx, &mut out)?;
            let finished = serde_json::to_value(&out)?;
            let changed = finished != *value;
            *value = finished;
            Ok(changed)
        });
        Replayed::Done(value, finish)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_only_hides_times_and_random_ids_that_are_new() {
        let before = r#"{"at":"2026-01-01T00:00:00Z","id":"0123abcd"}"#;
        let revision = format!("sha256:{}", "a".repeat(64));
        let value = json!({
            "at": "2026-01-01T00:00:00Z",
            "id": "0123abcd",
            "new": "2026-02-02T03:04:05.678Z",
            "trash": "t-89abcdef",
            "revision": revision,
        });
        assert_eq!(
            normalize(&value, before),
            json!({
                "at": "2026-01-01T00:00:00Z",
                "id": "0123abcd",
                "new": "<*>",
                "trash": "t-<*>",
                "revision": revision,
            })
        );
    }

    #[test]
    fn difference_keeps_only_what_the_change_touches() {
        let state = |progress: &str, name: &str, categories: Value| {
            json!({"progress": progress, "skills": [
                {"name": name, "categories": []},
                {"name": "pdf", "categories": categories},
            ]})
        };
        let effect = |progress: &str, name: &str, old: Value| {
            let before = state(progress, name, old);
            let after = state(progress, name, json!(["写作"]));
            difference(&before, &after, &before.to_string())
        };
        let first = effect("a", "notes", json!([]));
        assert_eq!(effect("b", "other", json!([])), first, "无关内容不影响");
        assert_ne!(
            effect("a", "notes", json!(["办公"])),
            first,
            "目标变化要失效"
        );
        assert_ne!(
            difference(&json!([1, 2]), &json!([2, 1]), ""),
            difference(&json!([1, 2, 3]), &json!([3, 2, 1]), ""),
        );
    }

    #[test]
    fn code_is_bound_to_entry_and_session() {
        let mcp = Entry::Mcp("a".into());
        assert!(Entry::Cli.refuse("cli").is_none());
        assert!(mcp.refuse("mcp:a").is_none());
        assert!(Entry::Cli.refuse("mcp:a").unwrap().contains("只能在 MCP"));
        assert!(mcp.refuse("cli").unwrap().contains("只能在 CLI"));
        assert!(mcp.refuse("mcp:b").unwrap().contains("另一个 MCP 会话"));
    }
}
