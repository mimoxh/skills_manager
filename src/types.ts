export type AgentType = "universal" | "codex" | "claude" | "claudeCode" | "claudeCowork" | "cursor" | "trae" | "custom" | "cherryStudio" | "opencode"
  | "antigravity" | "devin" | "mimocode" | "xiaomiMimo" | "alma" | "qoder" | "qoderCn" | "dsh" | "orcaBots" | "hermes" | "kiro" | "shared";
export interface AgentSkillCopy {
  agentId: string;
  agentName: string;
  skillPath: string;
  title: string;
  version?: string | null;
  updatedAt?: string | null;
  description?: string;
  readme?: string;
  isRegistered?: boolean;
  sourceUrl?: string | null;
  installedAt?: string | null;
  isSymlink?: boolean;
  managedByHub?: boolean;
}

export interface GroupedSkill {
  title: string;
  bestCopy: AgentSkillCopy;
  copies: AgentSkillCopy[];
  installedAgentIds: string[];
  missingAgentIds: string[];
  userTags: string[];
  description?: string;
  readme?: string;
  sourceUrl?: string | null;
  installedAt?: string | null;
  isUniversal?: boolean;
  universalAgentId?: string | null;
}

export interface ImportSkillResult {
  imported: number;
  skipped: number;
  message: string;
}

export interface AgentProfile {
  id: string;
  name: string;
  type: AgentType;
  skillsPath: string;
  adapterConfig?: Record<string, unknown> | null;
  userTags: string[];
  supportsUniversal?: boolean;
}

export type HarnessStatus = "detected" | "added" | "notDetected" | "unreadable";

/** 一个工具的一份 MCP 配置；Qoder 的 IDE 和命令行版各有一份。 */
export interface McpEntryPoint {
  target: string;
  label: string;
  configPath: string | null;
  defaultPath: string | null;
  writable: boolean;
  reason: string | null;
}

export interface HarnessMcp {
  state: "writable" | "readonly" | "unverified" | "unsupported";
  reason: string | null;
  entries: McpEntryPoint[];
}

export interface HarnessPreset {
  type: AgentType;
  name: string;
  status: HarnessStatus;
  inMainList: boolean;
  /** 已隐藏：既不在主列表，也不在「添加工具」里。 */
  hidden: boolean;
  agentIds: string[];
  skillsPath: string | null;
  mcpConfigPath: string | null;
  /** 能否作为 MCP 写入目标；有配置文件不代表能写。 */
  mcpWritable: boolean;
  /** 各份 MCP 配置的位置与可写状态。 */
  mcp: HarnessMcp;
  message: string | null;
}

export interface HarnessVerificationRecord {
  harnessId: string;
  skill: string | null;
  result: "passed" | "failed";
  method: "manual" | string;
  note: string | null;
  recordedAt: string;
}

export interface HarnessVerification {
  harnessId: string;
  harnessName: string;
  skillsPath: string;
  mcpConfigPath: string | null;
  skill: string | null;
  steps: string[];
  records: HarnessVerificationRecord[];
}

export interface InitialData {
  skills: GroupedSkill[];
  agents: AgentProfile[];
  hiddenAgents: AgentProfile[];
}

// ── MCP 类型 ──────────────────────────────────────────────────────────

export type McpTransport = "stdio" | "http" | "sse";

// ── MCP 资源库类型（#24）─────────────────────────────────────────────

export interface LibraryMcpServer {
  formatVersion: number;
  name: string;
  transport: McpTransport;
  command: string | null;
  args: string[];
  env: Record<string, string>;
  url: string | null;
  headers: Record<string, string>;
  secrets: string[];
  localPaths: string[];
  origin: string;
  addedAt: string;
  missingSecrets: string[];
  missingLocalPaths: string[];
  writable: boolean;
  /** 本机已填写的路径，只有桌面界面拿得到；资源库里只存占位，不同步。 */
  localPathValues: Record<string, string>;
}

export interface FillOutcome {
  name: string;
  filled: string[];
  missingSecrets: string[];
  missingLocalPaths: string[];
  writable: boolean;
}

export interface McpImportCandidateSource {
  harnessId: string;
  harnessName: string;
  configPath: string;
  /** 这份配置属于哪个写入目标；Qoder 的 IDE 和命令行版不是同一个。 */
  target: string;
  /** 在来源工具里是停用的：导入后按启用处理。 */
  disabled: boolean;
}

export interface McpImportCandidate {
  id: string;
  name: string;
  transport: McpTransport;
  command: string | null;
  args: string[];
  env: Record<string, string>;
  url: string | null;
  headers: Record<string, string>;
  secrets: string[];
  localPaths: string[];
  sources: McpImportCandidateSource[];
  /** 来源里有、但导入不会带过来的字段名。 */
  dropped: string[];
  library: "absent" | "same" | "conflict";
}

export interface McpScanResult {
  candidates: McpImportCandidate[];
  warnings: string[];
}

export interface McpImportSelection {
  id: string;
  rename?: string;
}

export interface McpImportOutcome {
  imported: string[];
  unchanged: string[];
}

// ── Skills 同步类型 ──────────────────────────────────────────────────

// ── 远程源码与外部 Agent 集成类型 ─────────────────────────────────────

// ── 更新类型 ──────────────────────────────────────────────────────────

