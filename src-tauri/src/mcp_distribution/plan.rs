//! 预览：每个「服务＝目标」要改哪个配置文件、改成什么，能不能改，为什么。

use super::*;
use crate::{
    mcp_config_file,
    mcp_library::Resolved,
    mcp_spec::{Endpoint, McpDecl},
};

/// 预览里的一项，和执行它要用的内容。
pub(super) struct Step {
    pub item: McpDistributionItem,
    pub work: Option<Work>,
}

pub(super) struct Work {
    pub path: PathBuf,
    pub dialect: &'static Dialect,
    /// 会用 `<文件>.lock` 互斥的工具名。
    pub locked_by: Option<String>,
    /// 本程序在这个文件里写这个条目时留下的记录。
    pub record: Option<McpInstallRecord>,
    /// 为空时是移除。
    pub write: Option<Write>,
}

pub(super) struct Write {
    /// 密钥和本机路径已换成真实值：只能写进配置文件，不能进预览、报错和日志。
    pub config: McpServerConfig,
    pub secret_fields: Vec<String>,
    pub source_fingerprint: String,
    /// 写在工具不读的旧位置上的条目，写好新的之后清掉。
    pub moved_from: Option<McpInstallRecord>,
}

pub(super) struct Planner<'a> {
    service: &'a AppService,
    stored: &'a [StoredServer],
    agents: Vec<AgentProfile>,
    records: Vec<McpInstallRecord>,
    local: LocalFile,
    /// 装了的内置工具，包括已隐藏的：它们照样会读共用的配置。
    present: Vec<AgentType>,
}

enum Stop {
    Blocked(String),
    Failed(AppError),
}

impl From<AppError> for Stop {
    fn from(error: AppError) -> Self {
        Self::Failed(error)
    }
}

fn blocked<T>(reason: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Blocked(reason.into()))
}

impl<'a> Planner<'a> {
    pub fn new(service: &'a AppService, stored: &'a [StoredServer]) -> AppResult<Self> {
        let everyone = service.list_agents_with(true)?;
        Ok(Self {
            service,
            stored,
            agents: service.list_agents()?,
            records: read_records(&service.data_dir())?.installs,
            local: mcp_library::read_local_file(&service.data_dir())?,
            present: everyone.into_iter().map(|agent| agent.agent_type).collect(),
        })
    }

    pub fn install(&self, pair: &PairRequest) -> AppResult<Step> {
        let server = mcp_library::find_stored(self.stored, &pair.server)
            .expect("normalize_request 已检查目标服务");
        let mut item = self.item(pair, "install");
        item.cause = format!("新安装：{} 尚未配置 {}", item.target_name, server.name);
        self.finish(item, |item| self.plan_install(item, server))
    }

    pub fn remove(&self, pair: &PairRequest) -> AppResult<Step> {
        let mut item = self.item(pair, "remove");
        item.cause = format!("移除：请求从 {} 移除 {}", item.target_name, item.server);
        item.default_selected = false;
        self.finish(item, |item| self.plan_remove(item))
    }

    fn item(&self, pair: &PairRequest, action: &str) -> McpDistributionItem {
        McpDistributionItem {
            id: format!("{}@{}", pair.server, pair.target),
            server: pair.server.clone(),
            target: pair.target.clone(),
            target_name: mcp_spec::target_name(&pair.target),
            agent_id: None,
            config_path: None,
            format: None,
            action: action.to_string(),
            status: "ready".to_string(),
            cause: String::new(),
            reason: None,
            missing_secrets: Vec::new(),
            missing_local_paths: Vec::new(),
            entry: None,
            launch: None,
            notes: Vec::new(),
            warning: None,
            plaintext_fields: Vec::new(),
            observed: "absent".to_string(),
            selectable: true,
            default_selected: true,
            backup: None,
            result: None,
            result_reason: None,
        }
    }

    fn finish(
        &self,
        mut item: McpDistributionItem,
        plan: impl FnOnce(&mut McpDistributionItem) -> Result<Option<Work>, Stop>,
    ) -> AppResult<Step> {
        let work = match plan(&mut item) {
            Ok(work) => work,
            Err(Stop::Failed(error)) => return Err(error),
            Err(Stop::Blocked(reason)) => {
                item.status = "blocked".to_string();
                item.reason = Some(reason);
                None
            }
        };
        if work.is_none() {
            item.selectable = false;
            item.default_selected = false;
            item.launch = None;
        }
        Ok(Step { item, work })
    }

