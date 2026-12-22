# #35 Mac 验收脚本

- `mac-acceptance.sh`：在全新目录里核对哈希、取源码、构建、跑全量 Rust 测试和跨机合成数据比较。
- `cross-fixture.mjs`、`cross-expected.json`：合成数据脚本和 Windows 11 上算出的期望修订指纹。
- `verification.md`：本轮修复与验证记录，含尚待 Mac 复验的项目。

## 打包

脚本要和源码 bundle、`SHA256SUMS` 放在同一目录。仓库里不存这两样。
重新打包时改 `mac-acceptance.sh` 里的 `HEAD_SHA`、`BUNDLE` 和取用的分支名（现在仍是上一轮的 `d95a6a5`、`mimox/p35-e2e`），再重算 `SHA256SUMS`。

## 运行

需要 Xcode 命令行工具、Rust stable、Node、git。首次构建会联网下载 Cargo 依赖。

    bash mac-acceptance.sh <已有的 skills_manager 仓库> <不存在的新工作目录>

脚本不改已有仓库，不推送。测试环境用 `env -i` 清空，HOME 指向工作目录，PATH 里不放 codex 和 claude，
所以涉及真实 Harness 的用例只会注明未验证，不能算作真实 Harness 已通过。不要用 root 运行，否则权限用例无效。

只重跑合成数据比较：

    node cross-fixture.mjs <skill-sync-manager 程序> <不存在的新目录> cross-expected.json

新目录里 `iso/` 是隔离根，`host-home/` 充当用户目录，两者并列。

工作目录里的资源库修订是只读的，删除前先恢复目录写权限（`find` 不跟随链接）：

    find <工作目录> -type d -exec chmod u+w {} + && rm -rf <工作目录>