export interface AppUpdateInfo {
  currentVersion: string;
  latestVersion?: string | null;
  hasUpdate: boolean;
  releaseName?: string | null;
  releaseNotes?: string | null;
  releaseUrl?: string | null;
  publishedAt?: string | null;
  assetName?: string | null;
  assetSize?: number | null;
  canAutoInstall: boolean;
  message?: string | null;
}

export interface AppUpdateInstallResult {
  version: string;
  exePath: string;
  message: string;
}

// ---- 旧版数据迁移预览（工单 #5） ----

export interface MigrationBackupInfo {
  path: string;
  manifest: string;
  reused: boolean;
}

export interface PreviewSource {
  sourceUrl: string;
  relativePath?: string | null;
  ref?: string | null;
  commit?: string | null;
}

export interface PreviewSkill {
  legacyDir: string;
  legacyPath: string;
  skill: string | null;
  variant: string | null;
  pendingGroup: string | null;
  version: string;
  versionInferred: boolean;
  revision: string;
  mergedWith: string[];
  materializedLinks?: Array<{ path: string; target: string }>;
  source?: PreviewSource | null;
}

export interface PreviewConflictSource {
  legacyDir: string;
  legacyPath: string;
  source?: PreviewSource | null;
  sourceUpdatedAt?: string | null;
  modifiedAt?: string | null;
}

export interface PreviewConflictMember {
  revision: string;
  primary: boolean;
  version: string;
  versionInferred: boolean;
  legacyDirs: string[];
  sources: PreviewConflictSource[];
}

export interface PreviewModifiedDiff {
  path: string;
  summary: string;
  lineDiff?: string | null;
}

export interface PreviewConflictDiff {
  base: string;
  other: string;
  otherLegacyDir: string;
  added: string[];
  removed: string[];
  modified: PreviewModifiedDiff[];
}

export interface PreviewNameConflict {
  group: string;
  title: string;
  options: ("history" | "variant" | "separate")[];
  members: PreviewConflictMember[];
  diffs: PreviewConflictDiff[];
}

export interface PreviewCategory {
  legacySkill: string;
  legacyTag: string;
  category: string;
  locked: boolean;
}

export interface PreviewHarnessTags {
  harness: string;
  tags: string[];
  localOnly: boolean;
  linkedCategories: string[];
}

export interface PreviewUnrecognized {
  item: string;
  path: string;
  reason: string;
}

export interface MigrationPreview {
  previewId: string;
  backup: MigrationBackupInfo;
  skills: PreviewSkill[];
  nameConflicts: PreviewNameConflict[];
  categories: PreviewCategory[];
  harnessTags: PreviewHarnessTags[];
  unrecognized: PreviewUnrecognized[];
}

export type MigrationStartup =
  | { status: "notNeeded"; notice?: string }
  | { status: "ready"; preview: MigrationPreview; notice?: string };

export type ConfirmOutcome =
  | { status: "migrated"; library: string; skills: number; revisions: number; harnessTags: string }
  | { status: "alreadyInitialized"; library: string };

export interface MigrationStatusLibrary {
  path: string;
  createdAt?: string | null;
  backup?: string | null;
}

export interface MigrationStatus {
  libraryInitialized: boolean;
  legacyDataPresent: boolean;
  needsPreview: boolean;
  library?: MigrationStatusLibrary | null;
}

/** 新版装到 Harness、回退带不走的内容。 */
export interface MigrationRollbackPlan {
  backup: string;
  harnessInstalls: Array<{
    skill: string;
    target: string;
    targetName: string;
    path: string;
    linked: boolean;
    next: string;
  }>;
  mcpWrites: Array<{ server: string; target: string; configPath: string; next: string }>;
  unreadableRecords: string[];
}

export interface LibraryRevisionFile {
  path: string;
  sha256: string;
  size: number;
}

export interface LibraryOrigin {
  legacyDir?: string | null;
  source?: PreviewSource | null;
  folder?: string | null;
  archive?: { path: string; entry?: string | null } | null;
  derivedFrom?: string | null;
}

export interface LibraryVerificationFlag {
  path: string;
  kinds: string[];
  change: "added" | "changed";
}

export interface LibraryVerificationLoad {
  status: string;
  harness?: string | null;
  harnessVersion?: string | null;
  skills: string[];
  reason?: string | null;
}

export interface LibraryVerificationRecord {
  revision: string;
  target: string;
  targetName: string;
  status: "passed" | "failed" | "unverified" | "pending";
  method: "automatic" | "manual";
  structure: {
    ok: boolean;
    reasons: string[];
  };
  content: {
    previousRevision?: string | null;
    flags: LibraryVerificationFlag[];
  };
  load: LibraryVerificationLoad;
  note?: string | null;
  recordedAt: string;
}

export interface LibraryRevisionVerification extends LibraryVerificationRecord {
  targetConfigured: boolean;
}

export interface LibraryVerificationOutcome extends LibraryVerificationRecord {
  recorded: boolean;
  steps?: string[];
}

export interface LibraryRevisionEntry {
  revision: string;
  importedAt: string;
  origins: LibraryOrigin[];
  integrity: "ok" | "mismatch" | "missing";
  distributable: boolean;
  verifications?: LibraryRevisionVerification[];
  pendingTargets?: PendingTarget[];
  distributableTo?: string[];
}

/** 文件清单和只读核对只在打开「验证与文件」时读取。 */
export interface LibraryRevisionFiles {
  revision: string;
  files: LibraryRevisionFile[];
  writeProtected: boolean;
}

