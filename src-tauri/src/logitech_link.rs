//! 系统已连接的 USB / Bluetooth 直连 HID++ 操作。只有用户显式选择匹配的 Logitech 接口才打开设备。

use crate::{
    devices, hidpp, logitech_battery, logitech_controls, logitech_keyboard, logitech_profiles,
    logitech_rate, logitech_wheel,
};
use serde::Serialize;
use std::{
    cell::UnsafeCell,
    ffi::c_void,
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
};
type Cf = *const c_void;
type Mut = *mut c_void;
type Report = extern "C" fn(Mut, i32, Mut, i32, u32, *mut u8, isize, u64);

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDDeviceCopyMatchingElements(device: Cf, matching: Cf, options: u32) -> Cf;
    fn IOHIDElementGetReportID(element: Cf) -> u32;
    fn IOHIDElementGetType(element: Cf) -> u32;
    fn IOHIDDeviceOpen(device: Cf, options: u32) -> i32;
    fn IOHIDDeviceClose(device: Cf, options: u32) -> i32;
    fn IOHIDDeviceSetReport(device: Cf, kind: i32, id: isize, bytes: *const u8, size: isize)
        -> i32;
    fn IOHIDDeviceScheduleWithRunLoop(device: Cf, run: Mut, mode: Cf);
    fn IOHIDDeviceUnscheduleFromRunLoop(device: Cf, run: Mut, mode: Cf);
    fn IOHIDDeviceRegisterInputReportWithTimeStampCallback(
        device: Cf,
        bytes: *mut u8,
        size: isize,
        callback: Option<Report>,
        ctx: Mut,
    );
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: Cf) -> isize;
    fn CFArrayGetValueAtIndex(array: Cf, index: isize) -> Cf;
    fn CFRelease(value: Cf);
    fn CFRunLoopGetCurrent() -> Mut;
    fn CFRunLoopRunInMode(mode: Cf, seconds: f64, one: bool) -> i32;
    fn CFRunLoopStop(run: Mut);
    static kCFRunLoopDefaultMode: Cf;
}

