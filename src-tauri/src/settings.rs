//! 输入规则与本地设置文件。配置按 Bundle ID 完整覆盖，不读其他应用的设置。

use crate::bindings::{self, KeyBinding, MouseBinding};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

/// 配置 JSON 的读写上限，单位为字节，允许恰好 1 MiB。
const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// 从已打开的配置文件读取至多上限加一个字节，随后解析并校验配置。
fn decode_settings(reader: impl Read) -> Result<Preferences, String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_SETTINGS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_SETTINGS_BYTES {
        return Err("Settings files must be at most 1 MiB".into());
    }
    let prefs: Preferences = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    prefs.validate()?;
    Ok(prefs)
}

/// 检查配置更新权限与形状；有损坏文件时，只有已确认的本地重置可覆盖。
pub(crate) fn validate_change(
    next: &Preferences,
    load_error: Option<&str>,
    persistent: bool,
    reset_confirmed: bool,
) -> Result<(), String> {
    if let Some(error) = load_error {
        if !persistent || !reset_confirmed {
            return Err(format!("Existing settings were not loaded: {error}"));
        }
    }
    next.validate()
}

/// 与事件引擎精确匹配所使用的标准 Bundle ID。
pub(crate) fn valid_bundle_id(id: &str) -> bool {
    id.len() <= 180
        && id.contains('.')
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
}

/// 应用允许编辑的行为。默认不改动系统输入。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Rules {
    pub(crate) smooth: bool,
    pub(crate) duration: u16,
    pub(crate) speed: f64,
    pub(crate) acceleration: f64,
    pub(crate) invert_vertical: bool,
    pub(crate) invert_horizontal: bool,
    pub(crate) shift_horizontal: bool,
    pub(crate) horizontal_gain: f64,
    pub(crate) side_navigation: bool,
    pub(crate) f18_to_escape: bool,
    pub(crate) mouse_bindings: Vec<MouseBinding>,
    pub(crate) key_bindings: Vec<KeyBinding>,
    pub(crate) hold_ms: u16,
    pub(crate) repeat_ms: u16,
    pub(crate) pan_gain: f64,
    pub(crate) pan_invert: bool,
    pub(crate) ctrl_zoom: bool,
    pub(crate) wheel_pixels: bool,
    pub(crate) hardware_hires: Option<bool>,
    pub(crate) scroll_raise: bool,
    pub(crate) bypass_scroll: bool,
    pub(crate) inherit_scroll: bool,
    pub(crate) inherit_buttons: bool,
    pub(crate) inherit_keys: bool,
    pub(crate) bypass_buttons: bool,
    pub(crate) left_clickthrough: Option<bool>,
    pub(crate) right_clickthrough: Option<bool>,
    pub(crate) bypass_keys: bool,
    pub(crate) wheel_routes: Vec<crate::wheel::ModifierRoute>,
    /// 仅在纯水平离散滚动中匹配的修饰键规则。
    pub(crate) horizontal_routes: Vec<crate::wheel::ModifierRoute>,
    /// 与普通滚轮分开的专用拇指轮设置。
    pub(crate) thumb: crate::thumb_rules::ThumbRules,
    pub(crate) fast_command: bool,
    pub(crate) fast_gain: f64,
    pub(crate) brake_point: u16,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            smooth: false,
            duration: 110,
            speed: 1.0,
            acceleration: 0.0,
            invert_vertical: false,
            invert_horizontal: false,
            shift_horizontal: false,
            horizontal_gain: 1.0,
            side_navigation: false,
            f18_to_escape: false,
            mouse_bindings: Vec::new(),
            key_bindings: Vec::new(),
            hold_ms: 320,
            repeat_ms: 85,
            pan_gain: 1.0,
            pan_invert: false,
            ctrl_zoom: false,
            wheel_pixels: false,
            hardware_hires: None,
            scroll_raise: false,
            bypass_scroll: false,
            inherit_scroll: false,
            inherit_buttons: false,
            inherit_keys: false,
            bypass_buttons: false,
            left_clickthrough: None,
            right_clickthrough: None,
            bypass_keys: false,
            wheel_routes: Vec::new(),
            horizontal_routes: Vec::new(),
            thumb: crate::thumb_rules::ThumbRules::default(),
            fast_command: false,
            fast_gain: 2.0,
            brake_point: 15,
        }
    }
}

