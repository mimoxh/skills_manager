//! 全部维护操作（工单 28）：CLI、stdio MCP 与桌面批准共用的同一份清单。
//!
//! 每个操作只描述「参数、说明、怎样执行」；校验与拒绝原因来自核心函数本身。
//! 新增写操作时在这里定义，并登记到文件末尾的清单，桌面才能批准它的申请。

use crate::{
    change_gate::{content_risks, distribution_risks, job, shadow_plan, ChangeOp, Ctx, Job, Plan},
    error::{AppError, AppResult},
    library_ai_classify::AutoClassificationReport,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

/// 在影子副本上预览、直接调用核心函数执行的操作。
macro_rules! shadow_ops {
    ($(
        $name:ident = $key:literal { $($field:ident: $ty:ty),* $(,)? } -> $out:ty,
        |$title_self:ident| $title:expr,
        |$self_:ident, $ctx:ident| $apply:expr;
    )*) => {$(
        #[derive(Serialize, Deserialize)]
        pub(crate) struct $name { $(pub(crate) $field: $ty),* }

        impl ChangeOp for $name {
            const NAME: &'static str = $key;
            type Out = $out;

            fn title(&self) -> String {
                let $title_self = self;
                $title
            }

            fn apply(&self, $ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
                let $self_ = self;
                $apply
            }
        }
    )*};
}

shadow_ops! {
    Recommend = "library-recommend" {
        skill: String,
        variant: Option<String>,
        version: Option<String>,
        revision: Option<String>,
    } -> crate::library_recommend::RecommendOutcome,
    |op| format!("改选 Skill「{}」的推荐版本", op.skill),
    |op, ctx| crate::library_recommend::set_recommended(ctx.loc, &crate::library_recommend::RecommendRequest {
        skill: op.skill.clone(),
        variant: op.variant.clone(),
        version: op.version.clone(),
        revision: op.revision.clone(),
    });

    Takeover = "harness-takeover" {
        selected: Vec<String>,
        decisions: Vec<crate::library_import::ImportDecision>,
    } -> crate::harness_takeover::TakeoverOutcome,
    |op| format!("把 {} 个 Harness 中的 Skill 接管入库", op.selected.len()),
    |op, ctx| crate::harness_takeover::take_over(ctx.loc, &op.selected, &op.decisions);

    CategoryAdd = "library-category-add" { name: String } -> Value,
    |op| format!("新增分类「{}」", op.name),
    |op, ctx| crate::library_categories::add_category(ctx.loc, &op.name);

    CategoryRename = "library-category-rename" { from: String, to: String } -> Value,
    |op| format!("把分类「{}」改名为「{}」", op.from, op.to),
    |op, ctx| crate::library_categories::rename_category(ctx.loc, &op.from, &op.to);

    CategoryDelete = "library-category-delete" { name: String, confirmed: bool } -> Value,
    |op| format!("删除分类「{}」", op.name),
    |op, ctx| crate::library_categories::delete_category(ctx.loc, &op.name, op.confirmed);

    CategorySet = "library-category-set" { skill: String, categories: Vec<String> } -> Value,
    |op| format!("设置 Skill「{}」的分类", op.skill),
    |op, ctx| crate::library_categories::set_skill_categories(ctx.loc, &op.skill, &op.categories);

    CategoryUnlock = "library-category-unlock" { skill: String } -> Value,
    |op| format!("解锁 Skill「{}」的分类", op.skill),
    |op, ctx| crate::library_categories::unlock_skill_categories(ctx.loc, &op.skill);

    DeleteSkill = "library-delete" { skill: String } -> crate::library_deletions::DeletedSkill,
    |op| format!("从资源库删除 Skill「{}」", op.skill),
    |op, ctx| crate::library_deletions::delete_skill(ctx.loc, &op.skill);

    DeleteVariant = "library-delete-variant" { skill: String, variant: String }
        -> crate::library_trash::DeleteVariantOutcome,
    |op| format!("把 {} / {} 变体移入回收站", op.skill, op.variant),
    |op, ctx| crate::library_trash::delete_variant(ctx.loc, &op.skill, &op.variant);

    DeleteVersion = "library-delete-version" { skill: String, variant: String, version: String }
        -> crate::library_trash::DeleteVersionOutcome,
    |op| format!("把 {} / {} / {} 移入回收站", op.skill, op.variant, op.version),
    |op, ctx| crate::library_trash::delete_version(ctx.loc, &op.skill, &op.variant, &op.version);

    DeviceRetire = "library-device-retire" { id: String } -> Value,
    |op| format!("退役设备 {}", op.id),
    |op, ctx| crate::library_usage::retire_device(ctx.loc, &op.id);

    StateRestore = "library-state-restore" { id: String } -> Value,
    |op| format!("恢复到历史状态 {}", op.id),
    |op, ctx| crate::library_history::state_restore(ctx.loc, &op.id);

    TrashRestore = "library-trash-restore" { id: String } -> Value,
    |op| format!("恢复回收站项 {}", op.id),
    |op, ctx| crate::library_trash::restore_trash_item(ctx.loc, &op.id);

    SyncConfig = "library-sync-config" { options: crate::library_sync::SyncConfigOptions }
        -> crate::library_sync::SyncConfigView,
    |_op| "修改新版同步配置".to_string(),
    |op, ctx| crate::library_sync::configure_library_sync(ctx.loc, &op.options);

    SyncDecide = "library-sync-decide" { revision: String, exclude: bool, not_sensitive: bool }
        -> crate::library_sync::SyncDecisionView,
    |op| format!("记录修订 {} 的同步决定", op.revision),
    |op, ctx| crate::library_sync::decide_library_sync(ctx.loc, &op.revision, op.exclude, op.not_sensitive);

    SyncDecideMcp = "library-sync-decide-mcp" { server: String }
        -> crate::library_sync::McpDecisionView,
    |op| format!("把 MCP 服务「{}」标为不含敏感内容，允许同步", op.server),
    |op, ctx| crate::library_sync::decide_mcp_not_sensitive(ctx.loc, &op.server);

    SyncResolve = "library-sync-resolve" {
        id: String,
        resolution: crate::library_sync_conflicts::ConflictResolution,
    } -> crate::library_sync_conflicts::SyncConflictResolved,
    |op| format!("解决同步冲突 {}", op.id),
    |op, ctx| crate::library_sync_conflicts::resolve_conflict(ctx.loc, &op.id, op.resolution.clone());

    AiConfig = "library-ai-config" { options: crate::library_ai_classify::AiConfigOptions }
        -> crate::library_ai_classify::AiConfigView,
    |_op| "修改 AI 自动分类配置".to_string(),
    |op, ctx| crate::library_ai_classify::configure_ai(ctx.loc, &op.options);

    AiApprove = "library-ai-approve" { skill: String } -> Value,
    |op| format!("采用 Skill「{}」的待审分类", op.skill),
    |op, ctx| crate::library_ai_classify::approve_review(ctx.loc, &op.skill);

    AiDismiss = "library-ai-dismiss" { skill: String } -> Value,
    |op| format!("忽略 Skill「{}」的待审分类", op.skill),
    |op, ctx| crate::library_ai_classify::dismiss_review(ctx.loc, &op.skill);

    CategoryLink = "harness-category-link" { target: String, categories: Vec<String> } -> Value,
    |op| format!("把 {} 关联到分类：{}", op.target, op.categories.join("、")),
    |op, ctx| crate::harness_category_links::link_categories(ctx.loc, &op.target, &op.categories);

    CategoryUnlink = "harness-category-unlink" { target: String, categories: Vec<String> } -> Value,
    |op| format!("取消 {} 与分类的关联：{}", op.target, op.categories.join("、")),
    |op, ctx| crate::harness_category_links::unlink_categories(ctx.loc, &op.target, &op.categories);

    InstallKeep = "library-install-keep" { skill: String, target: String } -> Value,
    |op| format!("取消关联时保留 {} 中的 Skill「{}」", op.target, op.skill),
    |op, ctx| crate::harness_category_links::keep_install(ctx.loc, &op.skill, &op.target);

    InstallUnkeep = "library-install-unkeep" { skill: String, target: String } -> Value,
    |op| format!("不再保留 {} 中的 Skill「{}」", op.target, op.skill),
    |op, ctx| crate::harness_category_links::unkeep_install(ctx.loc, &op.skill, &op.target);

    HarnessSave = "save-harness" { profile: crate::models::AgentProfile } -> Value,
    |op| format!(
        "保存 Harness 设置「{}」",
        if op.profile.name.is_empty() { op.profile.agent_type.as_str() } else { &op.profile.name }
    ),
    |op, ctx| ctx.with_service(|service| {
        Ok(crate::harness::agent_summary(&service.add_agent(op.profile.clone())?))
    });

    HarnessRemove = "remove-harness" { id: String, confirmed: bool } -> Value,
    |op| format!("删除 Harness 设置 {}", op.id),
    |op, ctx| ctx.with_service(|service| remove_harness(service, &op.id, op.confirmed));

    HarnessVerify = "verify-harness" {
        id: String,
        skill: Option<String>,
        result: String,
        note: Option<String>,
    } -> crate::custom_harness::HarnessVerification,
    |op| format!("记录 Harness {} 的人工验收结果：{}", op.id, op.result),
    |op, ctx| ctx.with_service(|service| {
        service.record_harness_verification(&op.id, op.skill.as_deref(), &op.result, op.note.clone())
    });

    McpImport = "import-mcp" { selections: Vec<(String, Option<String>)> }
        -> crate::mcp_library::ImportOutcome,
    |op| format!("把 {} 个 Harness 中的 MCP 服务导入资源库", op.selections.len()),
    |op, ctx| ctx.with_service(|service| service.import_mcp_servers(&op.selections));

    McpAdd = "add-library-mcp" { config: String } -> crate::mcp_library::ImportOutcome,
    |_op| "向资源库添加 MCP 服务".to_string(),
    |op, ctx| ctx.with_service(|service| service.add_library_mcp_servers(&op.config));

    McpFill = "library-mcp-fill" {
        name: String,
        secrets: BTreeMap<String, String>,
        local_paths: BTreeMap<String, String>,
    } -> crate::mcp_library::FillOutcome,
    |op| format!("填写 MCP 服务「{}」在本机的密钥与路径", op.name),
    |op, ctx| ctx.with_service(|service| {
        service.fill_library_mcp_server(&op.name, op.secrets.clone(), op.local_paths.clone())
    });

    McpRemove = "remove-library-mcp" { name: String } -> crate::mcp_library::RemovedServer,
    |op| format!("从资源库删除 MCP 服务「{}」", op.name),
    |op, ctx| ctx.with_service(|service| service.remove_library_mcp_server(&op.name));
}

fn remove_harness(
    service: &crate::service::AppService,
    id: &str,
    confirmed: bool,
) -> AppResult<Value> {
    let agent = service
        .list_agents()?
        .into_iter()
        .find(|agent| agent.id == id)
        .ok_or_else(|| AppError::Message(format!("找不到 Agent: {id}")))?;
    if agent.agent_type != crate::models::AgentType::Custom {
        return Err(AppError::Message("只能删除自定义 Harness".into()));
    }
    let installed = service.harness_installed_skills(id)?;
    if !confirmed && !installed.is_empty() {
        return Err(AppError::Message(format!(
            "{} 已有 {} 个安装：{}；删除 Harness 设置不会删除 {} 中的文件。确认删除请加 --yes",
            agent.name,
            installed.len(),
            installed.join("、"),
            agent.skills_path
        )));
    }
    service.remove_agent(id)?;
    Ok(json!({
        "id": id,
        "name": agent.name,
        "skillsPath": agent.skills_path,
        "installed": installed,
    }))
}

// ── 入库类：执行后按配置自动分类 ──────────────────────────────────────

/// 入库结果加上自动分类报告；分类需要联网，在放开锁之后进行。
#[derive(Serialize)]
pub(crate) struct Classified<T: Serialize> {
    #[serde(flatten)]
    pub(crate) outcome: T,
    #[serde(rename = "autoClassification", skip_serializing_if = "Option::is_none")]
    pub(crate) classification: Option<AutoClassificationReport>,
}

impl<T: Serialize> Classified<T> {
    fn new(outcome: T) -> Self {
        Self {
            outcome,
            classification: None,
        }
    }

    fn classify(&mut self, ctx: &Ctx, skill: &str, revision: &str) -> AppResult<()> {
        if let Some(report) =
            crate::library_ai_classify::classify_after_ingest(ctx.loc, skill, revision)?
        {
            self.classification
                .get_or_insert_with(Default::default)
                .results
                .extend(report.results);
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct LibraryAdd {
    pub(crate) source: PathBuf,
    pub(crate) skill: Option<String>,
}

impl ChangeOp for LibraryAdd {
    const NAME: &'static str = "library-add";
    type Out = Classified<crate::library_revisions::AddOutcome>;

    fn title(&self) -> String {
        format!("把文件夹入库：{}", self.source.display())
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::library_revisions::add_to_library(
            ctx.loc,
            &crate::library_revisions::AddRequest {
                source: self.source.clone(),
                skill: self.skill.clone(),
                origin: None,
            },
        )
        .map(Classified::new)
    }

    fn finish(&self, ctx: &Ctx, out: &mut Self::Out) -> AppResult<()> {
        let (skill, revision) = (out.outcome.skill.clone(), out.outcome.revision.clone());
        out.classify(ctx, &skill, &revision)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct LibraryImport {
    pub(crate) source: String,
    pub(crate) selected: Vec<String>,
    pub(crate) decisions: Vec<crate::library_import::ImportDecision>,
}

impl ChangeOp for LibraryImport {
    const NAME: &'static str = "library-import";
    type Out = Classified<crate::library_import::ImportOutcome>;

    fn title(&self) -> String {
        format!("从 {} 导入 {} 项到资源库", self.source, self.selected.len())
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::library_import::import_selected(
            ctx.loc,
            &self.source,
            &self.selected,
            &self.decisions,
        )
        .map(Classified::new)
    }

    fn finish(&self, ctx: &Ctx, out: &mut Self::Out) -> AppResult<()> {
        let imported: Vec<(String, String)> = out
            .outcome
            .imported
            .iter()
            .map(|item| (item.outcome.skill.clone(), item.outcome.revision.clone()))
            .collect();
        for (skill, revision) in imported {
            out.classify(ctx, &skill, &revision)?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct DraftPromote {
    pub(crate) id: String,
    pub(crate) skill: Option<String>,
    pub(crate) variant: Option<String>,
    pub(crate) targets: Vec<String>,
}

impl ChangeOp for DraftPromote {
    const NAME: &'static str = "draft-promote";
    type Out = Classified<crate::library_drafts::PromoteOutcome>;

    fn title(&self) -> String {
        format!("把草稿 {} 入库", self.id)
    }

    fn shadow_extra(&self) -> Vec<String> {
        // 只复制这一个草稿；不合规的 id 交给核心函数拒绝。
        let plain = !self.id.is_empty()
            && self
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
        plain
            .then(|| format!("drafts/{}", self.id))
            .into_iter()
            .collect()
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::library_drafts::promote_draft(
            ctx.loc,
            &crate::library_drafts::PromoteRequest {
                id: self.id.clone(),
                skill: self.skill.clone(),
                variant: self.variant.clone(),
                targets: self.targets.clone(),
            },
        )
        .map(Classified::new)
    }

    fn finish(&self, ctx: &Ctx, out: &mut Self::Out) -> AppResult<()> {
        let (skill, revision) = (out.outcome.skill.clone(), out.outcome.revision.clone());
        out.classify(ctx, &skill, &revision)
    }
}

// ── 影子预览里有不能真正执行的部分（运行 Harness 程序、联网） ─────────

#[derive(Serialize, Deserialize)]
pub(crate) struct LibraryVerify {
    pub(crate) revision: String,
    pub(crate) target: String,
    pub(crate) manual: Option<String>,
    pub(crate) note: Option<String>,
}

impl ChangeOp for LibraryVerify {
    const NAME: &'static str = "library-verify";
    type Out = crate::variant_verification::VerificationOutcome;

    fn title(&self) -> String {
        match &self.manual {
            Some(result) => format!(
                "记录修订 {} 在 {} 的人工验收结果：{result}",
                self.revision, self.target
            ),
            None => format!("在 {} 中验证修订 {}", self.target, self.revision),
        }
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        use crate::variant_verification::{verify_revision, ManualVerdict, VerifyRequest};
        verify_revision(
            ctx.loc,
            &VerifyRequest {
                revision: self.revision.clone(),
                target: self.target.clone(),
                manual: self.manual.clone().map(|result| ManualVerdict {
                    result,
                    note: self.note.clone(),
                }),
            },
        )
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let mut plan = shadow_plan(self, ctx)?;
        // 预览没有启动 Harness 程序：即使没有可写内容也不能当作结果。
        if plan
            .unchanged
            .as_ref()
            .is_some_and(|out| out.record.load.status == crate::variant_verification::PLANNED)
        {
            plan.unchanged = None;
        }
        Ok(plan)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct LocalKeep {
    pub(crate) skill: String,
    pub(crate) target: String,
}

impl ChangeOp for LocalKeep {
    const NAME: &'static str = "library-local-keep";
    type Out = crate::local_edits::KeepLocalEditOutcome;

    fn title(&self) -> String {
        format!(
            "把 {} 中的 Skill「{}」保留为本机自管",
            self.target, self.skill
        )
    }

    fn shadow_extra(&self) -> Vec<String> {
        vec!["local-edits/state.json".to_string()]
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::local_edits::keep_local_edit(ctx.loc, &self.skill, &self.target)
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct AiClassify {
    pub(crate) skills: Vec<String>,
}

impl ChangeOp for AiClassify {
    const NAME: &'static str = "library-ai-classify";
    type Out = AutoClassificationReport;

    fn title(&self) -> String {
        "把 Skill 内容发给已配置的 AI 接口并应用分类".to_string()
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::library_ai_classify::run_classify(ctx.loc, &self.skills)
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let mut plan = shadow_plan(self, ctx)?;
        let waiting = plan.unchanged.as_ref().is_some_and(|report| {
            report
                .results
                .iter()
                .any(|result| result.outcome == crate::library_ai_classify::PLANNED)
        });
        if waiting {
            plan.unchanged = None;
            let config =
                serde_json::to_value(crate::library_ai_classify::ai_config_status(ctx.loc)?)?;
            plan.preview["endpoint"] = config["endpoint"].clone();
            plan.preview["model"] = config["model"].clone();
            plan.binding["config"] = json!([config["endpoint"], config["model"]]);
        }
        Ok(plan)
    }
}

// ── 原本就有「预览编号」的操作 ────────────────────────────────────────

/// 预览编号与勾选项。
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Choice {
    /// 只用来核对，不属于操作内容：回传确认码时带不带都行。
    #[serde(skip)]
    pub(crate) preview_id: Option<String>,
    /// 只是查看预览：需要批准的变更这时不登记申请。
    #[serde(skip)]
    pub(crate) looking: bool,
    pub(crate) select: Vec<String>,
    pub(crate) deselect: Vec<String>,
}

impl Choice {
    fn explicit(&self) -> bool {
        self.preview_id.is_some() || !self.select.is_empty() || !self.deselect.is_empty()
    }

    fn id_or(&self, actual: &str) -> String {
        self.preview_id
            .clone()
            .unwrap_or_else(|| actual.to_string())
    }

    /// 由预览、勾选结果与风险原因组成计划。
    /// 给了预览编号或勾选项时原样报错；只看预览时，还不能执行只算「不发确认码」。
    fn plan<O: Serialize>(
        &self,
        preview: &O,
        token: &str,
        selected: AppResult<BTreeSet<String>>,
        risks: impl FnOnce(&[Value], &BTreeSet<String>) -> AppResult<Vec<String>>,
    ) -> AppResult<Plan<O>> {
        let explicit = self.explicit();
        let (ids, blocked) = match selected {
            Err(error) if explicit => return Err(error),
            Err(error) => (BTreeSet::new(), Some(error.to_string())),
            Ok(ids) if ids.is_empty() && !explicit => (
                ids,
                Some("没有默认勾选的可执行项；如需执行请明确勾选".to_string()),
            ),
            Ok(ids) => (ids, None),
        };
        let mut value = serde_json::to_value(preview)?;
        value["selected"] = json!(ids);
        let items = value["items"].as_array().cloned().unwrap_or_default();
        let reasons = risks(&items, &ids)?;
        let binding = json!({"selected": ids});
        Ok(Plan::from_preview(value, token.to_string(), binding)
            .needs_approval(reasons)
            .blocked(blocked)
            .looking(self.looking))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Distribute {
    pub(crate) skill: String,
    pub(crate) targets: Vec<String>,
    pub(crate) removes: Vec<String>,
    pub(crate) replaces: Vec<String>,
    pub(crate) choices: Vec<(String, String)>,
    pub(crate) choice: Choice,
}

impl Distribute {
    fn request(&self, preview_id: Option<String>) -> crate::distribution::DistributionRequest {
        crate::distribution::DistributionRequest {
            skill: self.skill.clone(),
            targets: self.targets.clone(),
            removes: self.removes.clone(),
            replaces: self.replaces.clone(),
            choices: self.choices.clone(),
            preview_id,
            select: self.choice.select.clone(),
            deselect: self.choice.deselect.clone(),
        }
    }
}

impl Distribute {
    /// 只读预览。
    pub(crate) fn preview(&self, ctx: &Ctx) -> AppResult<crate::distribution::DistributionPreview> {
        crate::distribution::preview_distribution(ctx.loc, &self.request(None))
    }
}

impl ChangeOp for Distribute {
    const NAME: &'static str = "library-distribute";
    type Out = crate::distribution::DistributionPreview;

    fn title(&self) -> String {
        format!("分发 Skill「{}」", self.skill)
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::distribution::confirm_distribution(ctx.loc, &self.request(Some(token.to_string())))
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = self.preview(ctx)?;
        let request = self.request(Some(self.choice.id_or(&preview.preview_id)));
        let selected = crate::distribution::check_confirmation(&preview, &request);
        self.choice
            .plan(&preview, &preview.preview_id, selected, |items, ids| {
                distribution_risks(ctx.loc, items, ids)
            })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Versions {
    pub(crate) operation: crate::install_versions::VersionOperation,
    pub(crate) skills: Vec<String>,
    pub(crate) targets: Vec<String>,
    pub(crate) version: Option<String>,
    pub(crate) revision: Option<String>,
    pub(crate) choice: Choice,
}

impl Versions {
    fn request(&self, preview_id: Option<String>) -> crate::install_versions::VersionRequest {
        crate::install_versions::VersionRequest {
            operation: self.operation,
            skills: self.skills.clone(),
            targets: self.targets.clone(),
            version: self.version.clone(),
            revision: self.revision.clone(),
            preview_id,
            select: self.choice.select.clone(),
            deselect: self.choice.deselect.clone(),
        }
    }
}

impl Versions {
    /// 只读预览。
    pub(crate) fn preview(&self, ctx: &Ctx) -> AppResult<crate::install_versions::VersionPreview> {
        crate::install_versions::preview_versions(ctx.loc, &self.request(None))
    }
}

impl ChangeOp for Versions {
    const NAME: &'static str = "library-versions";
    type Out = crate::install_versions::VersionPreview;

    fn title(&self) -> String {
        use crate::install_versions::VersionOperation;
        let action = match self.operation {
            VersionOperation::Update => "更新",
            VersionOperation::Pin => "固定",
            VersionOperation::Unpin => "取消固定",
            VersionOperation::Rollback => "回退",
        };
        if self.skills.is_empty() {
            format!("{action}本机安装的 Skill")
        } else {
            format!("{action} Skill：{}", self.skills.join("、"))
        }
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::install_versions::confirm_versions(ctx.loc, &self.request(Some(token.to_string())))
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = self.preview(ctx)?;
        let request = self.request(Some(self.choice.id_or(&preview.preview_id)));
        let selected = crate::install_versions::check_confirmation(&preview, &request);
        self.choice
            .plan(&preview, &preview.preview_id, selected, |items, ids| {
                distribution_risks(ctx.loc, items, ids)
            })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct LinkDistribute {
    pub(crate) targets: Vec<String>,
    pub(crate) choice: Choice,
}

impl LinkDistribute {
    fn request(
        &self,
        preview_id: Option<String>,
    ) -> crate::harness_category_links::LinkDistributionRequest {
        crate::harness_category_links::LinkDistributionRequest {
            targets: self.targets.clone(),
            preview_id,
            select: self.choice.select.clone(),
            deselect: self.choice.deselect.clone(),
        }
    }
}

impl LinkDistribute {
    /// 只读预览。
    pub(crate) fn preview(&self, ctx: &Ctx) -> AppResult<Value> {
        crate::harness_category_links::preview_link_distribution(ctx.loc, &self.request(None))
    }
}

impl ChangeOp for LinkDistribute {
    const NAME: &'static str = "library-link-distribute";
    type Out = Value;

    fn title(&self) -> String {
        "按 Harness 与分类的关联分发 Skill".to_string()
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::harness_category_links::confirm_link_distribution(
            ctx.loc,
            &self.request(Some(token.to_string())),
        )
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = self.preview(ctx)?;
        let token = preview["previewId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let request = self.request(Some(self.choice.id_or(&token)));
        let selected = crate::harness_category_links::validate_confirmation(&preview, &request);
        self.choice.plan(&preview, &token, selected, |items, ids| {
            distribution_risks(ctx.loc, items, ids)
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct McpDistribute {
    pub(crate) targets: Vec<String>,
    pub(crate) removes: Vec<String>,
    pub(crate) choice: Choice,
}

impl McpDistribute {
    /// 只读预览。
    pub(crate) fn preview(
        &self,
        ctx: &Ctx,
    ) -> AppResult<crate::mcp_distribution::McpDistributionOutput> {
        ctx.with_service(|service| {
            crate::mcp_distribution::preview_mcp_distribution(service, &self.targets, &self.removes)
        })
    }
}

impl ChangeOp for McpDistribute {
    const NAME: &'static str = "library-mcp-distribute";
    type Out = crate::mcp_distribution::McpDistributionOutput;

    fn title(&self) -> String {
        "把资源库中的 MCP 服务写入或移出 Harness".to_string()
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        ctx.with_service(|service| {
            crate::mcp_distribution::confirm_mcp_distribution(
                service,
                &self.targets,
                &self.removes,
                token,
                &self.choice.select,
                &self.choice.deselect,
            )
        })
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = self.preview(ctx)?;
        let selected = crate::mcp_distribution::check_confirmation(
            &preview,
            &self.choice.id_or(&preview.preview_id),
            &self.choice.select,
            &self.choice.deselect,
        );
        self.choice
            .plan(&preview, &preview.preview_id, selected, |items, ids| {
                Ok(items
                    .iter()
                    .filter(|item| {
                        item["id"].as_str().is_some_and(|id| ids.contains(id))
                            && item["action"] != "keep"
                    })
                    .map(|item| {
                        format!(
                            "{} 中 MCP 服务「{}」的启动命令、参数或连接信息会变化",
                            item["targetName"].as_str().unwrap_or("Harness"),
                            item["server"].as_str().unwrap_or("")
                        )
                    })
                    .collect())
            })
    }
}

/// 内置维护 Skill 的安装、升级与移除（工单 29）。
#[derive(Serialize, Deserialize)]
pub(crate) struct MaintenanceSkills {
    pub(crate) targets: Vec<String>,
    pub(crate) removes: Vec<String>,
    pub(crate) choice: Choice,
}

impl MaintenanceSkills {
    fn request(&self, preview_id: Option<String>) -> crate::maintenance_skills::MaintenanceRequest {
        crate::maintenance_skills::MaintenanceRequest {
            targets: self.targets.clone(),
            removes: self.removes.clone(),
            preview_id,
            select: self.choice.select.clone(),
            deselect: self.choice.deselect.clone(),
        }
    }

    /// 只读预览。
    pub(crate) fn preview(
        &self,
        ctx: &Ctx,
    ) -> AppResult<crate::maintenance_skills::MaintenancePreview> {
        crate::maintenance_skills::preview(ctx.loc, &self.request(None))
    }
}

impl ChangeOp for MaintenanceSkills {
    const NAME: &'static str = "maintenance-skills-distribute";
    type Out = crate::maintenance_skills::MaintenancePreview;

    fn title(&self) -> String {
        "安装、升级或移除内置维护 Skill".to_string()
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::maintenance_skills::confirm(ctx.loc, &self.request(Some(token.to_string())))
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = self.preview(ctx)?;
        let request = self.request(Some(self.choice.id_or(&preview.preview_id)));
        let selected = crate::maintenance_skills::check_confirmation(&preview, &request);
        self.choice
            .plan(&preview, &preview.preview_id, selected, |items, ids| {
                let mut reasons = Vec::new();
                for item in items {
                    // 自带内容没有可执行文件；会被换掉或移走的本机内容可能有。
                    if item["id"].as_str().is_some_and(|id| ids.contains(id)) {
                        reasons.extend(content_risks(
                            &format!(
                                "{} 中现有的「{}」",
                                item["targetName"].as_str().unwrap_or("Harness"),
                                item["skill"].as_str().unwrap_or_default()
                            ),
                            &[PathBuf::from(item["path"].as_str().unwrap_or_default())],
                            None,
                            true,
                        )?);
                    }
                }
                Ok(reasons)
            })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Upstream {
    pub(crate) skills: Vec<String>,
    pub(crate) choice: Choice,
}

impl Upstream {
    fn request(&self, preview_id: Option<String>) -> crate::library_upstream::UpstreamRequest {
        crate::library_upstream::UpstreamRequest {
            skills: self.skills.clone(),
            preview_id,
            select: self.choice.select.clone(),
            deselect: self.choice.deselect.clone(),
        }
    }
}

impl Upstream {
    /// 只读预览。
    pub(crate) fn preview(&self, ctx: &Ctx) -> AppResult<crate::library_upstream::UpstreamPreview> {
        crate::library_upstream::preview_upstream(ctx.loc, &self.request(None))
    }
}

impl ChangeOp for Upstream {
    const NAME: &'static str = "library-upstream-check";
    type Out = crate::library_upstream::UpstreamPreview;

    fn title(&self) -> String {
        "应用上游更新".to_string()
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::library_upstream::confirm_upstream(ctx.loc, &self.request(Some(token.to_string())))
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let (preview, selected, risks) = crate::library_upstream::plan_upstream(
            ctx.loc,
            self.request(self.choice.preview_id.clone()),
        )?;
        self.choice
            .plan(&preview, &preview.preview_id, Ok(selected), |_, _| {
                Ok(risks)
            })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Purge {
    #[serde(skip)]
    pub(crate) preview_id: Option<String>,
}

impl ChangeOp for Purge {
    const NAME: &'static str = "library-purge";
    type Out = Value;

    fn title(&self) -> String {
        "清理回收站与不再使用的修订".to_string()
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::library_trash::confirm_purge(ctx.loc, token)
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = crate::library_trash::preview_purge(ctx.loc)?;
        let blocked = (preview["usage"]["readable"] != true)
            .then(|| "使用记录不可读，未清理任何内容".to_string());
        let token = preview["previewId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if let Some(expected) = &self.preview_id {
            if let Some(reason) = blocked {
                return Err(AppError::Message(reason));
            }
            if expected != &token {
                return Err(AppError::Message("清理预览已过期，请重新预览".to_string()));
            }
        }
        Ok(Plan::from_preview(preview, token, Value::Null).blocked(blocked))
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct RevisionRestore {
    pub(crate) revision: String,
    #[serde(skip)]
    pub(crate) preview_id: Option<String>,
    #[serde(skip)]
    pub(crate) looking: bool,
}

impl ChangeOp for RevisionRestore {
    const NAME: &'static str = "library-revision-restore";
    type Out = crate::local_edits::RevisionRestorePreview;

    fn title(&self) -> String {
        format!("恢复被直接修改的修订 {}", self.revision)
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        crate::local_edits::confirm_revision_restore(ctx.loc, &self.revision, token)
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let preview = crate::local_edits::preview_revision_restore(ctx.loc, &self.revision)?;
        if let Some(expected) = &self.preview_id {
            crate::local_edits::check_restore(&preview, expected)?;
        }
        let current = crate::library_install::revision_content_dir(ctx.loc, &preview.revision);
        let risks = restore_risks(&preview, &current)?;
        let blocked = (!preview.restorable).then(|| {
            preview
                .reason
                .clone()
                .unwrap_or_else(|| "没有可用的恢复来源".to_string())
        });
        Ok(Plan::from_preview(
            serde_json::to_value(&preview)?,
            preview.preview_id.clone(),
            Value::Null,
        )
        .needs_approval(risks)
        .blocked(blocked)
        .looking(self.looking))
    }
}

/// 恢复会把哪些可执行文件或权限声明改回去；说不清差异时按需要批准处理。
fn restore_risks(
    preview: &crate::local_edits::RevisionRestorePreview,
    current: &Path,
) -> AppResult<Vec<String>> {
    let label = format!("Skill「{}」的修订恢复", preview.skill);
    let Some(diff) = &preview.diff else {
        return Ok(vec![format!("{label}无法列出具体差异，可能涉及可执行文件")]);
    };
    let executables: BTreeSet<String> = crate::variant_verification::executable_files(current)
        .unwrap_or_default()
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    let changed: Vec<&str> = diff
        .added
        .iter()
        .chain(&diff.removed)
        .chain(&diff.modified)
        .map(String::as_str)
        .collect();
    let affected: Vec<&str> = changed
        .iter()
        .copied()
        .filter(|path| {
            executables.contains(*path)
                || crate::variant_verification::executable_extension(
                    path.rsplit('/').next().unwrap_or(path),
                )
        })
        .collect();
    let mut reasons = Vec::new();
    if !affected.is_empty() {
        reasons.push(format!(
            "{label}涉及可执行文件变化：{}",
            affected.join("、")
        ));
    }
    if changed.contains(&"SKILL.md")
        && !crate::variant_verification::permission_metadata(current).is_null()
    {
        reasons.push(format!("{label}涉及权限声明变化（SKILL.md 元数据）"));
    }
    Ok(reasons)
}

#[derive(Serialize, Deserialize)]
pub(crate) struct MigrationConfirm {
    pub(crate) preview_id: String,
    pub(crate) decisions: BTreeMap<String, crate::library::ConflictChoice>,
}

impl MigrationConfirm {
    fn request(&self) -> crate::library::ConfirmRequest {
        crate::library::ConfirmRequest {
            preview_id: self.preview_id.clone(),
            decisions: self.decisions.clone(),
        }
    }
}

impl ChangeOp for MigrationConfirm {
    const NAME: &'static str = "migration-confirm";
    type Out = crate::library::ConfirmOutcome;

    fn title(&self) -> String {
        "确认迁移，初始化新版资源库".to_string()
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::library::confirm_migration(ctx.loc, &self.request())
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        crate::legacy_migration::check_isolation_containment(ctx.loc)?;
        if crate::legacy_migration::library_initialized(ctx.loc) {
            let library = ctx.loc.data_dir.join("library");
            return Ok(nothing_to_do(
                crate::library::ConfirmOutcome::AlreadyInitialized {
                    library: library.to_string_lossy().to_string(),
                },
            ));
        }
        let (_, preview, fingerprint) = crate::library::check_migration(ctx.loc, &self.request())?;
        let summary = json!({
            "previewId": self.preview_id,
            "backup": preview.backup.path,
            "skills": preview.skills.len(),
            "nameConflicts": preview.name_conflicts.len(),
            "decisions": self.decisions,
        });
        Ok(Plan::from_preview(summary, String::new(), json!(fingerprint)).nested())
    }
}

fn nothing_to_do<O>(out: O) -> Plan<O> {
    Plan::from_preview(json!({}), String::new(), Value::Null).unchanged(out)
}

#[derive(Serialize, Deserialize)]
pub(crate) struct MigrationRollback {}

impl ChangeOp for MigrationRollback {
    const NAME: &'static str = "migration-rollback";
    type Out = crate::library::RollbackOutcome;

    fn title(&self) -> String {
        "回退到迁移备份时的旧版数据与旧中枢".to_string()
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        crate::library::rollback(ctx.loc)
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let plan = crate::library::rollback_plan(ctx.loc)?;
        let value = serde_json::to_value(&plan)?;
        let binding = json!([plan.backup_name, plan.legacy_fingerprint, value]);
        Ok(Plan::from_preview(value, String::new(), binding))
    }
}

// ── 旧版入口（直接写中枢与 Harness） ──────────────────────────────────

#[derive(Serialize, Deserialize)]
pub(crate) struct SkillInstall {
    pub(crate) options: crate::models::RemoteInstallOptions,
}

impl ChangeOp for SkillInstall {
    const NAME: &'static str = "install-skill";
    type Out = crate::models::RemoteInstallResult;

    fn title(&self) -> String {
        format!("从 {} 安装 Skill 到中枢与所选 Harness", self.options.url)
    }

    fn apply(&self, ctx: &Ctx, token: &str) -> AppResult<Self::Out> {
        ctx.with_service(|service| {
            service.install_remote_source_checked(self.options.clone(), Some(token))
        })
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        ctx.with_service(|service| {
            let sources = service.remote_skill_sources(&self.options)?;
            let agents = service.list_agents()?;
            let hub = service.hub_skills_dir()?;
            let mut risks = Vec::new();
            let mut skills = Vec::new();
            for source in &sources.skills {
                let name = source.dir.file_name().unwrap_or_default();
                let mut places = vec![hub.join(name)];
                places.extend(
                    agents
                        .iter()
                        .filter(|agent| self.options.target_agent_ids.contains(&agent.id))
                        .map(|agent| Path::new(&agent.skills_path).join(name)),
                );
                // 每个会写入的位置单独比较，任何一处发生可执行文件变化都算。
                for place in &places {
                    risks.extend(content_risks(
                        &format!("写入 {} ", place.display()),
                        std::slice::from_ref(place),
                        Some(&source.dir),
                        true,
                    )?);
                }
                let states: Vec<Value> = places
                    .iter()
                    .map(|path| {
                        json!({
                            "path": path.to_string_lossy(),
                            "state": crate::distribution::observed_state(path),
                        })
                    })
                    .collect();
                skills.push(json!({"name": source.title, "places": states}));
            }
            let preview = json!({
                "source": self.options.url,
                "targets": self.options.target_agent_ids,
                "skills": skills,
            });
            Ok(
                Plan::from_preview(preview.clone(), sources.fingerprint, preview)
                    .nested()
                    .needs_approval(risks),
            )
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct SkillUninstall {
    pub(crate) skill: String,
    pub(crate) targets: Vec<String>,
}

impl ChangeOp for SkillUninstall {
    const NAME: &'static str = "uninstall-skill";
    type Out = Value;

    fn title(&self) -> String {
        format!(
            "从 {} 个位置卸载 Skill「{}」",
            self.targets.len(),
            self.skill
        )
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        ctx.with_service(|service| {
            service.uninstall_skill_from_agents(&self.skill, &self.targets)?;
            Ok(json!({"skill": self.skill, "targets": self.targets}))
        })
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        if self.targets.is_empty() {
            return Ok(nothing_to_do(json!({"skill": self.skill, "targets": []})));
        }
        ctx.with_service(|service| {
            let mut places = Vec::new();
            let mut risks = Vec::new();
            for target in &self.targets {
                let (agent, path) = service.uninstall_target(&self.skill, target)?;
                risks.extend(content_risks(
                    &format!("从 {} 卸载 Skill「{}」", agent.name, self.skill),
                    std::slice::from_ref(&path),
                    None,
                    true,
                )?);
                places.push(json!({
                    "target": target,
                    "targetName": agent.name,
                    "path": path.to_string_lossy(),
                    "state": crate::distribution::observed_state(&path),
                }));
            }
            let preview = json!({"skill": self.skill, "remove": places});
            Ok(Plan::from_preview(preview.clone(), String::new(), preview)
                .nested()
                .needs_approval(risks))
        })
    }
}

/// 所选 Harness 里这个服务当前的配置：申请之后被改过就要重新申请。
/// 返回可展示的目标列表、名称文字与现有配置的指纹（配置可能含密钥，不展示）。
fn mcp_targets(
    service: &crate::service::AppService,
    ids: &[String],
    server: &str,
) -> AppResult<(Vec<Value>, String, String)> {
    let agents = service.list_agents()?;
    let (servers, _) = service.mcp().scan_mcp_servers(&agents)?;
    let entries: Vec<_> = servers
        .iter()
        .filter(|entry| entry.name == server && entry.agent_ids.iter().any(|id| ids.contains(id)))
        .collect();
    let mut targets = Vec::new();
    let mut names = Vec::new();
    for id in ids {
        let agent = agents.iter().find(|agent| &agent.id == id);
        let name = agent.map_or(id.as_str(), |agent| agent.name.as_str());
        names.push(name.to_string());
        targets.push(json!({
            "target": id,
            "targetName": name,
            "known": agent.is_some(),
            "configured": entries.iter().any(|entry| entry.agent_ids.contains(id)),
        }));
    }
    let current = crate::hash::stable_fingerprint(&serde_json::to_value(&entries)?)?;
    Ok((targets, names.join("、"), current))
}

#[derive(Serialize, Deserialize)]
pub(crate) struct McpInstall {
    pub(crate) options: crate::models::RemoteMcpInstallOptions,
}

impl ChangeOp for McpInstall {
    const NAME: &'static str = "install-mcp-server";
    type Out = Vec<crate::models::McpOperationResult>;

    fn title(&self) -> String {
        format!(
            "把 MCP 服务「{}」写入所选 Harness",
            self.options.config.name
        )
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        ctx.with_service(|service| service.install_remote_mcp(self.options.clone()))
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        let config = &self.options.config;
        if self.options.target_agent_ids.is_empty() {
            return Err(AppError::Message("请至少选择一个目标 Agent。".into()));
        }
        ctx.with_service(|service| {
            let (targets, names, current) =
                mcp_targets(service, &self.options.target_agent_ids, &config.name)?;
            // 参数和环境变量的值可能是密钥：预览展示占位后的内容，环境变量只列名称。
            let safe = crate::mcp_library::prepare_server(
                &config.name,
                "stdio",
                config.command.as_deref(),
                &config.args,
                &config.env,
                config.url.as_deref(),
                &config.headers,
            );
            safe.refuse_masked()?;
            let mut preview = json!({
                "server": config.name,
                "command": safe.command,
                "args": safe.args,
                "env": config.env.keys().collect::<BTreeSet<_>>(),
                "localPaths": safe.local_values,
                "targets": targets,
            });
            crate::mcp_library::show_local_values(&mut preview, &json!(safe.local_values));
            let binding = json!([preview, current]);
            Ok(Plan::from_preview(preview, String::new(), binding)
                .nested()
                .needs_approval(vec![format!(
                    "{names} 中 MCP 服务「{}」的启动命令、参数或连接信息会变化",
                    config.name
                )]))
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct McpUninstall {
    pub(crate) name: String,
    pub(crate) targets: Vec<String>,
}

impl ChangeOp for McpUninstall {
    const NAME: &'static str = "remove-mcp-server";
    type Out = Vec<crate::models::McpOperationResult>;

    fn title(&self) -> String {
        format!("从所选 Harness 移除 MCP 服务「{}」", self.name)
    }

    fn apply(&self, ctx: &Ctx, _token: &str) -> AppResult<Self::Out> {
        ctx.with_service(|service| {
            let agents = service.list_agents()?;
            service
                .mcp()
                .remove_mcp_server_from_agents(&agents, &self.name, &self.targets)
        })
    }

    fn plan(&self, ctx: &Ctx) -> AppResult<Plan<Self::Out>> {
        if self.targets.is_empty() {
            return Ok(nothing_to_do(Vec::new()));
        }
        ctx.with_service(|service| {
            let (targets, names, current) = mcp_targets(service, &self.targets, &self.name)?;
            let preview = json!({"server": self.name, "targets": targets});
            let binding = json!([preview, current]);
            Ok(Plan::from_preview(preview, String::new(), binding)
                .nested()
                .needs_approval(vec![format!(
                    "{names} 中 MCP 服务「{}」会被移除，不再启动",
                    self.name
                )]))
        })
    }
}

// ── 桌面批准时按名字还原 ──────────────────────────────────────────────

macro_rules! registry {
    ($($op:ident),* $(,)?) => {
        /// 按登记的操作名还原申请；名字未知说明申请来自更新的版本。
        pub(crate) fn replay(operation: &str, params: Value) -> AppResult<Job> {
            match operation {
                $(<$op as ChangeOp>::NAME => job::<$op>(params),)*
                other => Err(AppError::Message(format!(
                    "不认识的操作 {other}，请升级后再批准"
                ))),
            }
        }

        #[cfg(test)]
        const NAMES: &[&str] = &[$(<$op as ChangeOp>::NAME),*];
    };
}

registry!(
    Recommend,
    Takeover,
    CategoryAdd,
    CategoryRename,
    CategoryDelete,
    CategorySet,
    CategoryUnlock,
    DeleteSkill,
    DeleteVariant,
    DeleteVersion,
    DeviceRetire,
    StateRestore,
    TrashRestore,
    SyncConfig,
    SyncDecide,
    SyncDecideMcp,
    SyncResolve,
    AiConfig,
    AiApprove,
    AiDismiss,
    CategoryLink,
    CategoryUnlink,
    InstallKeep,
    InstallUnkeep,
    HarnessSave,
    HarnessRemove,
    HarnessVerify,
    McpImport,
    McpAdd,
    McpFill,
    McpRemove,
    LibraryAdd,
    LibraryImport,
    DraftPromote,
    LibraryVerify,
    LocalKeep,
    AiClassify,
    Distribute,
    Versions,
    LinkDistribute,
    McpDistribute,
    MaintenanceSkills,
    Upstream,
    Purge,
    RevisionRestore,
    MigrationConfirm,
    MigrationRollback,
    SkillInstall,
    SkillUninstall,
    McpInstall,
    McpUninstall,
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_operation_name_is_unique() {
        let unique: BTreeSet<_> = NAMES.iter().collect();
        assert_eq!(unique.len(), NAMES.len());
    }
}