    /// 目标对应的 Harness 和它的那份配置。
    fn endpoint(&self, item: &mut McpDistributionItem) -> Result<(&AgentProfile, Endpoint), Stop> {
        let kind = item.target.split('.').next().unwrap_or(&item.target);
        let owner = |agent: &&AgentProfile| match item.target.strip_prefix("custom:") {
            Some(id) => agent.id == id,
            None => agent.agent_type != AgentType::Custom && agent.agent_type.as_str() == kind,
        };
        let Some(agent) = self.agents.iter().find(owner) else {
            let hidden = crate::library_install::hidden_reason(&self.service.locations()?, kind);
            return blocked(
                hidden.unwrap_or_else(|| format!("本机没有配置 Harness {}", item.target_name)),
            );
        };
        if !agent.name.trim().is_empty() {
            item.target_name = agent.name.clone();
        }
        let endpoints = mcp_spec::endpoints(agent).or_else(|error| blocked(error.to_string()))?;
        let endpoint = endpoints
            .into_iter()
            .find(|endpoint| endpoint.target == item.target);
        let reason = match &endpoint {
            Some(endpoint) => {
                item.target_name = endpoint.name.clone();
                endpoint.readonly()
            }
            None => Some(match mcp_spec::declared(&agent.agent_type) {
                Some(McpDecl::Unverified { why, .. } | McpDecl::Excluded(why)) => why,
                Some(McpDecl::Files(_)) => "无法确定配置文件的位置",
                None => return blocked("自定义 Harness 未填写 MCP 配置路径与格式"),
            }),
        };
        match (endpoint, reason) {
            (Some(endpoint), None) => {
                item.agent_id = Some(agent.id.clone());
                Ok((agent, endpoint))
            }
            (_, reason) => blocked(format!(
                "暂不支持写入 {} 的 MCP 配置：{}",
                item.target_name,
                reason.unwrap_or_default()
            )),
        }
    }

    /// 本程序为这个服务和目标留下的写入记录。
    fn records_of(&self, item: &McpDistributionItem) -> Vec<&McpInstallRecord> {
        let ours = |record: &&McpInstallRecord| {
            record.server.to_lowercase() == item.server.to_lowercase()
                && record.target == item.target
                && Some(&record.agent_id) == item.agent_id.as_ref()
        };
        self.records.iter().filter(ours).collect()
    }