impl Rules {
    /// 检查所有滑块的范围和有限性。
    pub(crate) fn valid(&self) -> bool {
        (25..=350).contains(&self.duration)
            && (100..=1500).contains(&self.hold_ms)
            && (35..=600).contains(&self.repeat_ms)
            && (0.25..=4.0).contains(&self.pan_gain)
            && (1.0..=8.0).contains(&self.fast_gain)
            && (0..=80).contains(&self.brake_point)
            && crate::wheel::routes_valid(&self.wheel_routes, false)
            && crate::wheel::routes_valid(&self.horizontal_routes, true)
            && self.thumb.valid()
            && bindings::valid(&self.mouse_bindings, &self.key_bindings)
            && (0.25..=4.0).contains(&self.speed)
            && (0.0..=3.0).contains(&self.acceleration)
            && (0.25..=4.0).contains(&self.horizontal_gain)
    }
}

/// 界面语言与跟随系统／浅色／深色选项。
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Preferences {
    pub(crate) theme: String,
    pub(crate) locale: String,
    pub(crate) hide_dock_icon: bool,
    pub(crate) show_caps_popup: bool,
    pub(crate) global: Rules,
    pub(crate) profiles: BTreeMap<String, Rules>,
    pub(crate) launchers: [Option<crate::launch_action::Target>; crate::launch_action::SLOTS],
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            theme: "system".to_owned(),
            locale: "zh".to_owned(),
            hide_dock_icon: false,
            show_caps_popup: false,
            global: Rules::default(),
            profiles: BTreeMap::new(),
            launchers: std::array::from_fn(|_| None),
        }
    }
}

/// 应用级的有效规则不克隆列表，输入回调可借用对应的全局或应用快照。
pub(crate) struct ActiveRules<'a> {
    pub(crate) wheel: &'a Rules,
    pub(crate) buttons: &'a Rules,
    pub(crate) keys: &'a Rules,
    pub(crate) bypass_scroll: bool,
    pub(crate) bypass_buttons: bool,
    pub(crate) bypass_keys: bool,
    pub(crate) primary_clickthrough: [bool; 2],
}

impl ActiveRules<'_> {
    /// 例外开关只改变已映射的组合，不会禁用未修饰的左键或右键。
    pub(crate) fn keep_click(
        &self,
        button: u8,
        mods: u64,
        partner: Option<u8>,
        action_pass: bool,
    ) -> bool {
        if button >= 2 || (mods == 0 && partner.is_none()) {
            action_pass
        } else {
            self.primary_clickthrough[usize::from(button)] && action_pass
        }
    }
}

impl Preferences {
    /// 按精确 Bundle ID 匹配；未匹配时返回全局配置。
    pub(crate) fn rules(&self, bundle: &str) -> &Rules {
        self.profiles.get(bundle).unwrap_or(&self.global)
    }

