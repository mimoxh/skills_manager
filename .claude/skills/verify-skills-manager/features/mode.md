# 明暗模式

用户在设置里切换明暗，刷新后保留选择。默认跟随系统。

## Sub-features
- dark 选择深色
- light 恢复浅色

## How to get to it (user POV)
左栏 → 设置 → 外观 → 明暗。

## Driving it with Playwright
Preconditions: doctor 通过，系统偏好为浅色。

- 运行 `"$V/run.mjs" mode`。设置点「深色」，change-after 和 change-reload 均应显示深色，skills-manager.theme 为 dark。
- 同一次运行再点「浅色」，restore-after 和 restore-reload 应恢复浅色，存储值为 light。

## Gotchas
浅色与跟随系统可能看起来一样。核对显式存储值，系统偏好动态变化未覆盖。