export interface LibraryVersionEntry {
  version: string;
  versionInferred: boolean;
  revisions: LibraryRevisionEntry[];
}

export interface LibraryVariantEntry {
  name: string;
  targets: string[];
  recommended: LibraryRecommendation | null;
  versions: LibraryVersionEntry[];
}

export interface LibraryCategoryEntry {
  name: string;
  locked: boolean;
}

export interface LibrarySkillEntry {
  name: string;
  /** 推荐修订里 SKILL.md 的简介；没有时为 null。 */
  description: string | null;
  categories: LibraryCategoryEntry[];
  categoriesLocked: boolean;
  variants: LibraryVariantEntry[];
}

export interface LibraryListing {
  initialized: boolean;
  path: string | null;
  skills: LibrarySkillEntry[];
}

export interface RevisionFileText {
  revision: string;
  path: string;
  size: number;
  text: string;
  truncated: boolean;
}

export interface PendingTarget {
  target: string;
  targetName: string;
  targetConfigured: boolean;
}

export type DraftSource =
  | {
      kind: "revision";
      revision: string;
      skill: string;
      variant: string;
      version: string;
    }
  | { kind: "folder"; folder: string };

export interface DraftListItem {
  id: string;
  name: string;
  path: string;
  createdAt: string;
  expiresAt: string;
  expiringSoon: boolean;
  source: DraftSource;
  fingerprint: string;
  passedTargets: string[];
}

export interface DraftNotice {
  id: string;
  name: string;
  expiresAt: string;
  message: string;
}

export interface CleanedDraft {
  id: string;
  name: string;
  expiresAt: string;
}

export interface DraftListOutcome {
  drafts: DraftListItem[];
  notices: DraftNotice[];
  cleaned: CleanedDraft[];
}

export interface DraftShowVerification extends LibraryVerificationRecord {
  stale: boolean;
}

export interface DraftPromotedRecord {
  revision: string;
  skill: string;
  variant: string;
  version: string;
  at: string;
}

export interface DraftShow {
  id: string;
  name: string;
  path: string;
  createdAt: string;
  expiresAt: string;
  expiringSoon: boolean;
  source: DraftSource;
  fingerprint: string;
  files: LibraryRevisionFile[];
  verifications: DraftShowVerification[];
  promotable: boolean;
  blockers: string[];
  promoted: DraftPromotedRecord[];
}

export interface DraftDetail {
  id: string;
  path: string;
  fingerprint: string;
  createdAt: string;
  expiresAt: string;
  source: DraftSource;
}

export interface PromoteOutcome {
  status: string;
  skill: string;
  variant: string;
  targets: string[];
  version: string;
  versionInferred: boolean;
  revision: string;
  newSkill: boolean;
  newVariant: boolean;
}

export interface LibraryRecommendation {
  version: string;
  versionInferred: boolean;
  revision: string;
  mode: "auto" | "manual";
  setAt: string;
}

export interface LibraryHistoryTargetVerification {
  target: string;
  targetName: string;
  status: string;
  method: string;
  recordedAt: string;
  targetConfigured: boolean;
}

export interface LibraryHistoryEntry {
  version: string;
  versionInferred: boolean;
  revision: string;
  importedAt: string;
  origins: LibraryOrigin[];
  integrity: "ok" | "mismatch" | "missing";
  distributable: boolean;
  recommended: boolean;
  verification: {
    status: "passed" | "failed" | "unverified";
    targets?: LibraryHistoryTargetVerification[];
  };
}

export interface LibraryHistoryVariant {
  name: string;
  targets: string[];
  recommended: LibraryRecommendation | null;
  history: LibraryHistoryEntry[];
}

export interface LibraryHistory {
  skill: string;
  variants: LibraryHistoryVariant[];
}

export interface LibraryRecommendOutcome {
  status: string;
  skill: string;
  variant: string;
  previous: LibraryRecommendation | null;
  recommended: LibraryRecommendation;
}

export interface ImportSource {
  kind: string;
  input: string;
  location: string;
  ref?: string | null;
  subpath?: string | null;
  commit?: string | null;
}

/** 文件很多的依赖目录，例如 node_modules；只作提示。 */
export interface DependencyDir {
  path: string;
  files: number;
}

export interface ImportCandidate {
  path: string;
  name: string;
  description?: string | null;
  version?: string | null;
  location: string;
  selected: boolean;
  existingSkill?: string | null;
  dependencies?: DependencyDir[];
}

export interface ImportScan {
  source: ImportSource;
  skills: ImportCandidate[];
}

export interface ImportedSkill {
  path: string;
  status: string;
  skill: string;
  variant: string;
  version: string;
  versionInferred: boolean;
  revision: string;
  newSkill: boolean;
  decision: string | null;
}

export interface ImportOutcome {
  source: ImportSource;
  imported: ImportedSkill[];
  pending: PendingImport[];
}

export interface CategoryCount {
  name: string;
  skillCount: number;
  lockedSkillCount: number;
}

export interface CategoryListing {
  categories: CategoryCount[];
  uncategorizedCount: number;
  skillCount: number;
}

export interface CategoryDeleteImpactSkill {
  name: string;
  locked: boolean;
}

export interface CategoryDeleteImpact {
  skills: CategoryDeleteImpactSkill[];
  becomesUncategorized: string[];
  linkedHarnesses: string[];
}