    fn plan_install(
        &self,
        item: &mut McpDistributionItem,
        server: &StoredServer,
    ) -> Result<Option<Work>, Stop> {
        let (agent, endpoint) = self.endpoint(item)?;
        let dialect = endpoint.dialect;
        let records = self.records_of(item);
        let at = |path: &Path| {
            let path = path.to_string_lossy();
            records
                .iter()
                .find(|record| record.config_path == path)
                .copied()
        };
        // 本程序写过、条目也还在的那个文件优先，否则写进新条目该去的文件。
        let holds = |path: &&PathBuf| {
            let text = mcp_config_file::read(path).ok().flatten();
            let entry =
                text.and_then(|text| mcp_config_edit::read(dialect, &text, &server.name).ok());
            at(path).is_some() && entry.flatten().is_some()
        };
        let path = endpoint
            .files
            .iter()
            .find(holds)
            .unwrap_or(&endpoint.path)
            .clone();
        let record = at(&path);
        item.config_path = Some(path.to_string_lossy().to_string());
        item.format = Some(dialect.name.to_string());
        if !contained_in_isolation(&path) {
            return blocked("配置文件路径不在隔离根目录内，未写入");
        }
        if agent.agent_type == AgentType::Custom {
            crate::custom_harness::check_mcp_file_matches_format(agent)
                .or_else(|error| blocked(error.to_string()))?;
        }
        let current = mcp_config_file::read(&path)
            .or_else(|error| blocked(format!("配置文件不可读，未改动：{error}")))?;
        let secret_fields = record.map(|record| record.secret_fields.as_slice());
        item.observed = observe(dialect, current.as_deref(), &server.name, secret_fields)?;
        let name = item.target_name.clone();
        if current.is_none() && !is_installed(&agent.agent_type) {
            return blocked(format!("没有检测到已安装的 {name}，不新建配置文件"));
        }
        let text = current.clone().unwrap_or_default();
        let surface = endpoint.surface;
        let old_file = surface.and_then(|surface| surface.migrates_from);
        if let Some(old_file) = old_file.filter(|_| current.is_none()) {
            let old = mcp_config_file::read(&path.with_file_name(old_file));
            let old = mcp_config_edit::read_all(dialect, &old.ok().flatten().unwrap_or_default());
            if old.is_ok_and(|entries| !entries.is_empty()) {
                return blocked(format!(
                    "{name} 还没把旧配置 {old_file} 里的 MCP 服务搬到 {}；先启动一次新版再写入",
                    file_name(&path)
                ));
            }
        }
        if surface.is_some_and(|surface| surface.strict) && !crate::json_edit::is_plain(&text) {
            return blocked(format!(
                "{name} 只认标准 JSON，文件里有注释或多余的逗号，它自己也读不了；先改好再写入"
            ));
        }
        let existing = mcp_config_edit::read(dialect, &text, &server.name)
            .or_else(|error| blocked(format!("配置文件无法解析，未改动：{error}")))?;
        let entry = existing
            .as_ref()
            .map(|entry| mcp_config_edit::normalized(dialect, &entry.config));
        let shown = |fields: &[String]| -> AppResult<String> {
            let config = config_from_stored(&masked_server(server, fields))?;
            let dialect = mcp_dialect::effective(dialect, &text);
            Ok(mcp_config_edit::render(dialect, &server.name, &config))
        };
        item.entry = Some(shown(&[])?);
        let source_fingerprint = source_fingerprint(server, dialect.name, &self.local)?;
        let mut before = None;
        match (record, &entry) {
            (None, None) => {}
            (None, Some(_)) => {
                return blocked(format!(
                    "配置文件中已有同名条目「{}」，不是本程序写入，保持不变",
                    server.name
                ));
            }
            (Some(_), None) => item.cause = "重新写入：条目已不在配置文件中".to_string(),
            (Some(record), Some(entry)) => {
                if !is_untouched(entry, record, dialect)? {
                    return blocked("条目在本程序写入后被修改，不覆盖");
                }
                let mut masked = entry.clone();
                mask_entry(&mut masked, &record.secret_fields);
                before = Some(masked);
                let refilled =
                    refilled_at_after_write(&self.local, &server.name, &record.written_at);
                item.action = "update".to_string();
                if source_fingerprint != record.source_fingerprint {
                    item.cause = "更新：资源库配置已变化".to_string();
                } else if let Some(filled_at) = refilled {
                    item.cause = format!(
                        "重写：本机重新填写了密钥或本机路径（填写于 {filled_at}，晚于上次写入 {}），需要重写配置",
                        record.written_at
                    );
                } else {
                    item.action = "keep".to_string();
                    item.status = "unchanged".to_string();
                    item.cause = "已是最新：配置与本程序写入记录一致".to_string();
                }
            }
        }
        let keeping = item.action == "keep";

        let secrets = self.service.secrets.as_ref();
        let config = match mcp_library::resolve_stored(server, secrets, &self.local)? {
            Resolved::Ready(config) => config,
            Resolved::Missing { .. } if keeping => return Ok(None),
            Resolved::Missing {
                secrets,
                local_paths,
            } => {
                let fields = [secrets.as_slice(), &local_paths].concat().join("、");
                item.status = "pendingFill".to_string();
                item.reason = Some(format!(
                    "待补填：{fields}；用 library-mcp-fill 在本机补填后重新预览"
                ));
                item.missing_secrets = secrets;
                item.missing_local_paths = local_paths;
                return Ok(None);
            }
        };
        if !keeping {
            if surface.is_some_and(|surface| surface.reserved.contains(&server.name.as_str())) {
                return blocked(format!(
                    "{} 是 {name} 的保留名，写了也不会加载；请换个名字",
                    server.name
                ));
            }
            if let Some(reason) = mcp_config_edit::refusal(dialect, &text, &config) {
                return blocked(reason);
            }
            for other in endpoint.files.iter().filter(|other| **other != path) {
                let text = mcp_config_file::read(other)
                    .ok()
                    .flatten()
                    .unwrap_or_default();
                if mcp_config_edit::read(dialect, &text, &server.name).is_ok_and(|e| e.is_some()) {
                    let [a, b] = [&path, other].map(|path| file_name(path));
                    return blocked(format!(
                        "{name} 会把 {a} 和 {b} 合并着读，{b} 里已有同名条目"
                    ));
                }
            }
        }
        let fitted = mcp_config_edit::fit(dialect, &config, &|name| std::env::var(name).ok());
        if !fitted.unset.is_empty() {
            let (fields, names): (Vec<_>, Vec<_>) = fitted.unset.into_iter().unzip();
            let why = format!(
                "{name} 不会展开 {} 里的环境变量引用，本机又没有设置 {}",
                listed(fields),
                listed(names)
            );
            if keeping {
                item.notes.push(format!("{why}，这个服务现在用不了"));
                return Ok(None);
            }
            return blocked(format!("{why}，没法写入真实值"));
        }
        if keeping {
            // 资源库没变，但写法或真实值已经和文件里的不一样，例如旧版写下的引用工具并不认。
            let next = mcp_config_edit::upsert(dialect, &text, &server.name, &fitted.config);
            if next.map_or(true, |next| next == text) {
                return Ok(None);
            }
            item.action = "update".to_string();
            item.status = "ready".to_string();
            item.cause = "重写：条目的写法或密钥和现在要写的不一致".to_string();
        }
        if !fitted.plaintext.is_empty() {
            item.warning = Some(format!(
                "将明文写入密钥到配置文件：{name} 不会展开 {} 里的环境变量引用，勾选后会写入 {} 的真实值",
                listed(fitted.plaintext.clone()),
                listed(fitted.variables)
            ));
            item.default_selected = false;
        }
        item.plaintext_fields = fitted.plaintext;
        item.entry = Some(shown(&item.plaintext_fields)?);
        item.launch = Some(serde_json::json!({
            "before": before,
            "after": launch_after(&masked_server(server, &item.plaintext_fields), &self.local),
        }));

        let retired = endpoint.retired();
        let old = records.iter().find(|record| {
            record.config_path != path.to_string_lossy()
                && retired
                    .iter()
                    .any(|path| record.config_path == path.to_string_lossy())
        });
        if current.is_none() {
            item.notes.push(format!("会新建 {}", path.display()));
        }
        if let Some(old) = old {
            item.notes.push(format!(
                "{name} 不读 {}，会改写到 {}，并清掉旧位置的条目",
                old.config_path,
                path.display()
            ));
        }
        if existing.is_some_and(|entry| entry.config.disabled) {
            item.notes
                .push(format!("这个服务在 {name} 里是停用的，更新后仍然停用"));
        }
        let sse = config.transport == McpTransport::Sse;
        self.note_readers(item, &endpoint, &path, sse);
        // 2.x 的结构前面已经拦住；旧结构的文件 2.x 也会读。
        if sse && dialect.name == mcp_dialect::OPENCODE.name {
            item.notes
                .push("OpenCode 2.x 不支持 SSE，只有 1.x 能连上".to_string());
        }
        let mut secret_fields = server.secrets.clone();
        let plaintext = item.plaintext_fields.iter();
        secret_fields.extend(
            plaintext
                .filter(|field| !server.secrets.contains(field))
                .cloned(),
        );
        Ok(Some(Work {
            locked_by: endpoint.locked_by(&path),
            path,
            dialect,
            record: record.cloned(),
            write: Some(Write {
                config: fitted.config,
                secret_fields,
                source_fingerprint,
                moved_from: old.map(|old| (*old).clone()),
            }),
        }))
    }

