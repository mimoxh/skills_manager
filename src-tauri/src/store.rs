use crate::{
    error::{AppError, AppResult},
    models::{AgentProfile, CatalogSource, DiscoveryPathEntry, SyncConfig, SyncConflict},
};

use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AppState {
    #[serde(default)]
    agents: Vec<AgentProfile>,
    #[serde(default)]
    installs: Vec<InstallRecord>,
    #[serde(default)]
    managed_targets: Vec<ManagedTargetRecord>,
    #[serde(default)]
    pending_hub_skills: Vec<PendingHubSkill>,
    #[serde(default)]
    discovery_paths: Vec<DiscoveryPathEntry>,
    #[serde(default)]
    operations: Vec<OperationRecord>,
    #[serde(default)]
    next_operation_id: i64,
    #[serde(default)]
    no_full_coverage_titles: HashSet<String>,
    #[serde(default)]
    no_full_coverage_mcp_titles: HashSet<String>,
    #[serde(default)]
    catalog_sources: Vec<CatalogSource>,
    #[serde(default)]
    skill_tags: HashMap<String, Vec<String>>,
    #[serde(default)]
    agent_tags: HashMap<String, Vec<String>>,
    /// 用户隐藏的 Harness ID。只有这份名单，设置、安装记录与标签都原样保留。
    #[serde(default)]
    hidden_agent_ids: Vec<String>,
    #[serde(default)]
    device_id: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    sync_config: SyncConfig,
    #[serde(default)]
    sync_skill_state: HashMap<String, SyncSkillState>,
    #[serde(default)]
    sync_conflicts: Vec<SyncConflict>,
    #[serde(default)]
    sync_last_error: Option<String>,
    #[serde(default)]
    sync_last_run_at: Option<String>,
    /// 中枢 Skill 的上游来源（key = 中枢目录名），用于检查与执行来源更新。
    #[serde(default)]
    skill_sources: HashMap<String, SkillSourceRecord>,
}

