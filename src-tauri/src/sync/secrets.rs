//! 机密存储：`secretAccessKey` 与加密口令不进 `state.json`，存 OS 钥匙串。
//!
//! 测试提供内存实现，避免触碰真实系统钥匙串。
//!
//! 系统钥匙串的访问控制按代码签名判断：应用每次重新构建（ad-hoc 签名下 cdhash 会变）
//! 都可能触发系统授权弹窗。`KeyringSecretStore` 因此在进程内存中缓存读取结果，
//! 避免 5 秒轮询与自动同步反复访问钥匙串；缓存里的明文只留在内存，释放时由 `Zeroizing` 擦除。

use crate::error::{AppError, AppResult};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zeroize::Zeroizing;

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> AppResult<Option<String>>;
    fn set(&self, key: &str, value: &str) -> AppResult<()>;
    fn delete(&self, key: &str) -> AppResult<()>;
    /// 文件型存储所在目录；系统钥匙串与内存实现返回 `None`。
    fn location(&self) -> Option<PathBuf> {
        None
    }
}

/// 钥匙串读取被拒/失败后的负缓存冷却时间：冷却期内 `get` 直接返回上次的错误，
/// 不再访问系统钥匙串，避免用户选「拒绝」或只选「允许」时 5 秒轮询反复弹窗。
const READ_ERROR_COOLDOWN: Duration = Duration::from_secs(60);

/// 正式运行用系统钥匙串；隔离运行用隔离根目录内的文件存储，绝不触碰系统钥匙串。
pub fn default_secret_store() -> Arc<dyn SecretStore> {
    if let Some(shadow) = crate::change_gate::shadow_secret_store() {
        return shadow;
    }
    match crate::isolation::root() {
        Some(root) => Arc::new(FileSecretStore::new(root.join("secrets"))),
        None => default_keyring_store().clone(),
    }
}

/// 进程级共享的钥匙串存储实例：`default_secret_store()` 每次返回同一实例，
/// 使 5 秒轮询、启动/定时同步、设置页与 MCP 等调用方共享同一份进程内缓存。
fn default_keyring_store() -> &'static Arc<KeyringSecretStore> {
    static STORE: OnceLock<Arc<KeyringSecretStore>> = OnceLock::new();
    STORE.get_or_init(|| Arc::new(KeyringSecretStore::new("skill-sync-manager")))
}

/// 预览用的覆盖层：读取落到真实存储，写入只留在内存里，绝不触碰真实机密。
pub struct OverlaySecretStore {
    base: Arc<dyn SecretStore>,
    changes: Mutex<std::collections::BTreeMap<String, Option<String>>>,
}

impl OverlaySecretStore {
    pub fn new(base: Arc<dyn SecretStore>) -> Self {
        Self {
            base,
            changes: Mutex::default(),
        }
    }

    fn guard(
        &self,
    ) -> AppResult<std::sync::MutexGuard<'_, std::collections::BTreeMap<String, Option<String>>>>
    {
        self.changes
            .lock()
            .map_err(|_| AppError::Message("Secret lock poisoned".to_string()))
    }

    /// 与真实存储不同的键；`None` 表示会被删除。
    pub fn changes(&self) -> std::collections::BTreeMap<String, Option<String>> {
        let changes = self.guard().map(|map| map.clone()).unwrap_or_default();
        changes
            .into_iter()
            .filter(|(key, value)| self.base.get(key).ok().as_ref() != Some(value))
            .collect()
    }
}

impl SecretStore for OverlaySecretStore {
    fn get(&self, key: &str) -> AppResult<Option<String>> {
        if let Some(value) = self.guard()?.get(key) {
            return Ok(value.clone());
        }
        self.base.get(key)
    }

    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        self.guard()?
            .insert(key.to_string(), Some(value.to_string()));
        Ok(())
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        self.guard()?.insert(key.to_string(), None);
        Ok(())
    }

    fn location(&self) -> Option<PathBuf> {
        self.base.location()
    }
}

