| 规则 | 强制检查 |
| --- | --- |
| EXE、ZIP 保留在本地，不纳入 Git | `node scripts/check-repo.mjs` 检查 Git 索引，推送、PR 和发布前运行 |
| 侧栏版本来自 Vite，README 便携包名使用当前版本或占位符 | `node scripts/check-repo.mjs` 检查侧栏徽标和 README 版本 |
| MCP 目标列表仅允许省略或完整字符串数组，非法值在调用服务前返回 -32602 | 四个工具共用 `parse_targets`，CI 运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib mcp_server::tests` |
