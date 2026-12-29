## Skills Manager v0.7.1

本次小版本更新聚焦桌面顶栏、左侧栏切换交互与 macOS 原生窗控体验，并修复若干视觉细节与构建/测试问题。

### 左侧栏与顶栏体验
- 移除左栏底部单独一行的收纳按钮，将其移至顶部标题栏，在展开（`222px`）与紧凑（`70px`）态之间保持固定位置，不再随侧栏宽度跳动。
- 新增全局快捷键 `Ctrl+B`（Windows / Linux）与 `⌘B`（macOS），可随时切换左侧栏展开与紧凑态。

### macOS 原生标题栏与窗控
- 仅在 Windows / Linux 显示自定义 `— □ ×` 窗口控制按钮；macOS 启用原生 `TitleBarStyle::Overlay` 红黄绿交通灯并隐藏自绘窗控。
- macOS 主窗口交通灯右侧仅保留侧栏收纳按钮，去掉顶栏品牌文字，对齐 Finder / Orca 等原生应用体验。

### 细节与构建修复
- 补足左栏底部「设置」胶囊底边与同步分割线之间的垂直留白（由 `2px` 调整为与下方同步区对称的 `12px / 12px`），展开态与紧凑态均保持视觉平衡。
- 补齐 macOS 正式 `src-tauri/icons/icon.icns`（包含 `16–1024px` 共 10 档清晰度），修复 macOS 上 `npm run native:build` 图标报错。
- 稳定 `reduced-transparency` 浏览器验证测试的偏好生效等待时序，消除偶发竞态。

### 安装包与下载说明
- **macOS**：当前安装包使用 `ad-hoc` 签名、尚未经过 Apple 公证；首次打开若系统提示无法验证开发者，请在「系统设置 → 隐私与安全性」中选择仍要打开。
- **Windows 便携版**：下载 `SkillsManager-v0.7.1-windows-portable.zip`，解压到可写目录，退出旧版后启动 `Skills Manager.exe`。
