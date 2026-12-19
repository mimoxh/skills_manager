# 侧边栏

用户可以收起导航腾出空间，再展开查看文字。

## Sub-features
- collapse 收纳
- expand 展开

## How to get to it (user POV)
左侧导航顶部的折叠按钮，收起后原位置提供展开按钮。

## Driving it with Playwright
Preconditions: doctor 通过，左栏已展开。

- 运行 `"$V/run.mjs" sidebar`。点「收纳侧边栏」，确认 collapsed.png 导航变窄且按钮提示变为「展开侧边栏」。
- 同一次运行点「展开侧边栏」，确认 end.png 恢复 doctor.png 的文字和宽度，提示恢复「收纳侧边栏」。

## Gotchas
按钮按 title 定位。人工比较截图宽度，脚本只断言切换提示。无持久化要求。
