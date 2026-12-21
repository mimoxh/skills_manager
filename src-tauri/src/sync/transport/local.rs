//! 本地目录传输：把对象的 key 映射为共享目录下的文件路径。
//!
//! 用于集成测试（模拟一个共享 bucket），生产环境可作为"文件夹同步"复用。

use super::{PutIfAbsent, SyncTransport};
use crate::error::{AppError, AppResult};
use crate::util::safe_relative_path;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub struct LocalDirTransport {
    root: PathBuf,
}

impl LocalDirTransport {
    pub fn new(root: impl Into<PathBuf>) -> AppResult<Self> {
        let root = root.into();
        fs::create_dir_all(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// 连通性自检：确保根目录可写并能列出对象。
    pub fn test_connection(&self) -> AppResult<()> {
        fs::create_dir_all(&self.root)?;
        self.list("").map(|_| ())
    }

    fn resolve(&self, key: &str) -> AppResult<PathBuf> {
        // 复用 safe_relative_path：拒绝绝对路径与 `..`，防止逃逸出 bucket 根。
        let relative = safe_relative_path(key)?;
        Ok(self.root.join(relative))
    }

    /// 把内容写进目标旁边的唯一临时文件，供随后一步到位地换成正式对象。
    fn write_temporary(path: &Path, bytes: &[u8]) -> AppResult<PathBuf> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp_name = format!(
            ".{}.{}.tmp-upload",
            path.file_name().and_then(|n| n.to_str()).unwrap_or("obj"),
            uuid::Uuid::new_v4().simple()
        );
        let tmp = path.with_file_name(tmp_name);
        fs::write(&tmp, bytes)?;
        Ok(tmp)
    }
}

impl SyncTransport for LocalDirTransport {
    fn put(&self, key: &str, bytes: &[u8]) -> AppResult<()> {
        let path = self.resolve(key)?;
        // 先写带唯一后缀的临时文件再原子替换，避免并发写入争用同一临时文件或读到半写对象。
        let tmp = Self::write_temporary(&path, bytes)?;
        if let Err(err) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(AppError::Io(err));
        }
        Ok(())
    }

    fn put_if_absent(&self, key: &str, bytes: &[u8]) -> AppResult<PutIfAbsent> {
        let path = self.resolve(key)?;
        let tmp = Self::write_temporary(&path, bytes)?;
        // 硬链接不会覆盖已有文件，且一出现就是完整内容；个别文件系统不支持，交给调用方兜底。
        let linked = fs::hard_link(&tmp, &path);
        let _ = fs::remove_file(&tmp);
        Ok(match linked {
            Ok(()) => PutIfAbsent::Created,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => PutIfAbsent::Exists,
            Err(_) => PutIfAbsent::Unsupported,
        })
    }

    fn get(&self, key: &str) -> AppResult<Option<Vec<u8>>> {
        let path = self.resolve(key)?;
        if !path.exists() {
            return Ok(None);
        }
        Ok(Some(fs::read(path)?))
    }

    fn list(&self, prefix: &str) -> AppResult<Vec<String>> {
        let normalized_prefix = prefix.trim_start_matches('/');
        let mut keys = Vec::new();
        for entry in WalkDir::new(&self.root).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                if name.ends_with(".tmp-upload") {
                    continue;
                }
            }
            let relative = match entry.path().strip_prefix(&self.root) {
                Ok(value) => value,
                Err(_) => continue,
            };
            let key = relative
                .components()
                .filter_map(|component| match component {
                    std::path::Component::Normal(value) => {
                        Some(value.to_string_lossy().to_string())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("/");
            if key.starts_with(normalized_prefix) {
                keys.push(key);
            }
        }
        keys.sort();
        Ok(keys)
    }

    fn delete(&self, key: &str) -> AppResult<()> {
        let path = self.resolve(key)?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(AppError::Io(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_get_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let transport = LocalDirTransport::new(dir.path()).unwrap();
        transport.put("blobs/abc.bin", b"payload").unwrap();
        assert_eq!(
            transport.get("blobs/abc.bin").unwrap().unwrap(),
            b"payload"
        );
    }

    #[test]
    fn put_if_absent_creates_once_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let transport = LocalDirTransport::new(dir.path()).unwrap();
        assert_eq!(
            transport.put_if_absent("a/format.json", b"first").unwrap(),
            PutIfAbsent::Created
        );
        assert_eq!(
            transport.put_if_absent("a/format.json", b"second").unwrap(),
            PutIfAbsent::Exists
        );
        assert_eq!(transport.get("a/format.json").unwrap().unwrap(), b"first");
        // 不留临时文件
        assert_eq!(fs::read_dir(dir.path().join("a")).unwrap().count(), 1);
    }

    #[test]
    fn missing_key_returns_none() {
        let dir = tempfile::tempdir().unwrap();
        let transport = LocalDirTransport::new(dir.path()).unwrap();
        assert!(transport.get("blobs/missing.bin").unwrap().is_none());
    }

    #[test]
    fn list_filters_by_prefix_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        let transport = LocalDirTransport::new(dir.path()).unwrap();
        transport.put("devices/b.json", b"b").unwrap();
        transport.put("devices/a.json", b"a").unwrap();
        transport.put("blobs/x.bin", b"x").unwrap();
        assert_eq!(
            transport.list("devices/").unwrap(),
            vec!["devices/a.json".to_string(), "devices/b.json".to_string()]
        );
        assert_eq!(transport.list("").unwrap().len(), 3);
    }

    #[test]
    fn delete_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let transport = LocalDirTransport::new(dir.path()).unwrap();
        transport.put("blobs/abc.bin", b"payload").unwrap();
        transport.delete("blobs/abc.bin").unwrap();
        assert!(transport.get("blobs/abc.bin").unwrap().is_none());
        transport.delete("blobs/abc.bin").unwrap();
    }

    #[test]
    fn rejects_path_escape() {
        let dir = tempfile::tempdir().unwrap();
        let transport = LocalDirTransport::new(dir.path()).unwrap();
        assert!(transport.put("../escape.bin", b"x").is_err());
        assert!(transport.get("/etc/passwd").is_err());
    }
}
