//! 仅获取用户在系统文件窗口中选定的应用标识，不打开或加载应用代码。

use objc2_foundation::{NSBundle, NSString};
use std::path::Path;

pub(crate) fn identifier(path: &Path) -> Result<String, String> {
    let ext = path.extension().and_then(|x| x.to_str());
    if !ext.is_some_and(|x| x.eq_ignore_ascii_case("app")) || !path.is_dir() {
        return Err("Choose a macOS .app bundle".into());
    }
    let path = path.to_str().ok_or("Invalid application path")?;
    let bundle = NSBundle::bundleWithPath(&NSString::from_str(path))
        .ok_or("Could not read that macOS app bundle")?;
    let id = bundle
        .bundleIdentifier()
        .ok_or("The selected app has no Bundle ID")?
        .to_string();
    if crate::settings::valid_bundle_id(&id) {
        Ok(id)
    } else {
        Err("The selected app has an invalid Bundle ID".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_identifier_of_unlaunched_nested_test_bundle() {
        let base = std::env::temp_dir().join(format!("mwb-bundle-test-{}", std::process::id()));
        let app = base.join("Nested Directory").join("Sample.app");
        let contents = app.join("Contents");
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(
            contents.join("Info.plist"),
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>test.mouseworkbench.fixture</string>
<key>CFBundlePackageType</key><string>APPL</string></dict></plist>"#,
        )
        .unwrap();
        assert_eq!(identifier(&app).unwrap(), "test.mouseworkbench.fixture");
        assert!(identifier(&contents).is_err());
        std::fs::remove_dir_all(base).unwrap();
    }
}
