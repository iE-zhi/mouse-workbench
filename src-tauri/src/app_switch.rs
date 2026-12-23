//! 用有界会话保留系统应用选择器，防止合成 Command 一直按下。

use std::time::{Duration, Instant};
/// 选择器空闲及可接受的排队时长上限，单位为毫秒。
const IDLE: Duration = Duration::from_millis(420);
/// 没有可用释放事件时，选择器最多保留 15 秒。
const MAX_HOLD: Duration = Duration::from_secs(15);

#[derive(Clone, Copy)]
struct Lease {
    owner: u8,
    epoch: u64,
    deadline: Instant,
    hard_stop: Instant,
    owns_command: bool,
    overflow_generation: u64,
}

#[derive(Default)]
pub(crate) struct AppSwitch(Option<Lease>);

pub(crate) trait Keyboard {
    /// 物理 Command 不应该被合成事件释放。
    fn physical_command(&self) -> bool;
    fn command(&mut self, pressed: bool) -> bool;
    fn tab(&mut self, reverse: bool);
}

impl AppSwitch {
    /// 确认即时选择动作并刷新当前会话。
    pub(crate) fn step(
        &mut self,
        owner: u8,
        epoch: u64,
        now: Instant,
        reverse: bool,
        kb: &mut impl Keyboard,
    ) {
        if !self.0.is_some_and(|l| {
            l.owner == owner && l.epoch == epoch && now < l.deadline && now < l.hard_stop
        }) {
            self.finish(kb);
            let owns_command = !kb.physical_command();
            if owns_command && !kb.command(true) {
                return;
            }
            self.0 = Some(Lease {
                owner,
                epoch,
                deadline: now + IDLE,
                hard_stop: now + MAX_HOLD,
                owns_command,
                overflow_generation: 0,
            });
        } else if let Some(lease) = &mut self.0 {
            // 真实 Command 中途松开时，只在下一次明确滚动后重开会话。
            if !lease.owns_command && !kb.physical_command() {
                if !kb.command(true) {
                    self.0 = None;
                    return;
                }
                lease.owns_command = true;
            }
            lease.deadline = now + IDLE;
        }
        kb.tab(reverse);
    }
    /// 处理滚轮选择动作。延误超过有效窗口的旧动作不会打开选择器。
    pub(crate) fn step_queued(
        &mut self,
        owner: u8,
        epoch: u64,
        timing: (Instant, Instant, u64),
        reverse: bool,
        kb: &mut impl Keyboard,
    ) {
        let (observed, now, overflow_generation) = timing;
        if now
            .checked_duration_since(observed)
            .is_some_and(|age| age < IDLE)
        {
            self.reconcile_overflow(
                |active| (active == owner).then_some(overflow_generation),
                kb,
            );
            self.step(owner, epoch, now, reverse, kb);
            if let Some(lease) = &mut self.0 {
                lease.deadline = observed + IDLE;
                lease.overflow_generation = overflow_generation;
            }
        }
    }

    /// 如果某按钮的释放未进入队列，结束该旧会话，不清理新会话或其他按钮。
    pub(crate) fn reconcile_overflow(
        &mut self,
        generation: impl Fn(u8) -> Option<u64>,
        kb: &mut impl Keyboard,
    ) {
        if self.0.is_some_and(|lease| {
            generation(lease.owner).is_some_and(|n| n != lease.overflow_generation)
        }) {
            self.finish(kb);
        }
    }