/// 中枢 Skill 的来源记录。`upstream_hash` 是最近一次安装/更新时上游内容的指纹（不含 .git），
/// 只有中枢内容与之相同时才写入，用来区分「上游有更新」与「本机改过」。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillSourceRecord {
    pub source_url: String,
    #[serde(default)]
    pub relative_path: Option<String>,
    #[serde(default)]
    pub upstream_hash: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// 每个 skill 的同步基准（key = `normalize(name)`），用于区分真冲突与快进。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SyncSkillState {
    #[serde(default)]
    pub last_merged_hash: Option<String>,
    #[serde(default)]
    pub last_synced_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallRecord {
    agent_id: String,
    skill_id: String,
    fingerprint: String,
    target_path: String,
    installed_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OperationRecord {
    id: i64,
    agent_id: String,
    skill_id: String,
    action: String,
    target_path: String,
    backup_path: Option<String>,
    created_at: String,
}

/// 批量安装记录输入：与 `record_install` 参数一一对应，供批量安装合并为一次 save。
pub struct InstallRecordInput {
    pub agent_id: String,
    pub skill_id: String,
    pub fingerprint: String,
    pub target_path: String,
    pub action: String,
    pub backup_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTargetRecord {
    pub skill_key: String,
    pub dir_name: String,
    pub agent_id: String,
    pub target_path: String,
    /// symlink, junction, copy, special, or legacy link.
    pub method: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PendingHubSkill {
    pub skill_key: String,
    pub title: String,
    pub dir_name: String,
    #[serde(default)]
    pub notified: bool,
    #[serde(default)]
    pub message: Option<String>,
}

const MAX_OPERATION_RECORDS: usize = 500;

pub struct AppStore {
    state: Mutex<AppState>,
    last_disk_stamp: Mutex<Option<(std::time::SystemTime, u64)>>,
    state_path: PathBuf,
    data_dir: PathBuf,
}

/// 解析应用数据目录：优先 `SKILLS_MANAGER_DATA_DIR`，其次隔离根目录，否则 `%LOCALAPPDATA%/skill-sync-manager`。
/// 同机双开做同步实验时，给第二个实例设不同目录即可得到独立 `device_id`。
pub fn resolve_data_dir_from(override_dir: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(dir) = override_dir {
        let path = PathBuf::from(dir);
        if !path.as_os_str().is_empty() {
            return path;
        }
    }
    crate::isolation::default_data_dir()
}

/// Agent 记录中保存的本机路径（说明，原始路径）：技能目录与 adapterConfig 中 key 含 path/root 的字符串值。
/// `AppStore::saved_paths` 与旧版迁移预览共用，保证隔离越界检查口径一致。
pub(crate) fn agent_saved_paths(agents: &[AgentProfile]) -> Vec<(String, String)> {
    let mut paths = Vec::new();
    for agent in agents {
        let owner = format!("Agent {}（{}）", agent.name, agent.id);
        paths.push((format!("{owner} 技能目录"), agent.skills_path.clone()));
        if let Some(serde_json::Value::Object(config)) = &agent.adapter_config {
            for (key, value) in config {
                let key_lower = key.to_lowercase();
                if let (Some(text), true) = (
                    value.as_str(),
                    key_lower.contains("path") || key_lower.contains("root"),
                ) {
                    paths.push((format!("{owner} {key}"), text.to_string()));
                }
            }
        }
    }
    paths
}

/// 只读取隐藏名单，供不经过 `AppStore` 的资源库路径使用；文件缺失或无法解析时视为没有隐藏项。
pub(crate) fn read_hidden_agent_ids(data_dir: &Path) -> HashSet<String> {
    #[derive(Deserialize, Default)]
    #[serde(rename_all = "camelCase")]
    struct Hidden {
        #[serde(default)]
        hidden_agent_ids: HashSet<String>,
    }
    fs::read_to_string(data_dir.join("state.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Hidden>(&text).ok())
        .unwrap_or_default()
        .hidden_agent_ids
}

impl AppStore {
    pub fn new() -> AppResult<Self> {
        Self::load_from(resolve_data_dir_from(std::env::var_os(
            "SKILLS_MANAGER_DATA_DIR",
        )))
    }

    fn disk_stamp(path: &std::path::Path) -> Option<(std::time::SystemTime, u64)> {
        let meta = fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// 从指定数据目录加载状态；state.json 损坏时保留原文件并回退默认状态，绝不静默覆盖用户数据。
    fn load_from(data_dir: PathBuf) -> AppResult<Self> {
        fs::create_dir_all(&data_dir)?;
        let state_path = data_dir.join("state.json");
        let stamp = Self::disk_stamp(&state_path);
        let state = if state_path.exists() {
            let text = fs::read_to_string(&state_path)?;
            match serde_json::from_str::<AppState>(&text) {
                Ok(state) => state,
                Err(error) => {
                    // 损坏/半写文件：保留副本供恢复与排查，再以默认状态启动
                    let backup = state_path.with_extension("json.corrupt");
                    let _ = fs::rename(&state_path, &backup);
                    eprintln!(
                        "[skills_manager] state.json 解析失败（{error}），原文件已保留至 {}，将以默认状态启动",
                        backup.display()
                    );
                    AppState::default()
                }
            }
        } else {
            AppState::default()
        };
        Ok(Self {
            state: Mutex::new(state),
            last_disk_stamp: Mutex::new(stamp),
            state_path,
            data_dir,
        })
    }

    /// 获取状态锁并自动检测磁盘 `state.json` 是否被外部进程（如 MCP Server / CLI / GUI）更新。
    fn lock_synced(&self) -> AppResult<std::sync::MutexGuard<'_, AppState>> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::Message("Store lock poisoned".to_string()))?;
        if let Some(current_stamp) = Self::disk_stamp(&self.state_path) {
            let mut last_stamp = self
                .last_disk_stamp
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *last_stamp != Some(current_stamp) {
                if let Ok(text) = fs::read_to_string(&self.state_path) {
                    if let Ok(disk_state) = serde_json::from_str::<AppState>(&text) {
                        *state = disk_state;
                        *last_stamp = Some(current_stamp);
                    }
                }
            }
        }
        Ok(state)
    }

    /// 从指定数据目录加载（同机双开 / 便携实例 / 测试）。
    pub fn with_data_dir(data_dir: PathBuf) -> AppResult<Self> {
        Self::load_from(data_dir)
    }

    #[cfg(test)]
    pub fn in_memory() -> AppResult<Self> {
        // 每个实例使用独立临时目录，避免并行测试争用同一 state.json.tmp 造成 rename 竞态
        let dir = tempfile::tempdir().expect("创建测试临时目录失败");
        let data_dir = dir.path().to_path_buf();
        // 保持目录存活（泄漏 guard，由系统临时目录清理兜底）
        std::mem::forget(dir);
        Self::with_data_dir(data_dir)
    }

    fn save(&self) -> AppResult<()> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| AppError::Message("Store lock poisoned".to_string()))?;
        if state.operations.len() > MAX_OPERATION_RECORDS {
            let excess = state.operations.len() - MAX_OPERATION_RECORDS;
            state.operations.drain(0..excess);
        }
        if let Some(parent) = self.state_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(&*state)?;
        // 使用唯一临时文件名再原子替换，避免多进程/多线程并发写同一个 .tmp 冲突或产生半写损坏文件
        let tmp_path = self
            .state_path
            .with_extension(format!("json.{}.tmp", uuid::Uuid::new_v4().simple()));
        fs::write(&tmp_path, json)?;
        if let Err(err) = fs::rename(&tmp_path, &self.state_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(AppError::Io(err));
        }
        if let Ok(mut last_stamp) = self.last_disk_stamp.lock() {
            *last_stamp = Self::disk_stamp(&self.state_path);
        }
        Ok(())
    }

    pub fn backup_root(&self) -> PathBuf {
        self.data_dir.join("backups")
    }

    pub fn import_root(&self) -> PathBuf {
        self.data_dir.join("imports")
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    pub fn save_agent(&self, profile: &AgentProfile) -> AppResult<()> {
        let mut state = self.lock_synced()?;
        if let Some(existing) = state.agents.iter_mut().find(|a| a.id == profile.id) {
            *existing = profile.clone();
        } else {
            state.agents.push(profile.clone());
        }
        drop(state);
        self.save()
    }

    pub fn hidden_agent_ids(&self) -> AppResult<HashSet<String>> {
        let state = self.lock_synced()?;
        Ok(state.hidden_agent_ids.iter().cloned().collect())
    }

    /// 只把 ID 记入隐藏名单；已经隐藏时不写盘。
    pub fn hide_agent(&self, agent_id: &str) -> AppResult<()> {
        let mut state = self.lock_synced()?;
        if state.hidden_agent_ids.iter().any(|id| id == agent_id) {
            return Ok(());
        }
        state.hidden_agent_ids.push(agent_id.to_string());
        drop(state);
        self.save()
    }

    /// 只把 ID 移出隐藏名单；没有隐藏时不写盘。
    pub fn unhide_agent(&self, agent_id: &str) -> AppResult<()> {
        let mut state = self.lock_synced()?;
        if !state.hidden_agent_ids.iter().any(|id| id == agent_id) {
            return Ok(());
        }
        state.hidden_agent_ids.retain(|id| id != agent_id);
        drop(state);
        self.save()
    }

    /// 状态文件中保存的全部本机路径（说明，原始路径），供隔离运行做越界检查。
    pub fn saved_paths(&self) -> AppResult<Vec<(String, String)>> {
        let state = self.lock_synced()?;
        let mut paths = agent_saved_paths(&state.agents);
        for target in &state.managed_targets {
            paths.push((
                format!("分发目标 {} → {}", target.dir_name, target.agent_id),
                target.target_path.clone(),
            ));
        }
        for entry in &state.discovery_paths {
            paths.push((format!("discovery {}", entry.label), entry.path.clone()));
        }
        for install in &state.installs {
            paths.push((
                format!("安装记录 {} → {}", install.skill_id, install.agent_id),
                install.target_path.clone(),
            ));
        }
        for operation in &state.operations {
            let owner = format!("操作记录 #{} {}", operation.id, operation.skill_id);
            paths.push((format!("{owner} 目标"), operation.target_path.clone()));
            if let Some(backup) = &operation.backup_path {
                paths.push((format!("{owner} 备份"), backup.clone()));
            }
        }
        for source in &state.catalog_sources {
            if let Some(cache) = &source.cache_path {
                paths.push((format!("仓库源 {} 缓存", source.name), cache.clone()));
            }
            if Path::new(&source.url).is_absolute() {
                paths.push((format!("仓库源 {} 本地地址", source.name), source.url.clone()));
            }
        }
        for (dir_name, record) in &state.skill_sources {
            if Path::new(&record.source_url).is_absolute() {
                paths.push((format!("技能来源 {dir_name}"), record.source_url.clone()));
            }
        }
        if let Some(folder) = crate::sync::local_root_from_endpoint(&state.sync_config.endpoint) {
            let folder = if state.sync_config.bucket.trim().is_empty() {
                folder
            } else {
                folder.join(state.sync_config.bucket.trim())
            };
            paths.push(("同步本地目录".into(), folder.to_string_lossy().to_string()));
        }
        Ok(paths)
    }

    pub fn list_agents(&self) -> AppResult<Vec<AgentProfile>> {
        let state = self.lock_synced()?;
        let mut agents = state.agents.clone();
        agents.sort_by(|a, b| a.name.cmp(&b.name).then(a.skills_path.cmp(&b.skills_path)));
        Ok(agents)
    }

    pub fn list_install_records(&self) -> AppResult<Vec<(String, String, String, String)>> {
        let state = self.lock_synced()?;
        Ok(state.installs.iter().map(|record| (
            record.agent_id.clone(), record.skill_id.clone(), record.target_path.clone(), record.fingerprint.clone()
        )).collect())
    }

    pub fn list_managed_targets(&self) -> AppResult<Vec<ManagedTargetRecord>> {
        let state = self.lock_synced()?;
        Ok(state.managed_targets.clone())
    }

    pub fn upsert_managed_target(&self, record: ManagedTargetRecord) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.managed_targets.retain(|item| !(item.skill_key == record.skill_key && item.agent_id == record.agent_id));
            state.managed_targets.push(record);
        }
        self.save()
    }

    pub fn remove_managed_target(&self, skill_key: &str, agent_id: &str) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.managed_targets.retain(|item| !(item.skill_key == skill_key && item.agent_id == agent_id));
        }
        self.save()
    }

    pub fn list_pending_hub_skills(&self) -> AppResult<Vec<PendingHubSkill>> {
        let state = self.lock_synced()?;
        Ok(state.pending_hub_skills.clone())
    }

    pub fn add_pending_hub_skill(&self, skill: PendingHubSkill) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            if let Some(existing) = state.pending_hub_skills.iter_mut().find(|item| item.skill_key == skill.skill_key) {
                if skill.message.is_some() && existing.message != skill.message {
                    existing.message = skill.message;
                    existing.notified = false;
                    drop(state);
                    return self.save();
                }
                return Ok(());
            }
            state.pending_hub_skills.push(skill);
        }
        self.save()
    }

    pub fn acknowledge_pending_hub_skills(&self, keys: &[String]) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            for item in &mut state.pending_hub_skills {
                if keys.contains(&item.skill_key) { item.notified = true; }
            }
        }
        self.save()
    }

    pub fn dismiss_pending_hub_skill(&self, skill_key: &str) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.pending_hub_skills.retain(|item| item.skill_key != skill_key);
        }
        self.save()
    }

    pub fn installed_fingerprint(
        &self,
        agent_id: &str,
        skill_id: &str,
    ) -> AppResult<Option<String>> {
        let state = self.lock_synced()?;
        Ok(state
            .installs
            .iter()
            .find(|i| i.agent_id == agent_id && i.skill_id == skill_id)
            .map(|i| i.fingerprint.clone()))
    }

    pub fn record_install(
        &self,
        agent_id: &str,
        skill_id: &str,
        fingerprint: &str,
        target_path: &str,
        action: &str,
        backup_path: Option<&str>,
    ) -> AppResult<()> {        let mut state = self.lock_synced()?;
        let now = chrono::Utc::now().to_rfc3339();

        if let Some(existing) = state
            .installs
            .iter_mut()
            .find(|i| i.agent_id == agent_id && i.skill_id == skill_id)
        {
            existing.fingerprint = fingerprint.to_string();
            existing.target_path = target_path.to_string();
            existing.installed_at = now.clone();
        } else {
            state.installs.push(InstallRecord {
                agent_id: agent_id.to_string(),
                skill_id: skill_id.to_string(),
                fingerprint: fingerprint.to_string(),
                target_path: target_path.to_string(),
                installed_at: now.clone(),
            });
        }

        let op_id = state.next_operation_id;
        state.next_operation_id += 1;
        state.operations.push(OperationRecord {
            id: op_id,
            agent_id: agent_id.to_string(),
            skill_id: skill_id.to_string(),
            action: action.to_string(),
            target_path: target_path.to_string(),
            backup_path: backup_path.map(|s| s.to_string()),
            created_at: now,
        });

        drop(state);
        self.save()
    }

    /// 批量记录安装：一次锁内应用全部变更 + 一次 save，避免逐 agent 安装时 N 次全量重写 state.json。
    pub fn record_installs(&self, records: &[InstallRecordInput]) -> AppResult<()> {
        let mut state = self.lock_synced()?;
        let now = chrono::Utc::now().to_rfc3339();
        for record in records {
            if let Some(existing) = state
                .installs
                .iter_mut()
                .find(|i| i.agent_id == record.agent_id && i.skill_id == record.skill_id)
            {
                existing.fingerprint = record.fingerprint.clone();
                existing.target_path = record.target_path.clone();
                existing.installed_at = now.clone();
            } else {
                state.installs.push(InstallRecord {
                    agent_id: record.agent_id.clone(),
                    skill_id: record.skill_id.clone(),
                    fingerprint: record.fingerprint.clone(),
                    target_path: record.target_path.clone(),
                    installed_at: now.clone(),
                });
            }

            let op_id = state.next_operation_id;
            state.next_operation_id += 1;
            state.operations.push(OperationRecord {
                id: op_id,
                agent_id: record.agent_id.clone(),
                skill_id: record.skill_id.clone(),
                action: record.action.clone(),
                target_path: record.target_path.clone(),
                backup_path: record.backup_path.clone(),
                created_at: now.clone(),
            });
        }
        drop(state);
        self.save()
    }

    pub fn record_uninstall(
        &self,
        agent_id: &str,
        skill_id: &str,
        target_path: &str,
        backup_path: Option<&str>,
    ) -> AppResult<()> {

        let mut state = self.lock_synced()?;
        let now = chrono::Utc::now().to_rfc3339();

        state
            .installs
            .retain(|i| !(i.agent_id == agent_id && i.skill_id == skill_id));

        let op_id = state.next_operation_id;
        state.next_operation_id += 1;
        state.operations.push(OperationRecord {
            id: op_id,
            agent_id: agent_id.to_string(),
            skill_id: skill_id.to_string(),
            action: "uninstall".to_string(),
            target_path: target_path.to_string(),
            backup_path: backup_path.map(|s| s.to_string()),
            created_at: now,
        });

        drop(state);
        self.save()
    }

    pub fn last_backup(
        &self,
        agent_id: &str,
        skill_id: &str,
    ) -> AppResult<Option<(String, String)>> {
        let state = self.lock_synced()?;
        Ok(state
            .operations
            .iter()
            .rev()
            .find(|op| op.agent_id == agent_id && op.skill_id == skill_id)
            .and_then(|op| {
                op.backup_path
                    .clone()
                    .map(|backup| (op.target_path.clone(), backup))
            }))
    }

    pub fn toggle_no_full_coverage(&self, title: &str) -> AppResult<bool> {
        let mut state = self.lock_synced()?;
        let norm = crate::util::normalize_title(title);
        let existing = state
            .no_full_coverage_titles
            .iter()
            .find(|t| crate::util::normalize_title(t) == norm)
            .cloned();
        let is_now_marked = if let Some(existing_key) = existing {
            state.no_full_coverage_titles.remove(&existing_key);
            false
        } else {
            state.no_full_coverage_titles.insert(title.to_string());
            true
        };
        drop(state);
        self.save()?;
        Ok(is_now_marked)
    }

    pub fn list_no_full_coverage(&self) -> AppResult<Vec<String>> {
        let state = self.lock_synced()?;
        Ok(state.no_full_coverage_titles.iter().cloned().collect())
    }

    pub fn toggle_no_full_coverage_mcp(&self, title: &str) -> AppResult<bool> {
        let mut state = self.lock_synced()?;
        let is_now_marked = if state.no_full_coverage_mcp_titles.contains(title) {
            state.no_full_coverage_mcp_titles.remove(title);
            false
        } else {
            state.no_full_coverage_mcp_titles.insert(title.to_string());
            true
        };
        drop(state);
        self.save()?;
        Ok(is_now_marked)
    }

    pub fn list_no_full_coverage_mcp(&self) -> AppResult<Vec<String>> {
        let state = self.lock_synced()?;
        Ok(state.no_full_coverage_mcp_titles.iter().cloned().collect())
    }

    pub fn set_skill_tags(&self, title: &str, tags: Vec<String>) -> AppResult<Vec<String>> {
        let key = crate::util::normalize_title(title);
        if key.is_empty() {
            return Err(AppError::Message("Skill 标题不能为空。".to_string()));
        }
        let tags = sanitize_tags(tags)?;
        let mut state = self.lock_synced()?;
        if tags.is_empty() {
            state.skill_tags.remove(&key);
        } else {
            state.skill_tags.insert(key, tags.clone());
        }
        drop(state);
        self.save()?;
        Ok(tags)
    }

    pub fn list_skill_tags(&self, title: &str) -> AppResult<Vec<String>> {
        let state = self.lock_synced()?;
        Ok(state
            .skill_tags
            .get(&crate::util::normalize_title(title))
            .cloned()
            .unwrap_or_default())
    }

    pub fn set_agent_tags(&self, agent_id: &str, tags: Vec<String>) -> AppResult<Vec<String>> {
        let key = agent_id.trim();
        if key.is_empty() {
            return Err(AppError::Message("Agent ID 不能为空。".to_string()));
        }
        let tags = sanitize_tags(tags)?;
        let mut state = self.lock_synced()?;
        if tags.is_empty() {
            state.agent_tags.remove(key);
        } else {
            state.agent_tags.insert(key.to_string(), tags.clone());
        }
        drop(state);
        self.save()?;
        Ok(tags)
    }

    pub fn list_agent_tags(&self, agent_id: &str) -> AppResult<Vec<String>> {
        let state = self.lock_synced()?;
        Ok(state
            .agent_tags
            .get(agent_id.trim())
            .cloned()
            .unwrap_or_default())
    }

    pub fn save_catalog_source(&self, source: &CatalogSource) -> AppResult<()> {
        let mut state = self.lock_synced()?;
        if let Some(existing) = state
            .catalog_sources
            .iter_mut()
            .find(|item| item.id == source.id)
        {
            *existing = source.clone();
        } else {
            state.catalog_sources.push(source.clone());
        }
        drop(state);
        self.save()
    }

    pub fn list_catalog_sources(&self) -> AppResult<Vec<CatalogSource>> {
        let state = self.lock_synced()?;
        let mut sources = state.catalog_sources.clone();
        sources.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(sources)
    }

    // ── 同步相关访问器 ────────────────────────────────────────────────

    /// 返回本机设备 id；为空时生成并持久化。设备 id 一经生成不再变化。
    pub fn ensure_device_id(&self) -> AppResult<String> {
        let existing = {
            let state = self.lock_synced()?;
            state.device_id.clone()
        };
        if !existing.trim().is_empty() {
            return Ok(existing);
        }
        let generated = format!("device-{}", uuid::Uuid::new_v4().simple());
        {
            let mut state = self.lock_synced()?;
            state.device_id = generated.clone();
        }
        self.save()?;
        Ok(generated)
    }

    pub fn device_name(&self) -> AppResult<String> {
        let state = self.lock_synced()?;
        Ok(state.device_name.clone())
    }

    pub fn set_device_name(&self, name: &str) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.device_name = name.trim().to_string();
        }
        self.save()
    }

    pub fn sync_config(&self) -> AppResult<SyncConfig> {
        let state = self.lock_synced()?;
        Ok(state.sync_config.clone())
    }

    pub fn set_sync_config(&self, config: &SyncConfig) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.sync_config = config.clone();
        }
        self.save()
    }

    pub fn sync_skill_state(&self, key: &str) -> AppResult<Option<SyncSkillState>> {
        let state = self.lock_synced()?;
        Ok(state.sync_skill_state.get(key).cloned())
    }

    pub fn set_sync_skill_state(&self, key: &str, value: SyncSkillState) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.sync_skill_state.insert(key.to_string(), value);
        }
        self.save()
    }

    pub fn list_sync_skill_state(&self) -> AppResult<HashMap<String, SyncSkillState>> {
        let state = self.lock_synced()?;
        Ok(state.sync_skill_state.clone())
    }

    pub fn sync_conflicts(&self) -> AppResult<Vec<SyncConflict>> {
        let state = self.lock_synced()?;
        Ok(state.sync_conflicts.clone())
    }

    pub fn set_sync_conflicts(&self, conflicts: Vec<SyncConflict>) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.sync_conflicts = conflicts;
        }
        self.save()
    }

    pub fn sync_last_error(&self) -> AppResult<Option<String>> {
        let state = self.lock_synced()?;
        Ok(state.sync_last_error.clone())
    }

    pub fn set_sync_last_error(&self, error: Option<&str>) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.sync_last_error = error.map(|value| value.to_string());
        }
        self.save()
    }

    pub fn sync_last_run_at(&self) -> AppResult<Option<String>> {
        let state = self.lock_synced()?;
        Ok(state.sync_last_run_at.clone())
    }

    pub fn set_sync_last_run_at(&self, value: Option<String>) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.sync_last_run_at = value;
        }
        self.save()
    }

    pub fn skill_source(&self, dir_name: &str) -> AppResult<Option<SkillSourceRecord>> {
        let state = self.lock_synced()?;
        Ok(state.skill_sources.get(dir_name).cloned())
    }

    pub fn set_skill_source(&self, dir_name: &str, record: SkillSourceRecord) -> AppResult<()> {
        {
            let mut state = self.lock_synced()?;
            state.skill_sources.insert(dir_name.to_string(), record);
        }
        self.save()
    }
}

