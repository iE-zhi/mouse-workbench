//! 鼠标手势与键位映射的数据模型；不在此模块读取系统输入。

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// CGEvent 中用户可配置的 Shift、Control、Option、Command 修饰位。
pub(crate) const MODS: u64 = (1 << 17) | (1 << 18) | (1 << 19) | (1 << 20);
/// 鼠标输入超出 20 点后识别为拖动。
const DRAG_DISTANCE: f64 = 20.0;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trigger {
    Click,
    Hold,
    Repeat,
    Pan,
    Left,
    Right,
    Up,
    Down,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// 同一键位映射保存目标键和独立修饰键。
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
pub(crate) struct Chord {
    pub(crate) key: u16,
    pub(crate) mods: u64,
}

impl Chord {
    /// 支持 macOS 虚拟键码和四个标准修饰键，不将修饰键本身当普通键。
    pub(crate) fn valid(self) -> bool {
        self.key <= 127 && !matches!(self.key, 54..=63) && self.mods & !MODS == 0
    }
}

/// 共用目标的来源：128 个键盘键码及 8 个鼠标按键，不做系统 I/O。
pub(crate) struct MappedKeys([Option<Chord>; 136]);

/// 鼠标事件已将按钮限制在 0–7，避免与键盘物理来源混淆。
pub(crate) fn mouse_key_source(button: usize) -> usize {
    debug_assert!(button < 8);
    128 + button
}

impl Default for MappedKeys {
    fn default() -> Self {
        Self([None; 136])
    }
}

/// 原事件未改写、改写后发给下游，或被合并进另一物理来源。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MappedEvent {
    /// 未接管。
    Original,
    /// 改写为指定组合。
    Rewrite(Chord),
    /// 相同目标仍有其他物理来源，不再发送这次事件。
    Consumed,
}

impl MappedKeys {
    /// 建立来源；多个物理键共享完全相同的目标，仅第一个发出按下。
    pub(crate) fn begin(&mut self, source: usize, target: Chord) -> MappedEvent {
        let occupied = self.0.contains(&Some(target));
        self.0[source] = Some(target);
        if occupied {
            MappedEvent::Consumed
        } else {
            MappedEvent::Rewrite(target)
        }
    }

    /// 最后一个来源释放才发出抬起；同一目标只让一个当前来源发送连发。
    pub(crate) fn existing(&mut self, source: usize, up: bool) -> MappedEvent {
        let Some(target) = self.0[source] else {
            return MappedEvent::Original;
        };
        let duplicate = if up {
            self.0[source] = None;
            self.0.contains(&Some(target))
        } else {
            self.0[..source].contains(&Some(target))
        };
        if duplicate {
            MappedEvent::Consumed
        } else {
            MappedEvent::Rewrite(target)
        }
    }

    /// 引擎停用时每个目标只清理一次。
    pub(crate) fn held_targets(&self) -> impl Iterator<Item = Chord> + '_ {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(i, &v)| v.filter(|target| !self.0[..i].contains(&Some(*target))))
    }
}

/// 鼠标手势可生成一个键盘快捷键或带修饰键的点击。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Action {
    Key { key: u16, mods: u64 },
    Click { button: u8, mods: u64 },
    AppSwitch,
    AppSwitchPrevious,
    MissionControl,
    PreviousSpace,
    NextSpace,
    ShowDesktop,
    DoNothing,
    ToggleMicMute,
    ToggleRatchet,
    AppExpose,
    ScrollLeft,
    ScrollRight,
    ZoomIn,
    ZoomOut,
    Pan,
    PanZoom,
    OpenTarget { slot: u8 },
}

impl Action {
    /// 拒绝未定义的按钮、修饰位及键码。
    fn valid(self) -> bool {
        match self {
            Self::Key { key, mods } => Chord { key, mods }.valid(),
            Self::Click { button, mods } => button <= 2 && mods & !MODS == 0,
            Self::OpenTarget { slot } => usize::from(slot) < crate::launch_action::SLOTS,
            _ => true,
        }
    }
}

