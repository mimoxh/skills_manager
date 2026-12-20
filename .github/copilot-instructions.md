| 规则 | 强制检查 |
| --- | --- |
| EXE、ZIP 保留在本地，不纳入 Git | `node scripts/check-repo.mjs` 检查 Git 索引，推送、PR 和发布前运行 |
| 侧栏版本来自 Vite，README 便携包名使用当前版本或占位符 | `node scripts/check-repo.mjs` 检查侧栏徽标和 README 版本 |
| MCP 目标列表仅允许省略或完整字符串数组，非法值在调用服务前返回 -32602 | 四个工具共用 `parse_targets`，CI 运行 `cargo test --manifest-path src-tauri/Cargo.toml --lib mcp_server::tests` |
| debug 构建不得在账户真实主目录下运行（测试、CLI、MCP、桌面都要经隔离根目录或把 HOME 指向临时目录） | `src-tauri/src/main.rs` 开头的 debug 守卫按 getpwuid 比较 HOME，未设隔离根目录即以 2 退出（`SKILLS_MANAGER_DEV_ALLOW_REAL_HOME=1` 显式放行）；`cargo test --manifest-path src-tauri/Cargo.toml --test dev_real_home_guard` 证明无参数启动与 --help 都被拦下且零写入，CI macOS 任务运行 |