#[derive(Serialize)]
pub(crate) struct Adapter {
    device_id: String,
    product: String,
    transport: Transport,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReceiverKind {
    Bolt,
    Unifying,
    Unclassified,
}

#[derive(Serialize)]
struct Receiver {
    product_id: u64,
    kind: ReceiverKind,
}

#[derive(Serialize)]
pub(crate) struct Inventory {
    direct: Vec<Adapter>,
    receivers: Vec<Receiver>,
    other_interfaces: u32,
}

fn receiver_kind(pid: u64, name: &str) -> Option<ReceiverKind> {
    match pid {
        0xc548 => Some(ReceiverKind::Bolt),
        0xc52b | 0xc532 => Some(ReceiverKind::Unifying),
        p if (0xc500..0xc600).contains(&p)
            || ["receiver", "dongle", "unifying", "bolt"]
                .into_iter()
                .any(|w| name.contains(w)) =>
        {
            Some(ReceiverKind::Unclassified)
        }
        _ => None,
    }
}

struct Found {
    id: u64,
    name: String,
    transport: Transport,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Transport {
    Usb,
    Bluetooth,
}

fn direct_transport(name: &str) -> Option<Transport> {
    match name {
        "USB" => Some(Transport::Usb),
        "Bluetooth" | "Bluetooth Low Energy" | "BluetoothLowEnergy" => Some(Transport::Bluetooth),
        _ => None,
    }
}

unsafe fn identify(device: Cf) -> Option<Found> {
    if device.is_null() || devices::number(device, c"VendorID") != 0x046d {
        return None;
    }
    let transport = direct_transport(&devices::string(device, c"Transport"))?;
    let pid = devices::number(device, c"ProductID");
    let name = devices::string(device, c"Product");
    let lower = name.to_ascii_lowercase();
    // 接收器不作为直连端打开，设备识别本身不发协议命令。
    if pid == 0 || name.is_empty() || receiver_kind(pid, &lower).is_some() {
        return None;
    }
    let id = devices::registry_id(device)?;
    let elements = IOHIDDeviceCopyMatchingElements(device, ptr::null(), 0);
    if elements.is_null() {
        return None;
    }
    let mut input = false;
    let mut output = false;
    let count = CFArrayGetCount(elements);
    if (0..=4096).contains(&count) {
        for i in 0..count {
            let el = CFArrayGetValueAtIndex(elements, i);
            if el.is_null() || IOHIDElementGetReportID(el) != 0x11 {
                continue;
            }
            match IOHIDElementGetType(el) {
                1..=4 => input = true,
                129 => output = true,
                _ => {}
            }
        }
    }
    CFRelease(elements);
    (input && output).then_some(Found {
        id,
        name,
        transport,
    })
}

/// 只读取连接接口和描述符，不打开设备。
pub(crate) fn scan() -> Result<Inventory, String> {
    devices::with_devices(|rows| {
        let mut direct = Vec::new();
        let mut receivers = std::collections::BTreeMap::new();
        let mut other_interfaces = 0_u32;
        for device in rows {
            unsafe {
                if device.is_null() || devices::number(device, c"VendorID") != 0x046d {
                    continue;
                }
                let pid = devices::number(device, c"ProductID");
                let name = devices::string(device, c"Product").to_ascii_lowercase();
                if devices::string(device, c"Transport") == "USB" {
                    if let Some(kind) = receiver_kind(pid, &name) {
                        receivers.insert(pid, kind);
                        continue;
                    }
                }
                if let Some(f) = identify(device) {
                    if direct.len() < 32 {
                        direct.push(Adapter {
                            device_id: f.id.to_string(),
                            product: f.name,
                            transport: f.transport,
                        });
                    }
                } else {
                    other_interfaces = other_interfaces.saturating_add(1);
                }
            }
        }
        Ok(Inventory {
            direct,
            receivers: receivers
                .into_iter()
                .map(|(product_id, kind)| Receiver { product_id, kind })
                .collect(),
            other_interfaces,
        })
    })
}

struct Callback {
    req: Option<hidpp::Request>,
    reply: Option<Result<[u8; 16], u8>>,
    run: Mut,
    transport: Transport,
    thumb: Option<(u8, ThumbSample)>,
    thumb_stream: Option<ThumbStream>,
}

/// USB 要求驱动提供完整 Report；蓝牙允许由系统单独传入 ID。
fn report_bytes(id: u32, wire: &[u8], transport: Transport) -> Option<([u8; 20], usize)> {
    let count = match id {
        0x10 => 7,
        0x11 => 20,
        _ => return None,
    };
    let mut report = [0; 20];
    if wire.len() == count && wire[0] == id as u8 {
        report[..count].copy_from_slice(wire);
    } else if transport == Transport::Bluetooth && wire.len() + 1 == count {
        report[0] = id as u8;
        report[1..count].copy_from_slice(wire);
    } else {
        return None;
    }
    Some((report, count))
}

/// 回调收到的位移及单调时刻，不记录其他输入。
pub(crate) struct ThumbMotion {
    pub(crate) delta: i16,
    pub(crate) observed: std::time::Instant,
    pub(crate) sequence: u32,
    pub(crate) epoch: u64,
}

struct ThumbStream {
    index: u8,
    sender: std::sync::mpsc::SyncSender<ThumbMotion>,
    epoch: Arc<AtomicU64>,
    sequence: u32,
    dropped: u32,
}

impl ThumbStream {
    /// 仅统计本机队列溢出；不能推断蓝牙或 USB 链路是否丢报。
    fn ingest(&mut self, report: &[u8], observed: std::time::Instant) {
        let Some(delta) = thumb_delta(self.index, report) else {
            return;
        };
        self.sequence = self.sequence.wrapping_add(1);
        if self
            .sender
            .try_send(ThumbMotion {
                delta,
                observed,
                sequence: self.sequence,
                epoch: self.epoch.load(Ordering::Acquire),
            })
            .is_err()
        {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
}

#[cfg(test)]
#[test]
fn thumb_queue_reports_loss_and_preserves_sequence_gap() {
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    let epoch = Arc::new(AtomicU64::new(30));
    let mut stream = ThumbStream {
        index: 9,
        sender,
        epoch: Arc::clone(&epoch),
        sequence: 0,
        dropped: 0,
    };
    let now = std::time::Instant::now();
    let report = [0x10, 0xff, 9, 0, 0, 27, 0];
    stream.ingest(&report, now);
    stream.ingest(&report, now);
    stream.ingest(&[0x10, 0xff, 8, 0, 0, 27, 0], now);
    epoch.store(31, Ordering::Release);
    let queued = receiver.try_recv().unwrap();
    assert_eq!((queued.sequence, queued.epoch), (1, 30));
    stream.ingest(&report, now);
    let queued = receiver.try_recv().unwrap();
    assert_eq!((queued.sequence, queued.epoch), (3, 31));
    assert_eq!(stream.dropped, 1);
}

/// 仅统计来自已识别拇指轮功能的运动报告，不保存完整报文。
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub(crate) struct ThumbSample {
    negative: u16,
    positive: u16,
    /// 相对位移的设备单位；不能当成整行数。
    displacement: i32,
}

impl ThumbSample {
    /// 匹配直连地址、特性索引和异步旋转事件；响应、其他功能和零位移不计入。
    fn ingest(&mut self, index: u8, report: &[u8]) {
        if u32::from(self.positive) + u32::from(self.negative) >= 1000 {
            return;
        }
        let Some(delta) = thumb_delta(index, report) else {
            return;
        };
        match delta.cmp(&0) {
            std::cmp::Ordering::Less => self.negative += 1,
            std::cmp::Ordering::Greater => self.positive += 1,
            std::cmp::Ordering::Equal => return,
        }
        self.displacement += i32::from(delta);
    }
}

/// 从选定功能的异步通知提取有符号位移。
fn thumb_delta(index: u8, report: &[u8]) -> Option<i16> {
    if !matches!(
        (report.first(), report.len()),
        (Some(0x10), 7) | (Some(0x11), 20)
    ) || report[1] != 0xff
        || report[2] != index
        || report[3] != 0
    {
        return None;
    }
    let delta = i16::from_be_bytes([report[4], report[5]]);
    (delta != 0).then_some(delta)
}

extern "C" fn receive(
    ctx: Mut,
    status: i32,
    _: Mut,
    _: i32,
    id: u32,
    buffer: *mut u8,
    len: isize,
    _: u64,
) {
    if status != 0
        || ctx.is_null()
        || buffer.is_null()
        || !matches!((id, len), (0x10, 6 | 7) | (0x11, 19 | 20))
    {
        return;
    }
    // 仅相同线程读取回调缓冲，按精确报文长度处理。
    unsafe {
        let state = &mut *ctx.cast::<Callback>();
        let bytes = std::slice::from_raw_parts(buffer, len as usize);
        let Some((report, count)) = report_bytes(id, bytes, state.transport) else {
            return;
        };
        if let Some((index, sample)) = &mut state.thumb {
            sample.ingest(*index, &report[..count]);
        }
        if let Some(stream) = &mut state.thumb_stream {
            stream.ingest(&report[..count], std::time::Instant::now());
        }
        let Some(req) = state.req else { return };
        state.reply = match req.matches(&report[..count]) {
            hidpp::Match::Unrelated => return,
            hidpp::Match::Error(code) => Some(Err(code)),
            hidpp::Match::Response(p) => Some(Ok(p)),
        };
        CFRunLoopStop(state.run);
    }
}

static BUSY: AtomicBool = AtomicBool::new(false);
/// 只有尚未开始事务的本机忙状态可排队重试。
pub(crate) const LINK_BUSY: &str = "A HID++ probe is running";
struct Busy;
impl Drop for Busy {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}

type Exchange<'a> = dyn FnMut(hidpp::Request) -> Result<[u8; 16], String> + 'a;

pub(crate) fn probe(id: u64) -> Result<Vec<hidpp::Feature>, String> {
    with_link(id, |send| hidpp::probe(send))
}

pub(crate) fn dpi(id: u64, target: Option<u16>) -> Result<hidpp::Dpi, String> {
    with_link(id, |send| hidpp::dpi_control(send, target))
}

pub(crate) fn controls(
    id: u64,
    change: Option<logitech_controls::Change>,
) -> Result<logitech_controls::Controls, String> {
    with_link(id, |send| logitech_controls::run(send, change))
}

/// 在已选直连的单个事务内查询或应用扩展 DPI。
pub(crate) fn extended_dpi(
    id: u64,
    desired: Option<hidpp::ExtendedDpiChange>,
) -> Result<hidpp::ExtendedDpi, String> {
    with_link(id, |send| hidpp::extended_dpi(send, desired))
}

pub(crate) fn battery(id: u64) -> Result<logitech_battery::Battery, String> {
    with_link(id, |send| logitech_battery::read(send))
}

pub(crate) fn rate(id: u64, target: Option<u16>) -> Result<logitech_rate::Rate, String> {
    with_link(id, |send| logitech_rate::run(send, target))
}

pub(crate) fn smartshift(
    id: u64,
    change: Option<logitech_wheel::SmartChange>,
) -> Result<logitech_wheel::SmartShift, String> {
    with_link(id, |send| logitech_wheel::smartshift(send, change))
}
pub(crate) fn toggle_smartshift(
    id: u64,
    allowed: impl FnOnce() -> bool,
) -> Result<logitech_wheel::SmartShift, String> {
    with_link(id, |send| logitech_wheel::toggle_smartshift(send, allowed))
}

pub(crate) fn hi_res(id: u64, target: Option<bool>) -> Result<logitech_wheel::HiRes, String> {
    with_link(id, |send| logitech_wheel::high_resolution(send, target))
}

pub(crate) fn hi_res_guarded(
    id: u64,
    target: Option<bool>,
    expected: Option<bool>,
) -> Result<logitech_wheel::HiRes, String> {
    with_link(id, |send| {
        logitech_wheel::high_resolution_guarded(send, target, expected)
    })
}

/// 持有同一设备事务直至读取、当前规则检查、写入和回读结束。
pub(crate) fn hi_res_if_current(
    id: u64,
    target: bool,
    expected: bool,
    is_current: impl FnOnce() -> bool,
) -> Result<Option<logitech_wheel::HiRes>, String> {
    with_link(id, |send| {
        logitech_wheel::high_resolution_if_current(send, Some(target), Some(expected), is_current)
    })
}

pub(crate) fn keyboard(
    id: u64,
    control: logitech_keyboard::Control,
    target: Option<u8>,
) -> Result<logitech_keyboard::Reading, String> {
    with_link(id, |send| logitech_keyboard::run(send, control, target))
}

pub(crate) fn thumb(id: u64, invert: Option<bool>) -> Result<logitech_wheel::Thumb, String> {
    with_link(id, |send| logitech_wheel::thumb(send, invert))
}

pub(crate) fn thumb_standard(id: u64) -> Result<logitech_wheel::Thumb, String> {
    with_link(id, |send| logitech_wheel::thumb_standard(send))
}

/// 只观察已主动配置为 HID++ 输出的拇指轮两秒。不更改设备路由或发送系统手势。
pub(crate) fn sample_thumb(id: u64) -> Result<ThumbSample, String> {
    with_session(id, |wire, state| {
        let index = thumb_report_index(wire)?;
        // 回调同线程，只在独占采样期间访问这一符合条件的功能。
        unsafe {
            (*state).thumb = Some((index, ThumbSample::default()));
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 2.0, false);
            (*state)
                .thumb
                .take()
                .map(|(_, v)| v)
                .ok_or("Thumbwheel capture was interrupted".into())
        }
    })
}

/// 只使用已经选定的独立设备报告模式。
fn thumb_report_index(wire: &mut Exchange<'_>) -> Result<u8, String> {
    let root = wire(hidpp::Request::feature(0x2150, 0))?;
    let index = root[0];
    if index == 0 || index == 0xff || root[1] & 0xe0 != 0 {
        return Err("This mouse does not advertise a thumb wheel".into());
    }
    if wire(hidpp::Request::setting(index, 1, 9, &[]))?[0] != 1 {
        return Err("Thumbwheel is using native scrolling; no separate HID++ motion can be sampled in this mode".into());
    }
    Ok(index)
}

/// 有界观察会话，允许停止；不更改设备路由。动作仅由上层对新鲜报告决定。
pub(crate) fn stream_thumb(
    id: u64,
    epoch: Arc<AtomicU64>,
    mut active: impl FnMut() -> bool,
    mut deliver: impl FnMut(ThumbMotion),
) -> Result<u32, String> {
    use std::time::{Duration, Instant};
    with_session(id, |wire, state| {
        let index = thumb_report_index(wire)?;
        let (tx, rx) = std::sync::mpsc::sync_channel(32);
        let deadline = Instant::now() + Duration::from_secs(20);
        unsafe {
            (*state).thumb_stream = Some(ThumbStream {
                index,
                sender: tx,
                epoch,
                sequence: 0,
                dropped: 0,
            });
        }
        while active() && Instant::now() < deadline {
            unsafe {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.025, true);
            }
            for motion in rx.try_iter().take(32) {
                if !active() {
                    break;
                }
                deliver(motion);
            }
        }
        Ok(unsafe {
            (*state)
                .thumb_stream
                .take()
                .map_or(0, |stream| stream.dropped)
        })
    })
}

pub(crate) fn profiles(
    id: u64,
    target: Option<u16>,
    mode: Option<bool>,
) -> Result<logitech_profiles::Status, String> {
    with_link(id, |send| logitech_profiles::run(send, target, mode))
}

fn with_link<T>(
    id: u64,
    transaction: impl FnOnce(&mut Exchange<'_>) -> Result<T, String>,
) -> Result<T, String> {
    with_session(id, |send, _| transaction(send))
}

/// 独占应用内的直连事务。状态指针只能在当前线程、回调仍注册期间使用。
fn with_session<T>(
    id: u64,
    transaction: impl FnOnce(&mut Exchange<'_>, *mut Callback) -> Result<T, String>,
) -> Result<T, String> {
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err(LINK_BUSY.into());
    }
    let _guard = Busy;
    devices::with_devices(|rows| unsafe {
        let (device, transport) = rows
            .into_iter()
            .find_map(|device| {
                let found = identify(device)?;
                (found.id == id).then_some((device, found.transport))
            })
            .ok_or("A matching direct Logitech USB/Bluetooth HID++ interface was not found")?;
        if IOHIDDeviceOpen(device, 0) != 0 {
            return Err("macOS would not open the interface; permissions were not changed".into());
        }
        let run = CFRunLoopGetCurrent();
        let state = UnsafeCell::new(Callback {
            req: None,
            reply: None,
            run,
            transport,
            thumb: None,
            thumb_stream: None,
        });
        let state_ptr = state.get();
        let mut buffer = [0u8; 64];
        IOHIDDeviceRegisterInputReportWithTimeStampCallback(
            device,
            buffer.as_mut_ptr(),
            64,
            Some(receive),
            state_ptr.cast(),
        );
        IOHIDDeviceScheduleWithRunLoop(device, run, kCFRunLoopDefaultMode);
        let mut exchange = |req: hidpp::Request| {
            // 不跨 CFRunLoop 调用保留可变引用；回调只在本线程访问 UnsafeCell。
            (*state_ptr).reply = None;
            (*state_ptr).req = Some(req);
            // 发送内部知晓的公开 HID++ 功能请求，界面不能提供原始报文。
            let code = IOHIDDeviceSetReport(
                device,
                1,
                0x11,
                req.report.as_ptr(),
                req.report.len() as isize,
            );
            if code != 0 {
                (*state_ptr).req = None;
                return Err(format!("HID report send failed (0x{:08x})", code as u32));
            }
            let timeout = if transport == Transport::Bluetooth {
                0.40
            } else {
                0.20
            };
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, timeout, false);
            (*state_ptr).req = None;
            match (*state_ptr).reply.take() {
                Some(Ok(p)) => Ok(p),
                Some(Err(code)) => Err(format!("Device rejected feature query (0x{code:02x})")),
                None => Err("No matching HID++ response".into()),
            }
        };
        let marker = (id as u8) ^ 0xa7;
        let result = match exchange(hidpp::Request::ping(marker)) {
            Ok(p) if hidpp::Request::valid_ping(p, marker) => transaction(&mut exchange, state_ptr),
            Ok(_) => Err("Could not verify the Logitech HID++ 2.x direct endpoint".into()),
            Err(e) => Err(format!("HID++ version check failed: {e}")),
        };
        IOHIDDeviceUnscheduleFromRunLoop(device, run, kCFRunLoopDefaultMode);
        IOHIDDeviceRegisterInputReportWithTimeStampCallback(
            device,
            buffer.as_mut_ptr(),
            64,
            None,
            ptr::null_mut(),
        );
        IOHIDDeviceClose(device, 0);
        result
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 拇指轮采样只接受选择的异步功能；普通鼠标报文、回复、其他设备地址均忽略。
    #[test]
    fn thumb_observer_excludes_responses_and_unrelated_reports() {
        let mut s = ThumbSample::default();
        for report in [
            [0x10, 0xff, 7, 0, 0xff, 0xfd, 0],
            [0x10, 0xff, 7, 0, 0, 5, 0],
            [0x10, 0xff, 7, 9, 0, 9, 0],
            [0x10, 0xff, 8, 0, 0, 8, 0],
            [0x10, 1, 7, 0, 0, 7, 0],
            [0x10, 0xff, 7, 0, 0, 0, 0],
        ] {
            s.ingest(7, &report);
        }
        assert_eq!(
            s,
            ThumbSample {
                negative: 1,
                positive: 1,
                displacement: 2
            }
        );
    }

    #[test]
    fn identifies_receiver_models_without_assuming_all_nano_models_are_unifying() {
        assert_eq!(receiver_kind(0xc548, ""), Some(ReceiverKind::Bolt));
        assert_eq!(receiver_kind(0xc52b, ""), Some(ReceiverKind::Unifying));
        assert_eq!(receiver_kind(0xc532, ""), Some(ReceiverKind::Unifying));
        assert_eq!(
            receiver_kind(0xc534, "usb receiver"),
            Some(ReceiverKind::Unclassified)
        );
        assert_eq!(receiver_kind(0xb034, "mouse"), None);
    }

    #[test]
    fn accepts_possible_ble_prefix_conventions_without_relaxing_usb() {
        let b = [0xff, 0, 7, 2, 0, 0xa7];
        assert!(report_bytes(0x10, &b, Transport::Usb).is_none());
        let (p, n) = report_bytes(0x10, &b, Transport::Bluetooth).unwrap();
        assert_eq!(&p[..n], &[0x10, 0xff, 0, 7, 2, 0, 0xa7]);
        assert!(report_bytes(0x11, &[0xff; 20], Transport::Bluetooth).is_none());
        assert!(report_bytes(0x20, &b, Transport::Bluetooth).is_none());
        assert_eq!(
            direct_transport("Bluetooth Low Energy"),
            Some(Transport::Bluetooth)
        );
        assert!(direct_transport("Virtual").is_none());
    }
}
