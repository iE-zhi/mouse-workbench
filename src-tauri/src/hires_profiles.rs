//! 会话内按应用切换硬件 Hi-Res。设备须手动选定，且只撤销本应用的改动。

use crate::{logitech_link, platform::Engine};
use serde::Serialize;
use std::{
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

struct Shared {
    target: AtomicU64,
    stop: AtomicBool,
    current: Mutex<Status>,
}
pub(crate) struct Controller {
    shared: Arc<Shared>,
    stopped: Mutex<mpsc::Receiver<()>>,
}
#[derive(Clone, Default, Serialize)]
pub(crate) struct Status {
    pub(crate) device_id: Option<String>,
    pub(crate) expected: Option<bool>,
    pub(crate) error: Option<String>,
}

#[derive(Clone, Copy)]
struct Lease {
    device: u64,
    baseline: bool,
    written: Option<bool>,
}

impl Lease {
    /// 切回无覆盖设置的应用时使用原设备值，而不是写死某个模式。
    fn transition(self, desired: Option<bool>) -> Option<(bool, bool)> {
        let expected = self.written.unwrap_or(self.baseline);
        let next = desired.unwrap_or(self.baseline);
        (expected != next).then_some((expected, next))
    }
}

impl Controller {
    pub(crate) fn start(engine: Arc<Engine>) -> Self {
        let shared = Arc::new(Shared {
            target: AtomicU64::new(0),
            stop: AtomicBool::new(false),
            current: Mutex::new(Status::default()),
        });
        let worker = Arc::clone(&shared);
        let (done, stopped) = mpsc::sync_channel(1);
        thread::spawn(move || {
            run(&worker, &engine);
            let _ = done.send(());
        });
        Self {
            shared,
            stopped: Mutex::new(stopped),
        }
    }
    pub(crate) fn choose(&self, id: Option<u64>) {
        self.shared.target.store(id.unwrap_or(0), Ordering::Release);
    }
    pub(crate) fn status(&self) -> Status {
        self.shared
            .current
            .lock()
            .map(|s| s.clone())
            .unwrap_or_default()
    }
    pub(crate) fn controls(&self, id: u64) -> bool {
        self.shared.target.load(Ordering::Acquire) == id
            || self
                .status()
                .device_id
                .as_deref()
                .is_some_and(|s| s == id.to_string())
    }
    pub(crate) fn shutdown(&self) {
        if !self.shared.stop.swap(true, Ordering::AcqRel) {
            if let Ok(done) = self.stopped.lock() {
                let _ = done.recv_timeout(Duration::from_secs(2));
            }
        }
    }
}
fn set_status(shared: &Shared, lease: Option<Lease>, error: Option<String>) {
    if let Ok(mut s) = shared.current.lock() {
        *s = Status {
            device_id: lease.map(|l| l.device.to_string()),
            expected: lease.map(|l| l.written.unwrap_or(l.baseline)),
            error,
        };
    }
}

fn desired_mode(engine: &Engine) -> Option<bool> {
    if !engine.enabled.load(Ordering::Acquire) || !engine.running.load(Ordering::Acquire) {
        return None;
    }
    let prefs = engine.prefs.read().ok()?;
    let front = engine.frontmost.read().ok()?;
    let active = prefs.active(&front.bundle);
    (!active.bypass_scroll)
        .then_some(active.wheel.hardware_hires)
        .flatten()
}

fn restore(lease: Lease) -> Result<(), String> {
    if let Some((expected, baseline)) = lease.transition(None) {
        logitech_link::hi_res_guarded(lease.device, Some(baseline), Some(expected))?;
    }
    Ok(())
}

fn run(shared: &Shared, engine: &Engine) {
    let mut lease: Option<Lease> = None;
    let mut err = None;
    while !shared.stop.load(Ordering::Acquire) {
        let target = shared.target.load(Ordering::Acquire);
        if lease.is_some_and(|l| l.device != target) {
            if let Some(old) = lease {
                match restore(old) {
                    Err(e) if e == logitech_link::LINK_BUSY => {
                        // 还没有向设备发命令；保留旧设备的还原责任，不能接管下一台。
                        thread::sleep(Duration::from_millis(240));
                        continue;
                    }
                    result => {
                        lease = None;
                        err = result.err();
                    }
                }
            }
            set_status(shared, None, err.clone());
        }
        if target != 0 && lease.is_none() {
            match logitech_link::hi_res(target, None) {
                Ok(current) => {
                    lease = Some(Lease {
                        device: target,
                        baseline: current.enabled,
                        written: None,
                    });
                    err = None;
                    set_status(shared, lease, None);
                }
                Err(e) if e == logitech_link::LINK_BUSY => {}
                Err(e) => {
                    let _ = shared.target.compare_exchange(
                        target,
                        0,
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    );
                    set_status(shared, None, Some(e));
                }
            }
        }
        if let Some(l) = &mut lease {
            let epoch = engine.epoch.load(Ordering::Acquire);
            let desired = desired_mode(engine);
            if let Some((expected, next)) = l.transition(desired) {
                let still_current = || {
                    !shared.stop.load(Ordering::Acquire)
                        && shared.target.load(Ordering::Acquire) == target
                        && engine.epoch.load(Ordering::Acquire) == epoch
                        && desired_mode(engine) == desired
                };
                match logitech_link::hi_res_if_current(l.device, next, expected, still_current) {
                    Ok(Some(_)) => {
                        l.written = (next != l.baseline).then_some(next);
                        set_status(shared, lease, None);
                    }
                    Ok(None) => {}
                    Err(e) if e == logitech_link::LINK_BUSY => {
                        // 拇指轮试用等只读会话暂时占用；下一轮重新取当前应用规则。
                    }
                    Err(e) => {
                        let _ = shared.target.compare_exchange(
                            target,
                            0,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                        // 外部已更改或设备不响应时停止接管，不争抢或盲目重试写入。
                        lease = None;
                        set_status(shared, None, Some(e));
                    }
                }
            }
        }
        thread::sleep(Duration::from_millis(240));
    }
    if let Some(l) = lease {
        let deadline = Instant::now() + Duration::from_millis(700);
        let result = retry_preflight_busy(
            || restore(l),
            || {
                if Instant::now() >= deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(25));
                true
            },
        );
        set_status(shared, None, result.err());
    }
}

/// 只有明确尚未发送任何设备命令的忙状态可重试。
fn retry_preflight_busy<T>(
    mut operation: impl FnMut() -> Result<T, String>,
    mut may_retry: impl FnMut() -> bool,
) -> Result<T, String> {
    loop {
        match operation() {
            Err(e) if e == logitech_link::LINK_BUSY && may_retry() => {}
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_opted_in_baseline_until_overridden_and_restores_on_exit() {
        let mut l = Lease {
            device: 42,
            baseline: false,
            written: None,
        };
        assert_eq!(l.transition(None), None);
        assert_eq!(l.transition(Some(true)), Some((false, true)));
        l.written = Some(true);
        assert_eq!(l.transition(Some(true)), None);
        assert_eq!(l.transition(None), Some((true, false)));
        let l = Lease {
            device: 7,
            baseline: true,
            written: Some(false),
        };
        assert_eq!(l.transition(None), Some((false, true)));
    }
    #[test]
    fn restore_retries_preflight_contention_but_not_errors_after_io() {
        let mut outcomes = [Err(logitech_link::LINK_BUSY.into()), Ok(7)].into_iter();
        assert_eq!(
            retry_preflight_busy(|| outcomes.next().unwrap(), || true),
            Ok(7)
        );
        let rejected = retry_preflight_busy::<()>(
            || Err("Device state changed".into()),
            || panic!("must not retry a real device error"),
        );
        assert_eq!(rejected.unwrap_err(), "Device state changed");
        let mut attempts = 0;
        let _ = retry_preflight_busy::<()>(
            || {
                attempts += 1;
                Err(logitech_link::LINK_BUSY.into())
            },
            || false,
        );
        assert_eq!(attempts, 1);
    }
}
