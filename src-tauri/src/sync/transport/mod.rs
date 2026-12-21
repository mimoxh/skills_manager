//! 传输层：引擎与具体后端解耦，所有传输只提供 `put/get/list/delete` 原语。
//!
//! - `local`：把 key 映射为本地文件路径，用于无网络的集成测试，也可作为"本地文件夹传输"。
//! - `s3`：OpenList S3 网关（Phase 0 验证后接入）。

pub mod local;
pub mod s3;

pub use local::LocalDirTransport;
pub use s3::S3Transport;

/// `local://D:/path` / `local:///tmp/path` / Windows 绝对路径 → 本地共享目录。
/// `http(s)://` 等其它 scheme 交给 S3。
pub fn local_root_from_endpoint(endpoint: &str) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    let endpoint = endpoint.trim();
    if endpoint.is_empty() {
        return None;
    }
    if let Some(rest) = endpoint.strip_prefix("local://") {
        let mut rest = rest.trim();
        // local:///D:/foo → D:/foo（去掉多出来的前导斜杠）
        if rest.len() >= 3 && rest.starts_with('/') && rest.as_bytes()[2] == b':' {
            rest = &rest[1..];
        }
        if rest.is_empty() {
            return None;
        }
        return Some(PathBuf::from(rest));
    }
    if endpoint.contains("://") {
        return None;
    }
    let path = Path::new(endpoint);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    None
}

pub fn is_local_endpoint(endpoint: &str) -> bool {
    local_root_from_endpoint(endpoint).is_some()
}

use crate::error::{AppError, AppResult};

/// 「仅当对象不存在时写入」的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PutIfAbsent {
    /// 由本次写入创建，且后端保证其他设备的同类写入会被拒绝。
    Created,
    /// 对象已存在，本次没有写入。
    Exists,
    /// 后端不能保证只有一方写成；本次没有写入 `key`。
    Unsupported,
}

pub trait SyncTransport: Send + Sync {
    fn put(&self, key: &str, bytes: &[u8]) -> AppResult<()>;
    fn get(&self, key: &str) -> AppResult<Option<Vec<u8>>>;
    fn list(&self, prefix: &str) -> AppResult<Vec<String>>;
    fn delete(&self, key: &str) -> AppResult<()>;
    /// 仅当 `key` 不存在时写入；默认声明不支持。
    fn put_if_absent(&self, _key: &str, _bytes: &[u8]) -> AppResult<PutIfAbsent> {
        Ok(PutIfAbsent::Unsupported)
    }
    /// 连通性自检；默认对根前缀做一次 list。
    fn test_connection(&self) -> AppResult<()> {
        self.list("").map(|_| ())
    }
}

const UNSAFE_CREATION: &str = "未创建同步目录：远端还没有同步数据，而该存储不能保证「仅当对象不存在时写入」（S3 需支持 If-None-Match 条件写入，共享文件夹需支持硬链接）。两台设备同时首次启用时，后到的写入会盖掉先写的，使已上传的加密内容再也无法解开。本次未上传任何内容，也不会改为未加密。请升级或改用支持条件写入的存储后再首次启用；已经建好的同步目录不受影响，可照常使用。";

/// 创建所有设备共用、确定后不再改变的对象，返回最终生效的内容（可能是别的设备写的）。
///
/// 调用方必须以返回值为准，不得继续使用自己准备的内容。后端支持条件写入时只有一方能写成；
/// 不支持时，已经读到「没有」的设备可能任意晚才写入并盖掉先写的，等待多久都不够，因此拒绝新建。
pub fn create_shared_object(
    transport: &dyn SyncTransport,
    key: &str,
    bytes: &[u8],
) -> AppResult<Vec<u8>> {
    match transport.put_if_absent(key, bytes)? {
        PutIfAbsent::Created => return Ok(bytes.to_vec()),
        PutIfAbsent::Exists => {}
        PutIfAbsent::Unsupported => {
            // 探测期间可能已由别的设备建好：已有的照常采用。
            return transport
                .get(key)?
                .ok_or_else(|| AppError::Message(UNSAFE_CREATION.to_string()));
        }
    }
    transport
        .get(key)?
        .ok_or_else(|| AppError::Message(format!("写入 {key} 后读取不到，请稍后重新同步")))
}