    fn plan_remove(&self, item: &mut McpDistributionItem) -> Result<Option<Work>, Stop> {
        let (agent, endpoint) = self.endpoint(item)?;
        let records = self.records_of(item);
        let current = endpoint.path.to_string_lossy().to_string();
        let record = records
            .iter()
            .find(|record| record.config_path == current)
            .or_else(|| records.first());
        let path = PathBuf::from(record.map_or(&current, |record| &record.config_path));
        let dialect = record
            .filter(|record| record.format != endpoint.dialect.name)
            .and_then(|record| mcp_dialect::named(&record.format))
            .unwrap_or(endpoint.dialect);
        item.config_path = Some(path.to_string_lossy().to_string());
        item.format = Some(dialect.name.to_string());
        if !contained_in_isolation(&path) {
            return blocked("配置文件路径不在隔离根目录内，未移除");
        }
        if agent.agent_type == AgentType::Custom && path == endpoint.path {
            crate::custom_harness::check_mcp_file_matches_format(agent)
                .or_else(|error| blocked(error.to_string()))?;
        }
        let Some(record) = record.map(|record| (*record).clone()) else {
            return blocked("本程序没有写入过该条目，不移除");
        };
        item.server = record.server.clone();
        item.cause = format!("移除：请求从 {} 移除 {}", item.target_name, item.server);
        let text = mcp_config_file::read(&path)
            .or_else(|error| blocked(format!("配置文件不可读，未移除：{error}")))?;
        let secret_fields = Some(record.secret_fields.as_slice());
        item.observed = observe(dialect, text.as_deref(), &item.server, secret_fields)?;
        let entry = mcp_config_edit::read(dialect, &text.unwrap_or_default(), &item.server)
            .or_else(|error| blocked(format!("配置文件无法解析，未改动：{error}")))?;
        match entry {
            None => item.cause = "条目已不在配置文件中，只清除写入记录".to_string(),
            Some(entry) => {
                let mut entry = mcp_config_edit::normalized(dialect, &entry.config);
                if !is_untouched(&entry, &record, dialect)? {
                    return blocked("条目在本程序写入后被修改，不移除");
                }
                self.note_readers(item, &endpoint, &path, entry.transport == "sse");
                mask_entry(&mut entry, &record.secret_fields);
                item.launch = Some(serde_json::json!({"before": entry, "after": null}));
            }
        }
        Ok(Some(Work {
            locked_by: endpoint.locked_by(&path),
            path,
            dialect,
            record: Some(record),
            write: None,
        }))
    }

