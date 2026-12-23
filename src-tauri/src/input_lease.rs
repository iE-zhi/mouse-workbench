//! 限制同一用户的多个工作台实例，避免同时接管系统输入。

use std::{
    fs::{self, File, OpenOptions},
    path::Path,
};

/// 锁随打开的描述符释放。保留路径本身，以免出现两个不同 inode 上的锁。
pub(crate) fn acquire(path: &Path) -> Result<File, String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create input lock directory: {e}"))?;
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("Could not open input lock: {e}"))?;
    file.try_lock().map_err(|e| match e {
        std::fs::TryLockError::WouldBlock => {
            "Another Mouse Workbench instance is using the input engine".to_owned()
        }
        std::fs::TryLockError::Error(e) => format!("Could not lock the input engine: {e}"),
    })?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn another_handle_is_blocked_until_the_owner_exits() {
        let folder =
            std::env::temp_dir().join(format!("mouse-workbench-test-lease-{}", std::process::id()));
        let path = folder.join("input.lock");
        let first = acquire(&path).unwrap();
        assert!(acquire(&path)
            .unwrap_err()
            .contains("Another Mouse Workbench"));
        drop(first);
        assert!(acquire(&path).is_ok());
        fs::remove_file(path).unwrap();
        fs::remove_dir(folder).unwrap();
    }
}
