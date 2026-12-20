# 原生隔离运行：macOS 验收步骤与缺口（#4）

状态：**macOS 未实测**。以下结论来自代码与框架源码核查，以及 Windows 上的验证；不得据此标记双端通过。

## macOS 上的现状

| 项 | 现状 | 依据 |
| --- | --- | --- |
| 数据目录、中枢、用户主目录、技能锁、各 Agent 技能目录与 MCP 配置 | 隔离时全部解析到隔离根目录（用户目录下的 `Library/Application Support` 等按 macOS 惯例放在隔离 `home/` 内） | 隔离模块统一解析，与平台无关的测试在 Windows 通过 |
| 机密 | 隔离时使用隔离根目录内的文件存储，不调用钥匙串 | 钥匙串边界替身测试（与平台无关） |
| 状态文件越界、上级跳转、链接越界、链接根目录 | 拒绝启动 | 链接测试在 Unix 上用符号链接，未在 Mac 运行 |
| 桌面 WebView | **隔离模式下拒绝启动桌面**，CLI 与 stdio MCP 不受影响 | 见下 |

### 为什么桌面必须拒绝

- WKWebView 不支持指定数据目录。Tauri 2.11 在 macOS 上只提供两种替代：`incognito`（非持久化数据存储）和 `data_store_identifier`（macOS 14 起，独立的 WKWebsiteDataStore）。后者的数据仍在真实 `~/Library/WebKit/<bundle id>/` 下。
- 除网站数据外，Cocoa 与 WebKit 还会写入真实用户资料库中的偏好设置、缓存、HTTP 存储和窗口恢复状态。这些位置由系统按账户解析，隔离模块无法重定向。
- 在真实 Mac 证明没有任何写入之前，无法保证隔离，因此按「无法保证隔离必须安全拒绝」处理。

## 真实 Mac 验收步骤

在**专用的 macOS 测试用户账户**中执行，避免任何步骤触及日常账户的数据和钥匙串。

1. 准备：安装 Xcode 命令行工具、Rust stable、Node；检出本分支；执行 `npm ci`。
2. 隔离测试：`HOME=$(mktemp -d) cargo test --manifest-path src-tauri/Cargo.toml --test 'isolation_*'`，确认全部通过，并记录 `isolation_native` 中链接相关用例在 Unix 上的结果。
3. 全量回归：`cargo test --manifest-path src-tauri/Cargo.toml`。
4. CLI 与 MCP：设置 `SKILLS_MANAGER_ISOLATION_ROOT=$(mktemp -d)/iso`，执行 `list-agents`，确认所有路径在隔离根目录内；用 stdio MCP 调用 `list_agents` 对照。
5. 桌面拒绝：在同一环境启动桌面程序，确认以非零状态退出并提示 WKWebView 无法隔离；启动前后对比以下位置是否存在及修改时间，必须不变：
   - `~/Library/WebKit/com.skill-sync.manager`
   - `~/Library/Caches/com.skill-sync.manager`
   - `~/Library/HTTPStorages/com.skill-sync.manager`
   - `~/Library/Preferences/com.skill-sync.manager.plist`
   - `~/Library/Saved Application State/com.skill-sync.manager.savedState`
   - `~/Library/Application Support/com.skill-sync.manager`
6. 钥匙串：在测试账户中执行 `security find-generic-password -s skill-sync-manager`，确认隔离运行前后都没有本程序条目。
7. 未设置隔离变量时启动桌面，确认正式运行不受影响。

## 若要在 macOS 上开放桌面隔离（未实施）

1. 隔离时以 `incognito(true)` 创建主窗口（非持久化数据存储）。
2. 在测试账户中用 `fs_usage` 或文件系统快照，确认整个会话没有在真实 `~/Library` 下创建或修改任何文件。
3. 只有第 2 步证明无写入后，才把 macOS 加入允许列表，并补一条在 Mac 上运行的原生验收测试。

## 缺口

- macOS 全部未实测；CI 中只有 MCP 与自更新单元测试在 macOS 上运行，隔离测试未进 CI。
- 现有代码在 macOS 上没有 Claude（桌面版）与 Cherry Studio 的默认目录，由 #13（工单 10）处理。
- Linux 桌面隔离同样未验证，当前一并拒绝。
- Windows 上 WebView 的行为级红灯没有产出：在旧实现上运行桌面会创建真实的 WebView 配置目录（目前不存在）。如需补充，应在 Windows Sandbox 或专用测试用户中运行变异版本。