export interface CategoryDeleteOutcome {
  status: "deleted" | "confirmationRequired";
  category: string;
  impact: CategoryDeleteImpact;
}

export interface SkillCategoriesOutcome {
  status: "updated" | "unchanged" | "unlocked";
  skill: string;
  categories: string[];
  locked: boolean;
}

export interface CategoryRenameOutcome {
  status: "renamed" | "unchanged";
  from: string;
  to: string;
  skills: string[];
}

export interface CompareOutcome {
  source: ImportSource;
  items: CompareItem[];
}

export interface CompareItem {
  path: string;
  name: string;
  version: string;
  versionInferred: boolean;
  revision: string;
  location: string;
  origin: LibraryOrigin;
  existingSkill: string;
  identical: IdenticalRevision | null;
  options: string[];
  suggested: {
    variant: string;
    separate: string;
  };
  comparisons: VariantComparison[];
}

export interface VariantComparison {
  variant: string;
  targets: string[];
  version: string;
  versionInferred: boolean;
  revision: string;
  importedAt: string;
  origins: LibraryOrigin[];
  integrity: "ok" | "mismatch" | "missing";
  added: string[];
  removed: string[];
  modified: PreviewModifiedDiff[];
}

export interface IdenticalRevision {
  variant: string;
  version: string;
  revision: string;
}

export interface ImportDecision {
  path: string;
  choice: "history" | "variant" | "separate";
  name?: string | null;
}

export interface PendingImport {
  path: string;
  name: string;
  existingSkill: string;
  options: string[];
}

export interface HarnessScan {
  harnesses: HarnessScanEntry[];
  skills: HarnessSkill[];
  warnings: string[];
}

export interface HarnessScanEntry {
  id: string;
  name: string;
  type: string;
  skillsPath: string;
  status: string;
  message?: string | null;
  unmanaged: number;
  managed: number;
}

export interface HarnessSkillRef {
  id: string;
  name: string;
  type: string;
}

export interface HarnessCopy {
  harness: string;
  harnessName: string;
  path: string;
  link?: string | null;
  status: string;
}

export interface HarnessSkill {
  id: string;
  revision: string;
  name: string;
  description?: string | null;
  version?: string | null;
  harnesses: HarnessSkillRef[];
  copies: HarnessCopy[];
  existingSkill?: string | null;
  inLibrary?: LibraryRevisionLocation | null;
  selected: boolean;
  dependencies?: DependencyDir[];
}

export interface LibraryRevisionLocation {
  skill: string;
  variant: string;
  version: string;
}

export interface TakeoverOutcome {
  imported: TakeoverImported[];
  pending: TakeoverPending[];
}

export interface TakeoverImported {
  id: string;
  name: string;
  status: string;
  skill: string;
  variant: string;
  version: string;
  versionInferred: boolean;
  revision: string;
  newSkill: boolean;
  decision: string | null;
  copies: TakeoverImportedCopy[];
}

export interface TakeoverImportedCopy {
  harness: string;
  harnessName: string;
  path: string;
  status: string;
}

export interface TakeoverPending {
  id: string;
  name: string;
  existingSkill: string;
  options: string[];
  compareSource: string;
}

export interface LibrarySyncConfigView {
  endpoint: string | null;
  bucket: string | null;
  region: string;
  encrypt: boolean;
  prefix: string;
  intervalMinutes: number;
  hasAccessKeyId: boolean;
  hasSecretAccessKey: boolean;
  hasPassword: boolean;
}

export interface LibrarySyncConfigInput {
  endpoint: string;
  bucket: string;
  region: string;
  encrypt: boolean;
  intervalMinutes?: number;
  accessKeyId?: string;
  secretAccessKey?: string;
  password?: string;
  clearPassword?: boolean;
}

export interface LibrarySyncFinding {
  rule: string;
  path: string;
  line?: number | null;
  reason: string;
  excerpt: string;
}

export interface LibrarySyncBlockedItem {
  revision: string;
  skill: string;
  variant: string;
  version: string;
  findings: LibrarySyncFinding[];
}

export interface LibrarySyncExcludedItem {
  revision: string;
  skill: string;
  variant: string;
  version: string;
  reason: string;
}

export interface LibrarySyncPlacement {
  skill: string;
  variant: string;
  version: string;
  revision: string;
}

export interface LibrarySyncSkippedItem {
  revision: string;
  skill: string;
  reason: string;
}

export interface LibrarySyncMetadataReportItem {
  kind: string;
  key: string;
  reason?: string;
}

export interface LibrarySyncMcpBlockedItem {
  server: string;
  findings: LibrarySyncFinding[];
}

export interface LibrarySyncMetadataConflict {
  kind: string;
  key: string;
  localValue: unknown;
  remoteValue: unknown;
  remoteDevice: string;
  remoteStampAt: string;
  detectedAt: string;
  id?: string;
  category?: string;
  localClock?: Record<string, number>;
  candidates?: unknown[];
}

export interface LibrarySyncReport {
  status: string;
  prefix: string;
  encrypted: boolean;
  uploaded: LibrarySyncPlacement[];
  downloaded: LibrarySyncPlacement[];
  blocked: LibrarySyncBlockedItem[];
  excluded: LibrarySyncExcludedItem[];
  skipped: LibrarySyncSkippedItem[];
  metadataApplied?: LibrarySyncMetadataReportItem[];
  metadataDeferred?: LibrarySyncMetadataReportItem[];
  mcpBlocked?: LibrarySyncMcpBlockedItem[];
  metadataConflicts?: LibrarySyncMetadataConflict[];
}

