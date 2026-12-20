# 配色

用户可以更换主题色并恢复默认配色。

## Sub-features
- berry 切换莓果
- cobalt 恢复钴蓝

## How to get to it (user POV)
标题栏 → 切换主题，或左栏 → 设置 → 外观。

## Driving it with Playwright
Preconditions: doctor 通过，初始为钴蓝。

- 运行 `"$V/run.mjs" palette`。标题栏菜单选择「莓果 · 湖青」，确认 menu-after 与 menu-reload 主色改变，skills-manager.palette 为 m3-berry。
- 同一次运行在设置选择「钴蓝 · 杏橙」，确认 settings-after 与 settings-reload 恢复蓝色，值为 m3-cobalt。

## Gotchas
标题栏也显示当前主题名。菜单限定 menuitemradio，设置限定主题卡片。其余五种配色未覆盖。