/// 单个鼠标手势及其修饰键。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct MouseBinding {
    pub(crate) button: u8,
    #[serde(default)]
    pub(crate) with_button: Option<u8>,
    #[serde(default = "legacy_multishot")]
    pub(crate) wheel_multishot: bool,
    pub(crate) trigger: Trigger,
    pub(crate) mods: u64,
    pub(crate) action: Action,
    pub(crate) passthrough: bool,
}

fn legacy_multishot() -> bool {
    true
}

/// 组合优先于单键规则。多个组合键按住时，选择编号最小且已配置的一项。
pub(crate) fn held_partner(mouse: &[MouseBinding], button: u8, mods: u64, held: u8) -> Option<u8> {
    mouse
        .iter()
        .filter(|m| m.button == button && m.mods == mods)
        .filter_map(|m| m.with_button)
        .filter(|i| *i < 8 && held & (1 << i) != 0)
        .min()
}

/// 普通按钮只绑定无修饰快捷键时，附加实际修饰键；显式修饰组保持精确匹配。
pub(crate) fn button_mods(
    bindings: &[MouseBinding],
    button: u8,
    partner: Option<u8>,
    physical: u64,
) -> (u64, u64) {
    if physical == 0 || partner.is_some() {
        return (physical, 0);
    }
    let mut default_seen = false;
    for binding in bindings
        .iter()
        .filter(|m| m.button == button && m.with_button.is_none())
    {
        if binding.mods != 0 || !matches!(binding.action, Action::Key { .. }) {
            return (physical, 0);
        }
        default_seen = true;
    }
    if default_seen {
        (0, physical)
    } else {
        (physical, 0)
    }
}

impl Action {
    /// 约定 CoreGraphics 水平滚轮正值向左，负值向右。
    pub(crate) fn horizontal_step(self) -> Option<i32> {
        match self {
            Self::ScrollLeft => Some(1),
            Self::ScrollRight => Some(-1),
            _ => None,
        }
    }

    pub(crate) fn with_extra_mods(self, extra: u64) -> Self {
        match self {
            Self::Key { key, mods } => Self::Key {
                key,
                mods: mods | (extra & MODS),
            },
            other => other,
        }
    }
}

/// 一段物理按键只有一对原始按下/抬起；首个成功动作决定是否保留。
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct OriginalClick(Option<bool>);
impl OriginalClick {
    pub(crate) fn complete_action(&mut self, pass: bool) {
        self.0.get_or_insert(pass);
    }
    /// 未触发任何动作时，混合组保留原输入。
    pub(crate) fn should_replay(self) -> bool {
        self.0.unwrap_or(true)
    }
}

/// 一组按下、自动重复和释放都使用相同目标的键盘映射。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct KeyBinding {
    pub(crate) source: Chord,
    pub(crate) target: Chord,
}

/// 验证规则数量、动作参数和输入组合的唯一性。
pub(crate) fn valid(mouse: &[MouseBinding], keyboard: &[KeyBinding]) -> bool {
    let mut seen = HashSet::new();
    if mouse.len() > 64 || keyboard.len() > 64 {
        return false;
    }
    if !mouse.iter().all(|m| {
        m.button <= 7
            && m.with_button.is_none_or(|i| i <= 7 && i != m.button)
            && (m.button >= 2 || m.mods != 0 || m.with_button.is_some() || m.passthrough)
            && (m.trigger == Trigger::Pan) == matches!(m.action, Action::Pan | Action::PanZoom)
            && (m.trigger != Trigger::Pan || !m.passthrough)
            && (m.trigger != Trigger::Repeat
                || matches!(m.action, Action::Key { .. } | Action::Click { .. }))
            && !(matches!(
                m.action,
                Action::OpenTarget { .. } | Action::ToggleMicMute | Action::ToggleRatchet
            ) && m.wheel_multishot
                && matches!(
                    m.trigger,
                    Trigger::WheelUp
                        | Trigger::WheelDown
                        | Trigger::WheelLeft
                        | Trigger::WheelRight
                ))
            && m.mods & !MODS == 0
            && m.action.valid()
            && seen.insert((m.button, m.with_button, m.mods, m.trigger))
    }) {
        return false;
    }
    for (i, m) in mouse.iter().enumerate() {
        if mouse[..i].iter().any(|n| {
            n.button == m.button
                && n.with_button == m.with_button
                && n.mods == m.mods
                && (n.trigger == Trigger::Pan || m.trigger == Trigger::Pan)
        }) {
            return false;
        }
    }
    let mut keys = HashSet::new();
    keyboard
        .iter()
        .all(|b| b.source.valid() && b.target.valid() && keys.insert(b.source))
}

