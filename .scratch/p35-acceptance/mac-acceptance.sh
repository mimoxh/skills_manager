#!/bin/bash
# #35 Mac 验收：从 bundle 取源码，在全新目录里构建并测试。
# 用法：bash mac-acceptance.sh <本机已有的 skills_manager 仓库> <不存在的新工作目录>
# 不改已有仓库、不推送、不做 NAS 同步、不调用真实模型；PATH 里不放 codex/claude，涉及它们的用例会注明未验证。
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
BASE=af2ccdb590fded89d8318b535ff2a55511815e7f
HEAD_SHA=d95a6a5e5f746ceef41b45a277771a3a047ea00d
BUNDLE="$HERE/skills-manager-p35-d95a6a5.bundle"
[ $# -eq 2 ] || { echo "用法：bash mac-acceptance.sh <已有仓库> <新工作目录>"; exit 2; }
REPO=$(cd "$1" && pwd)
[ ! -e "$2" ] || { echo "工作目录已存在，请换一个新的：$2"; exit 2; }
mkdir -p "$2"; WORK=$(cd "$2" && pwd -P)

(cd "$HERE" && shasum -a 256 -c SHA256SUMS)
git -C "$REPO" cat-file -e "$BASE^{commit}" || { echo "已有仓库缺少基线 ${BASE}（origin/main），先取到它再运行"; exit 3; }

git init -q "$WORK/src"
git -C "$WORK/src" fetch -q --no-tags "$REPO" '+refs/*:refs/from-local/*'
git -C "$WORK/src" bundle verify "$BUNDLE"
git -C "$WORK/src" fetch -q "$BUNDLE" refs/heads/mimox/p35-e2e:refs/heads/p35-acceptance
git -C "$WORK/src" checkout -q --detach refs/heads/p35-acceptance
[ "$(git -C "$WORK/src" rev-parse HEAD)" = "$HEAD_SHA" ] || { echo "HEAD 不是 $HEAD_SHA"; exit 4; }
git -C "$WORK/src" fsck --connectivity-only "$HEAD_SHA"
[ -z "$(git -C "$WORK/src" status --porcelain)" ] || { echo "检出后工作区不干净"; exit 4; }
echo "源码已核对：$HEAD_SHA"

mkdir -p "$WORK/bin" "$WORK/home" "$WORK/tmp" "$WORK/logs"
for tool in cargo rustc rustdoc node; do ln -s "$(command -v $tool)" "$WORK/bin/$tool"; done
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
run() { # 干净环境：不带任何令牌、密钥或真实用户目录
  env -i HOME="$WORK/home" TMPDIR="$WORK/tmp" LANG=en_US.UTF-8 PATH="$WORK/bin:/usr/bin:/bin:/usr/sbin:/sbin" \
    CARGO_HOME="$CARGO_HOME" RUSTUP_HOME="$RUSTUP_HOME" CARGO_TARGET_DIR="$WORK/target" CARGO_TERM_COLOR=never "$@"
}
M="$WORK/src/src-tauri/Cargo.toml"
run cargo test --locked --manifest-path "$M" --no-run 2>&1 | tee "$WORK/logs/build.log"
code=0
run cargo test --locked --no-fail-fast --manifest-path "$M" >"$WORK/logs/test.log" 2>&1 || code=$?
grep -E '^test result|^test .*FAILED|Running ' "$WORK/logs/test.log" || true
echo "全量测试退出码：${code}（完整输出 ${WORK}/logs/test.log）"

# 测试夹具删不掉带只读修订的临时目录。只清本脚本新建的临时目录；find 不跟随链接。
find "$WORK/tmp" -type d -exec chmod u+w {} +
rm -rf "$WORK/tmp" && mkdir "$WORK/tmp"

cross=0
run node "$HERE/cross-fixture.mjs" "$WORK/target/debug/skill-sync-manager" "$WORK/cross" "$HERE/cross-expected.json" || cross=$?
echo "跨机合成数据退出码：$cross"
[ -z "$(git -C "$WORK/src" status --porcelain)" ] || echo "注意：测试后工作区有改动"
[ "$code" -eq 0 ] && [ "$cross" -eq 0 ]
