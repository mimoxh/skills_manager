//! 夹具里的 `a/b` 路径字面量统一成本机分隔符，与程序输出的写法一致。
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// macOS/Linux 上结果不变；Windows 上把 `/` 换成 `\`。
/// 路径要按文本比较时必须经过这里，否则「不应出现某路径」一类断言会因写法不同而形同虚设。
pub fn native(path: impl AsRef<Path>) -> PathBuf {
    path.as_ref().components().collect()
}

/// 强制复制安装：Windows 屏蔽符号链接后还会改建目录联接，两者都要屏蔽。
pub const COPY_ONLY: &str = "distribution:link,distribution:junction";

/// 链接安装的登记方式：macOS/Linux 只能是符号链接；Windows 没有符号链接权限时是目录联接。
pub fn is_link_install(method: Option<&str>) -> bool {
    if cfg!(windows) {
        matches!(method, Some("link" | "junction"))
    } else {
        method == Some("link")
    }
}