    /// 别的工具也会读这个文件时，写明会一起变化。
    fn note_readers(
        &self,
        item: &mut McpDistributionItem,
        endpoint: &Endpoint,
        path: &Path,
        sse: bool,
    ) {
        let readers = endpoint.surface.map_or(&[][..], |surface| surface.readers);
        let names: Vec<String> = readers
            .iter()
            .filter(|reader| self.present.contains(&reader.agent_type))
            .filter(|reader| reader.file.map_or(true, |file| file == file_name(path)))
            .filter(|reader| reader.sse || !sse)
            .map(|reader| mcp_spec::target_name(reader.agent_type.as_str()))
            .collect();
        if !names.is_empty() {
            item.notes
                .push(format!("{} 也会读这份配置，会一起变化", names.join("、")));
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}

fn listed(mut names: Vec<String>) -> String {
    let mut seen = BTreeSet::new();
    names.retain(|name| seen.insert(name.clone()));
    names.join("、")
}

/// 内置工具有没有安装痕迹；自定义工具由用户登记，总算装了。
fn is_installed(agent_type: &AgentType) -> bool {
    crate::harness::location_for(agent_type).map_or(true, |location| {
        location.traces.iter().any(|trace| trace.exists())
    })
}

/// 条目还是本程序上次写下的样子；停用状态和其他用户字段不算。
pub(super) fn is_untouched(
    entry: &NormalizedMcpEntry,
    record: &McpInstallRecord,
    dialect: &Dialect,
) -> AppResult<bool> {
    let fingerprint = masked_entry_fingerprint(entry, &record.secret_fields, dialect.name)?;
    Ok(fingerprint == record.entry_fingerprint)
}

/// 预览依据的内容：这份配置里有哪些服务，本程序的条目写成什么样。文件别处的改动不影响它；
/// 密钥只以占位参与。`secret_fields` 为空时，同名条目不是本程序写的。
pub(super) fn observe(
    dialect: &'static Dialect,
    text: Option<&str>,
    name: &str,
    secret_fields: Option<&[String]>,
) -> AppResult<String> {
    let Some(text) = text else {
        return Ok("absent".to_string());
    };
    let Ok(entries) = mcp_config_edit::read_all(dialect, text) else {
        return Ok("unreadable".to_string());
    };
    let mut names: Vec<&str> = entries
        .iter()
        .map(|entry| entry.config.name.as_str())
        .collect();
    names.sort_unstable();
    let entry = mcp_config_edit::read(dialect, text, name).ok().flatten();
    let entry = entry.map(|entry| {
        let mut shown = mcp_config_edit::normalized(dialect, &entry.config);
        match secret_fields {
            Some(fields) => {
                mask_entry(&mut shown, fields);
                serde_json::json!({"entry": shown, "disabled": entry.config.disabled})
            }
            None => "foreign".into(),
        }
    });
    let fingerprint = crate::hash::stable_fingerprint(&serde_json::json!({
        "structure": std::ptr::eq(mcp_dialect::effective(dialect, text), dialect),
        "servers": names,
        "entry": entry,
    }))?;
    Ok(format!("sha256:{fingerprint}"))
}

/// 把要明文写入的字段换成占位，预览和申请里只显示占位。
fn masked_server(server: &StoredServer, fields: &[String]) -> StoredServer {
    let mut shown = server.clone();
    for field in fields {
        let mask = format!("<secret:{field}>");
        match field.split_once('.') {
            Some(("env", name)) => drop(shown.env.insert(name.to_string(), mask)),
            Some(("headers", name)) => drop(shown.headers.insert(name.to_string(), mask)),
            _ if field == "command" => shown.command = Some(mask),
            _ if field == "url" => shown.url = Some(mask),
            _ => {
                let index = field.trim_start_matches("args[").trim_end_matches(']');
                let arg = index
                    .parse()
                    .ok()
                    .and_then(|index: usize| shown.args.get_mut(index));
                if let Some(arg) = arg {
                    *arg = mask;
                }
            }
        }
    }
    shown
}
