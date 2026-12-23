//! 只有已确认的专用拇指轮位移才使用此规则；普通水平事件不进入此模块。

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const GESTURE_GAP: Duration = Duration::from_millis(250);

/// 拇指轮方向对应的输出；不会执行文件或脚本。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ThumbAction {
    #[default]
    Ignore,
    Horizontal,
    Vertical,
    ZoomIn,
    ZoomOut,
}

/// 两个物理方向独立绑定，使用 HID++ 报告的设备位移单位。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct ThumbRules {
    /// 负位移对应动作。
    pub(crate) negative: ThumbAction,
    /// 正位移对应动作。
    pub(crate) positive: ThumbAction,
    /// 每步所需的原始位移，范围 1–32767，默认 120。
    pub(crate) threshold: u16,
}

impl Default for ThumbRules {
    fn default() -> Self {
        Self {
            negative: ThumbAction::Ignore,
            positive: ThumbAction::Ignore,
            threshold: 120,
        }
    }
}

impl ThumbRules {
    /// 校验配置阈值，避免无界重复。
    pub(crate) fn valid(&self) -> bool {
        (1..=32767).contains(&self.threshold)
    }
}

/// 一批设备位移可生成的方向动作和步数，不调用系统输入 API。
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Plan {
    pub(crate) action: ThumbAction,
    pub(crate) steps: u8,
    pub(crate) negative: bool,
}

/// 用设备报告的方向和单位规划动作，每次最多 8 步。绕过配置时不产生输出。
pub(crate) fn plan(rules: &ThumbRules, bypass: bool, delta: i16) -> Result<Plan, String> {
    if !rules.valid() {
        return Err("Invalid thumbwheel motion threshold".into());
    }
    let negative = delta < 0;
    let action = if bypass || delta == 0 {
        ThumbAction::Ignore
    } else if negative {
        rules.negative
    } else {
        rules.positive
    };
    let steps = if action == ThumbAction::Ignore {
        0
    } else {
        (delta.unsigned_abs() / rules.threshold).min(8) as u8
    };
    Ok(Plan {
        action,
        steps,
        negative,
    })
}

/// 累计同一前台规则的设备报告；应用变化或换方向后丢弃旧余量。
#[derive(Default)]
pub(crate) struct Accumulator {
    epoch: Option<u64>,
    remainder: i32,
    observed: Option<Instant>,
}

impl Accumulator {
    /// 只记录阈值以内的余量，不补发超过上限的积压事件。
    pub(crate) fn step(
        &mut self,
        rules: &ThumbRules,
        bypass: bool,
        epoch: u64,
        delta: i16,
        observed: Instant,
    ) -> Option<Plan> {
        let valid = plan(rules, bypass, delta).ok()?;
        let new_gesture = self
            .observed
            .and_then(|previous| observed.checked_duration_since(previous))
            .is_none_or(|gap| gap >= GESTURE_GAP);
        if new_gesture
            || self.epoch != Some(epoch)
            || valid.action == ThumbAction::Ignore
            || self.remainder.signum() != i32::from(delta).signum()
        {
            self.remainder = 0;
        }
        self.epoch = Some(epoch);
        self.observed = Some(observed);
        if valid.action == ThumbAction::Ignore {
            return None;
        }
        let total = self.remainder + i32::from(delta);
        let steps = (total.unsigned_abs() / u32::from(rules.threshold)).min(8) as u8;
        self.remainder = total % i32::from(rules.threshold);
        (steps != 0).then_some(Plan { steps, ..valid })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 较细的报告要累积跨过阈值，但不能继承上一个前台或反方向的余量。
    #[test]
    fn partial_thumb_delta_accumulates_only_in_current_epoch() {
        let rules = ThumbRules {
            negative: ThumbAction::ZoomIn,
            positive: ThumbAction::Horizontal,
            threshold: 120,
        };
        let mut state = Accumulator::default();
        let now = Instant::now();
        assert!(state.step(&rules, false, 1, 60, now).is_none());
        assert_eq!(state.step(&rules, false, 1, 60, now).unwrap().steps, 1);
        assert!(state.step(&rules, false, 1, 90, now).is_none());
        assert!(state.step(&rules, false, 2, 50, now).is_none());
        assert!(state.step(&rules, false, 2, -70, now).is_none());
        assert_eq!(
            state.step(&rules, false, 2, -50, now).unwrap().action,
            ThumbAction::ZoomIn
        );
    }

    /// 停顿后的新手势不继承上一手势的残余位移。
    #[test]
    fn thumb_remainder_expires_between_gestures() {
        let rules = ThumbRules {
            positive: ThumbAction::Horizontal,
            ..ThumbRules::default()
        };
        let mut state = Accumulator::default();
        let now = Instant::now();
        assert!(state.step(&rules, false, 1, 90, now).is_none());
        let resumed = now + GESTURE_GAP;
        assert!(state.step(&rules, false, 1, 40, resumed).is_none());
        assert_eq!(
            state
                .step(&rules, false, 1, 80, resumed + Duration::from_millis(8))
                .unwrap()
                .steps,
            1
        );
    }

    /// 正负轴绑定互相独立，应用透传或不足一格时不执行动作。
    #[test]
    fn independent_thumb_routes_respect_direction_and_bypass() {
        let r = ThumbRules {
            negative: ThumbAction::ZoomIn,
            positive: ThumbAction::Vertical,
            threshold: 120,
        };
        assert_eq!(
            plan(&r, false, -240).unwrap(),
            Plan {
                action: ThumbAction::ZoomIn,
                steps: 2,
                negative: true
            }
        );
        assert_eq!(
            plan(&r, false, 240).unwrap(),
            Plan {
                action: ThumbAction::Vertical,
                steps: 2,
                negative: false
            }
        );
        assert_eq!(plan(&r, false, 119).unwrap().steps, 0);
        assert_eq!(plan(&r, true, -240).unwrap().steps, 0);
        assert_eq!(plan(&r, false, i16::MIN).unwrap().steps, 8);
    }
}
