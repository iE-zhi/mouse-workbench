//! 基于可访问性命中测试置前窗口，不生成点击或直接切换应用。
use crate::platform::{self, Engine};
use std::{
    ffi::{c_char, c_void, CStr},
    ptr,
    sync::{
        atomic::Ordering,
        mpsc::{self, SyncSender},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
type Cf = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateSystemWide() -> Cf;
    fn AXUIElementCopyElementAtPosition(app: Cf, x: f32, y: f32, out: *mut Cf) -> i32;
    fn AXUIElementCopyAttributeValue(element: Cf, attribute: Cf, out: *mut Cf) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Cf, timeout: f32) -> i32;
    fn AXUIElementPerformAction(element: Cf, action: Cf) -> i32;
    fn AXUIElementGetTypeID() -> usize;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringCreateWithCString(allocator: Cf, value: *const c_char, encoding: u32) -> Cf;
    fn CFGetTypeID(value: Cf) -> usize;
    fn CFEqual(a: Cf, b: Cf) -> u8;
    fn CFRelease(value: Cf);
}

struct Owned(Cf);
impl Owned {
    fn new(raw: Cf) -> Option<Self> {
        (!raw.is_null()).then(|| Self(raw))
    }
    fn string(value: &CStr) -> Option<Self> {
        Self::new(unsafe { CFStringCreateWithCString(ptr::null(), value.as_ptr(), 0x0800_0100) })
    }
    fn attribute(&self, name: &Self) -> Option<Self> {
        let mut out = ptr::null();
        let status = unsafe { AXUIElementCopyAttributeValue(self.0, name.0, &mut out) };
        let result = Self::new(out);
        if status == 0 {
            result
        } else {
            None
        }
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.0);
        }
    }
}

/// 过时任务直接丢弃，不在鼠标移动之后激活旧窗口。
pub(crate) struct Request {
    pub(crate) x: f64,
    pub(crate) y: f64,
    pub(crate) epoch: u64,
    pub(crate) since: Instant,
}

impl Request {
    /// 排队期间暂停引擎、按鼠标或换应用，都不再把窗口提到前面。
    fn still_valid(&self, now: Instant, epoch: u64, buttons: u8, can_dispatch: bool) -> bool {
        can_dispatch
            && buttons == 0
            && self.epoch == epoch
            && now
                .checked_duration_since(self.since)
                .is_some_and(|age| age <= Duration::from_millis(160))
    }

    fn near_pointer(&self, point: (f64, f64)) -> bool {
        let dx = self.x - point.0;
        let dy = self.y - point.1;
        dx * dx + dy * dy <= 144.0
    }
}

struct Ax {
    desktop: Owned,
    window: Owned,
    role: Owned,
    raise: Owned,
}

impl Ax {
    fn new() -> Option<Self> {
        let desktop = Owned::new(unsafe { AXUIElementCreateSystemWide() })?;
        // 限制挂起应用对 AX 工作线程的占用；滚轮处理不在这个线程。
        if unsafe { AXUIElementSetMessagingTimeout(desktop.0, 0.04) } != 0 {
            return None;
        }
        Some(Self {
            desktop,
            window: Owned::string(c"AXWindow")?,
            role: Owned::string(c"AXRole")?,
            raise: Owned::string(c"AXRaise")?,
        })
    }

    fn window_at(&self, x: f64, y: f64) -> Option<Owned> {
        if !x.is_finite() || !y.is_finite() {
            return None;
        }
        let mut out = ptr::null();
        let status = unsafe {
            AXUIElementCopyElementAtPosition(self.desktop.0, x as f32, y as f32, &mut out)
        };
        let hit = Owned::new(out)?;
        if status != 0 {
            return None;
        }
        if let Some(role) = hit.attribute(&self.role) {
            if unsafe { CFEqual(role.0, self.window.0) } != 0 {
                return Some(hit);
            }
        }
        let window = hit.attribute(&self.window)?;
        if unsafe { CFGetTypeID(window.0) == AXUIElementGetTypeID() } {
            Some(window)
        } else {
            None
        }
    }
}

/// 独立的、容量一的 AX 队列；窗口查询失败不吞掉滚轮输入。
pub(crate) fn start(engine: Arc<Engine>) -> SyncSender<Request> {
    let (tx, rx) = mpsc::sync_channel::<Request>(1);
    thread::spawn(move || {
        let mut ax = None;
        while let Ok(request) = rx.recv() {
            let valid = || {
                request.still_valid(
                    Instant::now(),
                    engine.epoch.load(Ordering::Acquire),
                    engine.physical_buttons.load(Ordering::Acquire),
                    engine.enabled.load(Ordering::Acquire)
                        && engine.running.load(Ordering::Acquire)
                        && !engine.sleeping.load(Ordering::Acquire),
                )
            };
            if !valid() || !platform::trusted() {
                continue;
            }
            if ax.is_none() {
                ax = Ax::new();
            }
            let Some(ctx) = &ax else {
                continue;
            };
            if let Some(window) = ctx.window_at(request.x, request.y).filter(|_| {
                valid() && platform::current_pointer().is_some_and(|p| request.near_pointer(p))
            }) {
                unsafe {
                    AXUIElementPerformAction(window.0, ctx.raise.0);
                }
            }
        }
    });
    tx
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raise_requires_current_pointer_near_scroll_origin() {
        let hit = Request {
            x: -40.0,
            y: 80.0,
            epoch: 1,
            since: Instant::now(),
        };
        assert!(hit.near_pointer((-40.0, 92.0)));
        assert!(!hit.near_pointer((-28.0, 81.0)));
        assert!(!hit.near_pointer((f64::NAN, 80.0)));
    }
    #[test]
    fn queued_raise_expires_after_click_or_input_session_change() {
        let origin = Instant::now();
        let request = Request {
            x: 10.,
            y: 20.,
            epoch: 13,
            since: origin,
        };
        let now = origin + Duration::from_millis(15);
        assert!(request.still_valid(now, 13, 0, true));
        assert!(!request.still_valid(now, 13, 1, true));
        assert!(!request.still_valid(now, 14, 0, true));
        assert!(!request.still_valid(now, 13, 0, false));
        assert!(!request.still_valid(origin + Duration::from_millis(161), 13, 0, true));
    }
}