export interface LibrarySyncDecisionView {
  revision: string;
  decision: string;
  decidedAt: string;
}

export interface LibrarySyncPendingUpload {
  revision: string;
  skill: string;
  variant: string;
  version: string;
  enqueuedAt: string | null;
  attempts: number;
  lastAttemptAt: string | null;
  lastError: string | null;
}

export interface LibrarySyncSameNameConflictRevision {
  revision: string;
  variant: string;
  version: string;
}

export interface LibrarySyncSameNameConflict {
  skill: string;
  localSkill: string;
  deviceId: string;
  revisions: LibrarySyncSameNameConflictRevision[];
  detectedAt: string;
}

export interface LibrarySyncStatusView {
  configured: boolean;
  endpoint: string | null;
  bucket: string | null;
  region: string;
  encrypt: boolean;
  prefix: string;
  intervalMinutes: number;
  hasAccessKeyId: boolean;
  hasSecretAccessKey: boolean;
  hasPassword: boolean;
  deviceId: string;
  lastRunAt?: string | null;
  lastError?: string | null;
  lastResult?: unknown;
  pendingReview: LibrarySyncBlockedItem[];
  excludedRevisions: LibrarySyncExcludedItem[];
  decisions: LibrarySyncDecisionView[];
  pendingUploadCount: number;
  pendingUploads: LibrarySyncPendingUpload[];
  sameNameConflictCount: number;
  sameNameConflicts: LibrarySyncSameNameConflict[];
  metadataConflictCount?: number;
  metadataConflicts?: LibrarySyncMetadataConflict[];
  libraryDeletions?: LibrarySyncDeletionView[];
  mcpDecisions?: LibrarySyncMcpDecisionView[];
}

export interface LibrarySyncDeletionView {
  kind: string;
  skill: string;
  revisions: string[];
  deletedAt?: string;
  source?: string;
}

export interface LibrarySyncMcpDecisionView {
  server: string;
  decision: string;
  decidedAt: string;
}

export interface LibrarySyncConflictSide {
  device: string;
  value: unknown;
  stampAt?: string | null;
}

export interface LibrarySyncConflict {
  id: string;
  category: string;
  kind: string;
  key?: string | null;
  skill?: string | null;
  local?: LibrarySyncConflictSide | null;
  remote: LibrarySyncConflictSide[];
  detectedAt: string;
  resolutions: string[];
}

export interface LibrarySyncConflictList {
  conflictCount: number;
  conflicts: LibrarySyncConflict[];
}

export interface ChangeRequestMcpDefinition {
  command?: string | null;
  args?: string[];
  env?: Record<string, string>;
  url?: string | null;
  headers?: Record<string, string>;
}

/** 导入会带来的内容：权限声明前后对照与 Skill 里的每个文件。像密钥的片段已换成占位。 */
export interface ChangeRequestContent {
  skill: string;
  variant: string;
  version: string;
  newSkill: boolean;
  permissions: {
    before: Record<string, unknown> | null;
    after: Record<string, unknown> | null;
  };
  files: {
    path: string;
    change: "added" | "removed" | "modified" | "unchanged";
    executable: boolean;
    size: number | null;
  }[];
  /** 清单过长时只给前一部分，这里是总数。 */
  fileCount: number;
}

export interface ChangeRequestPreview {
  items?: {
    id: string;
    cause?: string;
    configPath?: string;
    path?: string;
    diff?: RevisionDiff;
    launch?: { before: ChangeRequestMcpDefinition | null; after: ChangeRequestMcpDefinition | null };
  }[];
  selected?: string[];
  command?: string | null;
  args?: string[];
  mcpServers?: {
    name: string;
    before: ChangeRequestMcpDefinition | null;
    after: ChangeRequestMcpDefinition | null;
  }[];
  changes?: { path: string; change: string }[];
  contentChanges?: ChangeRequestContent[];
  [key: string]: unknown;
}

/** CLI 或 MCP 发起、只能由本人在桌面决定的变更。 */
export interface ChangeRequest {
  id: string;
  operation: string;
  title: string;
  /** 一句话说清这次要做什么；不含启动参数、来源地址或任何值。 */
  summary: string;
  reasons: string[];
  entry: string;
  createdAt: string;
  status: string;
  preview: ChangeRequestPreview;
  decidedAt?: string;
  error?: string;
}

export interface LibrarySyncConflictResolved {
  id: string;
  resolution: string;
  value: unknown;
  appliedAt?: string;
  choice?: string;
  name?: string;
  effective?: string;
}

export interface LibrarySyncConnectionCheck {
  status: "ok" | "failed" | "skipped" | string;
  message: string;
}

export interface LibrarySyncConnectionReport {
  ok: boolean;
  endpoint: string;
  bucket: string;
  checks: {
    address: LibrarySyncConnectionCheck;
    credentials: LibrarySyncConnectionCheck;
    bucket: LibrarySyncConnectionCheck;
  };
}

export interface InstallHint {
  kind: string;
  variants: string[];
  message: string;
}