/// 隔离运行使用的文件存储：目录内一个 JSON 文件，仅供测试与验收的合成凭据。
pub struct FileSecretStore {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl FileSecretStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, lock: Mutex::new(()) }
    }

    fn file(&self) -> PathBuf {
        self.dir.join("secrets.json")
    }

    fn read(&self) -> AppResult<HashMap<String, String>> {
        match fs::read_to_string(self.file()) {
            Ok(text) => Ok(serde_json::from_str(&text)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn write(&self, map: &HashMap<String, String>) -> AppResult<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.file(), serde_json::to_string_pretty(map)?)?;
        Ok(())
    }

    fn guard(&self) -> AppResult<std::sync::MutexGuard<'_, ()>> {
        self.lock
            .lock()
            .map_err(|_| AppError::Message("Secret lock poisoned".to_string()))
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, key: &str) -> AppResult<Option<String>> {
        let _guard = self.guard()?;
        Ok(self.read()?.get(key).cloned())
    }

    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        let _guard = self.guard()?;
        let mut map = self.read()?;
        map.insert(key.to_string(), value.to_string());
        self.write(&map)
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        let _guard = self.guard()?;
        let mut map = self.read()?;
        if map.remove(key).is_some() {
            self.write(&map)?;
        }
        Ok(())
    }

    fn location(&self) -> Option<PathBuf> {
        Some(self.dir.clone())
    }
}

/// 钥匙串底层读写：正式实现走 `keyring`，测试用内存替身（不触碰真实系统钥匙串）。
trait KeyringBackend: Send + Sync {
    /// `Ok(None)` 表示没有该条目（`NoEntry`）；`Err` 是完整的中文错误消息（不含任何机密值）。
    fn read(&self, key: &str) -> Result<Option<String>, String>;
    fn write(&self, key: &str, value: &str) -> Result<(), String>;
    fn remove(&self, key: &str) -> Result<(), String>;
}

/// 真正访问系统钥匙串的后端；系统会按当前进程的代码签名决定是否弹窗授权。
struct SystemKeyringBackend {
    service: String,
}

impl SystemKeyringBackend {
    fn entry(&self, key: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, key).map_err(|error| format!("打开钥匙串失败: {error}"))
    }
}

impl KeyringBackend for SystemKeyringBackend {
    fn read(&self, key: &str) -> Result<Option<String>, String> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(format!(
                "读取钥匙串失败: {error}（钥匙串访问被拒绝或不可用，请在系统弹窗中选择“始终允许”，或稍后重试）"
            )),
        }
    }

    fn write(&self, key: &str, value: &str) -> Result<(), String> {
        self.entry(key)?
            .set_password(value)
            .map_err(|error| format!("写入钥匙串失败: {error}"))
    }

    fn remove(&self, key: &str) -> Result<(), String> {
        match self.entry(key)?.delete_password() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(format!("删除钥匙串失败: {error}")),
        }
    }
}

/// 进程内单条缓存状态：区分读到的值、确认不存在、以及近期读取失败。
enum CachedRead {
    /// 读到的明文值（只在进程内存中，释放时由 `Zeroizing` 擦除）。
    Found(Zeroizing<String>),
    /// 确认没有该条目（`NoEntry`）。
    Missing,
    /// 读取被拒/失败：冷却截止前直接返回同一错误，不再访问系统钥匙串。
    Failed { message: String, retry_at: Instant },
}

/// 固定 service 名下按 key 存取的钥匙串实现，带进程内线程安全缓存。
///
/// `Found` / `Missing` 缓存到本进程 `set` / `delete` 或退出（同进程多次读取同一把钥匙
/// 只访问一次系统钥匙串）；`Failed` 按 `READ_ERROR_COOLDOWN` 冷却后再重试。
/// `set` / `delete` 立即更新对应 key 的缓存，下一次 `get` 就能读到新值 / 不存在。
pub struct KeyringSecretStore {
    backend: Arc<dyn KeyringBackend>,
    cache: Mutex<HashMap<String, CachedRead>>,
    error_cooldown: Duration,
}

