//! 专用的滚轮变换和位移分配；触控板连续事件由系统处理。

use crate::{bindings::MODS, settings::Rules};
use serde::{Deserialize, Serialize};

use std::time::{Duration, Instant};

/// 同方向连续滚轮加速的间隔上界，单位为毫秒，不包含边界值。
const RAPID: Duration = Duration::from_millis(95);
/// 同组滚轮达到新一轮的间隔下界，单位为毫秒，包含边界值。
const BURST_START: Duration = Duration::from_millis(300);

/// 上一次参与普通滚动的离散滚轮事件。
#[derive(Default)]
pub(crate) struct Burst {
    previous: Option<(Instant, u64, u64, u8)>,
}

impl Burst {
    /// 记录事件并返回是否触发连滚加速、是否开始一轮新滚动。
    /// 规则版本、修饰键或主方向不同，都不继承上一事件的加速。
    pub(crate) fn record(
        &mut self,
        now: Instant,
        epoch: u64,
        mods: u64,
        direction: Option<u8>,
    ) -> (bool, bool) {
        let Some(direction) = direction else {
            return (false, false);
        };
        let prior = self.previous.replace((now, epoch, mods, direction));
        let gap = prior
            .filter(|&(_, old_epoch, ..)| epoch == old_epoch)
            .and_then(|(old, ..)| now.checked_duration_since(old));
        let same_route =
            prior.is_some_and(|(_, _, old_mods, old_dir)| (mods, direction) == (old_mods, old_dir));
        (
            same_route && gap.is_some_and(|d| d < RAPID),
            gap.is_none_or(|d| d >= BURST_START),
        )
    }
}

/// 鼠标滚轮变换的三种路径。
#[derive(Debug, PartialEq)]
pub(crate) enum Output {
    /// 保留原事件。
    Pass,
    /// 替换成水平、垂直的整行滚动量。
    Lines(i32, i32),
    /// 要累计的小数行位移，横轴与纵轴各自保留不足一行的部分。
    FractionalLines(f64, f64),
    /// 输出水平、垂直像素，第三项为目标时长（毫秒），0 表示直接输出。
    Pixels(i32, i32, u16, u16),
}

/// 保留同一活动规则和修饰键下的离散行余数。
#[derive(Default)]
pub(crate) struct LineCarry {
    group: Option<(u64, u64)>,
    remainder: [f64; 2],
}

impl LineCarry {
    /// 连小数余量一起提交；发送失败时改由系统处理原事件，不能再累计同一份余量。
    pub(crate) fn try_dispatch(
        &mut self,
        x: f64,
        y: f64,
        epoch: u64,
        flags: u64,
        dispatch: impl FnOnce(i32, i32) -> bool,
    ) -> bool {
        let (x, y) = self.add(x, y, epoch, flags);
        if (x == 0 && y == 0) || dispatch(x, y) {
            true
        } else {
            *self = Self::default();
            false
        }
    }

    /// 返回应输出的整行位移；方向翻转不累计上一方向的剩余量。
    pub(crate) fn add(&mut self, x: f64, y: f64, epoch: u64, flags: u64) -> (i32, i32) {
        if self.group != Some((epoch, flags)) {
            self.group = Some((epoch, flags));
            self.remainder = [0., 0.];
        }
        let mut steps = [0; 2];
        for (i, input) in [x, y].into_iter().enumerate() {
            if input == 0. {
                continue;
            }
            let remainder = &mut self.remainder[i];
            if remainder.signum() != input.signum() {
                *remainder = 0.;
            }
            let sum = input + *remainder;
            // 避免正常小数累加在整行边界因浮点误差少发一行。
            let whole = (sum.abs() + 1e-9).floor().copysign(sum);
            *remainder = if (sum - whole).abs() < 1e-9 {
                0.
            } else {
                sum - whole
            };
            steps[i] = whole as i32;
        }
        (steps[0], steps[1])
    }
}

/// 离散滚轮修饰键动作；用户定义按四个标准修饰键精确匹配。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModifierAction {
    Horizontal,
    Vertical,
    Zoom,
    Multiply,
    Pass,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(crate) struct ModifierRoute {
    pub(crate) mods: u64,
    pub(crate) action: ModifierAction,
    pub(crate) gain: f64,
}

