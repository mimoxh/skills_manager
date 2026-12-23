# 搜索面板

用户用键盘打开搜索，跳到页面、Skill、工具或 MCP 服务。

## Sub-features
- open 打开
- jump 按名称跳转

## How to get to it (user POV)
任意页面按 Ctrl/⌘ + K，或点左栏的「搜索」。

## Driving it with Playwright
Preconditions: doctor 通过。

- 运行 `"$V/run.mjs" search`。按 Ctrl + K，确认 open.png 显示面板；输入 Harness 并回车，确认 end.png 已切到 Harness 页。

## Gotchas
预览没有后端，搜不到 Skill 和 MCP。有数据的搜索由 `npm run test:ui:browser` 覆盖。
