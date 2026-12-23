//! 在显式启动参数下读入一次性配置，不覆盖默认配置或执行外部目标。

use std::{ffi::OsString, path::PathBuf};

/// 只认独立的参数；其余 macOS 启动参数保持兼容。
pub(crate) fn requested(
    args: impl IntoIterator<Item = OsString>,
) -> Result<Option<PathBuf>, String> {
    let mut iter = args.into_iter();
    let mut path = None;
    while let Some(arg) = iter.next() {
        if arg == "--config" {
            if path.is_some() {
                return Err("--config accepts exactly one file".into());
            }
            path = Some(PathBuf::from(
                iter.next()
                    .filter(|v| !v.is_empty() && v != "--config")
                    .ok_or("--config requires a JSON file")?,
            ));
        }
    }
    Ok(path)
}

/// 只验证显式自检参数与临时文件；不读取日常配置，也不返回配置内容。
pub(crate) fn inspect(args: &[OsString]) -> Result<bool, String> {
    match args {
        [] => Ok(false),
        [flag, _] if flag == "--config" => {
            let file = requested(args.iter().cloned())?.ok_or("--config requires a JSON file")?;
            crate::settings::Preferences::load_external(&file)?;
            Ok(true)
        }
        _ => Err("Usage: mouse-workbench --self-check [--config path.json]".into()),
    }
}

/// 离线预览只加载显式 JSON，且与界面共用同一套生效规则。
pub(crate) fn wheel_preview(args: &[OsString]) -> Result<crate::wheel::Preview, String> {
    let [file, bundle, x, y, mods] = args else {
        return Err("Usage: mouse-workbench --wheel-preview FILE BUNDLE_OR_DASH X Y MODS".into());
    };
    let bundle = bundle.to_str().ok_or("Invalid bundle identifier")?;
    let x = x
        .to_str()
        .and_then(|v| v.parse::<i32>().ok())
        .ok_or("Invalid X axis")?;
    let y = y
        .to_str()
        .and_then(|v| v.parse::<i32>().ok())
        .ok_or("Invalid Y axis")?;
    let mods = mods
        .to_str()
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or("Invalid modifier mask")?;
    let preferences = crate::settings::Preferences::load_external(std::path::Path::new(file))?;
    crate::wheel::preview_profile(
        &preferences,
        if bundle == "-" { "" } else { bundle },
        x,
        y,
        mods,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 自检仅接受无参数或单个显式配置，非法参数不能落入正常启动。
    #[test]
    fn self_check_rejects_invalid_arguments_without_loading_defaults() {
        let from = |args: &[&str]| inspect(&args.iter().map(OsString::from).collect::<Vec<_>>());
        assert!(!from(&[]).unwrap());
        assert!(from(&["--config"]).is_err());
        assert!(from(&["--config", "/dev/null"]).is_err());
        assert!(from(&["--unexpected"]).is_err());
    }

    #[test]
    fn explicit_startup_config_is_single_and_missing_file_is_an_error() {
        let from = |args: &[&str]| requested(args.iter().map(OsString::from));
        assert_eq!(from(&["-psn_something"]).unwrap(), None);
        assert_eq!(
            from(&["--config", "a profile.json"]).unwrap(),
            Some(PathBuf::from("a profile.json"))
        );
        assert!(from(&["--config"]).is_err());
        assert!(from(&["--config", "one", "--config", "two"]).is_err());
        assert!(
            crate::settings::Preferences::load_external(std::path::Path::new("/dev/null")).is_err()
        );
    }
}
