//! fnOS 的回调环境只在当前操作内有效。按子进程职责过滤，避免修改并发线程的环境。
use std::{env, path::Path, process::Command};

// service 和 serve 会重新加载 Config，仍需平台提供的安装布局和端口。
const SERVICE_ENV: &[&[u8]] = &[
    b"TRIM_APPDEST",
    b"TRIM_PKGVAR",
    b"TRIM_PKGHOME",
    b"TRIM_PKGETC",
    b"TRIM_DATA_SHARE_PATHS",
    b"TRIM_DATA_ACCESSIBLE_PATHS",
    // 仅管理服务通过本机开放接口查询应用授权。受管内核仍清除所有平台变量。
    b"TRIM_API_TOKEN",
    b"TRIM_SERVICE_PORT",
];

pub(crate) fn service(executable: &Path) -> Command {
    command(executable, SERVICE_ENV)
}

pub(crate) fn runtime(executable: &Path) -> Command {
    let mut cmd = command(executable, &[]);
    cmd.env_remove("VIRTUAL_ENV")
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH");
    cmd
}

fn command(executable: &Path, keep: &[&[u8]]) -> Command {
    let mut cmd = Command::new(executable);
    for (key, _) in env::vars_os() {
        let name = key.as_encoded_bytes();
        if name.starts_with(b"wizard_") || (name.starts_with(b"TRIM_") && !keep.contains(&name)) {
            cmd.env_remove(key);
        }
    }
    cmd
}
