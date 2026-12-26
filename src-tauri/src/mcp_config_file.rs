//! 工具配置文件的安全读写：软链接、工具自己的锁、加密备份、原子替换和文件权限。

use crate::{
    error::{AppError, AppResult},
    library::fail_point,
    mcp_backups::{create_private, Backups},
    mcp_distribution::McpInstallRecord,
};
use std::{
    ffi::OsString,
    fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// 工具每隔几秒会刷新自己的锁；超过这么久没动静就是它退出时没清掉。
const ABANDONED: Duration = Duration::from_secs(10);
const LOCK_WAIT: Duration = Duration::from_secs(10);

/// 读配置文件；不存在时为 None。
pub fn read(path: &Path) -> AppResult<Option<String>> {
    read_bytes(path)?.map(text_of).transpose()
}

/// 准备改写的配置文件；放下它时松开工具的锁。
pub struct Opened {
    pub(crate) path: PathBuf,
    /// 链接指向的真实文件；不是链接时就是 `path`。
    real: PathBuf,
    original: Option<Vec<u8>>,
    _locks: Vec<ToolLock>,
}

impl Opened {
    /// `locked_by`：会用 `<文件>.lock` 目录互斥的工具名。
    pub fn open(path: &Path, locked_by: Option<&str>) -> AppResult<Self> {
        let is_link = fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
        let real = if is_link {
            fs::canonicalize(path).map_err(|_| {
                AppError::Message(format!(
                    "配置文件是一个失效的链接，未写入：{}",
                    path.display()
                ))
            })?
        } else {
            path.to_path_buf()
        };
        let mut locks = Vec::new();
        if let Some(tool) = locked_by {
            create_parent(path)?;
            locks.push(ToolLock::acquire(path, tool)?);
            if is_link {
                locks.push(ToolLock::acquire(&real, tool)?);
            }
        }
        Ok(Self {
            path: path.to_path_buf(),
            original: read_bytes(&real)?,
            real,
            _locks: locks,
        })
    }

    /// 打开时的内容；文件不存在时为 None。
    pub fn text(&self) -> AppResult<Option<String>> {
        self.original.clone().map(text_of).transpose()
    }

    /// 先备份原文，再原子替换；返回备份编号，原来没有文件时为 None。打开之后文件又变过时拒绝。
    pub fn save(
        &self,
        backups: &Backups,
        format: &str,
        records: &[McpInstallRecord],
        text: &str,
    ) -> AppResult<Option<String>> {
        if read_bytes(&self.real)? != self.original {
            return Err(AppError::Message(
                "写入前配置文件又变了，未写入".to_string(),
            ));
        }
        let backup = self.original.as_ref().map(|original| {
            fail_point("mcp-distribution:backup")
                .and_then(|()| backups.store(&self.path, format, records, original))
                .map_err(|error| AppError::Message(format!("备份失败，未写入：{error}")))
        });
        let backup = backup.transpose()?;
        fail_point("mcp-distribution:write")?;
        replace(&self.real, text.as_bytes())?;
        Ok(backup)
    }

    /// 恢复成打开时的样子；原来没有文件就删掉。
    pub fn restore(&self) -> AppResult<()> {
        match &self.original {
            Some(bytes) => replace(&self.real, bytes),
            None => match fs::remove_file(&self.real) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
        }
    }
}

fn read_bytes(path: &Path) -> AppResult<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn text_of(bytes: Vec<u8>) -> AppResult<String> {
    String::from_utf8(bytes).map_err(|_| AppError::Message("文件不是 UTF-8 文本".to_string()))
}

fn create_parent(path: &Path) -> AppResult<()> {
    Ok(path.parent().map_or(Ok(()), fs::create_dir_all)?)
}

/// 同目录写好临时文件再改名。沿用原文件的权限；新文件只有本人能读写。
fn replace(path: &Path, bytes: &[u8]) -> AppResult<()> {
    create_parent(path)?;
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(format!(".{}.tmp", uuid::Uuid::new_v4().simple()));
    let temporary = path.with_file_name(name);
    let result = create_private(&temporary).and_then(|mut file| {
        file.write_all(bytes)?;
        if let Ok(metadata) = fs::metadata(path) {
            file.set_permissions(metadata.permissions())?;
        }
        file.sync_all()?;
        drop(file);
        rename(&temporary, path)
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    Ok(result?)
}

/// Windows 上杀毒软件或编辑器可能短暂占着文件，等一会儿再试。
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut left = if cfg!(windows) { 10 } else { 0 };
    loop {
        match fs::rename(from, to) {
            // 拒绝访问、共享冲突、区域被锁定
            Err(error) if left > 0 && matches!(error.raw_os_error(), Some(5 | 32 | 33)) => {
                left -= 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

/// 工具写配置前会建一个 `<文件>.lock` 目录，写完删掉；本程序照同样的办法排队。
struct ToolLock(PathBuf);

impl ToolLock {
    fn acquire(file: &Path, tool: &str) -> AppResult<Self> {
        let mut path = file.as_os_str().to_os_string();
        path.push(".lock");
        let path = PathBuf::from(path);
        let started = Instant::now();
        loop {
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() != ErrorKind::AlreadyExists => return Err(error.into()),
                Err(_) => {}
            }
            let modified = fs::metadata(&path).and_then(|meta| meta.modified());
            let age = modified.ok().and_then(|time| time.elapsed().ok());
            if age.is_some_and(|age| age > ABANDONED) && fs::remove_dir(&path).is_ok() {
                continue;
            }
            if started.elapsed() >= lock_wait() {
                return Err(AppError::Message(format!(
                    "{tool} 正在写 {}，一直没有结束，未写入；请稍后重试",
                    file.file_name().unwrap_or_default().to_string_lossy()
                )));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for ToolLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

/// 隔离运行时可以改短，测试不用真等 10 秒。
fn lock_wait() -> Duration {
    let value = std::env::var("SKILLS_MANAGER_TEST_LOCK_WAIT_MS").ok();
    value
        .filter(|_| crate::isolation::is_active())
        .and_then(|value| value.parse().ok())
        .map_or(LOCK_WAIT, Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::secrets::MemorySecretStore;

    fn setup() -> (tempfile::TempDir, PathBuf, Backups) {
        let dir = tempfile::tempdir().unwrap();
        let backups = Backups::new(dir.path(), std::sync::Arc::new(MemorySecretStore::new()));
        let path = dir.path().join("工具/config.json");
        (dir, path, backups)
    }

    fn names(path: &Path) -> Vec<String> {
        let entries = fs::read_dir(path.parent().unwrap()).unwrap();
        let names = entries.map(|entry| entry.unwrap().file_name().to_string_lossy().to_string());
        names.collect()
    }

    #[test]
    fn a_change_is_backed_up_written_and_can_be_undone() {
        let (_dir, path, backups) = setup();
        assert_eq!(read(&path).unwrap(), None);
        let opened = Opened::open(&path, None).unwrap();
        assert_eq!(opened.text().unwrap(), None);
        assert_eq!(opened.save(&backups, "trae", &[], "一").unwrap(), None);
        assert_eq!(read(&path).unwrap().as_deref(), Some("一"));
        opened.restore().unwrap();
        assert!(!path.exists());

        fs::write(&path, "一").unwrap();
        let opened = Opened::open(&path, None).unwrap();
        let id = opened.save(&backups, "trae", &[], "二").unwrap().unwrap();
        assert_eq!(read(&path).unwrap().as_deref(), Some("二"));
        let (info, bytes) = backups.load(&id).unwrap();
        assert_eq!(
            (bytes, info.config_path),
            ("一".into(), path.to_string_lossy().to_string())
        );
        opened.restore().unwrap();
        assert_eq!(read(&path).unwrap().as_deref(), Some("一"));
        assert_eq!(names(&path), ["config.json"]);
    }

    #[test]
    fn a_file_changed_after_opening_is_not_overwritten() {
        let (_dir, path, backups) = setup();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "一").unwrap();
        let opened = Opened::open(&path, None).unwrap();
        fs::write(&path, "别的程序写的").unwrap();
        let error = opened.save(&backups, "trae", &[], "二").unwrap_err();
        assert_eq!(error.to_string(), "写入前配置文件又变了，未写入");
        assert_eq!(read(&path).unwrap().as_deref(), Some("别的程序写的"));
        assert!(backups.list().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn links_and_permissions_survive() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let (dir, path, backups) = setup();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let real = dir.path().join("dotfiles.json");
        fs::write(&real, "一").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o644)).unwrap();
        symlink("../dotfiles.json", &path).unwrap();

        let opened = Opened::open(&path, Some("工具")).unwrap();
        assert!(path.with_file_name("config.json.lock").is_dir());
        assert!(dir.path().join("dotfiles.json.lock").is_dir());
        opened.save(&backups, "trae", &[], "二").unwrap();
        drop(opened);
        assert_eq!(fs::read_link(&path).unwrap(), Path::new("../dotfiles.json"));
        assert_eq!(
            (read(&real).unwrap().as_deref(), mode(&real)),
            (Some("二"), 0o644)
        );
        assert_eq!(names(&path), ["config.json"]);

        fs::remove_file(&real).unwrap();
        let error = Opened::open(&path, None).err().unwrap().to_string();
        assert!(error.starts_with("配置文件是一个失效的链接"), "{error}");

        let fresh = dir.path().join("new.json");
        Opened::open(&fresh, None)
            .unwrap()
            .save(&backups, "trae", &[], "一")
            .unwrap();
        assert_eq!(mode(&fresh), 0o600);
    }

    #[test]
    fn a_lock_held_by_the_tool_is_waited_for() {
        let (_dir, path, _) = setup();
        let lock = path.with_file_name("config.json.lock");
        fs::create_dir_all(&lock).unwrap();
        let release = std::thread::spawn({
            let lock = lock.clone();
            move || {
                std::thread::sleep(Duration::from_millis(300));
                fs::remove_dir(lock).unwrap();
            }
        });
        let started = Instant::now();
        let opened = Opened::open(&path, Some("工具")).unwrap();
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(lock.is_dir());
        drop(opened);
        assert!(!lock.exists());
        release.join().unwrap();
    }
}
