# 配色

用户可以更换主题色并恢复默认配色。

## Sub-features
- berry 切换莓果
- neutral 恢复中性

## How to get to it (user POV)
左栏 → 设置 → 外观 → 配色。

## Driving it with Playwright
Preconditions: doctor 通过，初始为中性。

- 运行 `"$V/run.mjs" palette`。设置选择「莓果 · 湖青」，确认 change-after 与 change-reload 主色改变，skills-manager.palette 为 m3-berry。
- 同一次运行再选「中性」，确认 restore-after 与 restore-reload 恢复黑白灰，值为 neutral。

## Gotchas
按「配色」分组内的按钮定位。其余六种配色未覆盖。