/// 每个轴最多 16 个组合，只允许转换到另一轴。
pub(crate) fn routes_valid(routes: &[ModifierRoute], horizontal_source: bool) -> bool {
    let mut seen = std::collections::HashSet::new();
    let invalid = if horizontal_source {
        ModifierAction::Horizontal
    } else {
        ModifierAction::Vertical
    };
    routes.len() <= 16
        && routes.iter().all(|r| {
            r.action != invalid
                && r.mods & !MODS == 0
                && (0.25..=8.0).contains(&r.gain)
                && seen.insert(r.mods)
        })
}

/// 指定离散滚轮事件的轴转换。
#[derive(Clone, Copy)]
enum Redirect {
    None,
    Horizontal,
    Vertical,
}

pub(crate) enum Routed {
    Scroll(Output, u64),
    Zoom(bool),
}

/// 将单格离散滚轮规则输出传给预览界面，不创建或发送系统事件。
#[derive(Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Preview {
    /// 原事件不改写；记录仅被规则消费的标准修饰位。
    Preserve { consumed: u64 },
    /// 整行位移，横纵轴单位均为行。
    Lines { x: i32, y: i32, consumed: u64 },
    /// 该格规划的小数行量，实际只在累积满行后输出。
    FractionalLines { x: f64, y: f64, consumed: u64 },
    /// 像素位移，时长单位为毫秒。
    Pixels {
        x: i32,
        y: i32,
        duration_ms: u16,
        consumed: u64,
    },
    /// 向当前应用发送缩放方向。
    Zoom { increase: bool },
}

/// 使用正式路由进行单格预览；不模拟联动的鼠标按键手势。
pub(crate) fn preview(rules: &Rules, x: i32, y: i32, mods: u64) -> Result<Preview, String> {
    if !matches!((x, y), (0, -1 | 1) | (-1 | 1, 0)) || mods & !MODS != 0 || !rules.valid() {
        return Err("Invalid one-notch wheel preview".into());
    }
    Ok(
        match route(f64::from(x), f64::from(y), mods, false, false, rules) {
            Routed::Zoom(increase) => Preview::Zoom { increase },
            Routed::Scroll(output, preserved) => {
                let consumed = mods & !preserved;
                match output {
                    Output::Pass => Preview::Preserve { consumed },
                    Output::Lines(x, y) => Preview::Lines { x, y, consumed },
                    Output::FractionalLines(x, y) => Preview::FractionalLines { x, y, consumed },
                    Output::Pixels(x, y, duration_ms, _) => Preview::Pixels {
                        x,
                        y,
                        duration_ms,
                        consumed,
                    },
                }
            }
        },
    )
}

/// 查看已保存配置的有效规则；未知应用不会静默改用全局，例外透传优先。
pub(crate) fn preview_profile(
    prefs: &crate::settings::Preferences,
    bundle: &str,
    x: i32,
    y: i32,
    mods: u64,
) -> Result<Preview, String> {
    if !bundle.is_empty() && !prefs.profiles.contains_key(bundle) {
        return Err("Application profile was not found".into());
    }
    let active = prefs.active(bundle);
    if active.bypass_scroll && !active.wheel.bypass_scroll {
        let mut rules = active.wheel.clone();
        rules.bypass_scroll = true;
        preview(&rules, x, y, mods)
    } else {
        preview(active.wheel, x, y, mods)
    }
}