    pub(crate) fn release(&mut self, owner: u8, kb: &mut impl Keyboard) {
        if self.0.is_some_and(|l| l.owner == owner) {
            self.finish(kb);
        }
    }
    /// 持键期间允许停顿；只有活动规则相同且未超保底时限才延期。
    pub(crate) fn tick(
        &mut self,
        epoch: u64,
        enabled: bool,
        now: Instant,
        held: u8,
        kb: &mut impl Keyboard,
    ) {
        if let Some(lease) = &mut self.0 {
            if !enabled || epoch != lease.epoch || now >= lease.hard_stop {
                self.finish(kb);
            } else if lease.owner < 8 && held & (1 << lease.owner) != 0 {
                lease.deadline = now + IDLE;
            } else if now >= lease.deadline {
                self.finish(kb);
            }
        }
    }
    pub(crate) fn finish(&mut self, kb: &mut impl Keyboard) {
        if self.0.take().is_some_and(|l| l.owns_command) && !kb.physical_command() {
            kb.command(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct Fake {
        physical: bool,
        events: Vec<&'static str>,
    }
    impl Keyboard for Fake {
        fn physical_command(&self) -> bool {
            self.physical
        }
        fn command(&mut self, pressed: bool) -> bool {
            self.events.push(if pressed { "cmd+" } else { "cmd-" });
            true
        }
        fn tab(&mut self, reverse: bool) {
            self.events.push(if reverse { "back" } else { "next" });
        }
    }

    #[test]
    fn wheel_moves_selection_until_owner_releases() {
        let mut app = AppSwitch::default();
        let mut kb = Fake::default();
        let now = Instant::now();
        app.step(2, 5, now, false, &mut kb);
        app.step(2, 5, now + Duration::from_millis(100), true, &mut kb);
        app.release(3, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "back"]);
        app.release(2, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "back", "cmd-"]);
    }

    /// 过期队列不打开选择器；晚处理不延长物理事件的有效期。
    #[test]
    fn queued_scroll_uses_physical_event_deadline() {
        let mut app = AppSwitch::default();
        let mut kb = Fake::default();
        let now = Instant::now();
        app.step_queued(2, 5, (now, now + IDLE, 0), false, &mut kb);
        assert!(kb.events.is_empty());
        app.step_queued(2, 5, (now, now + IDLE / 2, 0), false, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next"]);
        app.tick(5, true, now + IDLE, 0, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "cmd-"]);
    }

    /// 模拟拥塞释放；清理旧会话，同时不影响用新代次创建的选择器。
    #[test]
    fn lost_release_does_not_hold_command_or_cancel_a_new_cycle() {
        let mut app = AppSwitch::default();
        let mut kb = Fake::default();
        let now = Instant::now();
        app.step_queued(2, 1, (now, now, 0), false, &mut kb);
        app.reconcile_overflow(|owner| (owner == 2).then_some(1), &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "cmd-"]);
        app.step_queued(2, 1, (now, now, 1), true, &mut kb);
        app.reconcile_overflow(|owner| (owner == 2).then_some(1), &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "cmd-", "cmd+", "back"]);
    }

    /// 新输入先于队列巡检时，也不复用已经释放的旧 Command 会话。
    #[test]
    fn new_cycle_reconciles_overflow_before_emitting_tab() {
        let mut app = AppSwitch::default();
        let mut kb = Fake::default();
        let now = Instant::now();
        app.step_queued(2, 1, (now, now, 0), false, &mut kb);
        app.step_queued(2, 1, (now, now, 1), true, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "cmd-", "cmd+", "back"]);
    }

    /// 停顿超过 420 ms 后仍可继续选择，持键泄漏时有总时间上限。
    #[test]
    fn physical_hold_keeps_app_switch_open_across_a_pause() {
        let mut app = AppSwitch::default();
        let mut kb = Fake::default();
        let now = Instant::now();
        app.step_queued(2, 1, (now, now, 0), false, &mut kb);
        let later = now + Duration::from_secs(2);
        app.tick(1, true, later, 1 << 2, &mut kb);
        app.step_queued(2, 1, (later, later, 0), true, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "back"]);
        app.tick(1, true, now + MAX_HOLD, 1 << 2, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "back", "cmd-"]);
    }

    #[test]
    fn stale_session_releases_owned_modifier_only() {
        let mut app = AppSwitch::default();
        let mut kb = Fake::default();
        let now = Instant::now();
        app.step(2, 5, now, false, &mut kb);
        app.tick(6, true, now, 0, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "cmd-"]);
        kb.physical = true;
        app.step(2, 6, now, false, &mut kb);
        app.tick(6, true, now + IDLE, 0, &mut kb);
        assert_eq!(kb.events, ["cmd+", "next", "cmd-", "next"]);
    }
}
