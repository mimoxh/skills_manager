//! 本机真实 Harness 程序的位置；没有就让用例注明未验证。
#![allow(dead_code)]

use std::path::PathBuf;

pub fn find_on_path(name: &str) -> Option<PathBuf> {
    // npm 在 Windows 上会放一个同名、无扩展名的 sh 脚本，不能选它。
    let names = if cfg!(windows) {
        [".com", ".exe", ".bat", ".cmd"]
            .map(|extension| format!("{name}{extension}"))
            .to_vec()
    } else {
        vec![name.to_string()]
    };
    std::env::split_paths(&std::env::var_os("PATH")?)
        .flat_map(|dir| {
            names
                .iter()
                .map(move |name| dir.join(name))
                .collect::<Vec<_>>()
        })
        .find(|path| path.is_file())
}

pub fn on_path(name: &str) -> bool {
    find_on_path(name).is_some()
}
