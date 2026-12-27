# Skills Manager

[English](README_EN.md)

Skills Manager 是一个本地 Windows 桌面工具，用于管理多个 AI 客户端中的 Agent Skills 和 MCP server 配置。Skill 与 MCP 先进资源库，再按你的选择写进本机各个 Harness；写入前都有预览，不用再手动复制文件夹或逐个编辑配置文件。

<p align="center">
  <img src="assets/preview-overview.png" alt="Skills Manager 本机工作台：待批准的变更、待处理事项，以及资源库装到了哪些工具" width="900" />
</p>

<p align="center"><sub>图中是合成的演示数据</sub> · <a href="assets/SCREENSHOTS.md">查看更多截图 →</a></p>

## 主要功能

- **本机工作台**：打开就看到待批准的变更和待处理事项（同步冲突、疑似敏感内容、AI 待审、MCP 待补填、本机修改），处理完立即消失；右侧画出资源库装到了哪些工具。
- **变更中心**：从标题栏打开。各页的开关只记下你想要的状态，和自动比对出来的安装、更新、移除一起列在这里，逐项写明原因、文件差异和启动命令，勾选后才执行；移除默认不勾选，同一目录有多个来源时由你选一个。
- **搜索**：`Ctrl/⌘ + K` 找 Skill、工具和 MCP，或执行没有风险的操作。
- **Skills 资源库**：分类在导航里展开，列表和详情并排。文件夹、ZIP 和 Git 地址共用一个「导入」入口，也能接管各 Harness 里已有的技能。每个 Skill 保留变体、版本、来源与验证记录，可改选推荐版本、固定、回退和从回收站恢复。
- **Harness 管理**：自动识别 19 个预设：Codex、Claude、Claude Code、Claude Desktop Cowork、Cursor、Trae、OpenCode、Cherry Studio、Antigravity、Devin CLI、MiMo Code、小米 MiMo 桌面版、Alma、Qoder、Qoder CN、DSH、Orca Bot、Hermes、Kiro（安装位置与只读规则见[技能目录一览](#技能目录一览)）。每个 Harness 一张卡片，只显示检测到或手动添加的，其余预设在「添加工具」里，也可以添加自定义 Harness。直接在卡片上勾选要安装的分类，该分类的 Skill 会持续出现在变更里。
- **MCP 资源库**：从本机 Harness 勾选导入，或粘贴 JSON 添加；再逐个服务选择要写入的 Harness，预览启动命令后确认。支持 `stdio`、`http`、`sse`，密钥只存系统钥匙串。
- **多设备同步**：通过你自己的 S3 桶同步资源库，可选客户端加密。冲突项单独暂停，其他内容照常同步；Harness 设置和安装记录只留在本机。
- **外部 Agent 接入（MCP Server 与 CLI）**：内置 stdio MCP Server（`SkillsManager.exe mcp`）与命令行工具，另有五个维护 Skill 教 Agent 如何安全地使用它们。涉及可执行文件、MCP 启动命令或权限的变更只能由本人在桌面批准；对外输出默认遮盖用途不明的 MCP 启动参数。
- **程序自更新**：Windows 版在「设置 → 关于与更新」检查新版本、查看版本说明并安装；下载包必须与发布页给出的 SHA-256 一致，缺少或不符都拒绝安装。macOS 版只打开发布页。
- **外观**：默认浅色，也可以固定深色或跟随系统；主色有靛蓝、海蓝、松绿和石墨四种。

## 技术栈

- 前端：React、TypeScript、Vite
- 桌面框架：Tauri 2
- 后端：Rust
- 数据处理：本地文件；同步走 S3 兼容存储

## 开发方式

安装依赖：

```powershell
npm install
```

启动 Vite Web 开发服务：

```powershell
npm run dev
```

以开发模式启动 Tauri 桌面应用：

```powershell
npm run desktop:dev
```

构建 Tauri 应用：

```powershell
npm run native:build
```

### 数据位置

资源库与本机记录保存在数据目录。旧版的 Skills 中枢（`SkillsManager.exe` 旁的 `skills/`）不再由桌面管理，迁移后原样保留；命令行 `install`、`uninstall` 与 MCP `install_skill`、`uninstall_skill` 只保留名字，不再改动它（见「CLI 与 MCP 的变更确认」）。旧版的仓库目录、「不需要全覆盖」标记和豁免已移除：旧数据留在原处，不再使用，也不会被删除。

便携版要自更新，程序目录必须允许当前用户写入，不要放在受保护的 `Program Files` 下。

运行 Rust 测试：

```powershell
npm run test:rust
```

运行界面规则的单元测试，以及用无头 Edge/Chrome 打开构建产物、注入合成数据的流程测试（不启动桌面，不读写本机数据）：

```powershell
npm run test:ui
npm run build
npm install --prefix .temp/verify --no-audit playwright-core@1.65.2
npm run test:ui:browser
```

### 预设 Harness 自动识别

Skills Manager 只按安装痕迹读取本机目录来识别预设 Harness，识别过程不会创建或修改 Harness 目录。主列表只显示已检测到或手动添加的 Harness；未检测到的预设保留在 Harness 页的「添加工具」中，可手动加入。某个预设目录不可读时只在主列表标记该项为「异常」，不影响其他预设识别。

CLI 可使用 `harness-presets [--json]`（别名 `presets`）查看同一结果（加 `--include-hidden` 连同已隐藏的），用 `add-agent <type> [--path <技能目录>]`（别名 `add-harness`）添加其中一个预设；MCP 工具 `list_harness_presets` 返回相同 JSON。名称和技能目录留空时由程序补默认值。

不想看到的 Harness 可以隐藏，预设和自定义都一样：在卡片菜单里点「隐藏」，或运行 `hide-agent <id>`（别名 `hide-harness`）。隐藏后它不再出现在列表和分发目标里，也不参与安装与同步，重新检测不会让它回来；它的目录、配置、安装记录、标签和验收记录都原样保留。在 Harness 页打开「显示已隐藏」或运行 `unhide-agent <id>`（别名 `unhide-harness`）即可恢复。隐藏名单只保存在本机。

Harness 设置只保存在本机、不进入同步内容：技能目录、MCP 配置位置、adapterConfig、添加与识别状态以及其他每台电脑各自的 Harness 配置都不会同步。

| 预设 | Windows 默认技能目录 | macOS 默认技能目录（未实测，待验） |
|---|---|---|
| Codex | `%USERPROFILE%\.codex\skills` | `~/.codex/skills` |
| Claude | `%APPDATA%\Claude\skills` | `~/Library/Application Support/Claude/skills` |
| Claude Code | `%USERPROFILE%\.claude\skills` | `~/.claude/skills` |
| Claude Desktop Cowork | `%LOCALAPPDATA%\Claude-3p\local-agent-mode-sessions\skills-plugin\<工作区>\<插件>\skills`（插件目录） | `~/Library/Application Support/Claude-3p/local-agent-mode-sessions/skills-plugin/<工作区>/<插件>/skills`（插件目录） |
| Cursor | `%USERPROFILE%\.cursor\skills` | `~/.cursor/skills` |
| Trae | `%USERPROFILE%\.trae\skills` | `~/.trae/skills` |
| OpenCode | `%XDG_CONFIG_HOME%\opencode\skills`，未设置时为 `%USERPROFILE%\.config\opencode\skills` | `$XDG_CONFIG_HOME/opencode/skills`，未设置时为 `~/.config/opencode/skills` |
| Cherry Studio | `%APPDATA%\CherryStudio\Data\Skills` | `~/Library/Application Support/CherryStudio/Data/Skills` |

#### 技能目录一览

每个 Harness 按顺序读一个或多个目录，同名时靠前的生效；卡片、工作台和 Skills 页的数字都由这张表算出。

| Harness | 自己的目录（按优先级） | 还会读取 | 新安装写到 |
|---|---|---|---|
| Codex | `$CODEX_HOME/skills`，默认 `~/.codex/skills` | `~/.agents/skills`；`.system`（系统自带，只读） | 共享目录 |
| Cursor | `~/.cursor/skills` | `~/.agents/skills` | 共享目录 |
| OpenCode | `~/.config/opencode/skills` | `~/.claude/skills`、`~/.agents/skills` | 共享目录 |
| Antigravity | `~/.gemini/config/skills`、`~/.gemini/antigravity-cli/skills`、`~/.gemini/skills` | `~/.agents/skills` | 共享目录 |
| Devin CLI | Windows：`%APPDATA%\devin\skills`、`%APPDATA%\cognition\skills`；macOS：`~/.config/devin/skills`、`~/.config/cognition/skills` | `~/.agents/skills` | 共享目录 |
| MiMo Code | `~/.config/mimocode/skills` | `~/.agents/skills` | 共享目录 |
| DSH | `$DSH_HOME/skills`，默认 `~/.dsh/skills` | `~/.agents/skills`（可由 `DSH_AGENTS_HOME` 改到别处） | 共享目录；`DSH_AGENTS_HOME` 指向别处时写自己的目录 |
| Claude Code | `$CLAUDE_CONFIG_DIR/skills`，默认 `~/.claude/skills` | — | 自己的目录 |
| Alma | `~/.config/alma/skills` | `~/.claude/skills` | 自己的目录 |
| Claude、Trae、Qoder、Qoder CN | 见上表；Qoder 为 `~/.qoder/skills`，Qoder CN 为 `~/.qoder-cn/skills` | — | 自己的目录 |
| Hermes、Kiro | `%LOCALAPPDATA%\hermes\skills` 或 `~/.hermes/skills`；`~/.kiro/skills` | — | 自己的目录，且只在目录已存在时可用 |
| 小米 MiMo 桌面版 | `%APPDATA%\Xiaomi MiMo\engine-config\skills`（应用内置） | — | 只读，不写入也不接管 |
| Orca Bot: <名称> | `~/.orca/bots/<名称>/skills`，逐个识别 | — | 只读，彼此隔离，不分发 |

- **共享目录**：`~/.agents/skills` 被多个 Harness 直接读取。装到其中任何一个，都只在共享目录写入一次。安装、更新、移除的预览用 `sharedRoot` 与 `affected` 列出全部受影响的 Harness（含已隐藏的），桌面确认前弹窗逐个列明。某个 Harness 自己的目录里已有单独的同名副本时，仍操作它自己那一份。给 Harness 改过技能目录后，新安装写到改过的目录。
- **只读内容**：系统自带（`.system`）、应用内置和 Orca Bot 的 Skill 默认折叠，不计入主计数。
- **Devin（Windows）**：`~/.config/devin/skills` 不在 Devin 的实际扫描路径里；里面有内容时只给出提示，不移动也不删除。
- **Hermes、Kiro**：只装了桌面端、没有本地技能目录时，只提示「已检测到桌面端，未发现本地 Skills 目录」，不猜路径，也不创建目录。
- Skills 页把资源库里没有的本机 Skill 列为「未接管」，并给出接管入口，不会自动导入。

#### MCP 配置一览

下表是各 Harness 用户级 MCP 配置的默认位置。「写入目标」是命令里 `<服务>=<目标>` 等号后面的名字；Qoder 和 Qoder CN 的 IDE 与命令行版各读各的文件，所以是两个目标。

| Harness | 写入目标 | Windows | macOS | 格式 | 状态 |
|---|---|---|---|---|---|
| Codex | `codex` | `%USERPROFILE%\.codex\config.toml` | `~/.codex/config.toml` | TOML | 可写 |
| Claude Code | `claudeCode` | `%USERPROFILE%\.claude.json` | `~/.claude.json` | 标准 JSON | 可写 |
| Cursor | `cursor` | `%USERPROFILE%\.cursor\mcp.json` | `~/.cursor/mcp.json` | JSON | 可写 |
| Trae | `trae` | `%APPDATA%\Trae\User\mcp.json` | `~/Library/Application Support/Trae/User/mcp.json` | JSON | 可写 |
| OpenCode | `opencode` | `%USERPROFILE%\.config\opencode\opencode.json` 或同目录 `opencode.jsonc` | `~/.config/opencode/opencode.json` 或同目录 `opencode.jsonc` | JSONC | 可写 |
| Antigravity | `antigravity` | `%USERPROFILE%\.gemini\config\mcp_config.json` | `~/.gemini/config/mcp_config.json` | JSON | 可写 |
| Devin CLI | `devin` | `%APPDATA%\devin\mcp_config.json` | `~/.config/devin/mcp_config.json` | JSONC | 可写 |
| MiMo Code | `mimocode` | `%USERPROFILE%\.config\mimocode\mimocode.jsonc`，也读同目录 `mimocode.json`、`config.json` | `~/.config/mimocode/mimocode.jsonc`，也读同目录 `mimocode.json`、`config.json` | JSONC | 可写 |
| Alma | `alma` | `%USERPROFILE%\.config\alma\mcp.json` | `~/.config/alma/mcp.json` | 标准 JSON | 可写 |
| Qoder IDE | `qoder.ide` | `%USERPROFILE%\.qoder\mcp.json` | `~/.qoder/mcp.json` | JSON | 可写 |
| Qoder CLI | `qoder.cli` | `%USERPROFILE%\.qoder\settings.json` | `~/.qoder/settings.json` | JSONC | 可写 |
| Qoder CN IDE | `qoderCn.ide` | `%USERPROFILE%\.qoder-cn\mcp.json` | `~/.qoder-cn/mcp.json` | JSON | 可写 |
| Qoder CN CLI | `qoderCn.cli` | `%USERPROFILE%\.qoder-cn\settings.json` | `~/.qoder-cn/settings.json` | JSONC | 可写 |
| Kiro | `kiro` | `%USERPROFILE%\.kiro\settings\mcp.json` | `~/.kiro/settings/mcp.json` | JSON | 可写 |
| DSH | — | `%USERPROFILE%\.dsh\cordis.patch.yml` | `~/.dsh/cordis.patch.yml` | YAML | 只能导入 |
| Hermes | — | `%LOCALAPPDATA%\hermes\config.yaml` 或 `%USERPROFILE%\.hermes\config.yaml` | `~/.hermes/config.yaml` | YAML | 只能导入 |
| Claude | — | `%APPDATA%\Claude\claude_desktop_config.json` | `~/Library/Application Support/Claude/claude_desktop_config.json` | JSON | 待核实：部分 Windows 安装读的是另一个文件，先不读不写 |
| 小米 MiMo 桌面版 | — | — | — | — | 待核实：可能和 MiMo Code 共用，先不读不写 |
| Cherry Studio | — | — | — | 应用自己的数据库 | 不支持 |
| Claude Desktop Cowork | — | — | — | — | 不支持：没有自己的配置，在 Claude 桌面版里设置 |
| Orca Bot | — | — | — | — | 不支持：请用 `orca bot tools` 管理 |

`CODEX_HOME`、`CLAUDE_CONFIG_DIR`、`XDG_CONFIG_HOME`（OpenCode、MiMo Code）、`MIMOCODE_HOME`、`QODER_CONFIG_DIR`、`QODERCN_CONFIG_DIR`（命令行版）、`KIRO_HOME`、`DSH_HOME`、`HERMES_HOME` 改过位置时跟着改。

位置依据各工具的官方文档、源码或本机实测。其中 Trae 的路径来自官方社区；国际版 Qoder IDE 的路径只在 Windows 上实测过，macOS 待验。

### 自定义 Harness

除内置预设外，可以登记任意本地 Harness；`~/.agents/skills` 由本程序作为共享目录管理，不能再登记成自定义 Harness。只填名称和技能目录即可作为 Skills 分发目标；此时它不会出现在 MCP 写入目标中。若要写入 MCP 配置，`mcpConfigPath` 与 `mcpFormat` 必须同时填写；格式支持 `generic`、`claude`、`codex`、`opencode`、`trae`。写入前会按所选格式检查既有文件内容：目标文件不存在或为空可以创建；若文件语法不符，或服务段键显示它是其他 MCP 格式，本程序拒绝写入并保持文件不变，避免误改其他 Harness 的配置。`generic` / `claude` / `trae` 使用 JSON 的 `mcpServers`，`opencode` 使用 JSON/JSONC 的 `mcp`，`codex` 使用 TOML 的 `mcp_servers`。

自定义 Harness 的目录不能与其他已保存或已识别 Harness（包括中枢）重复。不再使用时可以隐藏，设置、人工验收记录和技能目录中的文件都会保留。由于程序无法自动启动或刷新未知 Harness，验收采用人工流程：详情页或 CLI 会列出检查步骤，可针对全部技能或某个已安装技能记录「通过 / 未通过」与备注，历史只保存在本机。

CLI 示例：

```powershell
# 添加仅分发 Skills 的自定义 Harness
.\SkillsManager.exe add-agent custom --name "Acme Agent" --path "D:\tools\acme\skills"

# 添加可作为 MCP 写入目标的自定义 Harness
.\SkillsManager.exe add-agent custom --name "Acme Agent" --path "D:\tools\acme\skills" --mcp-config "D:\tools\acme\mcp.json" --mcp-format generic

# 查看机器可读 Harness 列表（含 type、skillsPath 与 supportsMcp）
.\SkillsManager.exe list-agents --json

# 编辑名称、目录或 MCP 设置；--no-mcp 可清除 MCP 设置
.\SkillsManager.exe edit-agent "<从 list-agents 复制的 Agent ID>" --name "Acme Agent v2"
.\SkillsManager.exe edit-agent "<Agent ID>" --mcp-config "D:\tools\acme\mcp.toml" --mcp-format codex

# 查看人工验收步骤与历史；或针对已安装技能记录结果
.\SkillsManager.exe verify-harness "<Agent ID>"
.\SkillsManager.exe verify-harness "<Agent ID>" --skill "demo-skill" --result passed --note "手动触发成功"

# 隐藏与恢复 Harness（预设和自定义都可以）；文件、配置与安装记录都保留
.\SkillsManager.exe hide-agent "<Agent ID>"
.\SkillsManager.exe list-agents --include-hidden
.\SkillsManager.exe unhide-agent "<Agent ID>"
```

桌面端 Harness 页提供相同能力：自定义表单保留「不使用 MCP」选项；选择格式后必须填写 MCP 配置文件路径；自定义 Harness 详情页包含「人工验收」区。

### 同机双开

同机双开第二个桌面实例时，为第二个进程设置独立数据目录（否则会争用同一 `state.json`）：

```powershell
$env:SKILLS_MANAGER_DATA_DIR="D:\tmp\skills-manager-device-b"
npm run desktop:dev
```

### 隔离运行（开发与验收）

设置 `SKILLS_MANAGER_ISOLATION_ROOT` 为一个绝对路径后，桌面、CLI 和 stdio MCP 的数据目录、技能中枢、用户主目录、全部 Agent 目录与 MCP 配置、临时目录、WebView 数据和机密都落在该目录内；机密不进系统钥匙串，自更新停用，子进程继承隔离后的 `HOME`、`USERPROFILE`、`APPDATA`、`LOCALAPPDATA` 与临时目录，git 不读取系统配置和宿主指定的配置（因而不会经凭据助手访问系统钥匙串）。根目录必须为空或带 `.skills-manager-isolation` 标记，不能与真实用户目录或真实 Agent 目录重叠，本身也不能是链接；任何路径越界时程序拒绝启动且不写入文件，状态文件里保存的路径（含本地同步目录）、含上级跳转的路径和经联接或符号链接指向外部的目录同样按越界处理。macOS 的 WKWebView 无法把数据放进隔离根目录，隔离模式下拒绝启动桌面，CLI 与 stdio MCP 不受影响。

```powershell
$env:SKILLS_MANAGER_ISOLATION_ROOT="$env:TEMP\sm-iso-a"
.\SkillsManager.exe list-agents
.\SkillsManager.exe isolation-clean "$env:TEMP\sm-iso-a"   # 只删除带标记的隔离根目录
pwsh scripts/desktop-isolation-smoke.ps1                    # 原生桌面隔离冒烟
```

debug 构建（`npm run desktop:dev`、`cargo run`、`cargo test` 启动的程序）在启动最开始检查：未设置 `SKILLS_MANAGER_ISOLATION_ROOT`、且 `HOME` 等于账户真实主目录（macOS/Linux 按 `getpwuid` 取，不信任 `HOME`；Windows 未设隔离根目录时一律视为真实主目录）时拒绝运行并以退出码 2 退出，连 `--help` 也不例外。请设置隔离根目录或把 `HOME` 等指向临时目录后再运行；确需使用真实主目录时显式设置 `SKILLS_MANAGER_DEV_ALLOW_REAL_HOME=1`。release 构建不受影响。

### 旧版数据备份与迁移预览

- 桌面启动时若检测到旧版数据（数据目录的 `state.json` 或中枢技能）且新版资源库尚未初始化，会先把旧版数据完整备份到 `<数据目录>\migration\backups\<时间>-<id>\`（`data/`、`hub/` 与 `manifest.json`：逐文件 sha256 校验与 MCP 配置引用；MCP 配置只引用路径与摘要，不复制本体），然后展示迁移预览。技能内部的符号链接会按原目标以链接形式备份，并原样进入迁移后的修订（绝不跟随），因此指纹与 `library-add` 一致；清单文件符号链接若解析后仍留在技能内，则像 `library-add` 一样跟随；指向技能外的列为无法识别且绝不跟随；中枢顶层条目本身是符号链接时会列为「链接技能，未迁移」，说明链接目标并提示可经 `library-scan` / `library-import` 从目标导入，绝不跟随。以上是 macOS/Linux 的做法；在 Windows 上，技能内指向该技能内部的链接（符号链接或目录联接）会复制成内容相同的普通文件再迁移，预览逐条标出（JSON 为 `materializedLinks`），旧中枢里的原链接不动；技能内有越出技能目录、循环、目标不存在、指向 `.git` 或展开后过大（超过 10000 项或 512 MB）的链接时，该技能列为无法识别并说明是哪条链接，不迁移也不改动原件，其余技能照常迁移。回退时优先把仍在原处的链接原样移回；链接已被删除时重建，没有权限重建的安全链接恢复为内容相同的普通文件并列出，其余无法重建的会中止回退且不改动当前数据。
- 预览内容：旧技能到 Skill / 变体 / 版本 / 修订的映射（内容相同的旧副本按指纹合并为同一修订）、技能标签 → 锁定分类、Agent 标签保留为本机 Harness 标签（不关联分类），以及无法识别的项（原样保留在备份中，不静默丢弃）。
- 同名但内容不同的技能不会自动合并，而是列为「同名待决定」组；每组按最小旧目录名排序的第一份是锚点，固定成为该 Skill 的通用变体，其余每一份分别选择：`history`（作为锚点通用变体下的历史版本）、`variant`（作为同一 Skill 的新变体）或 `separate`（作为独立 Skill）。桌面预览页可查看成员来源和行级差异并逐份选择；CLI 用 `--decide <旧目录名>=<history|variant|separate>`（可重复）。旧的按组写法会被拒绝并提示新写法。
- 确认迁移是一次性初始化：桌面点击「确认迁移」，或运行 `migration-confirm --preview-id <id> [--decide <旧目录名>=<history|variant|separate>] [--json]`。成功后新版资源库位于 `<数据目录>\library\`，本机 Harness 标签位于 `<数据目录>\harness-tags.json`；迁移只执行一次，重复确认不会重复迁移。可用 `migration-status [--json]` 查看是否已初始化、是否需要预览及来源备份。
- 旧版数据未变化时复用已有的完整备份，不会每次重复备份；备份失败时不生成预览并给出原因。「取消并退出」后旧版数据、旧中枢与全部 Harness 目录和配置与启动前逐字节一致；预览和确认阶段都不上传任何内容。
- 迁移前（有旧版数据且新版资源库尚未初始化）CLI 除 `migration-preview`、`migration-confirm`、`migration-status`、`migration-rollback`、`isolation-clean` 与帮助（`--help`/`-h`/`help`）之外的命令一律以非零退出码拒绝并提示先完成迁移，不做任何改动；stdio MCP 只响应 initialize 与 tools/list，每次工具调用都返回错误，完成迁移并重启 MCP 服务后恢复正常。
- 全新安装（无旧版数据）会在首次运行普通命令或启动桌面时自动初始化空资源库，不需要迁移，也不提供回退。备份与指纹排除新版自己产生的本机文件：`catalog-index.sqlite`（含 `-wal`/`-shm`）、`harness-verifications.json`、`library-mcp-local.json`、接管待确认登记 `harness-takeovers.json`、新版同步的配置 `library-sync.json`、锁 `library-sync.lock` 与待补传队列 `library-sync-queue.json`、草稿目录 `drafts/`、本机安装记录 `library-installs.json`、变体验证运行目录 `verification/`、本机修改状态及备份 `local-edits/`、维护 Skill 安装记录 `maintenance-skills.json`、MCP 分发写入记录 `library-mcp-installs.json` 与工具配置的加密备份 `mcp-config-backups/`。
- 回退：桌面「设置 → 高级 → 旧版数据」可请求回退并重启；CLI 使用 `migration-rollback [--yes] [--json]`。不带 `--yes` 只显示计划、绝不写入；带 `--yes` 才用备份恢复旧版数据与旧中枢。回退不改动 Harness：计划（CLI 与桌面确认框）会先列出新版装到各 Harness 的技能和 MCP 写入，CLI 还给出对应的卸载命令，请先卸载再回退；这只是提醒，仍可直接回退，但安装记录会随资源库移走，留下的副本、失效链接与 MCP 条目要自行清理。JSON 字段为 `harnessInstalls`、`mcpWrites`，安装记录读不出来时列入 `unreadableRecords`。新版资源库和本机 Harness 标签会移到 `<数据目录>\migration\rollbacks\` 下的回退存档并标记为未初始化。任一步失败会按日志逆序自动恢复；备份与回退存档都不会自动清理，请确认不再需要后自行删除。

### 资源库多修订

- 资源库按 Skill（分类）→ 变体 → 版本 → 不可变修订存储。修订按内容指纹去重；同版本不同内容分开保存，详情显示来源和入库时间。
- 修订在磁盘上被篡改时标为「指纹不符」且不可分发。
- Skills 页左边是紧凑列表，右边是详情，分类在导航里展开；详情分「概览与分发」「变体与版本」「验证与文件」「历史」四页。接管、上游更新、草稿、AI 待审、本机修改和回收站在列表上方的「更多」菜单里。
- 列表和「概览与分发」按磁盘上的真实情况显示每个工具里的状态：「已管理」（有安装记录）、「已安装，未登记」、「已安装（链接）」、「已安装（异名）」（目录名与 Skill 名称不同）、「已安装（内容不同）」和「未安装」。已经在磁盘上的不再显示「安装」按钮，并写明原因和下一步；安装记录或工具目录读不出来时显示「读取失败」，不会说成未安装。

### 变体隔离加载验证

- `library-verify` 按目标验证一个不可变修订：先检查 `SKILL.md` 与 frontmatter 中的 `name` / `description`，再与同一变体中上一次入库的修订比较内容，标出新增或变化的敏感文件、可执行文件与越界符号链接（解析后指向技能目录之外的链接；不跟随读取其目标）。
- Codex 与 Claude Code 目标会把修订复制到一次性隔离 HOME 中，运行真实 Harness 的离线加载探测；验证只读取技能清单或初始化事件，不执行 `SKILL.md` 内联命令或修订附带脚本。macOS 上使用 `sandbox-exec` 禁止网络并只允许写运行目录，运行目录在结束后删除。缺少可执行文件、隔离环境不可用、加载超时或输出无法识别时记为「未验证」；未验证不会覆盖已有的「通过 / 未通过」结果。
- 除 Codex 与 Claude Code 外，其余可安装的预设与自定义 Harness 一样返回人工验收步骤；人工放入技能目录并确认后，再用 `--manual passed|failed [--note <说明>]` 记录结果。MCP 对这些目标只返回待人工验收与步骤，不写入记录。结构检查未通过时不能记录人工通过。Codex 与 Claude Code 仍只由真实程序自动验证，不提供人工验收。
- 验证结果按「修订 × 目标」保存在 `<数据目录>\library\verifications.json`，并显示在 CLI / MCP / 桌面详情中。自定义 Harness 被隐藏后历史记录仍保留，并标注「本机未配置」。

### 草稿与变体

- 草稿是本机临时编辑副本，保存在 `<数据目录>\drafts\`；只在当前电脑使用，永远不同步，也不计入旧版备份与指纹。
- `draft-create --from <修订>` 从资源库修订复制可编辑草稿，`draft-import <文件夹>` 将外部文件夹导入为草稿；草稿内容路径中的文件可直接编辑。
- `draft-verify <id> --target <目标>` 对当前草稿执行与 `library-verify` 相同的结构、内容差异和隔离加载/人工验收检查；验证记录按当前内容指纹保存，内容再编辑后旧记录标记为需要重新验证。
- `draft-promote` 只有在当前内容至少通过一个目标验证后才能入库；全部未通过、未验证或验证后内容已变化时拒绝并列出原因，桌面入库按钮同样不可用。
- 入库可选择通用变体或专用变体：通用变体 `general` 不限目标且不能带目标；专用变体用 `--variant <名称>`，`--target` 可重复指定一个或多个 Harness。目标保存为排序去重后的规范键：预设为预设 id，自定义 Harness 一律为 `custom:<id>`。对没有目标的变体加 `--target` 会被拒绝并提示它按通用变体对待；应去掉 `--target` 归入该通用变体，或用新的变体名加 `--target` 新建专用变体。
- 草稿创建 7 天过期；最后 24 小时会在后续草稿命令中提醒，过期后在后续草稿命令中清理。已入库的修订不受草稿清理影响。
- `library-show` 的修订详情显示「待补验」（`pendingTargets`）和「可分发到」（`distributableTo`）。可用 `library-verify` 在其他目标或电脑上补充验证；结果写入 `<数据目录>\library\verifications.json`，该文件位于资源库内；预设 Harness 的验证结果随新版同步传到其他设备，自定义 Harness 的验证只留在本机。未通过某目标的修订不会列入该目标的可分发集合。
- MCP 可以新建、导入、读写和验证草稿，只会改动隔离草稿；入库用 `promote_draft`，须先预览再确认（见「CLI 与 MCP 的变更确认」）。人工验收结果只能由本人在 CLI 或桌面记录。

### 变体匹配与本机安装

- 匹配规则：优先使用该 Harness 的专用变体；否则使用通用变体（`general` 或没有目标的变体，例如导入 `--decide …=variant`、迁移选「新变体」）；新版同步从其他设备拉下的变体带着同步来的目标，专用变体在对端仍按其目标匹配。同一 Harness 有多个专用变体，或有多个通用变体时，必须用 `--variant <目标>=<变体>` 明确选择；没有匹配的专用或通用变体时该目标跳过并说明原因。试用其他变体也可用 `--variant` 指定，但必须先对该目标验证通过。安装后若出现更合适的专用变体，只在本机记录和再次预览中提示，现有安装不改动。
- 新安装默认跟随推荐版本（`follow`）；只有推荐修订指纹完整且已通过该目标验证，才允许安装或更新。
- 安装写入 `<Harness 技能目录>/<Skill 名称>`，分发方式与确认流程见下节「分发预览与确认」。修订里指向技能目录内部的符号链接保持原目标，不跟随、不复制目标内容；含越界符号链接的修订不安装也不更新，判定规则见下节。目标目录已存在（包括接管待确认的副本）且不是本程序从资源库安装时绝不覆盖，会保留并跳过。
- `library-installs` 的 `localCopies` 列出已在 Harness 目录里、但没有安装记录的 Skill，字段有 `skill`、`target`、`agentId`、`rootId`、`path`、`inLibrary`、`link`、`state`、`reason`、`sameContent`、`takenOver`。每次现场读取，不写任何文件，升级后不需要重新接管或迁移。归属依次按接管登记、内容指纹、名称判断；只有名称相同的一律标成 `modified`，不会当成相同内容。`state` 取值：
  - `registrable`：真实目录，名称与内容都对得上；接管过的可以登记，没接管过的先接管（看 `takenOver`）。
  - `linked`：是链接（符号链接或目录联接，包括指向旧中枢的）。显示为「外部链接，只读」，不能登记，也不再算待登记，因为之后的更新和卸载会改到链接指向的原件；原件和链接都不改动。
  - `unmanaged`：未接管，资源库里没有这个 Skill。
  - `renamed`：目录名与 Skill 名称不同；`modified`：内容不同；`unreadable`：在目录里但读不出来。
  - 某个 Harness 的技能目录整个读不出来时，只在它自己的 `harnesses[].readError` 写明原因，其他 Harness 照常列出。隔离运行时不读取隔离根目录之外的链接目标，此时不给出 `sameContent`。
- 安装记录保存在 `<数据目录>\library-installs.json`，包含目标、变体、版本、修订、安装时校验指纹、方式、可选 `linkTarget`、路径与时间；该文件只属于本机，不同步，也不计入旧版备份与指纹。已登记的安装在 `harness-scan` 中算作已管理；复制安装的目录被改动后不再算作已管理；链接/联接安装指向资源库，`harness-scan` 始终算作已管理（在 Harness 里修改会改到资源库修订，见下节）。

### 分发预览与确认

- `library-install <Skill> --target <目标>...` 现在永远先生成分发预览，不再接受 `--yes`；`library-distribute <Skill> [--target <目标>]... [--remove <目标>]...` 用同一结构同时覆盖新安装、跟随推荐更新和移除。预览不写 Harness 或安装记录。
- JSON/桌面预览按 Harness 分组，每项包含动作（新安装/更新/移除/保持/接管登记）、原因、状态与说明、来源/目标修订、由 `revision.json` 文件清单计算的 added/removed/modified 差异、计划分发方式、目标当前观测状态、可否选择和默认勾选状态。
- 移除项即使可执行也默认不勾选，确认时必须用 `--select <Skill>@<目标>` 明确加入；`--deselect` 可取消默认勾选的安装或更新。
- 多个 Harness 的可执行来源指向同一目标目录时会进入 `conflicts` 并全部默认不选；确认时每个目录必须恰好选择一个来源，否则以退出码 1 拒绝且零写入。
- 越界符号链接只有一套判定，安装、更新和内容检查（`library-verify`、`draft-verify` 的「越界符号链接」标记）结果一致：绝对目标一律算越界（修订会被复制和同步到别的机器，绝对路径只在本机有意义）；相对目标按所在目录逐段解析（经过修订内其他链接时继续解析）后越过修订根，也算越界。含越界链接的安装或更新项为 blocked、不可勾选，原因中列出这些链接，JSON 中以 `outsideLinks`（path、target）列出，确认时零写入，同一次分发的其他项照常；只指向修订内部的链接（包括经过 `..` 仍在内部的）照常分发。
- 接管后待确认的副本（见「发现并接管已有技能」）会在同一 Skill 的分发预览里列为接管登记项（action 为 `register`，id 为 `<Skill>@<目标>#<目录名>`），默认不勾选；用 `--select` 勾选并确认后才登记为本程序管理：原件内容不变，同时写入安装记录，之后和其他安装一样更新、固定或卸载（默认跟随推荐）；记录写不进去时退回待确认。不勾选就保持待确认。副本内容在接管后有变化，或副本是链接、目录名与 Skill 名称不一致时，该项为 blocked、不可勾选，说明里写明未接管的原因。
- 批量登记：`library-takeover-register` 一次列出所有 Skill 的待登记副本，可登记的和被拦的（附原因）都在内，一项都不默认勾选；`--preview-id <编号> --all` 登记全部可登记的，也可以用 `--select`/`--deselect` 逐个勾选。规则与上一条相同，链接、异名和内容已改的不会因为「全部登记」而放行。登记只写登记表与安装记录，不改动 Skill 目录、链接或原件；某一项失败不影响其他项。桌面上在「接管已有 Skill」和变更中心的「接管登记」里点「全部登记」，不需要先对单个 Skill 做别的操作。
- 确认必须带预览中的 `--preview-id`；该编号绑定请求、资源库修订与目标目录观测状态。预览生成后目标或资源库变化会使编号失效，程序重新计算预览、拒绝执行并报告新的预览编号；伪造编号同样拒绝且零写入。
- 分发优先创建符号链接，仅在 Windows 上尝试 Junction，最后回退复制；链接/联接和复制都先放入临时 staging 并校验修订指纹。记录中的 `method` 是实际使用的 `link`/`junction`/`copy`，`fingerprint` 是安装时校验过的内容指纹，`linkTarget` 保存创建链接/联接时的原始目标字符串。链接/联接安装指向资源库修订本身，而修订是只读的：在 Harness 里修改这些文件会失败，要改请新建草稿或导入新修订（见「本机修改与目录冲突保护」）。
- MCP 只读：`list_library_installs` 查询本机安装记录，`preview_distribution` 返回与 CLI `library-distribute --json` 完全相同的预览，`match_library_variants` 保留为只读安装/更新预览入口。CLI 预览另外附带 `status` 与确认码等确认信息。执行用 `distribute_library_skill`，规则见「CLI 与 MCP 的变更确认」。

### Harness 分类关联

- `harness-category-link <目标> <分类>...` / `harness-category-unlink <目标> <分类>...` 在本机维护 Harness 与分类的持续关联，`harness-category-links [--target <目标>]` 列出。关联只保存在本机 `data/harness-tags.json`，不进入同步内容，也不会直接修改任何 Harness。
- `library-link-distribute [--target <目标>]...` 只读生成关联分发预览：命中关联分类的 Skill 每个目标只产生一个建议项，即使同时命中多个分类（`linkedBy` 列出全部命中分类）；从未分类或已清空分类的 Skill 永不触发关联安装。
- 只有通过关联分发安装、之后失去全部关联且未手动保留的安装才会出现卸载建议，且默认不勾选；手动安装（`library-distribute` / `library-install`）的 Skill 不受关联变化影响。从资源库删除（`library-delete` 或同步来的删除记录）的 Skill 在已安装的目标上给出卸载建议（关联安装、手动保留与手动安装都适用），默认不勾选，确认前 Harness 安装保持不变。
- `library-install-keep <Skill> --target <目标>` 手动保留某个安装，保留后不受关联变化影响（预览中显示为不可执行的「已手动保留」项）；`library-install-unkeep` 取消保留后恢复关联语义。
- 与统一分发一样，所有变更只能经 `library-link-distribute` 预览加 `--preview-id` 确认执行；预览编号失效或伪造同样拒绝且零写入，关联、保留与分类变更本身永远不触碰 Harness 目录或安装记录。
- 分类重命名会跟随改写关联；其他设备改名分类同步过来后，本机关联也会跟随新名字。删除被关联的分类时确认提示会列出关联的 Harness，删除后关联保留但标记为已缺失、不再匹配任何内容。
- MCP 只读：`list_harness_links` 与 `preview_link_distribution` 返回与对应 CLI `--json` 完全相同的结果，绝不执行或写入。

### 固定版本、更新与回退

- 本机安装记录的 `mode` 区分 `follow`（跟随推荐）与 `pinned`（固定）；它只保存在 `<数据目录>\library-installs.json` 中，属于本机状态，不随新版同步传到其他设备。
- `library-installs` 顶层输出 `updateSuggestions`：只为跟随项给出推荐修订变化后的更新建议；固定项不出现在建议中。建议被阻止时带 `status: "blocked"` 与 `reason`（例如该修订尚未通过此目标验证），可更新时为 `status: "ready"`。推荐版本存在同步冲突时暂停该变体的更新建议，冲突解决后恢复。
- `library-update [--skill <Skill>]... [--target <目标>]...` 批量更新所有跟随安装，默认跨 Skill；过滤参数可重复。固定项不会更新，会在预览中列为「保持」并注明因固定而被批量更新跳过。
- `library-pin <Skill> --target <目标>...` 固定安装：不带版本时按当前修订只改安装记录；带 `--version <版本>` 或 `--revision <修订>` 时先切换内容再固定。目标修订必须完整且已通过该目标验证；同一版本有多个修订时必须用 `--revision` 明确选择。
- `library-rollback <Skill> --target <目标>... (--version <版本> | --revision <修订>)` 只能回到版本号不比当前新的修订（同一版本下的其他修订也可以；目标就是当前修订时提示无需回退）；回退成功后自动固定。这里的回退是本机安装版本回退，与迁移预览的回退无关。
- `library-unpin <Skill> --target <目标>...` 取消固定、恢复跟随；它只改安装记录，不改 Harness 内容。之后该安装会重新出现在 `updateSuggestions` 与批量更新预览中。
- 这四个版本操作都先预览、再用 `--preview-id` 确认；预览编号以 `vp-` 开头并绑定请求、资源库与目标状态，失效后必须重新预览。确认时仍可用 `--select` / `--deselect` 调整默认勾选。
- 更新、固定到修订或回退过程中失败（包括写安装记录失败）会尽量恢复到操作前的内容：链接安装恢复原链接，复制安装恢复原目录，命令退出码仍为 0 并在逐项结果中报告失败与恢复情况。
- 已知影响保持现状：链接/联接安装的文件不能在 Harness 里修改（资源库修订只读）；迁移回退后，指向新版资源库的链接安装会悬空。

### 本机修改与目录冲突保护

- 检测口径：`本机已修改` 是复制安装的内容与安装记录指纹不一致，或链接/联接安装的链接节点被换成目录、改指向别处；`资源库内容被直接修改` 是资源库修订内容与修订清单指纹不一致；`本机自管` 是用户已选择保留、之后不再被分发覆盖的本机内容；`安装目录不存在` 是安装记录仍在但目录已缺失。检测与暂停只针对受影响项，其他 Skill、其他 Harness 与未受影响的修订照常预览和分发。
- `library-local-edits [--skill <名>] [--json]` 只读列出这些现场状态、文件级差异、已存回草稿、资源库直改修订与备份。对有安装记录的本机修改，可选择：`保留`（`library-local-keep <Skill> --target <目标>`，转为本机自管）；`存回`（`library-local-save <Skill> --target <目标>`，复制为待验证草稿，之后仍需 `draft-verify` / `draft-promote`）；或 `替换`（`library-distribute <Skill> --replace <目标>`）。
- 替换预览展示本机内容到目标资源库修订的差异；确认替换前一定先把当前本机内容备份到 `<数据目录>\local-edits\backups\`，备份失败则零写入。若替换项与本机内容同时可选，二者进入同一路径冲突，确认时必须只选择 `<Skill>@<目标>`（用资源库内容替换）或 `<Skill>@<目标>#local`（保留本机内容）之一。替换与其他项一起确认时，如果最后写安装记录失败，已替换的内容恢复原样，本机自管标记保持不变；替换前的备份保留下来，结果的 `reason` 与 `backup.path` 给出它的位置。备份后放置内容失败时也一样：本机内容保持原样，`reason` 写明备份的位置和编号。
- 目标目录被外来内容占用但没有安装记录时，普通分发仍保持「已存在」并跳过；显式 `--replace` 才会给出「替换 / 保留本机内容」选择。选择保留后该目录登记为本机自管，不会被移除或覆盖；之后仍可再次 `--replace` 恢复资源库跟踪。
- 资源库修订写入后设为只读：迁移、入库、导入、草稿晋升、上游更新、同步拉取和恢复得到的修订都一样，旧版本留下的修订在下次启动时自动补上，只改权限、不改内容。链接/联接安装指向修订本身，所以经它改写、新增、删除或改名文件都会失败；要改请用 `draft-create --from <修订>` 新建草稿，或导入新修订。草稿、复制安装、本机自管内容和备份不受影响，照常可写。回收站清理、迁移回退和 `isolation-clean` 会自行处理权限；清理失败（如文件被占用）时原内容不变。
- 只读保护的范围：Windows 用只读属性加一条「拒绝所有人写入与删除」的权限项，macOS/Linux 去掉写权限位。它防的是误改，挡不住管理员、root 或有意修改权限的程序；exFAT/FAT 等不支持权限的磁盘上只能部分生效；另有硬链接的文件不会加保护，以免影响修订之外的同一份文件。没有完全受保护时，`library-show` 的 `writeProtected` 为 `false`（桌面显示「未完全受只读保护」），内容校验照常进行。Harness 若要往自己的 Skill 目录写文件，请改用复制安装。
- 要手工删除整个数据目录，先解除只读：Windows 依次运行 `icacls "<数据目录>\library" /remove:d *S-1-1-0 /T /L /Q` 与 `attrib -R "<数据目录>\library\*" /S /D`；macOS/Linux 运行 `chmod -R u+w "<数据目录>/library"`。
- 修订仍被改动时（旧版本遗留或绕过了保护），会被检测为 `资源库内容被直接修改`。新版同步会跳过该修订，既不覆盖远端也不覆盖本机；可用 `library-revision-import <修订>` 把当前内容导入为待验证草稿。存在完好的 copy 安装或新版同步远端对象时，可用 `library-revision-restore <修订>` 预览并确认恢复原状；恢复前同样先备份被修改内容。没有可靠来源时只能导入为新修订。
- 资源库列表、本机修改、同步状态、接管登记预览和分类关联预览按文件大小和修改时间判断内容有没有变过，没变就沿用上次的核对结果（只在内存里）。上传、分发和登记执行前总会重新核对全部内容，所以大小和时间都没变的改动，界面可能暂时显示完好，但不会被上传、分发或登记。
- 暂停同样作用于版本更新与删除后的卸载建议：本机已修改、本机自管、资源库直改或目录缺失的跟随安装，在 `library-installs` 的 `updateSuggestions` 与 `library-update` 预览中为 `blocked`，`reason` 与分发预览相同；上游更新入库或推荐推进都不会改动这些安装，其他安装照常更新。`library-pin` 与 `library-rollback` 遇到本机已修改的安装同样为 `blocked`，`reason` 写明可保留、存回或替换。已删除 Skill 的卸载建议也不会移除本机已修改或本机自管的内容；其中本机已修改项只提示保留（`library-local-keep`）、存回为草稿（`library-local-save`）或在 Harness 中自行删除该目录，不再建议替换；本机自管项只提示存回为草稿（有安装记录时）或自行删除。`library-local-edits` 列出已删除 Skill 的这些项时，理由和选项与此相同。
- MCP 只读：`list_local_edits` 返回与 CLI `library-local-edits --json` 相同的结果，不提供保留、存回、替换、导入或恢复工具；这些变更只能由 CLI 或桌面确认执行。

### 上游更新检查与批量更新

- `library-upstream-check` 与桌面资源库列表的「上游更新」只在显式运行命令或点击「检查上游更新」时访问来源；检查按来源去重浅克隆 Git 仓库，再读取记录中的仓库内路径。
- 每项有四种状态：「可更新」是上游内容与当前推荐修订不同；「已最新」是两者一致；「本机已修改」是推荐修订不是来自该来源且更晚入库，或推荐修订内容与指纹不符（例如经链接安装在 Harness 里直接改动）；「失败」是来源拉取失败、记录路径不存在或没有技能清单。单项失败不影响其他来源。
- 检查本身只读。确认必须使用以 `up-` 开头的预览编号；可更新项默认勾选，但上游版本号低于当前推荐的项默认不勾选，并在 `reason` 中写明，需要时用 `--select` 采用；可用 `--select` / `--deselect` 调整，编号失效后重新检查。
- 确认后，未入库的上游内容会作为同变体新版本入库，版本号取 `SKILL.md` frontmatter，缺省为 `1.0.0`；已入库且通过验证的内容只推进推荐。
- 新入库修订通过至少一个目标验证后，再次检查并确认才会推进推荐；未通过验证或验证失败时，推荐与已安装版本不变。
- 推荐推进后，跟随安装在 `library-installs` 的 `updateSuggestions` 中出现更新建议，固定安装不出现；用 `library-update` 预览并更新这些安装。本机已修改或本机自管的安装只给出带暂停原因的 `blocked` 建议，不会被覆盖。

### 推荐版本与历史版本

- 每个变体的首个入库版本自动成为推荐版本（迁移时全部修订时间相同，取版本最高者）；之后入库更早版本、同版本新修订甚至更高版本都不推进推荐，推进只通过手动改选，或上游更新检查中验证通过后的确认（见「上游更新检查与批量更新」）。
- `library-recommend <名称> [--variant <变体>] (--version <版本> | --revision <修订>)` 手动改选推荐；改选只写资源库索引，不动任何 Harness、state.json 或中枢，目标缺失或不唯一时一律拒绝且零写入。
- `library-history <名称> [--variant <变体>]` 按入库时间倒序列出历史版本（新的在前），含版本、修订、来源、完整性与验证状态；验证状态取自变体隔离加载验证的记录，按目标逐一列出（目标名与通过 / 未通过 / 未验证）：任一目标在修订完好时通过即为「已验证」，否则有未通过记录即为「验证未通过」，没有记录时为「未验证」。
- 桌面资源库详情显示每个变体的推荐版本与历史版本列表，非推荐修订可一键「设为推荐」；MCP 只提供查询（`get_library_skill` 结果含推荐、`get_library_skill_history`），不提供改选。

### 统一导入技能

- 桌面资源库列表的「导入技能」和 CLI `library-scan` / `library-import` 是同一入口，支持文件夹、ZIP 文件与 Git URL（`file://`、`https://`、`http://`、`ssh://`、`git://` 以及 `user@host:path` 的 scp 写法）；Git 子目录链接支持 `/tree/<ref>/<subdir>`、`/blob/<ref>/<subdir>/SKILL.md`、GitLab 的 `/-/tree/…` 与 Gitea/Forgejo 的 `/src/branch/…`。
- 导入必须先扫描再勾选，扫描结果默认全部不勾选；识别规则是目录含 `SKILL.md`、`skill.json`、`skill.yaml` 或 `skill.yml` 之一，最多向下 4 层，跳过点开头的目录、`node_modules`、`target`、`dist`，不跟随符号链接，命中技能的目录不再向下。
- 扫描结果的 `dependencies` 列出文件数达到 200 的依赖目录（`node_modules`、`bower_components`、`.venv`、`venv`）。只是提示：勾选后仍整份带入，本程序不会删减；不想带入，先在来源里去掉再扫描。桌面对这类 Skill 不默认勾选。
- 原始文件夹、ZIP 与仓库逐字节不变。每个勾选项成为一个新 Skill（一个通用变体、一个版本、一个修订，首个版本自动推荐）并记录来源：文件夹路径、ZIP 与条目路径，或 Git URL、仓库内路径、ref 与 commit。
- 与资源库已有 Skill 同名时不自动合并：未确认的项目保持等待且不入库；先用 `library-compare` 查看差异，再用 `--decide` 确认归并方式。勾选路径未知或勾选的非同名项之间规范化同名仍整体拒绝、零写入。
- ZIP 在写出任何文件前先检查全部条目；含路径穿越或绝对路径条目时整个 ZIP 拒绝且不写出文件。Git 拉取失败、仓库子目录不存在或扫描不到技能时资源库不变并说明原因。
- 导入只写新版资源库，不改动任何 Harness、`state.json` 或旧中枢。隔离模式下，文件夹、ZIP 与 `file://` Git 的本地来源都必须位于隔离根目录内。
- MCP 提供只读的 `scan_library_import`、`compare_library_import`，以及须确认的 `import_library_skills`。`library-add` 保留为把单个文件夹加入资源库（可用 `--skill` 归入已有 Skill）的底层命令。

### 同名技能比较与归并

- `library-compare <来源> [--select <路径>]... [--json]` 只读比较同名候选项：对每个已有变体取入库时间最新的修订，列出文件级新增、删除、修改与行级差异，同时显示候选项位置与既有修订来源。
- `library-import … --decide <路径>=<history|variant|separate>[:<名称>]` 逐项确认：`history` 加入既有变体（可选名称是变体名，默认 `general`）；`variant` 创建新变体；`separate` 创建独立 Skill。未给名称时按候选目录名命名，规范化重名则依次使用 `-2`、`-3`。
- 候选指纹与既有修订完全相同 → 导入结果为 duplicate，只追加来源，不产生新修订，也不需要 `--decide`。
- 批量导入时未确认的同名项进入 pending、退出码为 1 且自身不入库，但其他已确认或非同名项照常导入；无效的 `--decide` 在写入前整体拒绝。
- 推荐版本不会因 `history` 推进；只有新变体或新独立 Skill 的首个版本自动成为推荐。MCP 用只读工具 `compare_library_import` 比较（结果与 CLI JSON 相同），用 `import_library_skills` 导入；同名项没给归并方式时只返回等待项，不写入。

### 发现并接管已有技能

- 桌面资源库列表的「发现已有技能」和 CLI `harness-scan` / `harness-takeover` 扫描各 Harness 中尚未管理的技能：范围是预设识别到的以及已保存/自建的 Harness 技能目录，也包括共享目录 `~/.agents/skills`；程序旁的 Skills 中枢（`skills/`）、系统自带、应用内置和 Orca Bot 的目录不参与扫描。指向别处的链接标为 `externalLink`，只读显示。
- 以下副本算作已管理、不再列出：链接进 hub 或资源库的副本；旧版分发记录中内容未变化的副本；接管后经分发预览确认登记的副本。同一内容按修订指纹合并为一行，显示它出现的全部 Harness 与各副本位置（含链接标记）。
- 接管走统一导入流程，同名技能同样经过 `library-compare` 查看差异并用 `--decide` 确认归并方式，不会自动合并。Harness 原件绝不删除、移动或改写；指向资源库外的符号链接只读取，不跟随写入。接管的副本在分发预览确认前保持「待确认」，确认后才登记为本程序管理（桌面点「全部登记」，命令行用 `library-takeover-register`，或在分发预览中勾选对应的接管登记项并确认）。
- 接管扫描同样用 `dependencies` 提示大依赖目录；接管会收进整份内容，原件不动。
- MCP 只提供只读工具 `scan_harness_skills`（结果与 CLI `harness-scan --json` 相同），不提供接管工具。

### 清理失效的旧安装记录

- 旧版 `state.json` 里目标位置已不存在的安装记录标为「记录已失效」，不会据此重新分发。所在磁盘没接上或读不出来时不算失效。
- Harness 页会列出条数；点「查看并清理」核对后一次清理。命令行用 `stale-records-clean [--json]` 列出，`--preview-id <编号> --all` 清理全部，也可以用 `--select` 逐条勾选。
- 绝不自动删除：清理前先把 `state.json` 原样备份到 `<数据目录>\backups\stale-records\`，备份失败就不清理。清理只去掉记录，不改动任何 Skill 目录。

### 分类与锁定

- 一个 Skill 可同时属于多个分类。全新资源库自带 5 个预设分类：开发、文档、数据、设计、效率；预设与自建分类一样可新增、重命名、删除。删除分类只移除分类关联，Skill 本身不会被删除。
- 手动设置分类（CLI `library-category-set` 或桌面详情「编辑分类 → 保存并锁定」）即锁定：锁定的分类不会被自动分类覆盖；`library-category-unlock` 或桌面「解锁」解除锁定，分类保留。清空分类（`--none` 或不勾选任何分类）后回到「待分类」且不锁定。迁移时旧版技能标签映射为锁定分类。
- `library-categories` 列出有效分类与各分类的 Skill 计数；`library-list --category <分类>` 与 `library-list --uncategorized` 按分类或待分类筛选（两者互斥）；桌面 Skills 页左侧的分类列提供同样的筛选，并提供新增、重命名、删除操作。
- 新增只允许不重名的名称；重命名会同步更新所有 Skill 的条目且不改变锁定状态，目标与另一分类重名时拒绝（仅大小写变化允许）。`library-category-set` 只能使用已有分类，未知分类拒绝并列出可用分类。
- `library-category-delete <名称>` 在分类仍被 Skill 使用或有 Harness 关联时先提示影响（使用该分类的 Skill 及锁定状态、删除后变为待分类的 Skill、关联的 Harness），不加 `--yes` 时退出码仍为 0 且不写任何文件；确认删除请加 `--yes`。
- MCP 只读：`list_library_categories` 查询分类清单，`list_library_skills` 支持 `category` / `uncategorized` 筛选参数（互斥）。`propose_skill_categories` 只把建议放进「AI 待审」，不能直接改分类、新建分类或改动已锁定的 Skill。

### AI 自动分类

- `library-ai-config --endpoint <http(s)地址> --model <模型> --api-key-env <环境变量名>` 配置 OpenAI 兼容接口；密钥只从指定环境变量读入本机机密存储，绝不写入 `library-ai.json`、不回显、不同步。`--clear-api-key` 只清除密钥，`--clear` 清空配置与密钥；未配置时入库与手动分类都不发送请求、不写 `library-ai.json`。
- 配置后，`library-add`、`library-import` 与草稿入库（`draft-promote`）会自动分类新入库修订；`library-ai-classify [Skill...]` 可手动运行。首次请求只发送 Skill 名称与简介；只有把握不足时才发起第二次请求并附上脱敏后的 SKILL.md 正文；附件、references 与脚本内容从不发送。
- 脱敏会先移除代码块，再遮蔽邮箱、本地路径、URL 认证信息、常见令牌/密钥样式与 `api_key` 一类赋值；请求与错误摘要都不会包含 API 密钥。
- 高把握且只使用已有分类时直接写入（不锁定）；提议新分类、把握不足或接口失败会进入 `library-ai-review` 待审。`library-ai-approve <Skill>` 批准待审建议并锁定分类，`library-ai-dismiss <Skill>` 忽略；失败项只能重试或忽略。锁定的 Skill（包括同步来的锁定）不发送请求。
- 接口传输错误、408、429 与 5xx 最多重试 3 次，退避间隔 500ms、1000ms；其他 4xx 与格式无效的成功响应不重试。桌面设置页可保存同一配置，Skills 页的「AI 待审」面板可批准、忽略或重新分类。
- 接口地址、模型与待审清单只保存在本机 `<数据目录>/library-ai.json`，不随新版同步（包括历史与使用记录），也不进入旧版数据备份。AI 直接写入或经批准的分类与手动改动一样记入状态历史，可用 `library-state-restore` 恢复；回收站中的 Skill 不参与 AI 分类，恢复时分类与锁定原样还原，恢复本身不发送请求，之后仍按上述规则处理（锁定的不发送请求，未处理的待审项重新出现）。

### 新版同步（S3）

- 新版同步可以复用同一个桶，但只读写独立的 `skills-manager-v2/` 前缀；旧版同步的 `blobs/`、`devices/`、`_format.json` 等对象保持原样，不会被读取或改动。
- 首次建立同步目录（写入 `skills-manager-v2/format.json`，无论是否加密）要求存储支持「仅当对象不存在时写入」（S3 的 `If-None-Match: *`）：程序先在 `skills-manager-v2/.probe/` 下用一次性空对象验证，存储忽略或拒绝该条件时不新建、不上传任何内容，也不会改为未加密，并在错误与 `library-sync-status` 的 `lastError` 中说明原因；否则两台设备同时首次启用时，后到的写入可能盖掉先写的加密盐，使已上传的内容无法解开。已经建好的同步目录不需要该能力，可照常读写。
- 同步的内容包括技能修订本体，以及每个修订所属的 Skill / 变体 / 版本位置；来源信息会脱敏后保留，不包含本机路径。#27 起还同步专用变体的目标、推荐版本与改选记录（`mode`、`setAt`）、分类清单（含预设改名/删除）与锁定状态、预设 Harness 的验证结果（`passed` / `failed`，按修订 × 目标），以及可分享的 MCP 服务。MCP 服务中的密钥与本机路径只以 `<secret:…>` / `<local:…>` 占位符同步；对端用 `library-mcp-fill` 填齐本机值后，服务才标记为可写入。元数据保存在 `skills-manager-v2/meta/<设备>.json|.bin`；启用客户端加密时元数据同样加密。推荐所指修订本机尚未就绪时会推迟应用，不会让推荐指向不存在的修订；含疑似密钥的 MCP 服务会在上传前拦下并列入 `mcpBlocked`（`status=needsReview`）；每个元数据项都带版本向量；两端修改同一元数据项时双方值都保留，且只有这一项在每一端（包括先同步的一端）暂停同步，其他内容照常同步。冲突项在 `library-sync-conflicts` / `library-sync-conflict <id>` / MCP 只读工具 `list_library_sync_conflicts` 与 `get_library_sync_conflict` / 桌面工作台中列出，用 `library-sync-resolve <id> --local | --remote [<设备>]` 解决后各端收敛；三个及以上设备并发修改时所有并发值都会列出。
- 环境变量文件、私钥、疑似密钥值、本机用户路径不会进入同步内容；自定义 Harness 的验证结果、验证备注里的本机路径、草稿、分发关系、本机安装记录与固定状态（`library-installs.json`）、Harness 设置、`harness-tags.json`、`library-mcp-local.json`、本机修改状态与备份（`local-edits/`）、MCP 分发写入记录（`library-mcp-installs.json`）、工具配置的加密备份（`mcp-config-backups/`）也不同步；验证运行目录、接管登记（含待确认与已确认），以及同步自己的配置、锁与待补传队列都只留在本机。
- 下载时不自动归并同名 Skill：本机已有同名 Skill、且与远端某设备的同名项没有任何共同修订时，跳过该设备的这些修订，并在同步结果的 `skipped` 中注明「同名」，本机内容不变；同一 Skill 在其他设备上的后续修订（与本机有共同修订）照常并入。被跳过的项在 `library-sync-status` 与 MCP `get_library_sync_status` 中列为「同名冲突待处理」（`sameNameConflicts`：远端 Skill 名、本机 Skill 名、来源设备、涉及的修订、发现时间），每次成功同步后按当时情况刷新，同步失败时保留上一次的列表；同名冲突用 `library-sync-resolve <id> --decide history[:变体]|variant[:名称]|separate[:名称]` 处理（用词与 `library-import --decide` 相同），决定随同步传达到每一端，由持有方改名或合并后两端收敛——本机的 Skill 或变体可能被别处的决定改名。
- 删除：`library-delete <Skill>` 只从资源库删除该 Skill——修订内容保留在本机磁盘，不改动任何 Harness 安装；删除进入回收站（见「回收站、历史与版本保护」）；`remove-library-mcp <服务>` 只删除服务文件，Harness 配置与已填写的本机值保留。删除以删除记录（墓碑）同步，其他设备上的旧数据不会回灌。一端删除而另一端修改时双方保留，用 `--keep | --delete` 解决。删除记录列在 `library-sync-status` 的 `libraryDeletions` 中；`library-distribute <Skill>`（不带目标时覆盖全部已安装目标）与 `library-link-distribute` 对已删除的 Skill 给出默认不勾选的卸载建议。
- `envFile` 与 `privateKey` 属于硬排除；疑似密钥、令牌或本机路径的修订会先拦截为「待确认」，用户可查看脱敏摘录后选择「排除」或「确认非敏感」。含硬排除内容的修订不能确认为非敏感。含疑似密钥的 MCP 服务可用 `library-sync-decide --mcp <服务> --not-sensitive` 确认非敏感；确认绑定当前配置内容，配置变更后需重新确认；私钥块属于硬规则，不能确认。
- 可选客户端加密使用 Argon2id 派生密钥并以 ChaCha20-Poly1305 加密；每台设备必须使用相同口令，口令无法找回。口令不一致时同步会以「口令不一致」拒绝，且不写远端也不写本机资源库。
- Access Key、Secret Access Key 与加密口令只保存到机密存储：正常运行使用操作系统钥匙串，隔离模式使用 `<隔离根目录>/secrets`；它们不会出现在状态文件、远端对象、stdout/stderr 或前端返回值中。
- `library-sync-test` 分别报告地址、凭据、桶三项检查，便于区分网络不通、密钥错误、桶不存在、无权限或没有写权限。
- 自动同步在启动后先同步一次；资源库变更后在 5 秒合并窗口内触发一次（变更检测覆盖资源库索引、验证结果、MCP 服务、删除记录与同步决定）；按定时间隔定时同步（默认 15 分钟，可用 `library-sync-config --interval <1..1440|off>` 调整或关闭）；手动 `library-sync` 随时可用。桌面正常模式在后台线程运行同一运行时，CLI `library-sync-watch [--json]` 以前台长期运行方式提供同一能力（`--json` 每行一个事件 JSON）；stdio MCP 服务不做自动同步，只提供只读状态。
- 离线期间的本地变更进入持久队列 `<数据目录>/library-sync-queue.json`（跨重启保留入队时间与重试次数）；恢复联网后自动补传，失败后按 30 秒起步、指数翻倍、上限 15 分钟的退避重试，补传失败的项留在队列中直到成功。
- 同一时刻只有一个同步（含跨进程）：数据目录的 `library-sync.lock` 互斥，手动同步会等待进行中的自动同步结束后串行执行。同步等待网络时仍可保存分类、入库；写回前会重新读取本机最新内容再合并，同一项两边都改过时按同步冲突处理。
- `library-sync-status --json` 与 MCP `get_library_sync_status` 报告 `pendingUploadCount`、`pendingUploads`（待补传修订、尝试次数、最近错误）与 `intervalMinutes`；桌面「设置 → 同步」可设置定时间隔并显示待补传数量，工作台的「同步状态」会写明还有几项等待上传。

### 回收站、历史与版本保护

- 删除粒度：`library-delete <Skill>` 删除整个 Skill；`library-delete <Skill> --variant <变体>` 删除一个变体；`library-delete <Skill> --variant <变体> --version <版本>` 删除一个版本；`remove-library-mcp <服务>` 删除 MCP 服务。删除只动资源库，不改动任何 Harness 安装。拒绝规则：不能删除推荐修订所在的版本、不能删除变体仅剩的版本（应删除变体）、不能删除仅剩的变体（应删除整个 Skill）；回收站中的版本在恢复前不能设为推荐。
- 回收站：删除的变体、版本与 MCP 服务记在 `<数据目录>/library/trash.json`，整个 Skill 沿用 `<数据目录>/library/deletions.json` 的删除记录，保留 30 天。`library-trash [--json]` 列出各项的类型、删除时间、到期时间、来源（本机/同步）与受保护修订；`library-trash-restore <id>` 恢复（显式 id 即确认）：版本与变体回到索引，Skill 与 MCP 服务完整还原，30 天内可恢复，清理后不能恢复。墓碑随新版同步传到各端，旧数据不会回灌。
- 历史：Skill 的分类、目标与推荐改动以及 MCP 服务的新增/修改/删除，每次改动都在 `<数据目录>/library/history.json` 追加一条快照，保留 30 天。历史随新版同步：每台设备只发布本机发起的改动，查看时取各端条目的并集（标注来源设备与本机/远端），同步应用本身产生的条目不再显示；可恢复到其他设备产生的状态，恢复算作本机改动并随同步传回。`library-state-history --skill <Skill>` / `--mcp <服务>` 新到旧列出；`library-state-restore <条目 id>` 恢复到任一早期状态。恢复引用已删除内容的条目会被拒绝。
- 清理：`library-purge [--json]` 预览到期清理（每项 `keep`/`purge` 与原因、到期历史条数、使用记录是否可读），`library-purge --preview-id <编号>` 确认。确认时现读使用记录重算，编号过期则拒绝；到期历史（含同步来的条目）一并清除且不会因再次同步回灌；本机不再被引用的修订目录随清理删除，已配置同步时连没有任何设备清单引用的桶内修订对象一并删除。
- 版本保护：清理不会动受保护的修订。保护原因包括：本机安装使用中（区分「链接安装指向此修订」与「复制安装使用中」）、其他设备使用中（匿名设备 id 前 8 位）。`library-pin` 固定或跟随安装都计入保护。
- 匿名设备：`library-devices [--json]` 列出参与同步的设备，只有匿名 deviceId 与「设备 <前 8 位>」标签——设备名、路径、Harness 名称与安装方式不会进入使用记录；`library-device-retire <设备 id 或唯一前缀>` 退役设备（不能退役本机），退役后其使用记录不再保护修订。
- 使用记录不可读时不清理：任一端的使用记录或本机安装记录损坏时，清理预览显示 `usage.readable=false`，确认一律拒绝且零写入。
- 恢复不直接改动 Harness：历史恢复与回收站恢复的 `harnessImpact` 列出受影响的本机安装；Harness 内容只在之后的分发/更新预览确认后才变化。「本机已修改」或「本机自管」的安装附带 `localEdit` 与 `reason`，下一步指向 `library-local-edits`，不建议直接分发或更新。删除或恢复 MCP 服务时，`harnessImpact` 列出本程序写过该服务的 Harness 与配置路径，下一步是 `library-mcp-distribute --remove`（删除后）或 `--target`（恢复后），配置本身不变。

### MCP 资源库

- MCP 资源库集中保存可分享的 MCP 服务定义（一个服务一个文件，位于 `<数据目录>\library\mcp\servers\`），需先通过迁移预览与 `migration-confirm` 初始化新版资源库；未初始化时 `scan-mcp`、`import-mcp`、`add-library-mcp`、`list-library-mcp`、`library-mcp-fill` 与 MCP 工具 `list_library_mcp_servers` 一律拒绝且不写任何文件。
- 手填 JSON 添加：支持 `stdio`、`http`、`sse` 三种传输；JSON 可以是带 `mcpServers` 对象的形式，也可以是带 `name` 字段的单个服务对象。格式或语义错误会指出具体位置（行号列号或 `mcpServers.<名>.<字段>` 路径），任一服务非法则整条命令零写入。
- 扫描导入：`scan-mcp` 只读列出各 Harness 已配置的 MCP 服务候选；同名且配置完全相同（含密钥真实值，真实值不出现在任何输出）的合并为一个候选并记录全部来源，同名不同配置则以 `<名称>@<harnessId>` 区分。能扫描的 Harness 见「MCP 配置一览」，另外包括 Claude Code 各项目自己的服务。来源里的 `disabled` 表示它在那个工具里是停用的，导入后按启用处理；`dropped` 列出导入后不会保留的字段（例如 `cwd`、`timeout`）；WebSocket 等不支持的服务只给提示，不会当成别的类型导入。`import-mcp --select <候选>[=<新名称>]` 只导入勾选项，目标名与资源库已有服务冲突（同名不同配置）时整条拒绝、零写入；已相同的记为 unchanged 不重复写入。
- 密钥与路径脱敏：资源库文件中密钥值只记占位符 `<secret:…>`（如 `<secret:env.GITHUB_TOKEN>`），真实值只保存在本机机密存储；本机路径只记占位符 `<local:…>`，真实值单独保存在 `<数据目录>\library-mcp-local.json`（资源库目录之外，不作为可分享内容）。无法判断是否为密钥的环境变量一律按密钥处理。
- 命令行与 MCP 都可能由外部 Agent 调用，两者输出 MCP 定义时默认遮盖：只显示明确安全的启动参数（选项名、固定位置的包名、端口等），其余换成 `<hidden:字段名>`，报错也不带出配置内容。文本、JSON、预览和申请查询都一样，没有取消遮盖的开关；完整的新旧启动命令只在桌面「待批准」里显示。遮盖只影响显示，写入 Harness 的参数一字不差；占位不能写回资源库或 Harness。
- `list-library-mcp --json` 的每项额外报告 `missingSecrets`、`missingLocalPaths` 与 `writable`；两类缺失都为空时 `writable=true`。
- `library-mcp-fill <服务> [--secret <字段>=<环境变量名>]... [--local <字段>=<值>]...` 只填写本机密钥与本机路径：密钥值只从指定环境变量读取（变量不存在或为空时报错），本机路径直接给出；任一字段不属于该服务或值为空时整条拒绝、零写入。真实密钥不出现在输出中，也不会进入资源库或同步。
- 扫描和导入绝不修改任何 Harness 配置文件（包括失败的导入）；桌面端「MCP」页提供相同的列表；可以用「从工具导入」勾选本机 Harness 里的服务，或点「添加」粘贴 JSON。

#### 写入 Harness（MCP 分发）

- `library-mcp-distribute --target <服务>=<目标> ... [--remove <服务>=<目标> ...] [--preview-id <编号> [--select <条目>]... [--deselect <条目>]...] [--json]`：先只读预览（不写任何 Harness 配置），再用相同参数加 `--preview-id` 确认执行。目标是「MCP 配置一览」里的写入目标（例如 `codex`、`qoder.cli`），或自定义 Harness 的 `custom:<id>`；每个服务各自选择写入或移除目标，移除项默认不勾选，需显式 `--select`。
- 写法：每个工具按它自己的格式写。Codex 是 `[mcp_servers.<名>]`；OpenCode 和 MiMo Code 是 `mcp`（OpenCode 的文件里已经有 `mcp.servers` 时按 2.x 的结构写）；其他都是 `mcpServers`，地址键、传输方式的写法各不相同。工具连不上的服务直接拦住：Codex、Antigravity、Kiro 和 OpenCode 2.x 不支持 SSE，Qoder IDE 没有说明请求头怎么写。自定义 Harness 按所选格式写入它的 MCP 路径。
- 环境变量引用：资源库里的 `${NAME}` 会换成目标工具认的写法。Claude Code、Qoder CLI、Kiro 用 `${NAME}`，Cursor 用 `${env:NAME}`，OpenCode 和 MiMo Code 用 `{env:NAME}`，Codex 用 `bearer_token_env_var`、`env_http_headers` 和 `env_vars`。Trae、Antigravity、Alma、Qoder IDE 不会展开引用，Devin 只在请求头里展开：这时预览会写明「将明文写入密钥到配置文件」，默认不勾选，你明确勾选后才把真实值写进去；本机没有设置这个变量就拦住。密钥值不会出现在预览、报错、日志和写入记录里。
- 只动自己的内容：写入记录保存在 `<数据目录>\library-mcp-installs.json`（仅本机、不同步、不含密钥真实值），只有本程序写过、之后没被改过的条目才会更新或移除。更新只改启动命令、参数、地址、环境变量和请求头；你在工具里设置的停用、超时和其他字段、注释、顺序、缩进与换行都原样保留。Claude Code 各项目自己的服务只读不写。
- 备份与恢复：改写前先把原文件加密备份在本机，每个文件留最近 10 份，密钥在系统钥匙串里。`library-mcp-backups [--json]` 列出备份，`library-mcp-restore <备份编号> [--json]` 恢复整个文件（之后的其他改动也会撤销，须本人在桌面批准）；恢复前的内容也会留一份备份。备份失败就不写。
- 写文件：先写临时文件再替换，失败时恢复原样；软链接保持为链接；写 Claude Code 的配置时用它自己的锁排队。没有检测到安装的工具不会新建配置文件。旧版写在 `~/.opencode.json`（OpenCode 并不读它）的条目，更新时会搬到 OpenCode 实际读取的文件。
- 预览编号：只和这份配置里的 MCP 服务绑定。工具自己改了文件别处不影响确认；MCP 服务有变化时编号失效，需要重新预览。缺少本机密钥或路径的条目为「待补填」，先用 `library-mcp-fill` 填写。单个条目暂停或失败不影响其他条目。
- 会影响别的工具时在预览里写明：Devin 和 MiMo Code 也会读 Claude Code 的配置，Devin 还会读 Cursor 和 OpenCode 的配置。
- 已写入的服务在本机重新 `library-mcp-fill` 后，预览显示需要重写（`action` 为 `update`，`cause` 以「重写：」开头），而不是「已是最新」：每次填写在 `library-mcp-local.json` 中记录该服务的填写时间 `filledAt`（不记录密钥的值或任何哈希），填写时间晚于上次写入时就需要重写，确认后配置使用新值。
- MCP 工具 `preview_mcp_distribution` 提供同样的只读预览；`distribute_library_mcp` 只能提交申请，须本人在桌面批准。桌面端「MCP」页提供相同的逐服务选目标、预览与确认能力，取消勾选即移出，移出项要再勾选一次才执行。

### CLI 与 MCP 的变更确认

桌面、CLI 与 MCP 使用同一套校验，同样的错误输入得到同样的拒绝原因。CLI 与 MCP 的写操作分两步：

1. 第一次调用只返回预览，不做任何改动。普通变更同时给出一次性确认码（`status` 为 `needsConfirmation`，码在 `confirmation.code`）。
2. 在同一个入口用相同参数再调用一次并带上确认码：CLI 在原命令末尾加 `--confirm-code <码>`，MCP 传 `confirm_code`。

```powershell
.\SkillsManager.exe library-distribute pdf-tools --target cursor
.\SkillsManager.exe library-distribute pdf-tools --target cursor --confirm-code ABCD-EFGH-JKLM
```

- 确认码 10 分钟内有效、只能用一次，只在取得它的入口有效（MCP 还限同一会话）。参数、内容或目标变化后失效，必须重新预览；与这次变更无关的改动（例如后台同步写进度）不影响它。
- 确认码只显示给调用方；磁盘上只存它的摘要，不进入日志、同步内容或迁移备份。`--yes`、`-y` 与 `--preview-id` 都不能代替确认码。
- 涉及可执行文件、MCP 启动命令或连接信息、`SKILL.md` 权限声明变化的操作没有确认码：CLI 与 MCP 只登记申请（`pendingApproval`），必须由本人在桌面「工作台」的「待批准」里批准。那里会显示原因、改动清单与启动命令。申请之后内容变过就会失效，不执行。
- CLI 带预览编号的命令遇到这类变更时，第一次只显示预览（`needsApproval`），加 `--preview-id` 再运行才登记申请。
- 旧命令 `install`、`uninstall` 与旧工具 `install_skill`、`uninstall_skill` 只把参数换成新版的入库或分发，确认、批准与本机修改保护都一样。对应不上时拒绝并说明新版怎么做，不做任何改动：同名但内容不同、来源不是推荐版本、多技能来源带目标、目标不明或是旧中枢、要卸载的副本不是本程序安装的。`--conflict`、`conflict_policy` 不再起作用；升级前留下的旧安装、卸载申请不能再批准。
- 查看申请：CLI `change-requests`、`change-request <编号>`；MCP `list_change_requests`、`get_change_request`。两者都不能批准。
- 不需要确认码的写操作：新建、导入与验证草稿，把本机修改或被改动的修订存成草稿，手动运行同步，以及分类建议（只进入待审）。
- 工具、来源或资源库不可用时停止并说明原因，不留下部分写入。同一时间只执行一个变更，桌面操作也遵守。

### 内置维护 Skill

程序自带五份给外部 Agent 用的操作说明，教它通过本程序的 MCP 工具完成维护，不直接改资源库或 Harness 目录：

- `skills-manager-variant`：从资源库的一个修订建草稿，改写、逐个目标验证，确认后存成变体；原版不变。
- `skills-manager-import`：扫描文件夹、ZIP 或 Git 仓库，同名的逐个比较并等你决定归并方式，确认后导入。
- `skills-manager-update`：检查上游、入库并验证新版本、批量更新安装，处理固定与回退；固定和本机改过的安装会跳过。
- `skills-manager-classify`：查看待分类与待审，只能提出分类建议，不能改分类；再按 Harness 与分类的关联分发。
- `skills-manager-mcp`：导入、新增和修改 MCP 服务，处理待补填，写入或移出 Harness；涉及启动命令的变更只能提交申请，密钥不经过 Agent。

安装与升级：

- 桌面在「Harness」页的「维护 Skill」里按 Harness 勾选，先预览再确认；那里也显示已安装的版本。
- CLI：`maintenance-skills [--json]` 查看状态；`maintenance-skills-distribute --target <维护 Skill>=<目标> ... [--remove <维护 Skill>=<目标> ...] [--preview-id <编号> [--select <条目>]... [--deselect <条目>]...] [--json]` 安装或移除。MCP 对应 `list_maintenance_skills` 与 `distribute_maintenance_skills`。
- 程序更新带来新版时状态显示可升级。不带目标运行 `maintenance-skills-distribute` 会预览全部可升级的安装，列出新旧版本和文件变化，确认后才升级；已装版本比程序自带的新时不降级。
- 移除项默认不勾选，只删除所选 Harness 里的那一份，不影响资源库。
- 本机改过的内容或同名的其他目录默认不动；明确勾选替换时先备份到 `local-edits/`。其他目录不会被移除。

它们是系统工具：不进资源库，不出现在分类、待分类和接管扫描里，也不同步，安装记录只在本机。这五个名称不能用作资源库 Skill 的名称。

入库和安装到 Harness 各自预览、各自确认，涉及可执行文件等变化时仍须本人在桌面批准。需要的 MCP 工具缺少或报错时，Agent 应停止写入并说明原因。

## 外部 Agent 接入 (MCP Server & CLI)

SkillsManager 内置了标准 stdio JSON-RPC 2.0 MCP 服务与 Windows 控制台 CLI 接口，方便外部 Coding Agent（如 Claude Code, Claude Desktop, Cursor, Windsurf 等）自动化管理技能和 MCP 服务。

### 1. 作为 MCP Server 接入

在 Agent 的 MCP 配置文件中添加：

```json
{
  "mcpServers": {
    "skills-manager": {
      "command": "D:\\path\\to\\SkillsManager.exe",
      "args": ["mcp"]
    }
  }
}
```

*提示：在 Skills Manager 桌面端的 **设置 → 高级 → 接入本机 Agent** 中，可以勾选要接入的 Agent，预览后一次写入。*

**MCP 暴露的工具：**
- `list_agents`: 查询本机支持的 Agent 列表与路径；`include_hidden: true` 连同已隐藏的一起列出。
- `list_harness_presets`: 查询 8 个预设 Harness 的检测、添加与异常状态；同样支持 `include_hidden`。
- `hide_agent`、`unhide_agent`: 按 `agent_id` 隐藏或恢复显示 Harness，先返回预览和确认码；文件与配置都保留。
- `list_skills`: 查询已安装的 Skills 及其在各 Agent 的覆盖分布。
- `inspect_source`: 解析 GitHub / Git URL 或本地路径，预检其中的 Skills 与 MCP。
- `install_skill`: 旧工具名，按新版流程执行，先返回预览和确认码。`target_agent_ids: []` 只加入资源库；传 Agent ID 时把资源库里同一份内容分发过去（要先入库并通过验证）；省略该字段时返回来源内容与可选 Agent。
- `uninstall_skill`: 旧工具名，只移除本程序安装的副本，先返回预览和确认码。省略 `agent_ids` 时列出安装位置，不执行删除。
- `list_mcp_servers`: 查看所有 Agent 已配置的 MCP 服务器；密钥换成 `<secret:字段名>` 占位，不附配置原文。
- `scan_mcp_import`: 只读扫描各 Harness 中可导入资源库的 MCP 服务，同样不含密钥；结果与 CLI `scan-mcp --json` 一致。
- `list_library_mcp_servers`: 列出 MCP 资源库中的服务（与 `list-library-mcp --json` 相同）。
- 旧的 `install_mcp_server`、`remove_mcp_server` 已停用，不再列出：调用会被拒绝，升级前留下的申请也不能再批准。改用 `distribute_library_mcp`（CLI `library-mcp-distribute`）写入或移除资源库里的服务。
- `sync_skills`: 旧版同步已停用，调用只会提示改用新版同步（`library-sync`）。
- `list_library_skills`: 查询新版资源库中的 Skill、变体、版本、修订、来源与完整性；结果与 CLI `library-list --json` 一致。可选参数 `category`（只列出该分类）与 `uncategorized`（只列出待分类，两者互斥）。
- `list_library_categories`: 列出新版资源库的分类与各分类的 Skill 计数、锁定计数；结果与 CLI `library-categories --json` 一致。
- `get_library_skill`: 按参数 `name` 查询一个资源库 Skill 的详情与文件清单；结果与 CLI `library-show <名称> --json` 一致。
- `verify_library_revision`: 按必填参数 `revision` 与 `target` 验证资源库修订；结果与 CLI `library-verify <修订> --target <目标> --json` 一致。
- `list_drafts`: 只读列出当前草稿；`drafts` 条目与 CLI `draft-list --json` 一致，不清理过期草稿也不写入提醒标记。
- `list_library_installs`: 只读列出本机 Harness、资源库安装记录与未登记的本地副本（`localCopies`）；结果与 CLI `library-installs --json` 一致。
- `match_library_variants`: 只读计算变体匹配的安装/更新分发预览；结果与 CLI `library-install ... --json` 一致，绝不执行安装。
- `preview_distribution`: 只读生成统一分发预览（安装、更新与 `--remove` 移除）；结果与 CLI `library-distribute --json` 一致，绝不写入。
- `preview_mcp_distribution`: 只读生成 MCP 写入 Harness 预览；结果与 CLI `library-mcp-distribute --json` 预览一致，绝不写入。
- `list_maintenance_skills`: 只读列出内置维护 Skill 的内容、版本与各 Harness 的安装状态；结果与 CLI `maintenance-skills --json` 一致。
- `list_harness_links`: 只读列出 Harness 分类持续关联；结果与 CLI `harness-category-links --json` 一致。
- `preview_link_distribution`: 只读生成关联分类分发预览；结果与 CLI `library-link-distribute --json` 一致，绝不执行或写入。
- `preview_library_update`: 只读生成批量更新预览；结果与 CLI `library-update --json` 一致，绝不执行或写入。
- `list_local_edits`: 只读列出本机修改、自管项、资源库直改修订与备份；结果与 CLI `library-local-edits --json` 一致。
- `check_library_upstream`: 只读检查上游更新；结果与 CLI `library-upstream-check --json` 一致。
- `get_library_skill_history`: 按参数 `name`（必填）与 `variant`（可选）查询一个资源库 Skill 的版本历史；结果与 CLI `library-history <名称> --json` 一致。
- `scan_library_import`: 扫描文件夹、ZIP 或 Git URL 中可导入的技能；结果与 CLI `library-scan <来源> --json` 一致。
- `compare_library_import`: 只读比较同名候选项与各变体最新修订的文件级差异和双方来源；结果与 CLI `library-compare <来源> --json` 一致。
- `scan_harness_skills`: 只读扫描各 Harness 中尚未管理的技能（按修订指纹合并）；结果与 CLI `harness-scan --json` 一致，不提供接管工具。
- `get_library_sync_status`: 只读查看新版 S3 同步状态、待确认敏感内容与用户决定；结果与 CLI `library-sync-status --json` 一致。
- `list_library_sync_conflicts`: 只读列出同步冲突清单；结果与 CLI `library-sync-conflicts --json` 一致。
- `get_library_sync_conflict`: 按参数 `id` 只读查看单个同步冲突详情；结果与 CLI `library-sync-conflict <id> --json` 一致。
- `get_ai_classify_status`: 只读查询 AI 自动分类配置状态，结果与 CLI `library-ai-config --json` 相同，绝不包含密钥。
- `list_ai_classify_reviews`: 只读列出 AI 自动分类待审项，结果与 CLI `library-ai-review --json` 相同。
- `list_library_trash`: 只读列出回收站项与保护状态；结果与 CLI `library-trash --json` 一致。
- `get_library_state_history`: 按参数 `skill` 或 `mcp`（恰传其一）只读查看状态历史；结果与 CLI `library-state-history --json` 一致。
- `list_library_devices`: 只读列出参与同步的匿名设备；结果与 CLI `library-devices --json` 一致。
- `distribute_library_skill`、`distribute_library_links`、`distribute_library_mcp`: 把资源库内容装到或移出 Harness。
- `distribute_maintenance_skills`: 安装、升级或移除内置维护 Skill；不填目标时预览全部可升级的安装。
- `update_library_installs`、`pin_library_install`、`unpin_library_install`、`rollback_library_install`: 更新、固定、取消固定与回退；批量更新会跳过固定的安装。
- `apply_library_upstream`、`add_library_skill`、`import_library_skills`: 采用上游更新、入库文件夹与勾选导入。
- `create_draft`、`import_draft`、`get_draft`、`read_draft_file`、`write_draft_file`、`delete_draft_file`、`verify_draft`、`promote_draft`: 在隔离草稿里修改内容，验证后入库。只有入库需要确认。
- `propose_skill_categories`: 提交分类建议，等待审核。
- `import_library_mcp_servers`、`add_library_mcp_servers`、`fill_library_mcp_server`、`remove_library_mcp_server`: 维护 MCP 资源库；涉及启动命令时须本人在桌面批准。
- `list_change_requests`、`get_change_request`: 只读查看待批准申请与结果。

### 2. 命令行 CLI 用法

```powershell
# 查看本机 Agent 列表
.\SkillsManager.exe list-agents

# 查看预设 Harness 的识别与添加状态（--json 输出机器可读结果）
.\SkillsManager.exe harness-presets

# 手动添加未检测到的预设 Harness；Cowork 需指定插件的 skills 目录
.\SkillsManager.exe add-agent cursor
.\SkillsManager.exe add-agent claudeCowork --path "<插件目录>\skills"

# 查看所有已识别 Skills
.\SkillsManager.exe list-skills

# 探测 GitHub / Git 仓库或子目录中的 Skills 与 MCP
.\SkillsManager.exe inspect https://github.com/owner/repo

# 旧命令：把 Git / 本地技能加入资源库（先预览，再加 --confirm-code 执行）
.\SkillsManager.exe install https://github.com/owner/repo

# 旧命令：入库并通过验证后，安装到指定 Agent
.\SkillsManager.exe install https://github.com/owner/repo --target "<从 list-agents 复制的 Agent ID>"

# 旧命令：移除本程序安装的副本
.\SkillsManager.exe uninstall <Skill> --target "<Agent ID>"

# 启动 MCP 服务端（通常由外部 Agent 进程唤起）
.\SkillsManager.exe mcp

# 备份旧版数据并查看迁移预览（不做任何改动；--json 输出机器可读结果）
.\SkillsManager.exe migration-preview

# 确认一次性迁移（先回传预览中的 previewId；有同名待决定成员时逐份重复 --decide）
.\SkillsManager.exe migration-confirm --preview-id <id> --decide <旧目录名>=<history|variant|separate>

# 查看资源库迁移状态 / 显示或执行回退（不带 --yes 只显示计划）
.\SkillsManager.exe migration-status
.\SkillsManager.exe migration-rollback --yes

# 列出资源库 Skills、查看详情、将文件夹入库
.\SkillsManager.exe library-list [--json]
.\SkillsManager.exe library-show <名称> [--json]
.\SkillsManager.exe library-add <文件夹> [--skill <已有 Skill 名>] [--json]
.\SkillsManager.exe library-scan <来源> [--json]
.\SkillsManager.exe library-import <来源> --select <路径> [--select <路径>] [--json]
.\SkillsManager.exe library-compare <来源> [--select <路径>] [--json]
.\SkillsManager.exe library-import <来源> --select <路径> --decide <路径>=<history|variant|separate>[:<名称>]
.\SkillsManager.exe harness-scan --json
.\SkillsManager.exe harness-takeover --select <id> [--decide <id>=variant]
.\SkillsManager.exe library-history pdf-tools --json
.\SkillsManager.exe library-recommend pdf-tools --version 1.2.0

# 分类：清单、新增、重命名、删除（仍被使用时先提示影响，确认加 --yes）
.\SkillsManager.exe library-categories [--json]
.\SkillsManager.exe library-category-add <名称>
.\SkillsManager.exe library-category-rename <旧名称> <新名称>
.\SkillsManager.exe library-category-delete <名称> [--yes]

# 手动设置分类（即锁定）/ 清空为待分类 / 解锁 / 按分类筛选列表
.\SkillsManager.exe library-category-set pdf-tools --category 文档 --category 效率
.\SkillsManager.exe library-category-set pdf-tools --none
.\SkillsManager.exe library-category-unlock pdf-tools
.\SkillsManager.exe library-list --category 文档
.\SkillsManager.exe library-list --uncategorized

# 按 Codex 目标隔离加载验证；预设或自定义 Harness 记录人工验收
.\SkillsManager.exe library-verify <修订> --target codex --json
.\SkillsManager.exe library-verify <修订> --target <自定义 Harness id> --manual passed --note "已在目标中确认"

# 创建/导入草稿，查看草稿列表与详情
.\SkillsManager.exe draft-create --from <修订> --json
.\SkillsManager.exe draft-import <文件夹> --json
.\SkillsManager.exe draft-list --json
.\SkillsManager.exe draft-show <草稿 id> --json

# 验证草稿当前内容，并入库为通用或专用变体
.\SkillsManager.exe draft-verify <草稿 id> --target cursor --manual passed --note "已在 Cursor 中确认"
.\SkillsManager.exe draft-promote <草稿 id> --variant desk --target cursor --target trae --json

# 配置新版 S3 同步（凭据与口令只从指定环境变量读取；--encrypt/--password-env 可选）
.\SkillsManager.exe library-sync-config --endpoint https://s3.example.com --bucket nas-skills --access-key-id-env SM_AK --secret-access-key-env SM_SK --encrypt on --password-env SM_SYNC_PASSWORD

# 分别测试地址、凭据与桶权限
.\SkillsManager.exe library-sync-test

# 调整或关闭定时同步间隔（分钟；off 为关闭）
.\SkillsManager.exe library-sync-config --interval 15
.\SkillsManager.exe library-sync-config --interval off

# 手动执行一次新版同步 / 查看状态、待确认敏感内容与待补传队列
.\SkillsManager.exe library-sync
.\SkillsManager.exe library-sync-status --json

# 删除到回收站（版本 / 变体 / 整个 Skill）、查看与恢复
.\SkillsManager.exe library-delete pdf-tools --variant general --version 1.0.0 --json
.\SkillsManager.exe library-delete pdf-tools --variant cursor-only --json
.\SkillsManager.exe library-trash --json
.\SkillsManager.exe library-trash-restore version:pdf-tools/general/1.0.0 --json

# 状态历史与恢复
.\SkillsManager.exe library-state-history --skill pdf-tools --json
.\SkillsManager.exe library-state-restore <条目 id> --json

# 到期清理：先预览，再按编号确认
.\SkillsManager.exe library-purge --json
.\SkillsManager.exe library-purge --preview-id <编号> --json

# 查看同步设备（匿名）与退役设备
.\SkillsManager.exe library-devices --json
.\SkillsManager.exe library-device-retire <设备 id 或唯一前缀> --json

# 前台长期运行自动同步（启动/变更/定时自动触发；桌面正常模式已在后台运行同一运行时）
.\SkillsManager.exe library-sync-watch --json

# 对一个待确认修订记录排除或非敏感决定
.\SkillsManager.exe library-sync-decide <修订> --exclude
.\SkillsManager.exe library-sync-decide <修订> --not-sensitive

# 预览资源库 Skill 到本机 Harness 的分发（不写 Harness），再用预览编号确认
.\SkillsManager.exe library-install pdf-tools --target codex --target claudeCode --json
.\SkillsManager.exe library-install pdf-tools --target codex --target claudeCode --preview-id <预览编号> --json
.\SkillsManager.exe library-install pdf-tools --target cursor --variant cursor=cursor-b --preview-id <预览编号>

# 统一预览安装/更新与移除；移除默认不勾选，需显式 select
.\SkillsManager.exe library-distribute pdf-tools --target codex --target claudeCode --remove cursor --json
.\SkillsManager.exe library-distribute pdf-tools --target codex --target claudeCode --remove cursor --preview-id <预览编号> --deselect pdf-tools@claudeCode --select pdf-tools@cursor --json
.\SkillsManager.exe library-installs --json

# 列出并批量登记已接管的副本
.\SkillsManager.exe library-takeover-register --json
.\SkillsManager.exe library-takeover-register --preview-id <预览编号> --all --json

# 列出失效的旧安装记录；备份 state.json 后清理
.\SkillsManager.exe stale-records-clean --json
.\SkillsManager.exe stale-records-clean --preview-id <预览编号> --all --json

# 配置并运行 AI 自动分类；密钥只从环境变量写入本机机密存储
.\SkillsManager.exe library-ai-config --endpoint https://api.example.com/v1 --model <model> --api-key-env OPENAI_API_KEY
.\SkillsManager.exe library-ai-review --json
.\SkillsManager.exe library-ai-approve pdf-tools
.\SkillsManager.exe library-ai-dismiss pdf-tools
.\SkillsManager.exe library-ai-classify pdf-tools --json

# 维护 Harness 分类关联并预览关联分发；卸载建议默认不勾选，需显式 select
.\SkillsManager.exe harness-category-link opencode 开发 文档
.\SkillsManager.exe harness-category-links --json
.\SkillsManager.exe library-link-distribute --json
.\SkillsManager.exe library-link-distribute --preview-id <预览编号> --select pdf-tools@opencode --json
.\SkillsManager.exe library-install-keep pdf-tools --target opencode
.\SkillsManager.exe library-install-unkeep pdf-tools --target opencode

# 固定、更新、回退与取消固定都先预览；确认时使用 vp- 预览编号
.\SkillsManager.exe library-update --skill pdf-tools --preview-id <预览编号> --json
.\SkillsManager.exe library-pin pdf-tools --target codex --version 1.2.0 --json
.\SkillsManager.exe library-rollback pdf-tools --target codex --version 1.2.0 --json
.\SkillsManager.exe library-unpin pdf-tools --target codex --json

# 确认被拦下的 MCP 服务为非敏感（确认绑定当前配置内容）
.\SkillsManager.exe library-sync-decide --mcp <服务> --not-sensitive

# 列出 / 查看 / 解决同步冲突（--decide 仅用于同名冲突）
.\SkillsManager.exe library-sync-conflicts --json
.\SkillsManager.exe library-sync-conflict <id> --json
.\SkillsManager.exe library-sync-resolve <id> --local
.\SkillsManager.exe library-sync-resolve <id> --remote
.\SkillsManager.exe library-sync-resolve <id> --keep
.\SkillsManager.exe library-sync-resolve <id> --delete
.\SkillsManager.exe library-sync-resolve <id> --decide separate:<新名称>

# 从资源库删除 Skill（不改动 Harness 安装，修订内容保留在本机）
.\SkillsManager.exe library-delete <Skill>

# 查看本机修改与资源库直改；按需保留、存回或替换（替换冲突必须二选一）
.\SkillsManager.exe library-local-edits --json
.\SkillsManager.exe library-local-keep pdf-tools --target trae
.\SkillsManager.exe library-local-save pdf-tools --target trae
.\SkillsManager.exe library-distribute pdf-tools --replace trae --json
.\SkillsManager.exe library-distribute pdf-tools --replace trae --preview-id <预览编号> --select pdf-tools@trae --json
.\SkillsManager.exe library-revision-import <修订>
.\SkillsManager.exe library-revision-restore <修订> --preview-id <恢复预览编号>

# 上游更新检查只读；确认时使用 up- 预览编号，可用 select/deselect 调整
.\SkillsManager.exe library-upstream-check --json
.\SkillsManager.exe library-upstream-check --preview-id <编号> --deselect <Skill>/<变体> --json

# 扫描本机各 Harness 已配置的 MCP 服务（只读；--json 输出机器可读候选）
.\SkillsManager.exe scan-mcp --json

# 勾选导入扫描候选（同名不同配置可用 =新名称 改名导入）
.\SkillsManager.exe import-mcp --select github --select "notes@<harnessId>=notes-claude"

# 手填 JSON 添加 MCP 服务到资源库（也可用 --config 直接传 JSON 文本）
.\SkillsManager.exe add-library-mcp --file .\mcp-servers.json

# 列出 MCP 资源库中的服务（含 missingSecrets / missingLocalPaths / writable）
.\SkillsManager.exe list-library-mcp --json

# 填写同步来的 MCP 服务在本机的密钥与路径（密钥只从环境变量读取）
.\SkillsManager.exe library-mcp-fill github --secret env.GITHUB_TOKEN=SM_EXAMPLE_GITHUB_TOKEN --local command=C:\tools\github-mcp.exe

# 预览把资源库 MCP 服务写入 Harness（不写任何配置），再用预览编号确认执行；移除默认不勾选，需显式 --select
.\SkillsManager.exe library-mcp-distribute --target github=codex --target github=claudeCode --remove notes=trae --json
.\SkillsManager.exe library-mcp-distribute --target github=codex --target github=claudeCode --remove notes=trae --preview-id <预览编号> --select notes@trae --json
.\SkillsManager.exe library-mcp-distribute --target github=qoder.ide --target github=qoder.cli --json

# 列出改写工具 MCP 配置前的加密备份，并恢复其中一份（须本人在桌面批准）
.\SkillsManager.exe library-mcp-backups
.\SkillsManager.exe library-mcp-restore <备份编号>

# 安装内置维护 Skill；不带目标时预览全部可升级的安装
.\SkillsManager.exe maintenance-skills
.\SkillsManager.exe maintenance-skills-distribute --target skills-manager-variant=claudeCode --target skills-manager-import=claudeCode
.\SkillsManager.exe maintenance-skills-distribute
```

资源库命令说明：同名文件夹不带 `--skill` 会被拒绝，不会自动合并同名 Skill；资源库未初始化时这些命令拒绝并提示先完成迁移。

## 便携版发布包

构建 Windows 便携版：

```powershell
.\scripts\build-portable.ps1
```

该脚本会运行：

```powershell
npm run native:build -- --no-bundle
```

便携版构建产物为 `src-tauri\target\release\skill-sync-manager.exe`。`release/` 目录中的 `SkillsManager-v<VERSION>-windows-portable.zip`（`<VERSION>` 取自 `package.json`）是发布产物，适合上传到 GitHub Releases；根目录的 `SkillsManager.exe` 可用于本地快速验证。

程序内自更新从 `mimoxh/skills_manager` 的最新 Release 中查找以 `-windows-portable.zip` 结尾的资产，并取出其中的 `Skills Manager.exe`。发布时请保持该命名，否则客户端只会提示新版本、无法自动安装。
