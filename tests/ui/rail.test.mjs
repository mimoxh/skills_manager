// 左岛收纳按钮：状态与快捷键规则，以及位置、对齐和留白的源码守卫。npm run test:ui
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { railShortcut, railToggle, toggledRail } from "../../src/lib/appearance.ts";

const source = (path) => readFileSync(new URL(path, import.meta.url), "utf8");
const press = (overrides = {}) => ({
  key: "b", ctrlKey: true, metaKey: false, altKey: false, shiftKey: false, isComposing: false, repeat: false, ...overrides,
});

test("收纳按钮的文案、快捷键提示与下一状态按平台切换", () => {
  assert.equal(toggledRail("expanded"), "compact");
  assert.equal(toggledRail("compact"), "expanded");
  assert.deepEqual(railToggle("expanded", false), { expanded: true, label: "收起左侧栏", title: "收起左侧栏 (Ctrl+B)" });
  assert.deepEqual(railToggle("expanded", true), { expanded: true, label: "收起左侧栏", title: "收起左侧栏 (⌘B)" });
  assert.deepEqual(railToggle("compact", false), { expanded: false, label: "展开左侧栏", title: "展开左侧栏 (Ctrl+B)" });
  assert.deepEqual(railToggle("compact", true), { expanded: false, label: "展开左侧栏", title: "展开左侧栏 (⌘B)" });
});

test("Ctrl/⌘+B 切换左岛；输入控件、组合输入、修饰键和长按不切换", () => {
  assert.equal(railShortcut(press(), false), "toggle");
  assert.equal(railShortcut(press({ ctrlKey: false, metaKey: true }), false), "toggle");
  assert.equal(railShortcut(press({ key: "B" }), false), "toggle");
  assert.equal(railShortcut(press(), true), null, "输入控件里的 Ctrl+B 交给浏览器，不拦截");
  assert.equal(railShortcut(press({ isComposing: true }), false), null);
  assert.equal(railShortcut(press({ altKey: true }), false), null);
  assert.equal(railShortcut(press({ shiftKey: true }), false), null);
  assert.equal(railShortcut(press({ ctrlKey: false }), false), null);
  assert.equal(railShortcut(press({ key: "k" }), false), null);
  assert.equal(railShortcut(press({ repeat: true }), false), "stop", "长按只吞掉默认行为，不反复切换");
});

test("收纳按钮在左岛顶部、工作台正上方，顶栏不再渲染", () => {
  const topbar = source("../../src/components/layout/TopBar.tsx");
  const sidebar = source("../../src/components/layout/Sidebar.tsx");
  const app = source("../../src/App.tsx");
  assert.doesNotMatch(topbar, /RailToggle|PanelLeftClose|PanelLeftOpen|aria-expanded/);
  assert.match(sidebar, /<div className="sm-rail">\s*<RailToggle onToggle=\{\(\) => theme\.setRail\(toggledRail\(theme\.rail\)\)\} rail=\{theme\.rail\} \/>\s*<\/div>\s*<nav aria-label="主导航" className="sm-nav">/);
  assert.match(sidebar, /aria-expanded=\{expanded\}/);
  assert.match(app, /<TopBar title=\{<Brand \/>\}>/);
  assert.doesNotMatch(app, /RailToggle/);
  assert.match(app, /railShortcut\(event, editing\)/);
});

test("对齐与留白数值固定，macOS 交通灯与 54px 顶栏同轴", () => {
  const shell = source("../../src/styles/shell.css");
  const glass = source("../../src/styles/glass.css");
  const lib = source("../../src-tauri/src/lib.rs");
  assert.match(shell, /\.sm-side\s*\{[^}]*padding:\s*14px 12px;/);
  assert.match(shell, /\.sm-rail\s*\{[^}]*height:\s*30px;[^}]*padding-left:\s*7px;[^}]*margin-bottom:\s*6px;/);
  assert.match(shell, /\.sm-nav\s*\{[^}]*padding:\s*2px 4px 12px;/);
  assert.match(shell, /\.sm-nav button\s*\{[^}]*padding:\s*0 9px 0 13\.5px;/);
  assert.match(shell, /\.sm-sync\s*\{[^}]*padding:\s*12px 4px 0 10px;/);
  assert.match(glass, /\.sm-app \.sm-bar-mac \{ padding-left: 80px; \}/);
  assert.match(glass, /\.sm-app > \.sm-bar-mac \{ padding-left: 70px; \}/);
  assert.match(lib, /\.title_bar_style\(tauri::TitleBarStyle::Overlay\)\s*\.hidden_title\(true\)\s*\.traffic_light_position\(tauri::LogicalPosition::new\(14\.0, 29\.0\)\)/);
});
