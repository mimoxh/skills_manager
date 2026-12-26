//! 改写工具配置前的加密备份：只留在本机，不同步，每个配置文件留最近 10 份。

use crate::{
    change_gate::{hex, unhex},
    error::{AppError, AppResult},
    mcp_distribution::McpInstallRecord,
    sync::{crypto::Crypto, secrets::SecretStore},
};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) const DIR: &str = "mcp-config-backups";
const KEY: &str = "mcp-config-backup:key";
const KEEP: usize = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub id: String,
    pub config_path: String,
    /// 配置的写法，例如 opencode。
    pub format: String,
    pub created_at: String,
    /// 当时本程序在这个文件里的写入记录，恢复时一起恢复。
    pub records: Vec<McpInstallRecord>,
}

/// 每个备份一个文件：第一行是说明（不含配置内容），后面是密文；说明被改过就解不开。
pub struct Backups {
    dir: PathBuf,
    secrets: Arc<dyn SecretStore>,
}

impl Backups {
    pub fn new(data_dir: &Path, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            dir: data_dir.join(DIR),
            secrets,
        }
    }

    pub fn store(
        &self,
        config_path: &Path,
        format: &str,
        records: &[McpInstallRecord],
        bytes: &[u8],
    ) -> AppResult<String> {
        let now = chrono::Utc::now();
        let mut random = [0; 4];
        rand::thread_rng().fill_bytes(&mut random);
        let info = BackupInfo {
            id: format!("{}-{}", now.format("%Y%m%dT%H%M%S%3fZ"), hex(&random)),
            config_path: config_path.to_string_lossy().to_string(),
            format: format.to_string(),
            created_at: now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            records: records.to_vec(),
        };
        let header = serde_json::to_string(&info)?;
        let sealed = self.crypto(true)?.encrypt_random_nonce(bytes, &header)?;
        self.create_dir()?;
        let path = self.path(&info.id);
        let written = create_private(&path).and_then(|mut file| {
            file.write_all(format!("{header}\n").as_bytes())?;
            file.write_all(&sealed)?;
            file.sync_all()
        });
        if let Err(error) = written {
            let _ = fs::remove_file(&path);
            return Err(error.into());
        }
        let same = |other: &BackupInfo| other.config_path == info.config_path;
        for old in self.list()?.into_iter().filter(same).skip(KEEP) {
            fs::remove_file(self.path(&old.id))?;
        }
        Ok(info.id)
    }

    /// 新的在前；读不出说明的文件跳过。
    pub fn list(&self) -> AppResult<Vec<BackupInfo>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut backups: Vec<BackupInfo> = entries
            .filter_map(|entry| Some(self.open(&entry.ok()?.path()).ok()?.0))
            .collect();
        backups.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(backups)
    }

    pub fn load(&self, id: &str) -> AppResult<(BackupInfo, Vec<u8>)> {
        let plain = |c: char| c.is_ascii_alphanumeric() || c == '-';
        if id.is_empty() || !id.chars().all(plain) || !self.path(id).is_file() {
            return Err(AppError::Message(format!("没有编号为 {id} 的备份")));
        }
        let (info, header, mut rest) = self.open(&self.path(id))?;
        let mut sealed = Vec::new();
        rest.read_to_end(&mut sealed)?;
        let bytes = self.crypto(false)?.decrypt(&sealed, &header);
        let bytes = bytes.map_err(|_| AppError::Message(format!("备份 {id} 已损坏，打不开")))?;
        Ok((info, bytes))
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.bak"))
    }

    /// 读出说明那一行，密文留在后面。
    fn open(&self, path: &Path) -> AppResult<(BackupInfo, String, BufReader<fs::File>)> {
        let mut file = BufReader::new(fs::File::open(path)?);
        let mut header = String::new();
        file.read_line(&mut header)?;
        let header = header.trim_end().to_string();
        Ok((serde_json::from_str(&header)?, header, file))
    }

    fn crypto(&self, create: bool) -> AppResult<Crypto> {
        let key = match self.secrets.get(KEY)? {
            Some(key) => key,
            None if create => {
                let mut key = [0; 32];
                rand::thread_rng().fill_bytes(&mut key);
                let key = hex(&key);
                self.secrets.set(KEY, &key)?;
                key
            }
            None => return Err(AppError::Message("本机没有备份的密钥，打不开".to_string())),
        };
        let key = unhex(&key).try_into();
        Ok(Crypto::from_key(key.map_err(|_| {
            AppError::Message("备份的密钥无效".to_string())
        })?))
    }

    fn create_dir(&self) -> AppResult<()> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        Ok(builder.recursive(true).create(&self.dir)?)
    }
}

/// 新建一个只有本人能读写的文件；已经存在时报错。
pub(crate) fn create_private(path: &Path) -> std::io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::secrets::MemorySecretStore;

    fn backups(dir: &Path) -> Backups {
        Backups::new(dir, Arc::new(MemorySecretStore::new()))
    }

    #[test]
    fn a_backup_is_encrypted_listed_and_opens_again() {
        let dir = tempfile::tempdir().unwrap();
        let backups = backups(dir.path());
        assert!(backups.list().unwrap().is_empty());
        let text = "{\"token\": \"FAKE-明文密钥\"}\r\n".as_bytes();
        let id = backups
            .store(Path::new("/x/a.json"), "claude", &[], text)
            .unwrap();
        let (info, bytes) = backups.load(&id).unwrap();
        assert_eq!(bytes, text);
        assert_eq!(
            (info.config_path.as_str(), info.format.as_str()),
            ("/x/a.json", "claude")
        );
        let listed = backups.list().unwrap();
        assert_eq!((listed.len(), &listed[0].id), (1, &id));

        let path = backups.path(&id);
        let stored = fs::read(&path).unwrap();
        let shown = String::from_utf8_lossy(&stored);
        assert!(!shown.contains("FAKE") && !shown.contains("token"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&backups.dir), mode(&path)), (0o700, 0o600));
        }

        // 说明里的路径被改过：不能恢复到别的文件上。
        let end = stored.iter().position(|byte| *byte == b'\n').unwrap();
        let header = String::from_utf8_lossy(&stored[..end]).replace("/x/a.json", "/x/b.json");
        fs::write(&path, [header.as_bytes(), &stored[end..]].concat()).unwrap();
        assert_eq!(backups.list().unwrap()[0].config_path, "/x/b.json");
        assert!(backups.load(&id).is_err());
        fs::write(&path, &stored).unwrap();
        assert_eq!(backups.load(&id).unwrap().1, text);
        for id in ["", "../x", "没有"] {
            assert!(backups.load(id).is_err());
        }
    }

    #[test]
    fn only_the_newest_ten_of_each_file_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let backups = backups(dir.path());
        let other = backups
            .store(Path::new("/x/b.json"), "trae", &[], b"b")
            .unwrap();
        let ids: Vec<String> = (0..12u8)
            .map(|index| {
                std::thread::sleep(std::time::Duration::from_millis(2));
                backups
                    .store(Path::new("/x/a.json"), "claude", &[], &[index])
                    .unwrap()
            })
            .collect();
        let kept: Vec<String> = backups
            .list()
            .unwrap()
            .into_iter()
            .map(|info| info.id)
            .collect();
        let expected: Vec<String> = ids[2..].iter().rev().chain([&other]).cloned().collect();
        assert_eq!(kept, expected);
        assert_eq!(backups.load(&ids[11]).unwrap().1, [11]);
        assert!(backups.load(&ids[1]).is_err());
    }
}
