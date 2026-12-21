---
name: skills-manager-variant
description: 用 Skills Manager 为资源库里的 Skill 创建或修改变体（例如某个 Harness 专用的改写版）。当用户要求改写、定制、适配已有 Skill，或把改好的内容存回资源库时使用。
version: "1.0.0"
---

# 创建 Skill 变体

从资源库的一个修订复制出隔离草稿，在草稿里改写、验证，经用户确认后入库。原版不会被改动。

## 先检查工具

开始前确认 Skills Manager 的这些 MCP 工具全部可用：

`list_library_skills`、`get_library_skill`、`create_draft`、`get_draft`、`read_draft_file`、`write_draft_file`、`delete_draft_file`、`verify_draft`、`promote_draft`、`get_change_request`、`distribute_library_skill`

缺少任何一个，或某次调用返回错误时：停止所有写入，把原因原样告诉用户。不要直接改资源库或 Harness 目录里的文件，也不要换别的办法继续。

## 步骤

1. **选原版。** 用 `list_library_skills` 找到 Skill，用 `get_library_skill` 查看它的变体、版本和修订，和用户确认以哪个修订为底稿。
2. **建草稿。** `create_draft`，参数 `revision` 为完整的修订指纹。之后只改这个草稿。
3. **改写。** 用 `read_draft_file` 读，用 `write_draft_file`、`delete_draft_file` 改。改变了内容就同时提高 `SKILL.md` 里的 `version`。不要改 `name`。
4. **自查。** `get_draft` 查看文件清单和不能入库的原因，向用户概括改了什么。新增或修改脚本、可执行文件、权限声明时要单独说明。
5. **逐个目标验证。** 对每个要用的 Harness 各调用一次 `verify_draft`。
   - 返回 `passed` 才算通过。
   - 返回 `pending` 表示要人工验收：把步骤交给用户，由用户自己在桌面或命令行记录结论。不要替用户填写。
   - 验证之后又改了草稿，之前的结论就作废，要重新验证。
6. **申请入库。** `promote_draft`。专用变体用 `variant` 给出变体名、用 `targets` 给出适用的 Harness；改进通用版用 `variant: "general"`，不带 `targets`。按下面「确认」一节处理返回结果。
7. **安装是另一件事。** 入库不会安装。用户要安装时再调用 `distribute_library_skill`，它有自己的预览和确认，不能沿用入库时的同意或确认码。只能装到已通过验证的目标。

## 确认

写操作第一次调用只返回预览，不执行：

- `needsConfirmation`：把预览的要点告诉用户，等用户明确同意，再用完全相同的参数加上 `confirm_code` 调用一次。确认码只能用一次，过期或内容变化后要重新预览。用户没有回答就不要回传。
- `pendingApproval`：涉及可执行文件、MCP 启动命令或权限，只能由用户本人在 Skills Manager 桌面的「待批准」里决定。把原因告诉用户并停下；用户说处理好了，再用 `get_change_request` 查看结果。不要重复提交，也不要拆分改动来绕过批准。
- `previewOnly`：还不能执行，按 `blocked` 里的原因处理。