/// 滚动时，仍按住搭档的组合先于单键。松开搭档不临时转换成另一条规则。
pub(crate) fn wheel_button_order(
    candidates: [Option<Option<u8>>; 8],
    held: u8,
) -> impl Iterator<Item = usize> {
    [true, false].into_iter().flat_map(move |combinations| {
        candidates
            .into_iter()
            .enumerate()
            .filter_map(move |(i, candidate)| {
                let partner = candidate?;
                let pair_held = partner.is_none_or(|p| p < 8 && held & (1 << p) != 0);
                (held & (1 << i) != 0 && partner.is_some() == combinations && pair_held)
                    .then_some(i)
            })
    })
}

/// 选择旋转占优的轴；对角线幅度相同时保留既有垂直行为。
pub(crate) fn wheel_trigger(dx: f64, dy: f64) -> Option<(Trigger, u8)> {
    if !dx.is_finite() || !dy.is_finite() || (dx == 0. && dy == 0.) {
        return None;
    }
    if dx.abs() > dy.abs() {
        Some(if dx > 0. {
            (Trigger::WheelLeft, 4)
        } else {
            (Trigger::WheelRight, 8)
        })
    } else {
        Some(if dy > 0. {
            (Trigger::WheelUp, 1)
        } else {
            (Trigger::WheelDown, 2)
        })
    }
}

/// 初次按下才建立快捷键映射；未接管按下的系统连发不产生新的配对关系。
pub(crate) fn new_key_target(
    keys: &[KeyBinding],
    source: Chord,
    autorepeat: bool,
    f18_to_escape: bool,
) -> Option<Chord> {
    if autorepeat {
        return None;
    }
    keys.iter()
        .find(|binding| binding.source == source)
        .map(|binding| binding.target)
        .or_else(|| {
            (source.key == 79 && f18_to_escape).then_some(Chord {
                key: 53,
                mods: source.mods,
            })
        })
}

/// 根据已锁定的按钮、组合和手势分类查找释放动作。
pub(crate) fn release_mapping(
    rules: &[MouseBinding],
    button: u8,
    partner: Option<u8>,
    mods: u64,
    trigger: Trigger,
) -> Option<&MouseBinding> {
    rules.iter().find(|rule| {
        rule.button == button
            && rule.mods == mods
            && rule.with_button == partner
            && rule.trigger == trigger
    })
}

/// 对鼠标累计拖动和持续时间分类。纵轴向下为正。
pub(crate) fn drag_trigger(dx: f64, dy: f64) -> Option<Trigger> {
    (dx.is_finite() && dy.is_finite() && dx.abs().max(dy.abs()) >= DRAG_DISTANCE)
        .then(|| release_trigger(dx, dy, 0, u16::MAX))
}

