---
name: skills-manager-update
description: 用 Skills Manager 检查 Skill 的上游更新，批量更新本机安装，并处理固定、取消固定与回退到旧版本。当用户要求检查更新、升级 Skill、固定版本或退回旧版时使用。
version: "1.0.0"
---

# 更新与回退 Skill

更新分两层：先把上游的新内容存进资源库并验证，再更新装在 Harness 里的那一份。每一层都单独预览、单独确认。

## 先检查工具

开始前确认 Skills Manager 的这些 MCP 工具全部可用：

`check_library_upstream`、`apply_library_upstream`、`verify_library_revision`、`get_library_skill_history`、`list_library_installs`、`list_local_edits`、`preview_library_update`、`update_library_installs`、`pin_library_install`、`unpin_library_install`、`rollback_library_install`、`get_change_request`

缺少任何一个，或某次调用返回错误时：停止所有写入，把原因原样告诉用户。不要直接改资源库或 Harness 目录里的文件，也不要换别的办法继续。

## 更新

1. **检查上游。** 用 `check_library_upstream`，只查用户关心的 Skill 时填 `skills`。把新旧版本和文件变化告诉用户；检查失败的来源说明原因，不影响其他来源。
2. **存进资源库。** 用同样的 `skills` 调用 `apply_library_upstream`。结果为 `imported` 表示新版本已入库，但还没有验证，已安装的版本不变。
3. **逐个目标验证。** 对装着它的每个 Harness 各调用一次 `verify_library_revision`，`revision` 填检查结果里的上游修订。结果为 `pending` 时由用户自己验收，不要替用户填写。
4. **推进推荐版本。** 验证通过后再调用一次 `apply_library_upstream`，结果为 `advanced` 表示已改用新版本。这是一次新的变更，要重新预览和确认。
5. **更新安装。** 先用 `preview_library_update` 查看，再调用 `update_library_installs`。
   - 固定的安装会跳过。不要为了更新而替用户取消固定。
   - 本机改过的安装不会更新，也不要覆盖。用 `list_local_edits` 列出来，请用户在桌面处理。
   - 用户只想更新其中几项时，用 `targets` 限定目标，或用 `deselect` 去掉不要的项。

## 固定与回退

- **回退：** 用 `get_library_skill_history` 找到旧版本，用 `list_library_installs` 确认它装在哪里，再调用 `rollback_library_install`，`targets` 只填用户点名的 Harness，用 `version` 或 `revision` 指定版本。回退后会自动固定，告诉用户以后批量更新会跳过它。
- **固定：** `pin_library_install` 固定在当前或指定的版本。
- **取消固定：** `unpin_library_install`，恢复跟随推荐版本。只在用户明确要求时使用。

这三项都只影响所选目标，不改资源库内容。

## 确认

写操作第一次调用只返回预览，不执行：

- `needsConfirmation`：把预览的要点告诉用户，等用户明确同意，再用完全相同的参数加上 `confirm_code` 调用一次。确认码只能用一次，过期或内容变化后要重新预览。用户没有回答就不要回传。
- `pendingApproval`：涉及可执行文件、MCP 启动命令或权限，只能由用户本人在 Skills Manager 桌面的「待批准」里决定。把原因告诉用户并停下；用户说处理好了，再用 `get_change_request` 查看结果。不要重复提交，也不要拆分改动来绕过批准。
- `previewOnly`：还不能执行，按 `blocked` 里的原因处理。没有可更新的安装时也是这个状态。