export interface InstallItem {
  target: string;
  targetName: string;
  agentId?: string;
  skillsPath?: string;
  path?: string;
  status: string;
  variant?: string;
  selection?: string;
  mode?: string;
  version?: string;
  revision?: string;
  candidates?: string[];
  reason?: string;
  hints?: InstallHint[];
  outsideLinks?: { path: string; target: string }[];
  /** 这一处在多个工具共用的目录里。 */
  sharedRoot?: boolean;
  affected?: AffectedHarness[];
}

/** 改动共享目录时会受影响的工具；隐藏的工具同样读得到，也要列出。 */
export interface AffectedHarness {
  target: string;
  targetName: string;
  agentId: string;
  hidden: boolean;
}

export interface InstallRecordView {
  skill: string;
  target: string;
  targetName: string;
  agentId: string;
  variant: string;
  selection: string;
  mode: string;
  version: string;
  revision: string;
  fingerprint: string;
  method: string;
  linkTarget?: string;
  path: string;
  /** 所在目录，对应 `InstallListing.roots`。 */
  rootId?: string;
  /** 装在共享目录时，当初是为哪些工具装的。 */
  requestedBy?: string[];
  installedAt: string;
  hints?: InstallHint[];
}

export type RootKind = "own" | "shared" | "foreign" | "system" | "builtin";

/** 工具实际读取的一个目录；数字小的优先。 */
export interface ReadRoot {
  rootId: string;
  path: string;
  kind: RootKind;
  priority: number;
  verified: string;
}

/** 一个工具实际能用到的 Skill 数；系统与应用内置的单列，不进 `total`。 */
export interface HarnessCounts {
  total: number;
  direct: number;
  shared: number;
  foreign: number;
  unmanaged: number;
  system: number;
  builtin: number;
}

export interface InstallHarness {
  target: string;
  targetName: string;
  agentId: string;
  skillsPath: string;
  supported: boolean;
  /** 应用内置与隔离目录只读。 */
  writable: boolean;
  isolated: boolean;
  installRoot?: string;
  installStrategy: "own" | "shared";
  readRoots: ReadRoot[];
  counts: HarnessCounts;
  /** `counts.total` 数的就是这些位置。 */
  skills: string[];
  warnings?: { kind: string; path: string; message: string }[];
  /** 技能目录读不出来的原因。 */
  readError?: string;
}

export interface SkillRootView {
  id: string;
  path: string;
  kind: RootKind;
  writable: boolean;
  exists: boolean;
  readError?: string;
}

/** 已在 Harness 目录里、但没有安装记录的副本；只读清单也用这个结构。 */
export interface LocalCopyView {
  skill: string;
  target: string;
  targetName: string;
  agentId: string;
  rootId: string;
  path: string;
  link?: string;
  state: "registrable" | "linked" | "renamed" | "modified" | "unmanaged" | "unreadable" | "system" | "builtin" | "isolated" | "foreign";
  reason: string;
  /** `skill` 是不是资源库里的名称。 */
  inLibrary: boolean;
  /** 没有读到内容时不给出。 */
  sameContent?: boolean;
  /** 现在的内容接管过；没接管过的要先接管。 */
  takenOver: boolean;
}

export interface UpdateSuggestion {
  skill: string;
  target: string;
  targetName: string;
  agentId: string;
  path: string;
  fromVersion: string;
  fromRevision: string;
  version: string;
  revision: string;
  status: string;
  reason?: string;
}

export interface InstallListing {
  harnesses: InstallHarness[];
  installs: InstallRecordView[];
  updateSuggestions: UpdateSuggestion[];
  localCopies: LocalCopyView[];
  /** 系统内置、应用内置与隔离目录里的，只供查看。 */
  readonlyCopies: LocalCopyView[];
  roots: SkillRootView[];
  /** 识别到了应用、但没有可用的技能目录。 */
  notices: { target: string; targetName: string; message: string }[];
}

/** 指向已不存在目标的旧安装记录。 */
export interface StaleRecord {
  id: string;
  kind: string;
  kindName: string;
  skill: string;
  agentId: string;
  harnessName: string;
  path: string;
  label: string;
  reason: string;
  selectable: boolean;
  defaultSelected: boolean;
}

export interface StaleRecordsPreview {
  executed: boolean;
  previewId: string;
  items: StaleRecord[];
  removed?: number;
  /** 清理前 state.json 的备份位置。 */
  backup?: string;
}

export interface RevisionDiff {
  added: string[];
  removed: string[];
  modified: string[];
}

export interface DistributionGroup {
  target: string;
  targetName: string;
  agentId?: string;
  skillsPath?: string;
  items: string[];
}

export interface LocalEditView {
  state: string;
  label: string;
  revision?: string;
  currentFingerprint?: string;
  options: string[];
}

export interface DistributionBackup {
  id: string;
  path: string;
}

export interface DistributionItem extends InstallItem {
  id: string;
  action: "install" | "update" | "remove" | "keep" | "register" | "replace" | "keepLocal" | string;
  cause: string;
  fromRevision?: string;
  diff?: RevisionDiff;
  localEdit?: LocalEditView;
  backup?: DistributionBackup;
  method?: string;
  observed: string;
  selectable: boolean;
  defaultSelected: boolean;
  result?: "succeeded" | "skipped" | "failed" | string;
}

export interface DistributionConflict {
  path: string;
  items: string[];
}

export interface DistributionSummary {
  succeeded: number;
  skipped: number;
  failed: number;
}

export interface DistributionPreview {
  skill: string;
  executed: boolean;
  previewId: string;
  groups: DistributionGroup[];
  items: DistributionItem[];
  conflicts: DistributionConflict[];
  summary?: DistributionSummary;
}

