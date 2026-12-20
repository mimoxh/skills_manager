# MCP 删除先确认、自更新强制 SHA-256

负责人 2026-12-20 决定：

1. `uninstall_skill`、`remove_mcp_server` 省略 `agent_ids` 时先确认，不删除。
2. 自更新缺少 SHA-256 摘要或摘要格式不识别时拒绝更新。

## 1. MCP 删除先确认

对外 seam：MCP `tools/call`（`mcp_server::handle_request`）。只改这两个 MCP 工具；桌面端、CLI 和 `AppService` 的删除语义不变。

| `agent_ids` | 行为 |
| --- | --- |
| 省略，且找到匹配项 | 不删除任何东西，用 `tool_confirmation` 返回，`isError: false` |
| 省略，找不到匹配项 | 保持现有成功提示 |
| 显式字符串数组 | 只删列出的目标（现状） |
| `[]` | 什么都不删，普通成功结果（现状） |
| `null`、字符串、混合数组 | `-32602`（80f6a49 现状） |

确认结果的 `metadata`：

- `uninstall_skill`：`status: "needs_confirmation"`；`skill` 为匹配到的技能标题；`installedAgents` 为所有装有该技能的位置 `[{ id, name, isHub }]`，含中枢；`recommendedAgentIds` 为原来的缺省删除范围（非中枢副本；只有中枢时为中枢）。
- `remove_mcp_server`：`status: "needs_confirmation"`；`mcpName`；`configuredAgents` 为所有配置了该服务的 Agent `[{ id, name }]`。

确认文本列出这些位置，说明删除中枢会删掉原件，要求向用户确认后带 `agent_ids` 再调用，写法参照 `install_skill` 的确认文本。

同步更新两个工具的 `description` 和 `agent_ids` 说明，以及 `README.md`、`README_EN.md`、`assets/README.en.md` 的「MCP 暴露的工具」两行。

## 2. 自更新强制 SHA-256

对外 seam：`app_update::verify_digest`（`download_asset` 下载后调用）。

| 摘要 | 结果 |
| --- | --- |
| `sha256:<hex>`，与下载内容一致 | 通过 |
| `sha256:<hex>`，不一致 | 拒绝（现状） |
| 缺失 | 拒绝，错误信息含「SHA-256」 |
| 空串、无前缀、其他算法前缀 | 拒绝 |

GitHub Release v0.2.4–v0.6.0 的资产都带 `sha256:` digest（2026-12-20 用 `gh api` 核实），强制后现有和以后的发布都能正常更新。README 和发布说明已写「校验 SHA-256」，不改文案。不要改 `RELEASE_NOTES.md` 和版本号：`RELEASE_NOTES.md` 在 main 上变动会触发发布。

## 验收测试

- `src-tauri/src/mcp_server/acceptance.rs`
- `src-tauri/src/app_update/acceptance.rs`

运行（`CARGO_HOME`、`RUSTUP_HOME` 指向真实目录，`HOME` 和 `XDG_CONFIG_HOME` 指向临时目录；CI 的 mcp 任务同样运行）：

```sh
cargo test --manifest-path src-tauri/Cargo.toml --lib -- mcp_server:: app_update::
```

写入时 4 条失败：两个工具省略目标的确认、摘要缺失、摘要格式不识别。两个工具的显式列表和 `[]`、摘要一致和不一致，共 6 条是兼容护栏，写入时就通过。`app_update::tests::digest_verification` 断言缺失摘要通过，是旧策略的内部测试，实现时改掉。
