---
name: skills-manager-import
description: 用 Skills Manager 把文件夹、ZIP 或 Git 仓库里的 Skill 导入资源库，并逐个处理同名 Skill 的归并。当用户要求导入、收集、合并或整理 Skill 时使用。
version: "1.0.0"
---

# 导入与归并 Skill

扫描来源，让用户挑选，同名的逐个比较并由用户决定怎样归并，再经确认入库。来源文件不会被移动或修改。

## 先检查工具

开始前确认 Skills Manager 的这些 MCP 工具全部可用：

`scan_library_import`、`compare_library_import`、`import_library_skills`、`get_library_skill`、`verify_library_revision`、`get_change_request`、`distribute_library_skill`

缺少任何一个，或某次调用返回错误时：停止所有写入，把原因原样告诉用户。不要直接复制文件到资源库或 Harness 目录，也不要换别的办法继续。

## 步骤

1. **扫描。** `scan_library_import`，参数 `source` 为文件夹、ZIP 或 Git 地址。把发现的 Skill 列给用户，只导入用户选中的项。
2. **比较同名项。** 选中的项里有资源库已有的名称时，用 `compare_library_import` 取得差异，`paths` 填这些项的路径。
3. **逐个询问归并方式。** 每个同名项单独给用户看差异，单独得到答复。不要替用户决定，也不要把一个答复用到其他项上。
   - `history`：已有变体的历史或后续版本。
   - `variant`：同一个 Skill 的新变体，可用 `name` 指定变体名。
   - `separate`：只是同名，作为独立 Skill，用 `name` 给出新名称。
4. **申请导入。** `import_library_skills`，`select` 为选中的路径，`decisions` 为每个同名项的 `path`、`choice` 和可选的 `name`。用户还没决定的同名项不要放进 `select`；结果里的 `pending` 是仍在等用户决定的项。
5. **逐个目标验证。** 用户要使用某个导入的 Skill 时，用 `get_library_skill` 取得修订，对每个目标调用 `verify_library_revision`。结果为 `pending` 时由用户自己验收，不要替用户填写。
6. **安装是另一件事。** 导入不会安装。用户要安装时再调用 `distribute_library_skill`，它有自己的预览和确认，不能沿用导入时的同意或确认码。只能装到已通过验证的目标。

## 确认

写操作第一次调用只返回预览，不执行：

- `needsConfirmation`：把预览的要点告诉用户，等用户明确同意，再用完全相同的参数加上 `confirm_code` 调用一次。确认码只能用一次，过期或内容变化后要重新预览。用户没有回答就不要回传。
- `pendingApproval`：涉及可执行文件、MCP 启动命令或权限，只能由用户本人在 Skills Manager 桌面的「待批准」里决定。把原因告诉用户并停下；用户说处理好了，再用 `get_change_request` 查看结果。不要重复提交，也不要拆分改动来绕过批准。
- `previewOnly`：还不能执行，按 `blocked` 里的原因处理。