impl KeyringSecretStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self::with_backend(
            Arc::new(SystemKeyringBackend {
                service: service.into(),
            }),
            READ_ERROR_COOLDOWN,
        )
    }

    fn with_backend(backend: Arc<dyn KeyringBackend>, error_cooldown: Duration) -> Self {
        Self {
            backend,
            cache: Mutex::new(HashMap::new()),
            error_cooldown,
        }
    }

    fn cache(&self) -> std::sync::MutexGuard<'_, HashMap<String, CachedRead>> {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn cache_set(&self, key: &str, entry: CachedRead) {
        self.cache().insert(key.to_string(), entry);
    }

    fn cache_remove(&self, key: &str) {
        self.cache().remove(key);
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, key: &str) -> AppResult<Option<String>> {
        let now = Instant::now();
        {
            let cache = self.cache();
            if let Some(entry) = cache.get(key) {
                match entry {
                    CachedRead::Found(value) => return Ok(Some(value.as_str().to_string())),
                    CachedRead::Missing => return Ok(None),
                    CachedRead::Failed { message, retry_at } if now < *retry_at => {
                        return Err(AppError::Message(message.clone()));
                    }
                    CachedRead::Failed { .. } => {}
                }
            }
        }
        let outcome = self.backend.read(key);
        match outcome {
            Ok(Some(value)) => {
                let copy = value.clone();
                self.cache_set(key, CachedRead::Found(Zeroizing::new(value)));
                Ok(Some(copy))
            }
            Ok(None) => {
                self.cache_set(key, CachedRead::Missing);
                Ok(None)
            }
            Err(message) => {
                self.cache_set(
                    key,
                    CachedRead::Failed {
                        message: message.clone(),
                        retry_at: Instant::now() + self.error_cooldown,
                    },
                );
                Err(AppError::Message(message))
            }
        }
    }

    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        match self.backend.write(key, value) {
            Ok(()) => {
                self.cache_set(key, CachedRead::Found(Zeroizing::new(value.to_string())));
                Ok(())
            }
            Err(message) => {
                // 写入失败时不知道底层最终状态：清掉缓存，下次读取以底层为准。
                self.cache_remove(key);
                Err(AppError::Message(message))
            }
        }
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        match self.backend.remove(key) {
            Ok(()) => {
                self.cache_set(key, CachedRead::Missing);
                Ok(())
            }
            Err(message) => {
                self.cache_remove(key);
                Err(AppError::Message(message))
            }
        }
    }
}

/// 内存实现（测试用）。
#[derive(Default)]
pub struct MemorySecretStore {
    map: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> AppResult<Option<String>> {
        Ok(self
            .map
            .lock()
            .map_err(|_| AppError::Message("Secret lock poisoned".to_string()))?
            .get(key)
            .cloned())
    }

    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        self.map
            .lock()
            .map_err(|_| AppError::Message("Secret lock poisoned".to_string()))?
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        self.map
            .lock()
            .map_err(|_| AppError::Message("Secret lock poisoned".to_string()))?
            .remove(key);
        Ok(())
    }
}

/// 密钥命名：`s3-secret`、`encrypt-password`。
pub const SECRET_ACCESS_KEY: &str = "s3-secret";
pub const ENCRYPT_PASSWORD: &str = "encrypt-password";

