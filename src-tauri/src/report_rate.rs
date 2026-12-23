//! 按用户选中的 HID 鼠标统计输入报告时间，关闭后不保留测量数据。

use crate::devices;
use serde::Serialize;
use std::{
    ffi::c_void,
    sync::atomic::{AtomicBool, Ordering},
};
/// 三秒采样最多统计的相邻报告间隔数；达到上限后保留同一批样本。
const MAX_INTERVALS: usize = 32_000;

type Device = *const c_void;
type Cf = *const c_void;
type Value = extern "C" fn(*mut c_void, i32, *mut c_void, Cf);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDDeviceOpen(device: Device, options: u32) -> i32;
    fn IOHIDDeviceClose(device: Device, options: u32) -> i32;
    fn IOHIDDeviceScheduleWithRunLoop(device: Device, run: *mut c_void, mode: Cf);
    fn IOHIDDeviceUnscheduleFromRunLoop(device: Device, run: *mut c_void, mode: Cf);
    fn IOHIDDeviceRegisterInputValueCallback(
        device: Device,
        callback: Option<Value>,
        context: *mut c_void,
    );
    fn IOHIDValueGetElement(value: Cf) -> Cf;
    fn IOHIDValueGetTimeStamp(value: Cf) -> u64;
    fn IOHIDElementGetUsagePage(element: Cf) -> u32;
    fn IOHIDElementGetUsage(element: Cf) -> u32;
    fn IOHIDElementIsRelative(element: Cf) -> u8;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRunLoopGetCurrent() -> *mut c_void;
    fn CFRunLoopRunInMode(mode: Cf, seconds: f64, one: bool) -> i32;
    static kCFRunLoopDefaultMode: Cf;
}

#[repr(C)]
struct Timebase {
    numer: u32,
    denom: u32,
}
extern "C" {
    fn mach_timebase_info(value: *mut Timebase) -> i32;
}

/// 每次只进行一次测量；不会独占鼠标也不会发送命令给设备。
static BUSY: AtomicBool = AtomicBool::new(false);

struct ReleaseBusy;
impl Drop for ReleaseBusy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

#[derive(Default)]
struct Counts {
    reports: u32,
    first: u64,
    last: u64,
    intervals: Vec<u64>,
}

impl Counts {
    /// 合并同时间戳的 X/Y 回调；间隔与平均频率使用同一批报告。
    fn add(&mut self, t: u64) {
        if t == 0 || t <= self.last || self.intervals.len() >= MAX_INTERVALS {
            return;
        }
        if self.reports == 0 {
            self.first = t;
        } else {
            self.intervals.push(t - self.last);
        }
        self.last = t;
        self.reports = self.reports.saturating_add(1);
    }

    /// 以第一份到最后一份报告的时间为分母，不把开头、收尾静止时间算入。
    fn result(&mut self, scale: f64) -> Option<Reading> {
        let elapsed = self.last.checked_sub(self.first)? as f64 * scale;
        if self.reports < 10 || elapsed < 250_000_000.0 || !elapsed.is_finite() {
            return None;
        }
        self.intervals.sort_unstable();
        let at = |pct: usize| {
            let rank = (pct * self.intervals.len()).div_ceil(100);
            self.intervals[rank - 1] as f64 * scale / 1e6
        };
        Some(Reading {
            reports: self.reports,
            hz: f64::from(self.reports - 1) * 1e9 / elapsed,
            interval_p50_ms: at(50),
            interval_p95_ms: at(95),
        })
    }
}

/// 实测运动报告数、平均频率和间隔分位；不是硬件支持上限。
#[derive(Serialize)]
pub(crate) struct Reading {
    reports: u32,
    hz: f64,
    interval_p50_ms: f64,
    interval_p95_ms: f64,
}

extern "C" fn on_value(context: *mut c_void, code: i32, _: *mut c_void, value: Cf) {
    if code != 0 || context.is_null() || value.is_null() {
        return;
    }
    // 复合 HID 的键盘及其他集合不采样，只统计鼠标相对 X/Y 的时间戳。
    unsafe {
        let item = IOHIDValueGetElement(value);
        if !item.is_null()
            && IOHIDElementGetUsagePage(item) == 1
            && matches!(IOHIDElementGetUsage(item), 0x30 | 0x31)
            && IOHIDElementIsRelative(item) != 0
        {
            (*context.cast::<Counts>()).add(IOHIDValueGetTimeStamp(value));
        }
    }
}

/// 读取三秒设备报告；没有充分的运动数据时不返回估算值。
pub(crate) fn measure(id: u64) -> Result<Reading, String> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("A measurement is already running".into());
    }
    let _guard = ReleaseBusy;
    devices::with_devices(|rows| {
        // 容器持有设备的整个绑定周期；先解除回调再释放测量缓冲。
        unsafe {
            let device = rows
                .into_iter()
                .find(|d| {
                    !d.is_null() && devices::is_mouse(*d) && devices::registry_id(*d) == Some(id)
                })
                .ok_or("Mouse disconnected or not found")?;
            let mut counts = Counts {
                intervals: Vec::with_capacity(MAX_INTERVALS),
                ..Counts::default()
            };
            let mut scale = Timebase { numer: 0, denom: 0 };
            if mach_timebase_info(&mut scale) != 0 || scale.numer == 0 || scale.denom == 0 {
                return Err("HID time base unavailable".into());
            }
            let code = IOHIDDeviceOpen(device, 0);
            if code != 0 {
                return Err(format!(
                    "Could not open mouse for read-only sampling (0x{:08x})",
                    code as u32
                ));
            }
            let run = CFRunLoopGetCurrent();
            IOHIDDeviceRegisterInputValueCallback(
                device,
                Some(on_value),
                (&mut counts as *mut Counts).cast(),
            );
            IOHIDDeviceScheduleWithRunLoop(device, run, kCFRunLoopDefaultMode);
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 3.0, false);
            IOHIDDeviceUnscheduleFromRunLoop(device, run, kCFRunLoopDefaultMode);
            IOHIDDeviceRegisterInputValueCallback(device, None, std::ptr::null_mut());
            IOHIDDeviceClose(device, 0);
            counts.result(f64::from(scale.numer) / f64::from(scale.denom))
                .ok_or_else(|| "Not enough mouse reports. Keep moving the selected mouse during the measurement; macOS input permissions may also affect reporting.".into())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 固定节拍的频率与间隔一致，忽略原值为零、倒序及重复时间戳。
    #[test]
    fn rate_uses_report_intervals() {
        let mut c = Counts::default();
        assert!(c.result(1.0).is_none());
        for i in 1..=501 {
            c.add(i * 1_000_000);
        }
        c.add(0);
        c.add(3);
        c.add(501_000_000);
        let r = c.result(1.0).unwrap();
        assert_eq!(r.reports, 501);
        assert!((r.hz - 1000.0).abs() < 1e-9);
        assert_eq!((r.interval_p50_ms, r.interval_p95_ms), (1.0, 1.0));
    }

    /// 周期性停顿拉高尾部间隔；不应把平均频率误认为设备标称值。
    #[test]
    fn report_latency_exposes_intermittent_gaps() {
        let mut c = Counts::default();
        let mut stamp = 1;
        c.add(stamp);
        for i in 1..=300 {
            stamp += if i % 4 == 0 { 4_000_000 } else { 1_000_000 };
            c.add(stamp);
        }
        let r = c.result(1.0).unwrap();
        assert!(r.hz < 600.);
        assert_eq!((r.interval_p50_ms, r.interval_p95_ms), (1.0, 4.0));
    }
}
