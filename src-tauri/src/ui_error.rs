use std::{fmt::Display, io};

/// 保留已有的字符串错误通道，前缀给界面做本地化，后面的原始信息供诊断。
pub(crate) fn file_error(action: impl Display, error: &io::Error) -> String {
    let code = match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "disk_full",
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => "permission_denied",
        _ => "file_io",
    };
    format!("[desktop:{code}] {action}：{error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn storage_errors_retain_their_cause_across_ipc() {
        for (kind, code) in [
            (io::ErrorKind::StorageFull, "disk_full"),
            (io::ErrorKind::PermissionDenied, "permission_denied"),
            (io::ErrorKind::ReadOnlyFilesystem, "permission_denied"),
            (io::ErrorKind::NotFound, "file_io"),
        ] {
            let message = file_error("save", &io::Error::new(kind, "test detail"));
            assert_eq!(message, format!("[desktop:{code}] save：test detail"));
        }
    }
}
