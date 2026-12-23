# 主色

用户可以更换主色并恢复默认的靛蓝。

## Sub-features
- pine 切换松绿
- indigo 恢复靛蓝

## How to get to it (user POV)
左栏 → 设置 → 外观 → 主色。

## Driving it with Playwright
Preconditions: doctor 通过，初始为靛蓝。

- 运行 `"$V/run.mjs" palette`。设置选择「松绿」，确认 change-after 与 change-reload 主色改变，skills-manager.palette 为 pine。
- 同一次运行再选「靛蓝」，确认 restore-after 与 restore-reload 恢复，值为 indigo。

## Gotchas
按「主色」单选组内的选项定位。海蓝、石墨和旧版配色的对应关系未覆盖，由 tests/ui 检查。