/** 全部接管待确认的副本；确认后登记为本程序管理。 */
export interface RegistrationPreview {
  executed: boolean;
  previewId: string;
  items: (DistributionItem & { skill: string })[];
  summary?: DistributionSummary;
}

/** 本程序写入 Harness、尚未移除的 MCP 条目。 */
export interface McpInstallView {
  server: string;
  target: string;
  targetName: string;
  configPath: string;
  inLibrary: boolean;
}

export interface McpDistributionGroup {
  target: string;
  targetName: string;
  agentId?: string;
  configPath?: string;
  format?: string;
  items: string[];
}

export interface McpDistributionItem {
  id: string;
  server: string;
  target: string;
  targetName: string;
  agentId?: string;
  configPath?: string;
  format?: string;
  action: "install" | "update" | "keep" | "remove" | string;
  status: "ready" | "pendingFill" | "blocked" | "unchanged" | string;
  cause: string;
  reason?: string;
  missingSecrets: string[];
  missingLocalPaths: string[];
  entry?: string;
  launch?: { before: ChangeRequestMcpDefinition | null; after: ChangeRequestMcpDefinition | null };
  observed: string;
  selectable: boolean;
  defaultSelected: boolean;
  result?: "succeeded" | "skipped" | "failed" | string;
  resultReason?: string;
  /** 写进去之后的影响说明，逐条列出。 */
  notes?: string[];
  /** 会明文写入密钥时的警告；只有字段名与变量名，永远不含值。 */
  warning?: string;
  plaintextFields?: string[];
  /** 被覆盖内容的加密备份位置。 */
  backup?: string;
}

export interface McpDistributionSummary {
  succeeded: number;
  skipped: number;
  failed: number;
}

export interface McpDistributionOutput {
  executed: boolean;
  previewId: string;
  groups: McpDistributionGroup[];
  items: McpDistributionItem[];
  summary?: McpDistributionSummary;
}

export interface HarnessLinkedCategory {
  name: string;
  exists: boolean;
}

export interface HarnessCategoryLink {
  target: string;
  targetName: string;
  categories: HarnessLinkedCategory[];
  linkedInstalls: string[];
  keptInstalls: string[];
}

export interface HarnessCategoryLinkListing {
  links: HarnessCategoryLink[];
}

export interface LinkDistributionItem extends DistributionItem {
  skill: string;
  linkedBy: string[];
  kept: boolean;
}

export interface LinkDistributionPreview {
  executed: boolean;
  previewId: string;
  links: HarnessCategoryLink[];
  groups: DistributionGroup[];
  items: LinkDistributionItem[];
  conflicts: DistributionConflict[];
  summary?: DistributionSummary;
}

export interface MaintenanceSkillHarness {
  target: string;
  targetName: string;
  path: string;
  status: "notInstalled" | "current" | "upgradable" | "newer" | "modified" | "occupied" | "unsupported";
  installedVersion: string | null;
  reason: string | null;
}

export interface MaintenanceSkillList {
  skills: Array<{
    name: string;
    description: string;
    version: string;
    content: string;
    harnesses: MaintenanceSkillHarness[];
  }>;
}

export interface MaintenanceSkillItem {
  id: string;
  skill: string;
  target: string;
  targetName: string;
  path: string;
  action: "install" | "update" | "replace" | "register" | "remove" | "keep";
  cause: string;
  reason: string | null;
  fromVersion: string | null;
  toVersion: string | null;
  diff: { added: string[]; removed: string[]; modified: string[] } | null;
  selectable: boolean;
  defaultSelected: boolean;
  sharedRoot?: boolean;
  affected?: AffectedHarness[];
  backup?: string;
  result?: "succeeded" | "skipped" | "failed";
}

export interface MaintenanceSkillPreview {
  previewId: string;
  executed: boolean;
  items: MaintenanceSkillItem[];
  summary?: DistributionSummary;
}

export type VersionOperation = "update" | "pin" | "unpin" | "rollback";

export interface VersionPreview {
  operation: VersionOperation;
  executed: boolean;
  previewId: string;
  skills: string[];
  groups: DistributionGroup[];
  items: DistributionItem[];
  summary?: DistributionSummary;
}

export interface AiClassifyConfigView {
  configured: boolean;
  endpoint: string | null;
  model: string | null;
  hasApiKey: boolean;
  reviewCount: number;
}

export interface AiClassifyReviewEntry {
  skill: string;
  kind: "newCategory" | "lowConfidence" | "failed" | string;
  stage: string;
  suggestedCategories: string[];
  proposedCategories: string[];
  confidence: number | null;
  reason: string;
  attempts: number;
  revision: string;
  at: string;
}

export interface AiClassifyReviewListing {
  items: AiClassifyReviewEntry[];
}

export interface AiClassifyResult {
  skill: string;
  outcome: string;
  categories?: string[];
  reviewKind?: string;
  reason?: string;
  requests: number;
}

export interface AiClassifyReport {
  results: AiClassifyResult[];
}

// —— 回收站、历史与设备（#30）——
export interface TrashProtectedRevision {
  revision: string;
  reasons: string[];
}

export interface LibraryTrashItem {
  id: string;
  kind: string;
  skill?: string;
  variant?: string;
  version?: string;
  deletedAt: string;
  expiresAt: string;
  expired: boolean;
  source?: string;
  protectedRevisions?: TrashProtectedRevision[];
}