/// 自定义组合优先，未命中时保留历史预设；移除已被本应用用掉的修饰位。
pub(crate) fn route(
    x: f64,
    y: f64,
    flags: u64,
    continuous: bool,
    rapid: bool,
    rules: &Rules,
) -> Routed {
    const SHIFT: u64 = 1 << 17;
    const CONTROL: u64 = 1 << 18;
    const COMMAND: u64 = 1 << 20;
    if rules.bypass_scroll || continuous || !x.is_finite() || !y.is_finite() {
        return Routed::Scroll(Output::Pass, flags);
    }
    let routes = if y != 0. {
        &rules.wheel_routes
    } else if x != 0. {
        &rules.horizontal_routes
    } else {
        return Routed::Scroll(Output::Pass, flags);
    };
    if let Some(m) = routes.iter().find(|r| r.mods == flags & MODS) {
        let redirect = match m.action {
            ModifierAction::Zoom => return Routed::Zoom(if y == 0. { x > 0. } else { y > 0. }),
            ModifierAction::Pass => return Routed::Scroll(Output::Pass, flags),
            ModifierAction::Horizontal => Redirect::Horizontal,
            ModifierAction::Vertical => Redirect::Vertical,
            ModifierAction::Multiply => Redirect::None,
        };
        return Routed::Scroll(
            plan_discrete(x, y, redirect, m.gain, rapid, rules),
            flags & !m.mods,
        );
    }
    if y != 0. && rules.ctrl_zoom && flags & CONTROL != 0 {
        return Routed::Zoom(y > 0.);
    }
    let mut used = 0;
    let shifted = rules.shift_horizontal && y != 0. && flags & SHIFT != 0;
    if shifted {
        used |= SHIFT;
    }
    let multiplier = if rules.fast_command && flags & COMMAND != 0 {
        used |= COMMAND;
        rules.fast_gain
    } else {
        1.
    };
    let out = plan_discrete(
        x,
        y,
        if shifted {
            Redirect::Horizontal
        } else {
            Redirect::None
        },
        multiplier,
        rapid,
        rules,
    );
    Routed::Scroll(out, flags & !used)
}

/// 对离散轮输入应用方向、修饰键、增益和连滚加速。
#[cfg(test)]
fn plan(x: f64, y: f64, shifted: bool, continuous: bool, rapid: bool, rules: &Rules) -> Output {
    if continuous {
        return Output::Pass;
    }
    plan_discrete(
        x,
        y,
        if shifted && rules.shift_horizontal {
            Redirect::Horizontal
        } else {
            Redirect::None
        },
        1.,
        rapid,
        rules,
    )
}

/// 事件线程只借用规则；修饰键只改变这次规划的局部参数。
fn plan_discrete(
    x: f64,
    y: f64,
    redirect: Redirect,
    multiplier: f64,
    rapid: bool,
    rules: &Rules,
) -> Output {
    if !x.is_finite() || !y.is_finite() || (x == 0.0 && y == 0.0) {
        return Output::Pass;
    }
    let original = (x, y);
    let (mut x, mut y) = original;
    if rules.invert_horizontal {
        x = -x;
    }
    if rules.invert_vertical {
        y = -y;
    }
    match redirect {
        Redirect::Horizontal => {
            x += y;
            y = 0.;
        }
        Redirect::Vertical => {
            y += x;
            x = 0.;
        }
        Redirect::None => {}
    }
    let gain = (rules.speed * multiplier)
        * if rapid {
            1.0 + rules.acceleration * 0.38
        } else {
            1.0
        };
    x *= gain * rules.horizontal_gain;
    y *= gain;
    if rules.smooth {
        Output::Pixels(
            (x * 14.0).round().clamp(-4000.0, 4000.0) as i32,
            (y * 14.0).round().clamp(-4000.0, 4000.0) as i32,
            rules.duration,
            rules.brake_point,
        )
    } else if rules.wheel_pixels {
        Output::Pixels(
            (x * 14.0).round().clamp(-4000.0, 4000.0) as i32,
            (y * 14.0).round().clamp(-4000.0, 4000.0) as i32,
            0,
            0,
        )
    } else if (x, y) != original {
        let x = x.clamp(-400., 400.);
        let y = y.clamp(-400., 400.);
        if x.fract() != 0. || y.fract() != 0. {
            Output::FractionalLines(x, y)
        } else {
            Output::Lines(x as i32, y as i32)
        }
    } else {
        Output::Pass
    }
}

/// 返回按实际时间进度应达到的累计位移，最后一帧精确等于目标。
pub(crate) fn cumulative(delta: i32, progress: f64, brake: u16) -> i32 {
    if progress >= 1. {
        return delta;
    }
    let t = progress.max(0.);
    let b = f64::from(brake.min(80)) / 100.0;
    let area = b + (1.0 - b) / 3.0;
    let position = if t <= b {
        t
    } else {
        let u = (t - b) / (1.0 - b);
        b + (1.0 - b) * (1.0 - (1.0 - u).powi(3)) / 3.0
    };
    (f64::from(delta) * position / area).round() as i32
}