/// 测试用内存替身后端：记录每次底层读写，绝不触碰真实系统钥匙串。
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;

    #[derive(Default)]
    pub(crate) struct FakeBackend {
        values: Mutex<HashMap<String, String>>,
        reads: Mutex<Vec<String>>,
        writes: Mutex<Vec<(String, String)>>,
        deletes: Mutex<Vec<String>>,
        read_failure: Mutex<Option<String>>,
    }

    impl FakeBackend {
        pub(crate) fn new() -> Arc<Self> {
            Arc::new(Self::default())
        }

        pub(crate) fn with_value(&self, key: &str, value: &str) {
            self.values
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
        }

        pub(crate) fn fail_reads(&self, message: &str) {
            *self.read_failure.lock().unwrap() = Some(message.to_string());
        }

        pub(crate) fn heal_reads(&self) {
            *self.read_failure.lock().unwrap() = None;
        }

        pub(crate) fn read_keys(&self) -> Vec<String> {
            self.reads.lock().unwrap().clone()
        }

        pub(crate) fn read_count(&self) -> usize {
            self.reads.lock().unwrap().len()
        }

        pub(crate) fn write_count(&self) -> usize {
            self.writes.lock().unwrap().len()
        }

        pub(crate) fn delete_count(&self) -> usize {
            self.deletes.lock().unwrap().len()
        }

        pub(crate) fn stored(&self, key: &str) -> Option<String> {
            self.values.lock().unwrap().get(key).cloned()
        }
    }

    impl KeyringBackend for FakeBackend {
        fn read(&self, key: &str) -> Result<Option<String>, String> {
            self.reads.lock().unwrap().push(key.to_string());
            if let Some(message) = self.read_failure.lock().unwrap().clone() {
                return Err(message);
            }
            Ok(self.values.lock().unwrap().get(key).cloned())
        }

        fn write(&self, key: &str, value: &str) -> Result<(), String> {
            self.writes
                .lock()
                .unwrap()
                .push((key.to_string(), value.to_string()));
            self.values
                .lock()
                .unwrap()
                .insert(key.to_string(), value.to_string());
            Ok(())
        }

        fn remove(&self, key: &str) -> Result<(), String> {
            self.deletes.lock().unwrap().push(key.to_string());
            self.values.lock().unwrap().remove(key);
            Ok(())
        }
    }

    /// 用内存替身构造独立缓存的钥匙串存储；冷却期可调短以便验证到期重试。
    pub(crate) fn store_with_backend(
        backend: Arc<FakeBackend>,
        error_cooldown: Duration,
    ) -> KeyringSecretStore {
        KeyringSecretStore::with_backend(backend, error_cooldown)
    }

    pub(crate) fn store(backend: Arc<FakeBackend>) -> KeyringSecretStore {
        store_with_backend(backend, Duration::from_secs(60))
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{store, store_with_backend, FakeBackend};
    use super::*;

    #[test]
    fn memory_store_round_trips() {
        let store = MemorySecretStore::new();
        assert_eq!(store.get(SECRET_ACCESS_KEY).unwrap(), None);
        store.set(SECRET_ACCESS_KEY, "abc").unwrap();
        assert_eq!(
            store.get(SECRET_ACCESS_KEY).unwrap().as_deref(),
            Some("abc")
        );
        store.delete(SECRET_ACCESS_KEY).unwrap();
        assert_eq!(store.get(SECRET_ACCESS_KEY).unwrap(), None);
    }

    #[test]
    fn repeated_gets_of_present_secret_hit_cache_after_first_read() {
        let backend = FakeBackend::new();
        backend.with_value("s3-secret", "top-secret-value");
        let store = store(Arc::clone(&backend));
        for _ in 0..5 {
            assert_eq!(
                store.get("s3-secret").unwrap().as_deref(),
                Some("top-secret-value")
            );
        }
        assert_eq!(backend.read_keys(), vec!["s3-secret".to_string()]);
        assert_eq!(backend.read_count(), 1);
    }

    #[test]
    fn repeated_gets_of_missing_secret_hit_cache_after_first_read() {
        let backend = FakeBackend::new();
        let store = store(Arc::clone(&backend));
        for _ in 0..5 {
            assert_eq!(store.get("library-sync:password").unwrap(), None);
        }
        assert_eq!(backend.read_count(), 1, "未存储也应缓存，只读一次底层");
    }

    #[test]
    fn set_and_delete_update_cache_immediately() {
        let backend = FakeBackend::new();
        backend.with_value("k", "old");
        let store = store(Arc::clone(&backend));
        assert_eq!(store.get("k").unwrap().as_deref(), Some("old"));
        assert_eq!(backend.read_count(), 1);

        store.set("k", "new").unwrap();
        assert_eq!(store.get("k").unwrap().as_deref(), Some("new"));
        assert_eq!(backend.read_count(), 1, "set 之后应直接命中新值缓存");
        assert_eq!(backend.stored("k").as_deref(), Some("new"));

        store.delete("k").unwrap();
        assert_eq!(store.get("k").unwrap(), None);
        assert_eq!(backend.read_count(), 1, "delete 之后应直接命中不存在缓存");
        assert_eq!(backend.stored("k"), None);
        assert_eq!(backend.delete_count(), 1);
    }

    #[test]
    fn set_makes_previously_missing_key_visible_without_reread() {
        let backend = FakeBackend::new();
        let store = store(Arc::clone(&backend));
        assert_eq!(store.get("k").unwrap(), None);
        assert_eq!(backend.read_count(), 1);

        store.set("k", "v").unwrap();
        assert_eq!(store.get("k").unwrap().as_deref(), Some("v"));
        assert_eq!(backend.read_count(), 1);

        store.delete("k").unwrap();
        assert_eq!(store.get("k").unwrap(), None);
        assert_eq!(backend.read_count(), 1);
        assert_eq!(backend.write_count(), 1);
    }

    #[test]
    fn denied_read_is_negatively_cached_and_surfaced_as_error_not_missing() {
        let backend = FakeBackend::new();
        backend.fail_reads("读取钥匙串失败: 用户拒绝");
        let store = store(Arc::clone(&backend));
        for _ in 0..5 {
            let error = store
                .get("library-sync:secret-access-key")
                .expect_err("读取被拒必须报错，不能返回 None 冒充未配置");
            assert!(error.to_string().contains("读取钥匙串失败"), "{error}");
        }
        assert_eq!(backend.read_count(), 1, "冷却期内不得再访问底层钥匙串");
    }

    #[test]
    fn denied_read_retries_once_per_cooldown_then_recovers() {
        let backend = FakeBackend::new();
        backend.with_value("k", "v");
        backend.fail_reads("读取钥匙串失败: 用户拒绝");
        let store = store_with_backend(Arc::clone(&backend), Duration::from_millis(20));

        assert!(store.get("k").is_err());
        assert!(store.get("k").is_err());
        assert_eq!(backend.read_count(), 1, "冷却窗口内只调用一次底层");

        std::thread::sleep(Duration::from_millis(60));
        assert!(store.get("k").is_err(), "冷却到期重试仍失败就继续报错");
        assert_eq!(backend.read_count(), 2);

        backend.heal_reads();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(store.get("k").unwrap().as_deref(), Some("v"));
        assert_eq!(backend.read_count(), 3);
        assert_eq!(store.get("k").unwrap().as_deref(), Some("v"));
        assert_eq!(backend.read_count(), 3, "恢复后重新命中缓存");
    }

    #[test]
    fn set_and_delete_clear_negative_cache_after_denied_read() {
        let backend = FakeBackend::new();
        backend.fail_reads("读取钥匙串失败: 用户拒绝");
        let store = store(Arc::clone(&backend));
        assert!(store.get("k").is_err());
        assert_eq!(backend.read_count(), 1);

        store.set("k", "fresh").unwrap();
        assert_eq!(store.get("k").unwrap().as_deref(), Some("fresh"));
        assert_eq!(backend.read_count(), 1, "set 应立即清掉错误缓存");

        store.delete("k").unwrap();
        assert_eq!(store.get("k").unwrap(), None);
        assert_eq!(backend.read_count(), 1, "delete 应立即清掉错误缓存");
    }

    #[test]
    fn cached_reads_are_thread_safe() {
        let backend = FakeBackend::new();
        backend.with_value("k", "v");
        let store = Arc::new(store(Arc::clone(&backend)));
        assert_eq!(store.get("k").unwrap().as_deref(), Some("v"));

        let handles: Vec<_> = (0..8)
            .map(|_| {
                let store = Arc::clone(&store);
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        assert_eq!(store.get("k").unwrap().as_deref(), Some("v"));
                    }
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(backend.read_count(), 1, "并发命中同一份缓存，只读底层一次");
    }

    #[test]
    fn default_secret_store_reuses_one_shared_keyring_instance() {
        let first = default_keyring_store();
        let second = default_keyring_store();
        assert!(
            Arc::ptr_eq(first, second),
            "default_keyring_store 必须复用同一份进程级缓存实例"
        );
        if crate::isolation::root().is_none() && crate::change_gate::shadow_secret_store().is_none()
        {
            let a = default_secret_store();
            let b = default_secret_store();
            assert!(
                Arc::ptr_eq(&a, &b),
                "default_secret_store 多次调用必须共享同一实例与缓存"
            );
        }
    }
}
