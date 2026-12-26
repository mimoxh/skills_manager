//! 只在测试里记账：哪些目录被完整哈希、被扫描敏感内容、被遍历过。正式构建里没有这个模块。
//! 按线程记，并行的用例互不影响。

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Work {
    /// 读了目录里的全部文件来算指纹。
    Hash,
    /// 读了目录里的全部文件来找敏感内容。
    Scan,
    /// 只列了目录里的条目。
    Walk,
}

thread_local! {
    static LOG: RefCell<Vec<(Work, PathBuf)>> = const { RefCell::new(Vec::new()) };
}

pub(crate) fn note(work: Work, dir: &Path) {
    let real = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    LOG.with(|log| log.borrow_mut().push((work, real)));
}

/// 运行一段代码，返回它的结果和这期间读过的目录。
pub(crate) fn watch<T>(run: impl FnOnce() -> T) -> (T, Vec<(Work, PathBuf)>) {
    LOG.with(|log| log.borrow_mut().clear());
    let value = run();
    (value, LOG.with(|log| log.borrow().clone()))
}