#[cfg(test)]
mod tests {
    /// 同向快速沿用加速，反向、切换修饰键或前台后重新计时。
    #[test]
    fn consecutive_wheel_acceleration_is_scoped_to_direction_and_rule() {
        let start = Instant::now();
        let mut burst = Burst::default();
        let ms = |n| start + Duration::from_millis(n);
        assert_eq!(burst.record(ms(0), 1, 0, Some(1)), (false, true));
        assert_eq!(burst.record(ms(60), 1, 0, Some(1)), (true, false));
        assert_eq!(burst.record(ms(61), 1, 0, None), (false, false));
        assert_eq!(burst.record(ms(62), 1, 0, Some(2)), (false, false));
        assert_eq!(burst.record(ms(63), 1, 1 << 17, Some(2)), (false, false));
        assert_eq!(burst.record(ms(64), 2, 1 << 17, Some(2)), (false, true));
        assert_eq!(burst.record(ms(159), 2, 1 << 17, Some(2)), (false, false));
        assert_eq!(burst.record(ms(459), 2, 1 << 17, Some(2)), (false, true));
    }

    use super::*;

    /// 默认规则、触控板连续事件和未修改的离散事件透传。
    #[test]
    fn passthrough() {
        assert_eq!(
            plan(0., 1., false, false, false, &Rules::default()),
            Output::Pass
        );
        let rules = Rules {
            smooth: true,
            invert_vertical: true,
            ..Rules::default()
        };
        assert_eq!(plan(0., 1., false, true, false, &rules), Output::Pass);
    }

    /// 正负位移、单轴反转和修饰键转换方向。
    #[test]
    fn invert_and_shift() {
        let rules = Rules {
            invert_vertical: true,
            shift_horizontal: true,
            ..Rules::default()
        };
        assert_eq!(
            plan(0., 1., true, false, false, &rules),
            Output::Lines(-1, 0)
        );
        assert_eq!(
            plan(2., -1., false, false, false, &rules),
            Output::Lines(2, 1)
        );
    }

    /// 软件像素输出不改变 HID 分辨率，也不改写连续滚轮。
    #[test]
    fn discrete_pixels() {
        let r = Rules {
            wheel_pixels: true,
            ..Rules::default()
        };
        assert_eq!(
            plan(0.5, -1., false, false, false, &r),
            Output::Pixels(7, -14, 0, 0)
        );
        assert_eq!(plan(0.5, -1., false, true, false, &r), Output::Pass);
    }

    #[test]
    fn modifier_routes_exact_match_and_strip_consumed_flags() {
        let pair = (1 << 17) | (1 << 19);
        let r = Rules {
            shift_horizontal: true,
            wheel_routes: vec![
                ModifierRoute {
                    mods: pair,
                    action: ModifierAction::Horizontal,
                    gain: 2.,
                },
                ModifierRoute {
                    mods: 1 << 18,
                    action: ModifierAction::Pass,
                    gain: 1.,
                },
            ],
            ..Rules::default()
        };
        assert!(matches!(route(0., 1., pair | (1 << 16), false, false, &r),
            Routed::Scroll(Output::Lines(2, 0), f) if f == 1<<16));
        assert!(matches!(
            route(0., 1., pair, true, false, &r),
            Routed::Scroll(Output::Pass, _)
        ));
        assert!(matches!(
            route(0., 1., 1 << 18, false, false, &r),
            Routed::Scroll(Output::Pass, _)
        ));
        let zero = Rules {
            wheel_routes: vec![ModifierRoute {
                mods: 0,
                action: ModifierAction::Zoom,
                gain: 1.,
            }],
            ..Rules::default()
        };
        assert!(routes_valid(&zero.wheel_routes, false));
        assert!(matches!(
            route(0., -1., 0, false, false, &zero),
            Routed::Zoom(false)
        ));
        assert!(matches!(
            route(0., -1., 1 << 18, false, false, &zero),
            Routed::Scroll(Output::Pass, _)
        ));
        assert!(routes_valid(&r.wheel_routes, false));
        assert!(!routes_valid(
            &[r.wheel_routes[0].clone(), r.wheel_routes[0].clone()],
            false
        ));
    }

