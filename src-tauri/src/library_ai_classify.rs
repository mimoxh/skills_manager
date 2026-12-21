//! 工单 #21：AI 自动分类的本机配置、请求构造与入库后触发。

use crate::{
    error::{AppError, AppResult},
    legacy_migration::{check_isolation_containment, library_initialized, LegacyLocations},
    library_categories::CategorySuggestion,
    library_revisions::{read_index, read_revision_file},
};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{fs, path::PathBuf, time::Duration};

pub const API_KEY_SECRET: &str = "library-ai:api-key";
/// 预览里的占位结果：确认后才会请求 AI 接口。
pub(crate) const PLANNED: &str = "planned";
const CONFIDENCE_THRESHOLD: f64 = 0.7;

const SYSTEM_PROMPT: &str = "你是 Skills Manager 的分类助手。只能从 existingCategories 中选择分类；确实都不合适时才可在 newCategories 中提议新分类（新分类不会被直接创建）。只回复一个 JSON 对象，格式为 {\"categories\":[…],\"newCategories\":[…],\"confidence\":0到1的小数}，不要回复其他文字。";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AiState {
    pub(crate) format_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default)]
    pub(crate) reviews: Vec<AiReviewEntry>,
}

impl Default for AiState {
    fn default() -> Self {
        Self {
            format_version: 1,
            endpoint: None,
            model: None,
            reviews: Vec::new(),
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AiReviewEntry {
    pub(crate) skill: String,
    pub(crate) kind: String,
    pub(crate) stage: String,
    pub(crate) suggested_categories: Vec<String>,
    pub(crate) proposed_categories: Vec<String>,
    pub(crate) confidence: Option<f64>,
    pub(crate) reason: String,
    pub(crate) attempts: u32,
    pub(crate) revision: String,
    pub(crate) at: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiConfigView {
    pub configured: bool,
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub has_api_key: bool,
    pub review_count: usize,
}

#[derive(Default, Serialize, Deserialize)]
pub struct AiConfigOptions {
    pub endpoint: Option<String>,
    pub model: Option<String>,
    pub api_key_env: Option<String>,
    pub api_key: Option<String>,
    pub clear_api_key: bool,
    pub clear: bool,
}

impl AiConfigOptions {
    fn modifies_anything(&self) -> bool {
        self.endpoint.is_some()
            || self.model.is_some()
            || self.api_key_env.is_some()
            || self.api_key.is_some()
            || self.clear_api_key
            || self.clear
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoClassificationReport {
    pub results: Vec<ClassifyResult>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassifyResult {
    pub skill: String,
    pub outcome: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub requests: u32,
}

fn state_path(loc: &LegacyLocations) -> PathBuf {
    loc.data_dir.join("library-ai.json")
}

fn load_state(loc: &LegacyLocations) -> AppResult<Option<AiState>> {
    match fs::read_to_string(state_path(loc)) {
        Ok(text) => Ok(Some(serde_json::from_str(&text)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn save_state(loc: &LegacyLocations, state: &AiState) -> AppResult<()> {
    fs::create_dir_all(&loc.data_dir)?;
    let id = uuid::Uuid::new_v4().simple().to_string();
    let temporary = loc
        .data_dir
        .join(format!(".library-ai.json.tmp-{}", &id[..8]));
    let result = fs::write(&temporary, serde_json::to_string_pretty(state)?)
        .map_err(AppError::from)
        .and_then(|()| fs::rename(&temporary, state_path(loc)).map_err(AppError::from));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn valid_endpoint(endpoint: &str) -> bool {
    let Some(rest) = endpoint
        .strip_prefix("https://")
        .or_else(|| endpoint.strip_prefix("http://"))
    else {
        return false;
    };
    let host = rest.split('/').next().unwrap_or_default();
    !host.is_empty() && !host.chars().any(char::is_whitespace) && endpoint.trim() == endpoint
}

fn env_value(name: &str) -> AppResult<String> {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => Ok(value),
        _ => Err(AppError::Message(format!(
            "环境变量 {name} 未设置或为空，未做任何改动"
        ))),
    }
}

fn secret_present() -> AppResult<bool> {
    Ok(crate::sync::secrets::default_secret_store()
        .get(API_KEY_SECRET)?
        .is_some_and(|value| !value.is_empty()))
}

fn review_is_valid(index: &crate::library::LibraryIndex, entry: &AiReviewEntry) -> bool {
    let wanted = crate::util::normalize_title(&entry.skill);
    index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == wanted)
        .is_some_and(|skill| {
            skill.categories.is_empty()
                && !crate::library_categories::categories_locked(&skill.categories)
        })
}

fn effective_reviews(index: &crate::library::LibraryIndex, state: &AiState) -> Vec<AiReviewEntry> {
    let mut reviews: Vec<_> = state
        .reviews
        .iter()
        .filter(|entry| review_is_valid(index, entry))
        .cloned()
        .collect();
    reviews.sort_by(|a, b| a.skill.cmp(&b.skill));
    reviews
}

fn config_view(loc: &LegacyLocations, state: &AiState) -> AppResult<AiConfigView> {
    let index = read_index(loc)?;
    Ok(AiConfigView {
        configured: state.endpoint.is_some() && state.model.is_some(),
        endpoint: state.endpoint.clone(),
        model: state.model.clone(),
        has_api_key: secret_present()?,
        review_count: effective_reviews(&index, state).len(),
    })
}

/// 只读读取 AI 自动分类配置视图；不输出密钥。
pub fn ai_config_status(loc: &LegacyLocations) -> AppResult<AiConfigView> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let state = load_state(loc)?.unwrap_or_default();
    config_view(loc, &state)
}

/// 只读列出仍有效的待审项；失效条目不在结果中出现。
pub fn list_reviews(loc: &LegacyLocations) -> AppResult<serde_json::Value> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let index = read_index(loc)?;
    let state = load_state(loc)?.unwrap_or_default();
    Ok(json!({"items": effective_reviews(&index, &state)}))
}

fn save_state_pruned(loc: &LegacyLocations, state: &mut AiState) -> AppResult<()> {
    let index = read_index(loc)?;
    state.reviews.retain(|entry| review_is_valid(&index, entry));
    save_state(loc, state)
}

fn upsert_review(loc: &LegacyLocations, entry: AiReviewEntry) -> AppResult<()> {
    let mut state = load_state(loc)?.unwrap_or_default();
    let wanted = crate::util::normalize_title(&entry.skill);
    state
        .reviews
        .retain(|item| crate::util::normalize_title(&item.skill) != wanted);
    state.reviews.push(entry);
    save_state_pruned(loc, &mut state)
}

fn remove_review(loc: &LegacyLocations, skill: &str) -> AppResult<()> {
    let Some(mut state) = load_state(loc)? else {
        return Ok(());
    };
    let wanted = crate::util::normalize_title(skill);
    state
        .reviews
        .retain(|item| crate::util::normalize_title(&item.skill) != wanted);
    save_state_pruned(loc, &mut state)
}

fn review_entry(
    skill: &str,
    kind: &str,
    stage: &str,
    suggested_categories: Vec<String>,
    proposed_categories: Vec<String>,
    confidence: Option<f64>,
    reason: String,
    attempts: u32,
    revision: &str,
) -> AiReviewEntry {
    AiReviewEntry {
        skill: skill.to_string(),
        kind: kind.to_string(),
        stage: stage.to_string(),
        suggested_categories,
        proposed_categories,
        confidence,
        reason,
        attempts,
        revision: revision.to_string(),
        at: chrono::Utc::now().to_rfc3339(),
    }
}

pub fn configure_ai(loc: &LegacyLocations, options: &AiConfigOptions) -> AppResult<AiConfigView> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    if options.clear
        && (options.endpoint.is_some()
            || options.model.is_some()
            || options.api_key_env.is_some()
            || options.api_key.is_some()
            || options.clear_api_key)
    {
        return Err(AppError::Message(
            "--clear 不能与其他修改参数同用，未做任何改动".to_string(),
        ));
    }
    if options.clear_api_key && options.api_key_env.is_some() {
        return Err(AppError::Message(
            "--clear-api-key 不能同时指定 --api-key-env，未做任何改动".to_string(),
        ));
    }
    if let Some(endpoint) = &options.endpoint {
        if !valid_endpoint(endpoint) {
            return Err(AppError::Message(
                "endpoint 只接受 http:// 或 https:// 地址，未做任何改动".to_string(),
            ));
        }
    }
    if let Some(model) = &options.model {
        if model.trim().is_empty() {
            return Err(AppError::Message(
                "model 不能为空，未做任何改动".to_string(),
            ));
        }
    }
    if options.api_key_env.is_some() && options.api_key.is_some() {
        return Err(AppError::Message(
            "API 密钥只能指定一种来源，未做任何改动".to_string(),
        ));
    }
    let api_key = match (&options.api_key, &options.api_key_env) {
        (Some(value), None) => Some(Ok(value.clone())),
        (None, Some(name)) => Some(env_value(name)),
        (None, None) => None,
        (Some(_), Some(_)) => unreachable!(),
    }
    .transpose()?;

    let store = crate::sync::secrets::default_secret_store();
    let mut state = load_state(loc)?.unwrap_or_default();
    if !options.modifies_anything() {
        return config_view(loc, &state);
    }

    if let Some(value) = api_key {
        store.set(API_KEY_SECRET, &value)?;
    }
    if options.clear_api_key || options.clear {
        store.delete(API_KEY_SECRET)?;
    }
    if options.clear {
        state.endpoint = None;
        state.model = None;
    } else {
        if let Some(endpoint) = &options.endpoint {
            state.endpoint = Some(endpoint.trim_end_matches('/').to_string());
        }
        if let Some(model) = &options.model {
            state.model = Some(model.trim().to_string());
        }
    }
    save_state(loc, &state)?;
    config_view(loc, &state)
}

fn regex_once(pattern: &str) -> Regex {
    Regex::new(pattern).expect("内置脱敏正则应可编译")
}
fn strip_fenced_code(text: &str) -> String {
    let mut out = String::new();
    let mut in_fence: Option<String> = None;
    let mut omitted = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let fence = if trimmed.starts_with("```") {
            Some('`')
        } else if trimmed.starts_with("~~~") {
            Some('~')
        } else {
            None
        };
        if let Some(marker) = fence {
            let count = trimmed.chars().take_while(|ch| *ch == marker).count();
            let token = marker.to_string().repeat(count);
            if in_fence.is_none() {
                in_fence = Some(token);
                if !omitted {
                    out.push_str("[代码块已省略]\n");
                    omitted = true;
                }
                continue;
            }
            if in_fence
                .as_ref()
                .is_some_and(|open| trimmed.starts_with(open))
            {
                in_fence = None;
            }
            continue;
        }
        if in_fence.is_none() {
            out.push_str(line);
            out.push('\n');
        }
    }
    out.trim_end().to_string()
}

fn sanitize_text(text: &str, is_body: bool) -> String {
    let mut value = if is_body {
        strip_fenced_code(text)
    } else {
        text.to_string()
    };
    for pattern in [
        r"(?s)-----BEGIN [^-]*PRIVATE KEY-----.*?-----END [^-]*PRIVATE KEY-----",
        r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b",
        r"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,}",
        r"github_pat_[A-Za-z0-9_]{50,}",
        r"sk-(?:ant-|proj-)?[A-Za-z0-9_-]{20,}",
        r"xox[abprs]-[A-Za-z0-9-]{10,}",
        r"AIza[0-9A-Za-z_-]{35}",
        r"(?i)bearer\s+[A-Za-z0-9._~+/=-]{20,}",
    ] {
        value = regex_once(pattern)
            .replace_all(&value, "[密钥]")
            .to_string();
    }
    value = regex_once(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/@:]+:[^\s/@]+@")
        .replace_all(&value, "$1[密钥]@")
        .to_string();
    value = regex_once(
        r#"(?i)\b(password|passwd|pwd|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret)\b(["']?)\s*([:=])\s*(["']?)([^\s"'<>{}$]{8,})"#,
    )
    .replace_all(&value, "$1$2$3$4[密钥]")
    .to_string();
    value = regex_once(r"[A-Za-z0-9+/=_-]{32,}")
        .replace_all(&value, |captures: &regex::Captures<'_>| {
            let token = captures.get(0).expect("整体捕获").as_str();
            if token.chars().any(|ch| ch.is_ascii_alphabetic())
                && token.chars().any(|ch| ch.is_ascii_digit())
            {
                "[密钥]".to_string()
            } else {
                token.to_string()
            }
        })
        .to_string();
    value = regex_once(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}")
        .replace_all(&value, "[邮箱]")
        .to_string();
    for pattern in [r"\b[A-Za-z]:[\\/]\S+", r"\\\\\S+", r"~/\S+"] {
        value = regex_once(pattern)
            .replace_all(&value, "[路径]")
            .to_string();
    }
    value = regex_once(r#"(^|[\s"'(=])(/[^\s/]+/\S+)"#)
        .replace_all(&value, "$1[路径]")
        .to_string();
    if is_body {
        let mut chars = value.chars();
        let truncated: String = chars.by_ref().take(4000).collect();
        if chars.next().is_some() {
            value = format!("{truncated}…[已截断]");
        }
    }
    value
}

struct ActiveConfig {
    endpoint: String,
    model: String,
    api_key: Option<String>,
}

fn active_config(loc: &LegacyLocations) -> AppResult<Option<ActiveConfig>> {
    let Some(state) = load_state(loc)? else {
        return Ok(None);
    };
    let (Some(endpoint), Some(model)) = (state.endpoint, state.model) else {
        return Ok(None);
    };
    let api_key = crate::sync::secrets::default_secret_store().get(API_KEY_SECRET)?;
    Ok(Some(ActiveConfig {
        endpoint,
        model,
        api_key,
    }))
}

struct ModelReply {
    categories: Vec<String>,
    new_categories: Vec<String>,
    confidence: f64,
}

fn parse_confidence(value: Option<&serde_json::Value>) -> f64 {
    match value {
        Some(serde_json::Value::Number(number)) => number.as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
        Some(serde_json::Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "high" => 0.9,
            "medium" => 0.6,
            "low" => 0.3,
            _ => text.parse::<f64>().unwrap_or(0.0).clamp(0.0, 1.0),
        },
        _ => 0.0,
    }
}

fn parse_model_reply(content: &str) -> Option<ModelReply> {
    let stripped = content
        .trim()
        .trim_start_matches("```json")
        .trim_start_matches("```")
        .trim_end_matches("```")
        .trim();
    let start = stripped.find('{')?;
    let end = stripped.rfind('}')?;
    if end < start {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(&stripped[start..=end]).ok()?;
    let strings = |key: &str| {
        value[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect::<Vec<_>>()
    };
    Some(ModelReply {
        categories: strings("categories"),
        new_categories: strings("newCategories"),
        confidence: parse_confidence(value.get("confidence")),
    })
}

fn valid_model_category(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn resolve_model_categories(reply: &ModelReply, existing: &[String]) -> (Vec<String>, Vec<String>) {
    let mut categories = Vec::<String>::new();
    let mut proposed = Vec::<String>::new();
    for raw in reply.categories.iter().chain(reply.new_categories.iter()) {
        let Some(name) = valid_model_category(raw) else {
            continue;
        };
        let normalized = crate::util::normalize_title(&name);
        if categories
            .iter()
            .chain(proposed.iter())
            .any(|item| crate::util::normalize_title(item) == normalized)
        {
            continue;
        }
        if categories.len() + proposed.len() >= 3 {
            break;
        }
        if let Some(stored) = existing
            .iter()
            .find(|item| crate::util::normalize_title(item) == normalized)
        {
            categories.push(stored.clone());
        } else {
            proposed.push(name);
        }
    }
    (categories, proposed)
}

struct ClassificationFailure {
    reason: String,
    attempts: u32,
}

struct SingleRequestFailure {
    detail: String,
    retryable: bool,
    use_call_prefix: bool,
}

fn truncate_chars(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn scrub_failure_text(text: &str, config: &ActiveConfig) -> String {
    let mut text = text.replace(['\r', '\n'], " ");
    if let Some(api_key) = &config.api_key {
        if !api_key.is_empty() {
            text = text.replace(api_key, "[密钥]");
        }
    }
    text
}

fn execute_classification_once(
    config: &ActiveConfig,
    skill_name: &str,
    description: &str,
    body_text: Option<&str>,
    existing: &[String],
) -> Result<ModelReply, SingleRequestFailure> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build();
    let mut skill = json!({
        "name": skill_name,
        "description": sanitize_text(description, false),
    });
    if let Some(body_text) = body_text {
        skill["body"] = json!(sanitize_text(body_text, true));
    }
    let user = json!({
        "skill": skill,
        "existingCategories": existing,
    });
    let body = json!({
        "model": config.model,
        "temperature": 0,
        "messages": [
            {"role": "system", "content": SYSTEM_PROMPT},
            {"role": "user", "content": user.to_string()},
        ],
    });
    let url = format!("{}/chat/completions", config.endpoint.trim_end_matches('/'));
    let mut request = agent.post(&url).set("Content-Type", "application/json");
    if let Some(api_key) = &config.api_key {
        if !api_key.is_empty() {
            request = request.set("Authorization", &format!("Bearer {api_key}"));
        }
    }
    let response = match request.send_string(&body.to_string()) {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let summary = scrub_failure_text(
                &truncate_chars(&response.into_string().unwrap_or_default(), 200),
                config,
            );
            return Err(SingleRequestFailure {
                detail: format!("HTTP {code} {summary}"),
                retryable: code == 408 || code == 429 || (500..=599).contains(&code),
                use_call_prefix: true,
            });
        }
        Err(ureq::Error::Transport(error)) => {
            return Err(SingleRequestFailure {
                detail: scrub_failure_text(&error.to_string(), config),
                retryable: true,
                use_call_prefix: true,
            });
        }
    };
    let parsed = (|| {
        let text = response.into_string().ok()?;
        let outer: serde_json::Value = serde_json::from_str(&text).ok()?;
        let content = outer["choices"]
            .as_array()
            .and_then(|choices| choices.first())
            .and_then(|choice| choice["message"]["content"].as_str())?;
        parse_model_reply(content)
    })();
    parsed.ok_or(SingleRequestFailure {
        detail: "模型回复格式无效".to_string(),
        retryable: false,
        use_call_prefix: false,
    })
}

fn request_classification(
    config: &ActiveConfig,
    skill_name: &str,
    description: &str,
    body_text: Option<&str>,
    existing: &[String],
) -> Result<(ModelReply, u32), ClassificationFailure> {
    for attempt in 1..=3u32 {
        if attempt > 1 {
            std::thread::sleep(Duration::from_millis(500 * 2u64.pow(attempt - 2)));
        }
        match execute_classification_once(config, skill_name, description, body_text, existing) {
            Ok(reply) => return Ok((reply, attempt)),
            Err(failure) if failure.retryable && attempt < 3 => continue,
            Err(failure) => {
                let reason = if failure.use_call_prefix {
                    format!("接口调用失败（已尝试 {attempt} 次）：{}", failure.detail)
                } else {
                    failure.detail
                };
                return Err(ClassificationFailure {
                    reason,
                    attempts: attempt,
                });
            }
        }
    }
    unreachable!("重试循环总会返回")
}

fn review_result(
    loc: &LegacyLocations,
    skill: &str,
    kind: &str,
    stage: &str,
    suggested_categories: Vec<String>,
    proposed_categories: Vec<String>,
    confidence: Option<f64>,
    reason: String,
    attempts: u32,
    revision: &str,
) -> ClassifyResult {
    let entry = review_entry(
        skill,
        kind,
        stage,
        suggested_categories,
        proposed_categories,
        confidence,
        reason.clone(),
        attempts,
        revision,
    );
    match upsert_review(loc, entry) {
        Ok(()) => ClassifyResult {
            skill: skill.to_string(),
            outcome: "review".to_string(),
            categories: None,
            review_kind: Some(kind.to_string()),
            reason: Some(reason),
            requests: attempts,
        },
        Err(error) => ClassifyResult {
            skill: skill.to_string(),
            outcome: "failed".to_string(),
            categories: None,
            review_kind: Some(kind.to_string()),
            reason: Some(format!("写入 AI 待审失败：{error}")),
            requests: attempts,
        },
    }
}

fn classify_with_revision(
    loc: &LegacyLocations,
    config: &ActiveConfig,
    skill_name: &str,
    revision: &str,
) -> AppResult<ClassifyResult> {
    let index = read_index(loc)?;
    let normalized = crate::util::normalize_title(skill_name);
    let Some(skill) = index
        .skills
        .iter()
        .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
    else {
        return Ok(ClassifyResult {
            skill: skill_name.to_string(),
            outcome: "skippedMissing".to_string(),
            categories: None,
            review_kind: None,
            reason: None,
            requests: 0,
        });
    };
    if crate::library_categories::categories_locked(&skill.categories) {
        return Ok(ClassifyResult {
            skill: skill.name.clone(),
            outcome: "skippedLocked".to_string(),
            categories: None,
            review_kind: None,
            reason: None,
            requests: 0,
        });
    }
    let markdown = read_revision_file(loc, revision, "SKILL.md")?.text;
    let description = crate::skill_scan::read_markdown_frontmatter(&markdown)
        .and_then(|(_, _, description)| description)
        .unwrap_or_default();
    let markdown_body = crate::skill_scan::extract_markdown_body(&markdown).unwrap_or_default();
    let existing = crate::library_categories::effective_categories(&index);
    let mut requests = 0;
    let mut reply: Option<ModelReply> = None;
    let mut categories = Vec::new();
    let mut proposed = Vec::new();
    let mut stage = "name";

    for body_text in [None, Some(markdown_body.as_str())] {
        stage = if body_text.is_some() { "body" } else { "name" };
        let current =
            match request_classification(config, &skill.name, &description, body_text, &existing) {
                Ok((current, count)) => {
                    requests += count;
                    current
                }
                Err(failure) => {
                    requests += failure.attempts;
                    return Ok(review_result(
                        loc,
                        &skill.name,
                        "failed",
                        stage,
                        Vec::new(),
                        Vec::new(),
                        None,
                        failure.reason,
                        requests,
                        revision,
                    ));
                }
            };
        let (current_categories, current_proposed) = resolve_model_categories(&current, &existing);
        let sufficient = current.confidence >= CONFIDENCE_THRESHOLD
            && (!current_categories.is_empty() || !current_proposed.is_empty());
        categories = current_categories;
        proposed = current_proposed;
        reply = Some(current);
        if sufficient {
            break;
        }
    }

    let reply = reply.expect("至少应有一次分类请求");
    if reply.confidence >= CONFIDENCE_THRESHOLD && !categories.is_empty() && proposed.is_empty() {
        let outcome = crate::library_categories::apply_category_suggestions(
            loc,
            &[CategorySuggestion {
                skill: skill.name.clone(),
                categories: categories.clone(),
            }],
        )?;
        if outcome.applied.contains(&skill.name) {
            remove_review(loc, &skill.name)?;
            return Ok(ClassifyResult {
                skill: skill.name.clone(),
                outcome: "classified".to_string(),
                categories: Some(categories),
                review_kind: None,
                reason: None,
                requests,
            });
        }
    }

    let (kind, reason) = if proposed.is_empty() {
        (
            "lowConfidence",
            format!(
                "AI 把握不足（{:.2} < 0.70），已使用脱敏正文",
                reply.confidence
            ),
        )
    } else {
        (
            "newCategory",
            format!("AI 提议新分类：{}，批准后才创建", proposed.join("、")),
        )
    };
    Ok(review_result(
        loc,
        &skill.name,
        kind,
        stage,
        categories,
        proposed,
        Some(reply.confidence),
        reason,
        requests,
        revision,
    ))
}

fn internal_error_result(
    loc: &LegacyLocations,
    skill: &str,
    revision: &str,
    error: &crate::error::AppError,
) -> ClassifyResult {
    review_result(
        loc,
        skill,
        "failed",
        "internal",
        Vec::new(),
        Vec::new(),
        None,
        format!("AI 分类内部失败：{error}"),
        0,
        revision,
    )
}

fn internal_error_report(
    loc: &LegacyLocations,
    skill: &str,
    revision: &str,
    error: crate::error::AppError,
) -> AutoClassificationReport {
    AutoClassificationReport {
        results: vec![internal_error_result(loc, skill, revision, &error)],
    }
}

/// 入库后的自动触发：未配置时返回 None，也不写 library-ai.json；任何内部错误都只进入报告，不让入库失败。
pub fn classify_after_ingest(
    loc: &LegacyLocations,
    skill: &str,
    revision: &str,
) -> AppResult<Option<AutoClassificationReport>> {
    let outcome = (|| -> AppResult<Option<AutoClassificationReport>> {
        let Some(config) = active_config(loc)? else {
            return Ok(None);
        };
        let index = read_index(loc)?;
        let normalized = crate::util::normalize_title(skill);
        let Some(entry) = index
            .skills
            .iter()
            .find(|entry| crate::util::normalize_title(&entry.name) == normalized)
        else {
            return Ok(Some(AutoClassificationReport {
                results: vec![ClassifyResult {
                    skill: skill.to_string(),
                    outcome: "skippedMissing".to_string(),
                    categories: None,
                    review_kind: None,
                    reason: None,
                    requests: 0,
                }],
            }));
        };
        if !entry.categories.is_empty() {
            return Ok(Some(AutoClassificationReport {
                results: Vec::new(),
            }));
        }
        let result = classify_with_revision(loc, &config, &entry.name, revision)?;
        Ok(Some(AutoClassificationReport {
            results: vec![result],
        }))
    })();
    match outcome {
        Ok(report) => Ok(report),
        Err(error) => Ok(Some(internal_error_report(loc, skill, revision, error))),
    }
}

fn manual_revision(skill: &crate::library::LibrarySkill) -> Option<String> {
    let variant = skill
        .variants
        .iter()
        .find(|variant| variant.is_generic())
        .or_else(|| skill.variants.first())?;
    crate::library_recommend::effective_recommendation(variant).map(|entry| entry.revision)
}

fn skipped_result(skill: &str, outcome: &str) -> ClassifyResult {
    ClassifyResult {
        skill: skill.to_string(),
        outcome: outcome.to_string(),
        categories: None,
        review_kind: None,
        reason: None,
        requests: 0,
    }
}

/// 这次会处理哪些 Skill：没有指定时取全部未分类、未锁定且不在待审队列里的。
fn classify_targets(
    index: &crate::library::LibraryIndex,
    state: &AiState,
    skills: &[String],
) -> Vec<String> {
    let review_pending = |skill: &str| {
        effective_reviews(index, state).iter().any(|entry| {
            entry.skill == skill && (entry.kind == "newCategory" || entry.kind == "lowConfidence")
        })
    };
    let mut targets = Vec::new();
    if skills.is_empty() {
        for skill in &index.skills {
            if skill.categories.is_empty()
                && !crate::library_categories::categories_locked(&skill.categories)
                && !review_pending(&skill.name)
            {
                targets.push(skill.name.clone());
            }
        }
    } else {
        targets.extend(skills.iter().cloned());
    }
    targets
}

/// 手动分类：无名称时处理未锁定、无分类、且没有 newCategory/lowConfidence 待审项的 Skill。
pub fn run_classify(
    loc: &LegacyLocations,
    skills: &[String],
) -> AppResult<AutoClassificationReport> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let Some(config) = active_config(loc)? else {
        return Err(AppError::Message(
            "未配置 AI 自动分类接口（library-ai-config --endpoint … --model …），未发送任何请求"
                .to_string(),
        ));
    };
    let index = read_index(loc)?;
    let state = load_state(loc)?.unwrap_or_default();
    let targets = classify_targets(&index, &state, skills);

    let mut results = Vec::new();
    for target in targets {
        let normalized = crate::util::normalize_title(&target);
        let Some(skill) = index
            .skills
            .iter()
            .find(|skill| crate::util::normalize_title(&skill.name) == normalized)
        else {
            results.push(skipped_result(&target, "skippedMissing"));
            continue;
        };
        if crate::library_categories::categories_locked(&skill.categories) {
            results.push(skipped_result(&skill.name, "skippedLocked"));
            continue;
        }
        if !skill.categories.is_empty() {
            results.push(skipped_result(&skill.name, "skippedCategorized"));
            continue;
        }
        let Some(revision) = manual_revision(skill) else {
            results.push(skipped_result(&skill.name, "skippedMissing"));
            continue;
        };
        if crate::change_gate::in_shadow() {
            // 预览只列出会处理的 Skill 与修订，不发送任何请求。
            let mut planned = skipped_result(&skill.name, PLANNED);
            planned.reason = Some(format!("将把修订 {revision} 的内容发给 AI 接口"));
            results.push(planned);
            continue;
        }
        results.push(classify_with_revision(
            loc,
            &config,
            &skill.name,
            &revision,
        )?);
    }
    Ok(AutoClassificationReport { results })
}

/// 批准一个有效待审项；用户确认视同手动设置，因此写入后锁定。
pub(crate) fn propose_categories(
    loc: &LegacyLocations,
    skill: &str,
    categories: &[String],
    reason: &str,
) -> AppResult<serde_json::Value> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let index = read_index(loc)?;
    let wanted = crate::util::normalize_title(skill);
    let Some(found) = index
        .skills
        .iter()
        .find(|item| crate::util::normalize_title(&item.name) == wanted)
    else {
        return Err(AppError::Message(format!("资源库中没有 Skill：{skill}")));
    };
    if crate::library_categories::categories_locked(&found.categories) {
        return Err(AppError::Message(format!(
            "Skill「{}」的分类已锁定，不能提议修改，未做任何改动",
            found.name
        )));
    }
    if !found.categories.is_empty() {
        return Err(AppError::Message(format!(
            "Skill「{}」已有分类，不能提议修改，未做任何改动",
            found.name
        )));
    }
    let known = crate::library_categories::list_categories(loc)?.categories;
    let mut suggested: Vec<String> = Vec::new();
    let mut proposed: Vec<String> = Vec::new();
    for name in categories {
        let name = name.trim();
        if name.is_empty() {
            return Err(AppError::Message(
                "分类名称不能为空，未做任何改动".to_string(),
            ));
        }
        let key = crate::util::normalize_title(name);
        let same = |item: &String| crate::util::normalize_title(item) == key;
        let existing = known.iter().find(|category| same(&category.name));
        if suggested.iter().any(same) || proposed.iter().any(same) {
            continue;
        }
        match existing {
            Some(category) => suggested.push(category.name.clone()),
            None => proposed.push(name.to_string()),
        }
    }
    if suggested.is_empty() && proposed.is_empty() {
        return Err(AppError::Message(
            "至少提议一个分类，未做任何改动".to_string(),
        ));
    }
    let revision = manual_revision(found).unwrap_or_default();
    let kind = if proposed.is_empty() {
        "lowConfidence"
    } else {
        "newCategory"
    };
    let entry = review_entry(
        &found.name,
        kind,
        "proposed",
        suggested,
        proposed,
        None,
        if reason.trim().is_empty() {
            "外部 Agent 提议".to_string()
        } else {
            format!("外部 Agent 提议：{}", reason.trim())
        },
        0,
        &revision,
    );
    upsert_review(loc, entry.clone())?;
    Ok(json!({
        "status": "proposed",
        "review": entry,
        "note": "只登记了提议；分类没有改动，需要用户在待审里采用或忽略",
    }))
}

pub fn approve_review(loc: &LegacyLocations, skill: &str) -> AppResult<serde_json::Value> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let index = read_index(loc)?;
    let state = load_state(loc)?.unwrap_or_default();
    let wanted = crate::util::normalize_title(skill);
    let Some(entry) = effective_reviews(&index, &state)
        .into_iter()
        .find(|entry| crate::util::normalize_title(&entry.skill) == wanted)
    else {
        return Err(AppError::Message(format!(
            "没有 {skill} 的有效 AI 待审项，未做任何改动"
        )));
    };
    if entry.kind == "failed" {
        return Err(AppError::Message(format!(
            "{skill} 的 AI 待审项是调用失败，不能批准；请用 library-ai-classify {skill} 重试或 library-ai-dismiss 忽略，未做任何改动"
        )));
    }
    let mut categories = entry.suggested_categories.clone();
    let mut created = Vec::new();
    if entry.kind == "newCategory" {
        for proposed in &entry.proposed_categories {
            let exists = crate::library_categories::list_categories(loc)?
                .categories
                .iter()
                .any(|category| {
                    crate::util::normalize_title(&category.name)
                        == crate::util::normalize_title(proposed)
                });
            if !exists {
                crate::library_categories::add_category(loc, proposed)?;
                created.push(proposed.clone());
            }
            if !categories.iter().any(|item| {
                crate::util::normalize_title(item) == crate::util::normalize_title(proposed)
            }) {
                categories.push(proposed.clone());
            }
        }
    }
    if categories.is_empty() {
        return Err(AppError::Message(format!(
            "{skill} 的 AI 待审建议为空，不能批准，未做任何改动"
        )));
    }
    let outcome = crate::library_categories::set_skill_categories(loc, &entry.skill, &categories)?;
    remove_review(loc, &entry.skill)?;
    Ok(json!({
        "status": "approved",
        "skill": entry.skill,
        "categories": outcome["categories"],
        "createdCategories": created,
        "locked": true,
    }))
}

/// 忽略一个有效待审项；Skill 保持待分类。
pub fn dismiss_review(loc: &LegacyLocations, skill: &str) -> AppResult<serde_json::Value> {
    check_isolation_containment(loc)?;
    if !library_initialized(loc) {
        return Err(AppError::Message(
            "新版资源库未初始化，请先完成迁移（migration-preview / migration-confirm）".to_string(),
        ));
    }
    let index = read_index(loc)?;
    let state = load_state(loc)?.unwrap_or_default();
    let wanted = crate::util::normalize_title(skill);
    let Some(entry) = effective_reviews(&index, &state)
        .into_iter()
        .find(|entry| crate::util::normalize_title(&entry.skill) == wanted)
    else {
        return Err(AppError::Message(format!(
            "没有 {skill} 的有效 AI 待审项，未做任何改动"
        )));
    };
    remove_review(loc, &entry.skill)?;
    Ok(json!({
        "status": "dismissed",
        "skill": entry.skill,
    }))
}

pub fn human_summary(report: &AutoClassificationReport) -> Option<String> {
    let result = report.results.first()?;
    match result.outcome.as_str() {
        "classified" => Some(format!(
            "AI 分类：{} → {}",
            result.skill,
            result
                .categories
                .as_ref()
                .map(|categories| categories.join("、"))
                .unwrap_or_default()
        )),
        "review" => Some(format!(
            "AI 分类：{} 进入待审（{}）",
            result.skill,
            result.reason.as_deref().unwrap_or("未直接生效")
        )),
        _ => None,
    }
}