    /// 透传开关是应用本地策略；继承项随全局规则的下一次更新即时变化。
    pub(crate) fn active(&self, bundle: &str) -> ActiveRules<'_> {
        let local = self.rules(bundle);
        let select = |inherit: bool| if inherit { &self.global } else { local };
        let wheel = select(local.inherit_scroll);
        let buttons = select(local.inherit_buttons);
        let keys = select(local.inherit_keys);
        ActiveRules {
            wheel,
            buttons,
            keys,
            bypass_scroll: local.bypass_scroll || wheel.bypass_scroll,
            bypass_buttons: local.bypass_buttons || buttons.bypass_buttons,
            bypass_keys: local.bypass_keys || keys.bypass_keys,
            primary_clickthrough: [
                local
                    .left_clickthrough
                    .or(self.global.left_clickthrough)
                    .unwrap_or(true),
                local
                    .right_clickthrough
                    .or(self.global.right_clickthrough)
                    .unwrap_or(true),
            ],
        }
    }

    /// 文件导入与导出都移除会打开网站或运行本机快捷指令的绑定。
    pub(crate) fn clear_external_actions(&mut self) {
        self.launchers.fill(None);
        for rules in std::iter::once(&mut self.global).chain(self.profiles.values_mut()) {
            rules
                .mouse_bindings
                .retain(|binding| !matches!(binding.action, bindings::Action::OpenTarget { .. }));
        }
    }

    /// 检查结构及输入范围。
    pub(crate) fn validate(&self) -> Result<(), String> {
        if !matches!(self.theme.as_str(), "system" | "light" | "dark")
            || !matches!(self.locale.as_str(), "zh" | "en")
            || !self.global.valid()
            || !self
                .launchers
                .iter()
                .flatten()
                .all(crate::launch_action::Target::valid)
        {
            return Err("Invalid theme, language or scroll parameters".to_owned());
        }
        if self.profiles.len() > 64
            || self
                .profiles
                .iter()
                .any(|(id, rules)| !valid_bundle_id(id) || !rules.valid())
        {
            return Err("Invalid application profiles (maximum: 64)".to_owned());
        }
        Ok(())
    }

    /// 读取本机配置；文件不存在时使用默认设置，其他错误原样返回。
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        Self::load_file(path, true)
    }

    /// 读取显式指定的配置；文件不存在时返回错误，且不会带入外部启动动作。
    pub(crate) fn load_external(path: &Path) -> Result<Self, String> {
        let mut prefs = Self::load_file(path, false)?;
        prefs.clear_external_actions();
        Ok(prefs)
    }

    /// 仅读取普通文件，同时校验路径和打开的文件句柄。
    fn load_file(path: &Path, allow_missing: bool) -> Result<Self, String> {
        let check = |meta: fs::Metadata| {
            if meta.is_file() && meta.len() <= MAX_SETTINGS_BYTES {
                Ok(())
            } else {
                Err("Settings must be a regular JSON file of at most 1 MiB".to_owned())
            }
        };
        match path.metadata() {
            Ok(meta) => check(meta)?,
            Err(error) if allow_missing && error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(error.to_string()),
        }
        let file = fs::File::open(path).map_err(|e| e.to_string())?;
        check(file.metadata().map_err(|e| e.to_string())?)?;
        decode_settings(file)
    }

    /// 校验后写入同目录临时文件并原子替换当前配置。
    pub(crate) fn store(&self, path: &Path) -> Result<(), String> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let body = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        if body.len() as u64 > MAX_SETTINGS_BYTES {
            return Err("Settings files must be at most 1 MiB".into());
        }
        let next = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&next, body).map_err(|e| e.to_string())?;
        fs::rename(&next, path).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    /// 临时和持久设置都拒绝非法范围；仅已确认的本地恢复能替换损坏配置。
    #[test]
    fn validated_changes_cover_temporary_mode_and_recovery() {
        use super::{validate_change, Preferences};
        let good = Preferences::default();
        let mut bad = good.clone();
        bad.global.duration = 0;
        assert!(validate_change(&bad, None, false, false).is_err());
        assert!(validate_change(&bad, None, true, false).is_err());
        assert!(validate_change(&good, None, false, true).is_ok());
        assert!(validate_change(&good, Some("broken"), false, true).is_err());
        assert!(validate_change(&good, Some("broken"), true, false).is_err());
        assert!(validate_change(&good, Some("broken"), true, true).is_ok());
    }

    /// 用默认配置替换损坏的测试文件后，可重新读取而不遗留临时文件。
    #[test]
    fn defaults_can_replace_a_corrupt_config_file() {
        use std::fs;
        let dir =
            std::env::temp_dir().join(format!("mouse-workbench-recover-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("prefs.json");
        fs::write(&path, b"{ invalid").unwrap();
        assert!(super::Preferences::load(&path).is_err());
        super::Preferences::default().store(&path).unwrap();
        assert!(super::Preferences::load(&path).is_ok());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
    }

    /// 验证同一读取边界接受恰好 1 MiB 的 JSON，拒绝额外一个字节。
    #[test]
    fn settings_reader_enforces_byte_limit() {
        let mut json = b"{}".to_vec();
        json.resize(super::MAX_SETTINGS_BYTES as usize, b' ');
        assert!(super::decode_settings(json.as_slice()).is_ok());
        json.push(b' ');
        assert!(super::decode_settings(json.as_slice()).is_err());
    }

    /// 本机配置允许缺失，而显式导入不能把缺失文件或目录当作默认设置。
    #[test]
    fn explicit_settings_file_must_exist_and_be_regular() {
        let missing =
            std::env::temp_dir().join(format!("mouse-workbench-absent-{}", std::process::id()));
        assert!(!missing.exists());
        assert!(super::Preferences::load(&missing).is_ok());
        assert!(super::Preferences::load_external(&missing).is_err());
        assert!(super::Preferences::load_external(&std::env::temp_dir()).is_err());
    }

    #[test]
    fn dock_option_defaults_visible_for_old_configs_and_round_trips() {
        let mut old: Preferences = serde_json::from_str("{}").unwrap();
        assert!(!old.hide_dock_icon);
        old.hide_dock_icon = true;
        let data = serde_json::to_string(&old).unwrap();
        let roundtrip: Preferences = serde_json::from_str(&data).unwrap();
        assert!(roundtrip.hide_dock_icon);
    }

    use super::*;

    #[test]
    fn per_app_left_click_override_keeps_plain_buttons_and_inherited_mappings() {
        let mut p = Preferences::default();
        p.profiles.insert(
            "test.local.app".to_owned(),
            Rules {
                inherit_buttons: true,
                left_clickthrough: Some(false),
                ..Rules::default()
            },
        );
        let app = p.active("test.local.app");
        assert!(std::ptr::eq(app.buttons, &p.global));
        assert!(!app.keep_click(0, 1 << 17, None, true));
        assert!(app.keep_click(0, 0, None, true));
        assert!(app.keep_click(1, 1 << 17, None, true));
        assert!(app.keep_click(4, 1 << 17, None, true));
        assert!(p.active("other.app").keep_click(0, 1 << 17, None, true));
    }

    /// 精确匹配覆盖，不匹配则使用全局设置。
    #[test]
    fn resolve_exact_profile() {
        let mut p = Preferences::default();
        p.profiles.insert(
            "com.example.test".into(),
            Rules {
                smooth: true,
                ..Rules::default()
            },
        );
        assert!(p.rules("com.example.test").smooth);
        assert!(!p.rules("com.example.other").smooth);
        assert!(!p.rules("com.example.test.Helper").smooth);
    }

    #[test]
    fn profiles_inherit_partially_without_losing_local_rules() {
        let mut p = Preferences::default();
        p.global.speed = 2.;
        p.profiles.insert(
            "com.example.app".into(),
            Rules {
                speed: 3.,
                hold_ms: 700,
                inherit_scroll: true,
                inherit_keys: true,
                bypass_keys: true,
                ..Rules::default()
            },
        );
        let r = p.active("com.example.app");
        assert_eq!(r.wheel.speed, 2.);
        assert_eq!(r.buttons.hold_ms, 700);
        assert!(r.bypass_keys);
        p.global.speed = 1.5;
        assert_eq!(p.active("com.example.app").wheel.speed, 1.5);
        p.profiles
            .get_mut("com.example.app")
            .unwrap()
            .inherit_scroll = false;
        assert_eq!(p.active("com.example.app").wheel.speed, 3.);
        assert!(!p.active("com.example.other").bypass_keys);
    }

    /// 拒绝恶意或非有限数值。
    #[test]
    fn validate_bounds() {
        let mut p = Preferences::default();
        p.global.speed = f64::INFINITY;
        assert!(p.validate().is_err());
        p.global.speed = 1.0;
        p.profiles.insert("../file".into(), Rules::default());
        assert!(p.validate().is_err());
    }
    #[test]
    fn portable_settings_cannot_carry_external_launch_actions() {
        let mut p = Preferences::default();
        p.launchers[0] = Some(crate::launch_action::Target::Website(
            "https://example.com/".into(),
        ));
        let mapping = MouseBinding {
            button: 3,
            with_button: None,
            wheel_multishot: false,
            trigger: bindings::Trigger::Click,
            mods: 0,
            action: bindings::Action::OpenTarget { slot: 0 },
            passthrough: true,
        };
        p.global.mouse_bindings.push(mapping);
        p.global.mouse_bindings.push(MouseBinding {
            trigger: bindings::Trigger::Hold,
            action: bindings::Action::ShowDesktop,
            ..mapping
        });
        p.profiles.insert(
            "com.example.app".into(),
            Rules {
                mouse_bindings: vec![mapping],
                ..Rules::default()
            },
        );
        assert!(p.validate().is_ok());
        p.clear_external_actions();
        assert!(p.launchers.iter().all(Option::is_none));
        assert_eq!(p.global.mouse_bindings.len(), 1);
        assert!(p.rules("com.example.app").mouse_bindings.is_empty());
    }
}