    /// 预览遵循水平独立规则、鼠标透传及单格输入限制。
    #[test]
    fn preview_uses_same_horizontal_rules_and_retains_passthrough() {
        let option = 1 << 19;
        let rules = Rules {
            horizontal_routes: vec![ModifierRoute {
                mods: option,
                action: ModifierAction::Vertical,
                gain: 2.,
            }],
            ..Rules::default()
        };
        assert_eq!(
            preview(&rules, -1, 0, option).unwrap(),
            Preview::Lines {
                x: 0,
                y: -2,
                consumed: option
            }
        );
        assert_eq!(
            preview(&rules, 0, -1, option).unwrap(),
            Preview::Preserve { consumed: 0 }
        );
        assert!(preview(&rules, 1, 1, option).is_err());
        assert!(preview(&rules, 1, 0, 1).is_err());
    }

    /// 预览跟随全局的新规则，应用本地透传优先，未知应用不报告假结果。
    #[test]
    fn preview_resolves_inherited_controls_and_local_bypass() {
        use crate::settings::Preferences;
        let mut prefs = Preferences::default();
        prefs.global.speed = 3.0;
        let bundle = "example.mouse.preview";
        prefs.profiles.insert(
            bundle.into(),
            Rules {
                inherit_scroll: true,
                speed: 2.0,
                ..Rules::default()
            },
        );
        assert_eq!(
            preview_profile(&prefs, bundle, 0, 1, 0).unwrap(),
            Preview::Lines {
                x: 0,
                y: 3,
                consumed: 0
            }
        );
        prefs.profiles.get_mut(bundle).unwrap().bypass_scroll = true;
        assert_eq!(
            preview_profile(&prefs, bundle, 0, 1, 0).unwrap(),
            Preview::Preserve { consumed: 0 }
        );
        assert!(preview_profile(&prefs, "example.absent", 0, 1, 0).is_err());
    }

    /// 横滚规则只处理纯水平离散输入；轴转换保留来源方向，触控板和双轴输入不命中。
    #[test]
    fn horizontal_rules_are_separate_from_vertical_and_continuous_events() {
        let option = 1 << 19;
        let mut rules = Rules {
            invert_horizontal: true,
            horizontal_routes: vec![ModifierRoute {
                mods: option,
                action: ModifierAction::Vertical,
                gain: 2.,
            }],
            ..Rules::default()
        };
        assert!(routes_valid(&rules.horizontal_routes, true));
        assert!(!routes_valid(&rules.horizontal_routes, false));
        assert!(matches!(
            route(1., 0., option, false, false, &rules),
            Routed::Scroll(Output::Lines(0, -2), 0)
        ));
        assert!(
            matches!(route(1., 1., option, false, false, &rules), Routed::Scroll(Output::Lines(-1, 1), f) if f == option)
        );
        assert!(
            matches!(route(1., 0., option, true, false, &rules), Routed::Scroll(Output::Pass, f) if f == option)
        );
        rules.horizontal_routes[0].action = ModifierAction::Zoom;
        assert!(matches!(
            route(-1., 0., option, false, false, &rules),
            Routed::Zoom(false)
        ));
    }

    /// 四个 1/4 格合成一行；反转和应用切换不会继承积累。
    #[test]
    fn fractional_line_scaling_conserves_notches_without_crossing_routes() {
        let settings = Rules {
            speed: 0.25,
            ..Rules::default()
        };
        assert_eq!(
            plan(0., 1., false, false, false, &settings),
            Output::FractionalLines(0., 0.25)
        );
        let mut carry = LineCarry::default();
        for _ in 0..3 {
            assert_eq!(carry.add(0., 0.25, 1, 0), (0, 0));
        }
        assert_eq!(carry.add(0., 0.25, 1, 0), (0, 1));
        assert_eq!(carry.add(0.75, 0.75, 1, 0), (0, 0));
        assert_eq!(carry.add(-0.5, 0.5, 1, 0), (0, 1));
        assert_eq!(carry.add(-0.75, 0.5, 2, 0), (0, 0));
        assert_eq!(carry.add(-0.75, 0.5, 2, 1), (0, 0));
    }

