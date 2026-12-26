---
name: skills-manager-mcp
description: 用 Skills Manager 维护 MCP 服务：把已有配置导入资源库、新增服务、修改启动命令、补填本机密钥与路径，并写入或移出所选 Harness。当用户要求导入、添加、修改、分发或移除 MCP 服务时使用。
version: "1.1.0"
---

# 维护 MCP 配置

MCP 服务先存进资源库，再写入用户选的 Harness。涉及启动命令、参数或连接信息的变更你只能提交申请，由用户本人在桌面批准。

## 先检查工具

开始前确认 Skills Manager 的这些 MCP 工具全部可用：

`list_library_mcp_servers`、`scan_mcp_import`、`import_library_mcp_servers`、`add_library_mcp_servers`、`fill_library_mcp_server`、`remove_library_mcp_server`、`preview_mcp_distribution`、`distribute_library_mcp`、`get_change_request`

缺少任何一个，或某次调用返回错误时：停止所有写入，把原因原样告诉用户。不要直接改 Harness 的配置文件，也不要换别的办法继续。

## 不要接触密钥

- 不要向用户索要密钥，不要让用户把密钥发到对话里，也不要把密钥写进任何参数。
- 不要打开 Harness 的配置文件，里面可能有明文密钥。上面列出的工具会把密钥换成 `<secret:字段名>` 这样的占位；看到占位说明密钥没有给你，不要去别处找。
- 启动参数里不能确认安全的内容也会换成 `<hidden:字段名>`，本机路径换成 `<local:字段名>`，用命令行查看也一样。只有用户在桌面能看到完整内容；你只需说明哪些参数被遮盖了，不要猜，也不要追问。
- 占位不是真实值，不能填回任何工具；交回来会被拒绝。需要复制一个服务时，用 `import_library_mcp_servers` 或请用户在桌面操作。

## 步骤

1. **看现状。** 用 `list_library_mcp_servers` 列出资源库里的服务。`writable` 为 false 表示本机还有待补填的内容，见第 5 步。
2. **导入已有配置。** 用 `scan_mcp_import` 扫描各 Harness，把候选和来源列给用户挑选。选中后调用 `import_library_mcp_servers`，`select` 填候选的 `id`。
   - `library` 为 `same`：已经在资源库，不用导入。
   - `library` 为 `conflict`：资源库有同名但配置不同的服务。把两边的区别告诉用户，由用户决定；要导入就在 `renames` 里给出新名称。
   - 来源的 `disabled` 为 true：它在那个工具里是停用的，导入后按启用处理。`dropped` 是导入后不会保留的字段。两者都要告诉用户。
3. **新增服务。** 用 `add_library_mcp_servers`，`config` 为 `mcpServers` JSON。需要密钥的服务不要用这一步：请用户在桌面「MCP」页里粘贴 JSON 添加。
4. **修改启动命令。**
   - 命令、参数等在 `localPaths` 里列出的字段，用 `fill_library_mcp_server` 的 `local_paths` 改，键为字段名，例如 `command`。
   - 其他字段不能直接改。用新名称新增一个服务，写入 Harness 并由用户确认可用后，再移出旧服务，最后用 `remove_library_mcp_server` 删除它。
   - 资源库里的改动不会自动进入 Harness，还要重新做第 6 步。
5. **处理待补填。** `missingLocalPaths` 里的字段问用户本机路径，用 `fill_library_mcp_server` 的 `local_paths` 填。`missingSecrets` 里的密钥由用户在桌面「MCP」页里补填；只有用户已经把密钥放进启动本 MCP 服务的环境变量时，才用 `secret_envs` 填变量名。
6. **选择目标。** 问清要写入哪些 Harness，用 `preview_mcp_distribution` 查看，`targets` 每项为 `<服务>=<目标>`。再用同样的 `targets` 调用 `distribute_library_mcp`。
   - Qoder 和 Qoder CN 的 IDE 与命令行版是两个目标：`qoder.ide`、`qoder.cli`、`qoderCn.ide`、`qoderCn.cli`。问清用户用的是哪个，或者两个都写。
   - 状态为 `pendingFill` 的项要先补填，`blocked` 的把 `reason` 告诉用户：可能是工具不支持这种服务、同名条目不是本程序写的、本机没设置某个环境变量，或者这个工具只能导入。
   - 有 `warning` 的项会把真实密钥明文写进那个工具的配置文件，默认不勾选。把 `warning` 原样告诉用户，只有用户明确同意这一项，才在 `select` 里填它；不要替用户决定，也不要因为别的项已同意就一起勾选。
   - `notes` 里写着会一起受影响的工具、会新建的文件等，要一并告诉用户。
7. **移出 Harness。** `distribute_library_mcp` 的 `removes` 每项为 `<服务>=<目标>`，并在 `select` 里填 `<服务>@<目标>`。从资源库删除是另一件事，不会改动 Harness。
8. **写坏了怎么办。** 每次改写前都有加密备份。恢复只能由用户用命令行 `library-mcp-backups`、`library-mcp-restore` 并在桌面批准；你没有对应的工具，不要自己改配置文件。

## 确认

写操作第一次调用只返回预览，不执行：

- `pendingApproval`：只能由用户本人在 Skills Manager 桌面的「待批准」里决定。把原因告诉用户并停下；用户说处理好了，再用 `get_change_request` 查看结果。不要重复提交，也不要拆分改动来绕过批准。一个申请批准后，下一步仍要另外申请。
- `needsConfirmation`：把预览的要点告诉用户，等用户明确同意，再用完全相同的参数加上 `confirm_code` 调用一次。确认码只能用一次，过期或内容变化后要重新预览。用户没有回答就不要回传。
- `previewOnly`：还不能执行，按 `blocked` 里的原因处理。