export interface LibraryTrashView {
  items: LibraryTrashItem[];
}

export interface HarnessImpactEntry {
  skill?: string;
  server?: string;
  variant?: string;
  target: string;
  targetName?: string;
  configPath?: string;
  fromRevision?: string | null;
  toRevision?: string | null;
  localEdit?: LocalEditView;
  reason?: string;
  next?: string;
}

export interface TrashRestoreOutcome {
  id: string;
  kind: string;
  restored: boolean;
  harnessImpact: HarnessImpactEntry[];
}

export interface PurgePlanItem {
  id: string;
  kind: string;
  action: string;
  reason?: string;
  expired?: boolean;
  protectedRevisions?: TrashProtectedRevision[];
}

export interface LibraryPurgePreview {
  previewId: string;
  now?: string;
  usage: { readable: boolean; source?: string; error?: string };
  trash: PurgePlanItem[];
  history?: { expiredEntries: number };
  purged?: string[];
  removedRemoteObjects?: number;
  removedHistoryEntries?: number;
}

export interface LibraryDeviceEntry {
  deviceId: string;
  label: string;
  thisDevice: boolean;
  retired: boolean;
  retiredAt?: string;
  updatedAt?: string;
  revisions?: string[];
}

export interface LibraryDevicesView {
  thisDevice: string;
  fetchedAt?: string | null;
  devices: LibraryDeviceEntry[];
  protectedRevisions?: TrashProtectedRevision[];
}

export interface StateHistoryEntry {
  id: string;
  at: string;
  current?: boolean;
  value: unknown;
  device?: string | null;
  thisDevice?: boolean;
}

export interface LibraryStateHistoryView {
  kind: string;
  name?: string;
  entries: StateHistoryEntry[];
}

export interface StateRestoreOutcome {
  kind: string;
  changed?: boolean;
  harnessImpact: HarnessImpactEntry[];
}

export interface LocalEditInstallEntry {
  id: string;
  skill: string;
  target: string;
  targetName: string;
  agentId: string;
  path: string;
  method: string;
  revision?: string;
  state: string;
  label: string;
  reason: string;
  currentFingerprint?: string;
  diff?: RevisionDiff;
  options: string[];
  savedDrafts: string[];
  keptAt?: string;
}

export interface LocalEditRestoreSource {
  kind: string;
  id?: string;
  path?: string;
}

export interface LocalEditRevisionEntry {
  revision: string;
  skill: string;
  variant: string;
  version: string;
  state: string;
  currentFingerprint?: string;
  diff?: RevisionDiff;
  affectedInstalls: string[];
  restoreSources: LocalEditRestoreSource[];
  restorable: boolean;
  reason: string;
  options: string[];
  importedDrafts: string[];
}

export interface LocalEditBackupEntry {
  id: string;
  kind: string;
  skill: string;
  target?: string;
  agentId?: string;
  revision?: string;
  originalPath: string;
  path: string;
  fingerprint: string;
  createdAt: string;
}

export interface LocalEditsListing {
  installs: LocalEditInstallEntry[];
  revisions: LocalEditRevisionEntry[];
  backups: LocalEditBackupEntry[];
}

export interface KeepLocalEditOutcome {
  status: string;
  skill: string;
  target: string;
  agentId: string;
  keptAt: string;
}

export interface SaveLocalEditOutcome {
  status: string;
  draft: DraftDetail;
}

export interface RevisionImportOutcome {
  status: string;
  draft: DraftDetail;
}

export interface RestoreAffectedInstall {
  id: string;
  target: string;
  targetName: string;
  path: string;
}

export interface RevisionRestorePreview {
  revision: string;
  skill: string;
  variant: string;
  version: string;
  executed: boolean;
  previewId: string;
  state: string;
  currentFingerprint?: string;
  diff?: RevisionDiff;
  restorable: boolean;
  reason?: string;
  source?: LocalEditRestoreSource;
  restoreSources: LocalEditRestoreSource[];
  affected: RestoreAffectedInstall[];
  backupRoot: string;
  status?: string;
  backup?: LocalEditBackupEntry;
}

export interface UpstreamVersionRef {
  version: string;
  versionInferred: boolean;
  revision: string;
}

export interface UpstreamInfo {
  commit: string;
  version: string;
  versionInferred: boolean;
  revision: string;
  inLibrary: boolean;
  passedTargets: string[];
}

export interface UpstreamResult {
  status: "advanced" | "imported" | "skipped" | "failed" | string;
  reason?: string;
  recommended?: UpstreamVersionRef;
}

export interface UpstreamSummary {
  advanced: number;
  imported: number;
  skipped: number;
  failed: number;
}

export interface UpstreamItem {
  id: string;
  skill: string;
  variant: string;
  source?: PreviewSource | null;
  status: "updateAvailable" | "upToDate" | "locallyModified" | "failed" | string;
  reason: string;
  current?: UpstreamVersionRef | null;
  upstream?: UpstreamInfo | null;
  added: string[];
  removed: string[];
  modified: PreviewModifiedDiff[];
  selectable: boolean;
  defaultSelected: boolean;
  result?: UpstreamResult;
}

export interface UpstreamPreview {
  executed: boolean;
  previewId: string;
  skills: string[];
  items: UpstreamItem[];
  summary?: UpstreamSummary;
}
