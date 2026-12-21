---
name: skills-manager-classify
description: 用 Skills Manager 查看待分类的 Skill 和待审建议、提出分类建议，并把已分类的 Skill 按 Harness 与分类的关联分发。当用户要求整理、归类 Skill，或按分类安装时使用。
version: "1.0.0"
---

# 分类与分发 Skill

你只能提出分类建议，由用户采用或忽略。已分类的 Skill 才能按关联分发，分发另外预览和确认。

## 先检查工具

开始前确认 Skills Manager 的这些 MCP 工具全部可用：

`list_library_skills`、`get_library_skill`、`list_library_categories`、`list_ai_classify_reviews`、`propose_skill_categories`、`list_harness_links`、`preview_link_distribution`、`distribute_library_links`、`get_change_request`

缺少任何一个，或某次调用返回错误时：停止所有写入，把原因原样告诉用户。不要直接改资源库文件，不要用命令行替用户设置分类或采用建议，也不要换别的办法继续。

## 提出分类建议

1. **看现状。** 用 `list_library_skills` 并设 `uncategorized` 为 true，列出待分类的 Skill；用 `list_library_categories` 看已有分类；用 `list_ai_classify_reviews` 看已在待审的建议。
2. **判断分类。** 用 `get_library_skill` 看 Skill 的说明。优先从已有分类里选，可以多选。
3. **提交建议。** 对每个 Skill 调用一次 `propose_skill_categories`，在 `reason` 里用一句话说明理由。
   - 已有分类都不合适时可以提议新名称。它只是建议，用户采用后才会建立。
   - 该 Skill 已有待审建议时，新的提交会替换旧的。先把旧建议告诉用户，用户同意再提交。
   - 提示已锁定或已有分类时就跳过，不要设法绕过。要改动由用户在桌面处理。
4. **交给用户。** 告诉用户提了哪些建议，请用户在桌面 Skills 页的「AI 待审」里采用或忽略。用户采用前，分类没有任何变化。

## 按分类分发

1. **看关联。** 用 `list_harness_links` 查看每个 Harness 关联了哪些分类。关联由用户在桌面设置，你不能修改。
2. **预览。** 用 `preview_link_distribution`，`targets` 填用户要的 Harness。待分类的 Skill 不会出现。告诉用户哪些会安装、更新，哪些只是建议卸载，哪些因为没有验证等原因不能执行。
3. **执行。** 用同样的 `targets` 调用 `distribute_library_links`。建议卸载的项默认不勾选，用户点名要卸载时才放进 `select`。

## 确认

`propose_skill_categories` 只登记建议，不需要确认码。`distribute_library_links` 第一次调用只返回预览，不执行：

- `needsConfirmation`：把预览的要点告诉用户，等用户明确同意，再用完全相同的参数加上 `confirm_code` 调用一次。确认码只能用一次，过期或内容变化后要重新预览。用户没有回答就不要回传。
- `pendingApproval`：涉及可执行文件或权限，只能由用户本人在 Skills Manager 桌面的「待批准」里决定。把原因告诉用户并停下；用户说处理好了，再用 `get_change_request` 查看结果。不要重复提交，也不要拆分改动来绕过批准。
- `previewOnly`：还不能执行，按 `blocked` 里的原因处理。
