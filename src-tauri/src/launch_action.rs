//! 手势打开经配置的可信目标。不会把 JSON、路径或快捷指令名称交给 shell。

use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

pub(crate) const SLOTS: usize = 8;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(crate) enum Target {
    Website(String),
    LocalItem(String),
    Shortcut(String),
}

impl Target {
    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::Website(value) => {
                let Some(url) = tauri::Url::parse(value).ok() else {
                    return false;
                };
                value.len() <= 2048
                    && !value.chars().any(char::is_control)
                    && matches!(url.scheme(), "https" | "http")
                    && url.host_str().is_some()
                    && url.username().is_empty()
                    && url.password().is_none()
            }
            Self::LocalItem(value) => valid_local(value),
            Self::Shortcut(value) => {
                !value.is_empty()
                    && value.len() <= 160
                    && value.trim() == value
                    && !value.starts_with('-')
                    && !value.chars().any(char::is_control)
            }
        }
    }
}

fn valid_local(value: &str) -> bool {
    let path = Path::new(value);
    value.len() <= 1000
        && !value.chars().any(char::is_control)
        && path.is_absolute()
        && path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "app"
                        | "pdf"
                        | "txt"
                        | "md"
                        | "png"
                        | "jpg"
                        | "jpeg"
                        | "heic"
                        | "mp4"
                        | "mov"
                        | "mp3"
                        | "wav"
                        | "csv"
                        | "rtf"
                        | "docx"
                        | "xlsx"
                        | "pptx"
                )
            })
}

static RUNNING: AtomicBool = AtomicBool::new(false);

/// 无 shell 进程，阻塞等待运行在独立线程；手势重复不会并发堆积外部动作。
pub(crate) fn execute(target: Target) {
    if !target.valid() || RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawn = thread::Builder::new()
        .name("gesture-open".into())
        .spawn(move || {
            let mut cmd = match target {
                Target::Website(url) => {
                    let mut cmd = Command::new("/usr/bin/open");
                    cmd.args(["--", &url]);
                    cmd
                }
                Target::LocalItem(path) => {
                    // 在使用时校验符号链接解析后的实际目标，而非只看显示文件名。
                    let Ok(real) = Path::new(&path).canonicalize() else {
                        RUNNING.store(false, Ordering::Release);
                        return;
                    };
                    if !real.to_str().is_some_and(valid_local) {
                        RUNNING.store(false, Ordering::Release);
                        return;
                    }
                    let mut cmd = Command::new("/usr/bin/open");
                    cmd.arg("--").arg(real);
                    cmd
                }
                Target::Shortcut(name) => {
                    let mut cmd = Command::new("/usr/bin/shortcuts");
                    cmd.arg("run").arg(name);
                    cmd
                }
            };
            let _ = cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            RUNNING.store(false, Ordering::Release);
        });
    if spawn.is_err() {
        RUNNING.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn targets_require_explicit_bounded_types() {
        assert!(Target::Website("https://example.com/path?a=b".into()).valid());
        assert!(!Target::Website("https://login@example.com/".into()).valid());
        assert!(!Target::Website("file:///tmp/test.app".into()).valid());
        assert!(!Target::Website("shortcuts://run-shortcut?name=test".into()).valid());
        assert!(Target::LocalItem("/Applications/App.app".into()).valid());
        assert!(!Target::LocalItem("/tmp/script.command".into()).valid());
        assert!(!Target::LocalItem("notes.pdf".into()).valid());
        assert!(Target::Shortcut("我的快捷指令".into()).valid());
        assert!(!Target::Shortcut("--help".into()).valid());
    }
}
