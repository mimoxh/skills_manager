# 明暗模式

用户可以从两个入口切换明暗并在刷新后保留选择。

## Sub-features
- dark 选择深色
- light 恢复浅色

## How to get to it (user POV)
标题栏 → 切换主题，或左栏 → 设置 → 外观。

## Driving it with Playwright
Preconditions: doctor 通过，系统偏好为浅色。

- 运行 `"$V/run.mjs" mode`。标题栏点「切换主题」→「深色」，menu-after 和 menu-reload 均应显示深色，skills-manager.theme 为 dark。
- 同一次运行在设置点「浅色」，settings-after 和 settings-reload 应恢复浅色，存储值为 light。

## Gotchas
浅色与跟随系统可能看起来一样。核对显式存储值，系统偏好动态变化未覆盖。