    /// 未参与当前输入的轴设置不将带小数的原始滚动改写为整行事件。
    #[test]
    fn inactive_axis_settings_preserve_fractional_events() {
        let rules = Rules {
            invert_horizontal: true,
            horizontal_gain: 2.,
            ..Rules::default()
        };
        assert_eq!(plan(0., 0.5, false, false, false, &rules), Output::Pass);
        assert_eq!(
            plan(0.5, 0., false, false, false, &rules),
            Output::Lines(-1, 0)
        );
    }

    /// 精确匹配的一倍增益只消耗修饰键，明示透传保留原始标志。
    #[test]
    fn identity_multiplier_consumes_only_configured_modifiers() {
        let option = 1 << 19;
        let caps = 1 << 16;
        let mut rules = Rules {
            wheel_routes: vec![ModifierRoute {
                mods: option,
                action: ModifierAction::Multiply,
                gain: 1.,
            }],
            ..Rules::default()
        };
        assert!(matches!(
            route(0., 0.5, option | caps, false, false, &rules),
            Routed::Scroll(Output::Pass, f) if f == caps
        ));
        rules.wheel_routes[0].action = ModifierAction::Pass;
        assert!(matches!(
            route(0., 0.5, option | caps, false, false, &rules),
            Routed::Scroll(Output::Pass, f) if f == option | caps
        ));
    }

    #[test]
    fn target_duration_keeps_milliseconds_without_frame_rounding() {
        let cfg = Rules {
            smooth: true,
            duration: 109,
            ..Rules::default()
        };
        assert!(matches!(
            plan(0., 1., false, false, false, &cfg),
            Output::Pixels(0, 14, 109, _)
        ));
    }

    #[test]
    fn multipliers_do_not_trigger_unrelated_redirects_or_mutate_rules() {
        let shift = 1 << 17;
        let command = 1 << 20;
        let r = Rules {
            speed: 2.,
            fast_command: true,
            fast_gain: 3.,
            shift_horizontal: true,
            wheel_routes: vec![ModifierRoute {
                mods: shift | command,
                action: ModifierAction::Multiply,
                gain: 2.,
            }],
            ..Rules::default()
        };
        assert!(matches!(
            route(0., 1., shift | command, false, false, &r),
            Routed::Scroll(Output::Lines(0, 4), 0)
        ));
        assert!(matches!(
            route(0., 1., command, false, false, &r),
            Routed::Scroll(Output::Lines(0, 6), 0)
        ));
        assert!(matches!(
            route(0., 1., shift, false, false, &r),
            Routed::Scroll(Output::Lines(2, 0), 0)
        ));
        assert_eq!(plan(0., 1., false, false, false, &r), Output::Lines(0, 2));
    }

    /// 累计位移守恒，且不反向振荡。
    #[test]
    fn precision_conserved() {
        for d in [-83, 0, 127] {
            let seq = (0..=27)
                .map(|n| cumulative(d, f64::from(n) / 27., 15))
                .collect::<Vec<_>>();
            assert_eq!(seq[0], 0);
            assert_eq!(seq[27], d);
            assert!(seq
                .windows(2)
                .all(|v| if d < 0 { v[1] <= v[0] } else { v[1] >= v[0] }));
        }
    }
}

#[cfg(test)]
#[test]
fn native_scroll_fallback_cannot_reuse_a_failed_fractional_remainder() {
    let mut carry = LineCarry::default();
    assert!(carry.try_dispatch(0., 0.75, 1, 0, |_, _| panic!("no whole line")));
    assert!(!carry.try_dispatch(0., 0.75, 1, 0, |x, y| {
        assert_eq!((x, y), (0, 1));
        false
    }));
    assert!(carry.try_dispatch(0., 0.5, 1, 0, |_, _| panic!("old remainder was discarded")));
    assert!(carry.try_dispatch(0., 0.5, 1, 0, |x, y| (x, y) == (0, 1)));
}