fn sanitize_tags(tags: Vec<String>) -> AppResult<Vec<String>> {
    let mut seen = HashSet::new();
    let mut cleaned = Vec::new();
    for tag in tags {
        let trimmed = tag.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.chars().count() > 32 {
            return Err(AppError::Message(format!(
                "标签不能超过 32 个字符: {}",
                trimmed
            )));
        }
        let normalized = trimmed.to_lowercase();
        if seen.insert(normalized) {
            cleaned.push(trimmed.to_string());
        }
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        AgentType, CatalogSource, CatalogSourceKind, SyncConflict, SyncConflictKind,
    };

    #[test]
    fn saves_and_lists_agents() {
        let store = AppStore::in_memory().unwrap();
        let profile = AgentProfile {
            id: "test-1".into(),
            name: "Test Agent".into(),
            agent_type: AgentType::Custom,
            skills_path: "/tmp/test".into(),
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: false,
        };
        store.save_agent(&profile).unwrap();
        let agents = store.list_agents().unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "test-1");
    }

    #[test]
    fn state_without_a_hidden_list_loads_as_nothing_hidden() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("state.json"),
            r#"{"agents":[{"id":"a","name":"A","type":"custom","skillsPath":"/a"}],"agentTags":{"a":["x"]}}"#,
        )
        .unwrap();
        let store = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
        assert!(store.hidden_agent_ids().unwrap().is_empty());
        assert!(read_hidden_agent_ids(dir.path()).is_empty());
        assert_eq!(store.list_agents().unwrap().len(), 1);

        store.hide_agent("a").unwrap();
        assert!(read_hidden_agent_ids(dir.path()).contains("a"));
        let reloaded = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
        assert!(reloaded.hidden_agent_ids().unwrap().contains("a"));
    }

    #[test]
    fn hiding_keeps_agent_installs_targets_and_tags() {
        let store = AppStore::in_memory().unwrap();
        let profile = AgentProfile {
            id: "test-1".into(),
            name: "Test".into(),
            agent_type: AgentType::Custom,
            skills_path: "/tmp/test".into(),
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: false,
        };
        store.save_agent(&profile).unwrap();
        store
            .record_install("test-1", "skill-a", "fp1", "/target", "installed", None)
            .unwrap();
        store
            .upsert_managed_target(ManagedTargetRecord {
                skill_key: "skill-a".into(),
                dir_name: "skill-a".into(),
                agent_id: "test-1".into(),
                target_path: "/target".into(),
                method: "copy".into(),
                fingerprint: "fp1".into(),
            })
            .unwrap();
        store.set_agent_tags("test-1", vec!["工作".into()]).unwrap();
        let without_list = || {
            let text = fs::read_to_string(&store.state_path).unwrap();
            let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
            let hidden = value["hiddenAgentIds"].take();
            (value, hidden)
        };
        let (before, _) = without_list();

        store.hide_agent("test-1").unwrap();
        store.hide_agent("test-1").unwrap();
        assert_eq!(
            without_list(),
            (before.clone(), serde_json::json!(["test-1"]))
        );
        store.unhide_agent("test-1").unwrap();
        store.unhide_agent("test-1").unwrap();
        assert_eq!(without_list(), (before, serde_json::json!([])));
    }

    #[test]
    fn records_and_queries_install() {
        let store = AppStore::in_memory().unwrap();
        store
            .record_install("a1", "s1", "fp123", "/target/path", "installed", None)
            .unwrap();
        assert_eq!(
            store.installed_fingerprint("a1", "s1").unwrap(),
            Some("fp123".to_string())
        );
    }

    #[test]
    fn saves_and_lists_catalog_sources() {
        let store = AppStore::in_memory().unwrap();
        let source = CatalogSource {
            id: "custom-demo".into(),
            name: "Custom Demo".into(),
            url: "https://example.com/demo.git".into(),
            kind: CatalogSourceKind::Custom,
            icon: "custom".into(),
            enabled: true,
            last_refreshed_at: None,
            cache_path: None,
        };

        store.save_catalog_source(&source).unwrap();

        let sources = store.list_catalog_sources().unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].id, "custom-demo");
    }

    #[test]
    fn saves_sanitized_skill_tags_by_normalized_title() {
        let store = AppStore::in_memory().unwrap();

        store
            .set_skill_tags(
                "  Demo Skill  ",
                vec![
                    " AI ".to_string(),
                    "ai".to_string(),
                    "".to_string(),
                    "中文标签".to_string(),
                ],
            )
            .unwrap();

        let tags = store.list_skill_tags("demo skill").unwrap();
        assert_eq!(tags, vec!["AI".to_string(), "中文标签".to_string()]);
    }

    #[test]
    fn saves_sanitized_agent_tags_by_agent_id() {
        let store = AppStore::in_memory().unwrap();

        store
            .set_agent_tags(
                "agent-1",
                vec![
                    " 生产力 ".to_string(),
                    "生产力".to_string(),
                    "".to_string(),
                    "AI".to_string(),
                ],
            )
            .unwrap();

        let tags = store.list_agent_tags("agent-1").unwrap();
        assert_eq!(tags, vec!["生产力".to_string(), "AI".to_string()]);
    }

    #[test]
    fn rejects_agent_tags_longer_than_thirty_two_chars() {
        let store = AppStore::in_memory().unwrap();

        let result = store.set_agent_tags("agent-1", vec!["a".repeat(33)]);

        assert!(result.is_err());
    }

    #[test]
    fn empty_agent_tags_clear_existing_tags() {
        let store = AppStore::in_memory().unwrap();
        store
            .set_agent_tags("agent-1", vec!["测试".to_string()])
            .unwrap();

        store.set_agent_tags("agent-1", Vec::new()).unwrap();

        assert!(store.list_agent_tags("agent-1").unwrap().is_empty());
    }

    #[test]
    fn save_is_atomic_and_round_trips_through_disk() {
        let dir = tempfile::tempdir().unwrap();
        let store = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
        let profile = AgentProfile {
            id: "test-atomic".into(),
            name: "Atomic Agent".into(),
            agent_type: AgentType::Custom,
            skills_path: "/tmp/test".into(),
            adapter_config: None,
            user_tags: Vec::new(),
            supports_universal: false,
        };
        store.save_agent(&profile).unwrap();

        // 新实例应从磁盘重新加载到数据
        let reloaded = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
        let agents = reloaded.list_agents().unwrap();
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "test-atomic");
        // 无残留临时文件
        assert!(!dir.path().join("state.json.tmp").exists());
    }

    #[test]
    fn device_id_is_generated_once_and_stable() {
        let store = AppStore::in_memory().unwrap();
        let first = store.ensure_device_id().unwrap();
        assert!(first.starts_with("device-"));
        assert_eq!(store.ensure_device_id().unwrap(), first);
    }

    #[test]
    fn resolve_data_dir_honors_override() {
        let custom = PathBuf::from("D:/tmp/skills-manager-device-b");
        assert_eq!(
            resolve_data_dir_from(Some(custom.clone().into_os_string())),
            custom
        );
        let fallback = resolve_data_dir_from(Some(std::ffi::OsString::new()));
        // 整套测试在隔离环境里跑时，默认位置改在隔离根内；两种环境都要精确落点。
        match crate::isolation::root() {
            Some(root) => assert_eq!(fallback, root.join("data")),
            None => assert!(fallback.ends_with("skill-sync-manager")),
        }
        let explicit = resolve_data_dir_from(Some(std::ffi::OsString::from("E:/x")));
        assert_eq!(explicit, PathBuf::from("E:/x"));
    }

    #[test]
    fn sync_fields_persist_and_recover_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
            store.ensure_device_id().unwrap();
            store.set_device_name("win-desktop").unwrap();
            store
                .set_sync_config(&SyncConfig {
                    enabled: true,
                    endpoint: "https://openlist.example/s3".into(),
                    bucket: "skills".into(),
                    ..SyncConfig::default()
                })
                .unwrap();
            store
                .set_sync_skill_state(
                    "demo skill",
                    SyncSkillState {
                        last_merged_hash: Some("abc".into()),
                        last_synced_at: Some("2026-09-11T00:00:00Z".into()),
                    },
                )
                .unwrap();
            store
                .set_sync_conflicts(vec![SyncConflict {
                    skill_id: "demo skill".into(),
                    name: "Demo Skill".into(),
                    dir_name: "demo-skill".into(),
                    local_hash: Some("local".into()),
                    remote_hash: Some("remote".into()),
                    remote_device_id: "device-mac".into(),
                    kind: SyncConflictKind::BothModified,
                    detected_at: "2026-09-11T00:00:00Z".into(),
                }])
                .unwrap();
            store.set_sync_last_error(Some("offline")).unwrap();
        }

        let reloaded = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
        assert_eq!(reloaded.device_name().unwrap(), "win-desktop");
        assert_eq!(reloaded.sync_config().unwrap().bucket, "skills");
        assert!(reloaded.sync_config().unwrap().enabled);
        let state = reloaded.sync_skill_state("demo skill").unwrap().unwrap();
        assert_eq!(state.last_merged_hash.as_deref(), Some("abc"));
        let conflicts = reloaded.sync_conflicts().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind, SyncConflictKind::BothModified);
        assert_eq!(reloaded.sync_last_error().unwrap().as_deref(), Some("offline"));
    }

    #[test]
    fn corrupt_state_file_is_backed_up_not_lost() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("state.json"), "{ not valid json !!!").unwrap();

        let store = AppStore::with_data_dir(dir.path().to_path_buf()).unwrap();
        assert!(store.list_agents().unwrap().is_empty());
        // 原文件被保留而非覆盖
        assert!(dir.path().join("state.json.corrupt").exists());
        assert!(!dir.path().join("state.json").exists());
    }
}