/// 超过拖动阈值时按最远的方向锁定一次，避免拉回原位时误当单击。
pub(crate) fn release_trigger(dx: f64, dy: f64, elapsed_ms: u128, hold_ms: u16) -> Trigger {
    if dx.abs().max(dy.abs()) >= DRAG_DISTANCE {
        if dx.abs() >= dy.abs() {
            if dx < 0.0 {
                Trigger::Left
            } else {
                Trigger::Right
            }
        } else if dy < 0.0 {
            Trigger::Up
        } else {
            Trigger::Down
        }
    } else if elapsed_ms >= u128::from(hold_ms) {
        Trigger::Hold
    } else {
        Trigger::Click
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 边界按距离优先，再按时间选择长按。
    #[test]
    fn horizontal_action_keeps_direction_through_json() {
        for (value, delta) in [("scroll_left", 1), ("scroll_right", -1)] {
            let json = format!(r#"{{"kind":"{value}"}}"#);
            let action: Action = serde_json::from_str(&json).unwrap();
            assert_eq!(action.horizontal_step(), Some(delta));
            assert_eq!(serde_json::to_string(&action).unwrap(), json);
        }
        assert!(Action::ZoomIn.horizontal_step().is_none());
    }

    #[test]
    fn gesture_bounds() {
        assert_eq!(release_trigger(19., 0., 299, 300), Trigger::Click);
        assert_eq!(release_trigger(19., 0., 300, 300), Trigger::Hold);
        assert_eq!(release_trigger(-20., 0., 300, 300), Trigger::Left);
        assert_eq!(release_trigger(0., 21., 0, 300), Trigger::Down);
    }

    #[test]
    fn explicit_partner_wins_only_while_held() {
        let m = MouseBinding {
            button: 0,
            with_button: Some(4),
            wheel_multishot: false,
            trigger: Trigger::Click,
            mods: 0,
            action: Action::ShowDesktop,
            passthrough: false,
        };
        assert!(valid(
            &[
                m,
                MouseBinding {
                    with_button: Some(5),
                    ..m
                }
            ],
            &[]
        ));
        assert!(!valid(
            &[MouseBinding {
                with_button: Some(0),
                ..m
            }],
            &[]
        ));
        assert_eq!(held_partner(&[m], 0, 0, 1 << 4), Some(4));
        assert_eq!(held_partner(&[m], 0, 0, 1 << 5), None);
        assert_eq!(held_partner(&[m], 0, 1 << 17, 1 << 4), None);
    }

    #[test]
    fn plain_button_key_inherits_modifiers_unless_a_modified_group_exists() {
        let shift = 1 << 17;
        let command = 1 << 20;
        let base = MouseBinding {
            button: 4,
            with_button: None,
            wheel_multishot: false,
            trigger: Trigger::Click,
            mods: 0,
            action: Action::Key {
                key: 6,
                mods: command,
            },
            passthrough: false,
        };
        assert_eq!(button_mods(&[base], 4, None, shift), (0, shift));
        assert_eq!(
            base.action.with_extra_mods(shift),
            Action::Key {
                key: 6,
                mods: command | shift
            }
        );
        assert_eq!(
            button_mods(
                &[
                    base,
                    MouseBinding {
                        mods: command,
                        ..base
                    }
                ],
                4,
                None,
                shift
            ),
            (shift, 0)
        );
        assert_eq!(button_mods(&[base], 4, Some(2), shift), (shift, 0));
        assert_eq!(
            button_mods(
                &[MouseBinding {
                    action: Action::ShowDesktop,
                    ..base
                }],
                4,
                None,
                shift
            ),
            (shift, 0)
        );
    }

    #[test]
    fn mixed_policies_are_allowed_and_first_action_owns_button_lifetime() {
        let click = MouseBinding {
            button: 4,
            with_button: None,
            wheel_multishot: false,
            trigger: Trigger::Click,
            mods: 0,
            action: Action::ShowDesktop,
            passthrough: true,
        };
        let hold = MouseBinding {
            trigger: Trigger::Hold,
            passthrough: false,
            ..click
        };
        assert!(valid(&[click, hold], &[]));
        let mut policy = OriginalClick::default();
        assert!(policy.should_replay());
        policy.complete_action(false);
        policy.complete_action(true);
        assert!(!policy.should_replay());
        let mut policy = OriginalClick::default();
        policy.complete_action(true);
        policy.complete_action(false);
        assert!(policy.should_replay());
    }

    /// 两个来源映射到同一组合时，第一次按下和最后一次释放正确配对。
    #[test]
    fn identical_keyboard_targets_share_one_press_lifetime() {
        let target = Chord { key: 53, mods: 0 };
        let mut mapped = MappedKeys::default();
        assert_eq!(mapped.begin(10, target), MappedEvent::Rewrite(target));
        assert_eq!(mapped.begin(11, target), MappedEvent::Consumed);
        assert_eq!(mapped.existing(11, false), MappedEvent::Consumed);
        assert_eq!(mapped.held_targets().collect::<Vec<_>>(), [target]);
        assert_eq!(mapped.existing(10, true), MappedEvent::Consumed);
        assert_eq!(mapped.existing(11, false), MappedEvent::Rewrite(target));
        assert_eq!(mapped.existing(11, true), MappedEvent::Rewrite(target));
        assert_eq!(mapped.existing(11, true), MappedEvent::Original);
        assert!(mapped.held_targets().next().is_none());
    }

    /// 切换应用或在一直按住键时启用引擎，等待下一次实际按下才生效。
    #[test]
    fn new_mapping_ignores_repeat_without_an_owned_key_down() {
        let binding = KeyBinding {
            source: Chord {
                key: 10,
                mods: 1 << 18,
            },
            target: Chord { key: 11, mods: 0 },
        };
        assert_eq!(
            new_key_target(&[binding], binding.source, true, false),
            None
        );
        assert_eq!(
            new_key_target(&[binding], binding.source, false, false),
            Some(binding.target)
        );
        let f18 = Chord { key: 79, mods: 0 };
        assert_eq!(new_key_target(&[], f18, true, true), None);
        assert_eq!(
            new_key_target(&[], f18, false, true),
            Some(Chord { key: 53, mods: 0 })
        );
    }

    /// 拒绝重复键和拦截左键的手势配置。
    #[test]
    fn rejects_conflicting_bindings() {
        let binding = KeyBinding {
            source: Chord { key: 79, mods: 0 },
            target: Chord { key: 53, mods: 0 },
        };
        assert!(valid(&[], &[binding]));
        assert!(!valid(&[], &[binding, binding]));
        let m = MouseBinding {
            button: 0,
            with_button: None,
            wheel_multishot: true,
            trigger: Trigger::Click,
            mods: 0,
            action: Action::Click { button: 1, mods: 0 },
            passthrough: false,
        };
        assert!(!valid(&[m], &[]));
        assert!(valid(&[MouseBinding { mods: 1 << 17, ..m }], &[]));
        let pan = MouseBinding {
            trigger: Trigger::Pan,
            action: Action::Pan,
            button: 2,
            ..m
        };
        assert!(valid(&[pan], &[]));
        assert!(!valid(&[pan, MouseBinding { button: 2, ..m }], &[]));
        assert!(!valid(
            &[MouseBinding {
                trigger: Trigger::Repeat,
                action: Action::AppSwitch,
                ..pan
            }],
            &[]
        ));
        assert_eq!(drag_trigger(f64::NAN, 50.), None);
        assert_eq!(drag_trigger(0., -20.), Some(Trigger::Up));
    }
    /// 双键轮动优先；松开搭档后只考虑其他仍有效的独立按键。
    #[test]
    fn combo_wheel_order_requires_the_partner_to_remain_held() {
        let mut p = [None; 8];
        p[2] = Some(None);
        p[4] = Some(Some(2));
        assert_eq!(
            wheel_button_order(p, (1 << 2) | (1 << 4)).collect::<Vec<_>>(),
            [4, 2]
        );
        assert!(wheel_button_order(p, 1 << 4).next().is_none());
        assert_eq!(wheel_button_order(p, 1 << 2).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn wheel_dominant_axis_and_directions() {
        assert_eq!(wheel_trigger(-3., 1.), Some((Trigger::WheelRight, 8)));
        assert_eq!(wheel_trigger(3., 0.), Some((Trigger::WheelLeft, 4)));
        assert_eq!(wheel_trigger(1., -1.), Some((Trigger::WheelDown, 2)));
        assert_eq!(wheel_trigger(0., 0.), None);
        assert_eq!(wheel_trigger(f64::NAN, 1.), None);
    }
}

#[cfg(test)]
#[test]
fn mouse_and_keyboard_share_release_for_the_same_target() {
    let mut keys = MappedKeys::default();
    let target = Chord { key: 0, mods: 0 };
    assert_eq!(
        keys.begin(mouse_key_source(3), target),
        MappedEvent::Rewrite(target)
    );
    assert_eq!(keys.begin(12, target), MappedEvent::Consumed);
    assert_eq!(
        keys.begin(mouse_key_source(4), target),
        MappedEvent::Consumed
    );
    assert_eq!(keys.held_targets().collect::<Vec<_>>(), vec![target]);
    assert_eq!(
        keys.existing(mouse_key_source(3), true),
        MappedEvent::Consumed
    );
    assert_eq!(keys.existing(12, true), MappedEvent::Consumed);
    assert_eq!(
        keys.existing(mouse_key_source(4), true),
        MappedEvent::Rewrite(target)
    );
    assert!(keys.held_targets().next().is_none());
}
