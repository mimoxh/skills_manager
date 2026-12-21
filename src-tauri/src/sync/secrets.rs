//! 机密存储：`secretAccessKey` 与加密口令不进 `state.json`，存 OS 钥匙串。
//!
//! 测试提供内存实现，避免触碰真实系统钥匙串。

use crate::error::{AppError, AppResult};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub trait SecretStore: Send + Sync {
    fn get(&self, key: &str) -> AppResult<Option<String>>;
    fn set(&self, key: &str, value: &str) -> AppResult<()>;
    fn delete(&self, key: &str) -> AppResult<()>;
    /// 文件型存储所在目录；系统钥匙串与内存实现返回 `None`。
    fn location(&self) -> Option<PathBuf> {
        None
    }
}

/// 正式运行用系统钥匙串；隔离运行用隔离根目录内的文件存储，绝不触碰系统钥匙串。
pub fn default_secret_store() -> Arc<dyn SecretStore> {
    if let Some(shadow) = crate::change_gate::shadow_secret_store() {
        return shadow;
    }
    match crate::isolation::root() {
        Some(root) => Arc::new(FileSecretStore::new(root.join("secrets"))),
        None => Arc::new(KeyringSecretStore::new("skill-sync-manager")),
    }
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

/// 固定 service 名下按 key 存取的钥匙串实现。
pub struct KeyringSecretStore {
    service: String,
}

impl KeyringSecretStore {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, key: &str) -> AppResult<keyring::Entry> {
        keyring::Entry::new(&self.service, key)
            .map_err(|error| AppError::Message(format!("打开钥匙串失败: {error}")))
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, key: &str) -> AppResult<Option<String>> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(value)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(AppError::Message(format!("读取钥匙串失败: {error}"))),
        }
    }

    fn set(&self, key: &str, value: &str) -> AppResult<()> {
        self.entry(key)?
            .set_password(value)
            .map_err(|error| AppError::Message(format!("写入钥匙串失败: {error}")))
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        match self.entry(key)?.delete_password() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(AppError::Message(format!("删除钥匙串失败: {error}"))),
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

#[cfg(test)]
mod tests {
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
}
