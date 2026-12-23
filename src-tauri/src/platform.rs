//! macOS 辅助功能事件引擎；原始输入仅保存在当前事件线程的短期状态。

use crate::{
    app_switch::{AppSwitch, Keyboard},
    bindings::{self, Action, Chord, MappedEvent, MappedKeys, OriginalClick, Trigger, MODS},
    settings::Preferences,
    thumb_rules,
    wheel::{self, Output},
    window_raise,
};
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSArray, NSBundle, NSString, NSURL};
use std::{
    ffi::c_void,
    path::PathBuf,
    ptr,
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc, Mutex, RwLock,
    },
    thread,
    time::{Duration, Instant},
};

type Ref = *mut c_void;
type ConstRef = *const c_void;
type Tap = extern "C" fn(Ref, u32, Ref, Ref) -> Ref;

/// 用于排除应用自己投递的事件。
const OWN_TAG: i64 = 0x4d57_4b42;
const SOURCE_USER_DATA: u32 = 42;
const MOUSE_CLICK_COUNT: u32 = 1;
const HORIZONTAL_SCROLL_DELTA: u32 = 12;
const VERTICAL_SCROLL_DELTA: u32 = 11;
/// CoreGraphics 标识连续滚动及惯性阶段的字段。
const SCROLL_IS_CONTINUOUS: u32 = 88;
const SCROLL_MOMENTUM_PHASE: u32 = 123;
const MOUSE_BUTTON_NUMBER: u32 = 3;
const KEY_CODE: u32 = 9;
/// 系统生成的键盘连发按下标志。
const KEY_AUTOREPEAT: u32 = 8;
/// 事件队列最多暂存的滚轮命令。
const QUEUE: usize = 48;
/// 特定侧键使用 Command 修饰位。
const COMMAND: u64 = 1 << 20;
/// 系统 Control 修饰位。
const CONTROL: u64 = 1 << 18;
/// macOS Fn / Globe 修饰位，对应 Fn-F11 显示桌面。
const FUNCTION: u64 = 1 << 23;
/// 长按连发状态的检查间隔，不占用无手势时的事件循环。
const GESTURE_TICK: f64 = 0.016;
const EVENT_MASK: u64 = (1 << 1)
    | (1 << 2)
    | (1 << 3)
    | (1 << 4)
    | (1 << 6)
    | (1 << 7)
    | (1 << 10)
    | (1 << 11)
    | (1 << 22)
    | (1 << 25)
    | (1 << 26)
    | (1 << 27);
/// 系统未报告显示刷新率时保持稳定的备用节拍。
const FALLBACK_PULSE: Duration = Duration::from_millis(8);

fn display_pulse(hz: f64) -> Duration {
    if (30. ..=240.).contains(&hz) {
        Duration::from_secs_f64(hz.recip())
    } else {
        FALLBACK_PULSE
    }
}

fn display_interval() -> Duration {
    unsafe {
        let mode = CGDisplayCopyDisplayMode(CGMainDisplayID());
        if mode.is_null() {
            return FALLBACK_PULSE;
        }
        let hz = CGDisplayModeGetRefreshRate(mode);
        CFRelease(mode);
        display_pulse(hz)
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn CGPreflightListenEventAccess() -> bool;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayCopyDisplayMode(display: u32) -> Ref;
    fn CGDisplayModeGetRefreshRate(mode: Ref) -> f64;
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        mask: u64,
        callback: Tap,
        context: Ref,
    ) -> Ref;
    fn CGEventTapEnable(tap: Ref, enable: bool);
    fn CGEventGetIntegerValueField(event: Ref, field: u32) -> i64;
    fn CGEventGetDoubleValueField(event: Ref, field: u32) -> f64;
    fn CGEventSetIntegerValueField(event: Ref, field: u32, value: i64);
    fn CGEventGetLocation(event: Ref) -> Point;
    fn CGEventCreate(source: ConstRef) -> Ref;
    fn CGEventCreateMouseEvent(source: ConstRef, kind: u32, point: Point, button: u32) -> Ref;
    fn CGEventGetFlags(event: Ref) -> u64;
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventSetType(event: Ref, kind: u32);
    #[cfg(test)]
    fn CGEventGetType(event: Ref) -> u32;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventCreateScrollWheelEvent2(
        source: ConstRef,
        units: u32,
        count: u32,
        y: i32,
        x: i32,
        z: i32,
    ) -> Ref;
    fn CGEventCreateKeyboardEvent(source: ConstRef, key: u16, down: bool) -> Ref;
    fn CGEventPost(location: u32, event: Ref);
    fn CGEventCreateCopy(event: ConstRef) -> Ref;
    fn CGEventTapPostEvent(proxy: Ref, event: Ref);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFMachPortCreateRunLoopSource(alloc: ConstRef, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(run: Ref, source: Ref, mode: ConstRef);
    fn CFRunLoopRemoveSource(run: Ref, source: Ref, mode: ConstRef);
    fn CFRunLoopRunInMode(mode: ConstRef, seconds: f64, one: bool) -> i32;
    fn CFRelease(object: ConstRef);
    static kCFRunLoopDefaultMode: ConstRef;
}

/// 事件线程共享状态。默认未启动，重启不会接管输入。
pub(crate) struct Engine {
    pub(crate) prefs: RwLock<Preferences>,
    pub(crate) frontmost: RwLock<Frontmost>,
    pub(crate) enabled: AtomicBool,
    pub(crate) running: AtomicBool,
    pub(crate) error: Mutex<Option<String>>,
    pub(crate) epoch: Arc<AtomicU64>,
    pub(crate) sleeping: AtomicBool,
    pub(crate) power_epoch: AtomicU64,
    pub(crate) ratchet_device: AtomicU64,
    pub(crate) mic_notice: AtomicU8,
    ratchet_busy: AtomicBool,
    /// 输出队列无法容纳释放事件时，每个鼠标按钮独立递增。
    lost_cycle_release: [AtomicU64; 8],
    /// 当前事件会话中实际按住的鼠标键。
    pub(crate) physical_buttons: AtomicU8,
    output: SyncSender<Job>,
    thumb_session: AtomicU64,
    thumb_sequence: AtomicU64,
}

impl Engine {
    /// 初始化共享状态并启动待命线程。
    pub(crate) fn start(prefs: Preferences, lock_path: PathBuf) -> Arc<Self> {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let engine = Arc::new(Self {
            prefs: RwLock::new(prefs),
            frontmost: RwLock::new(Frontmost::default()),
            enabled: AtomicBool::new(false),
            running: AtomicBool::new(false),
            error: Mutex::new(None),
            epoch: Arc::new(AtomicU64::new(0)),
            sleeping: AtomicBool::new(false),
            power_epoch: AtomicU64::new(0),
            ratchet_device: AtomicU64::new(0),
            mic_notice: AtomicU8::new(0),
            ratchet_busy: AtomicBool::new(false),
            lost_cycle_release: std::array::from_fn(|_| AtomicU64::new(0)),
            physical_buttons: AtomicU8::new(0),
            output: tx.clone(),
            thumb_session: AtomicU64::new(0),
            thumb_sequence: AtomicU64::new(1),
        });
        let owned = Arc::clone(&engine);
        let output_engine = Arc::clone(&engine);
        thread::spawn(move || output_worker(rx, output_engine));
        let raise = window_raise::start(Arc::clone(&engine));
        thread::spawn(move || tap_worker(owned, tx, raise, lock_path));
        engine
    }
}

/// 配置仍按 Bundle ID 匹配；进程身份用于丢弃旧窗口所属进程的待发事件。
#[derive(Debug, Default, Eq, PartialEq)]
pub(crate) struct Frontmost {
    pub(crate) bundle: String,
    pub(crate) pid: i32,
}

/// 在主线程读取当前进程身份；不读取窗口标题，不保存进程号。
pub(crate) fn frontmost_application() -> Frontmost {
    let Some(app) = NSWorkspace::sharedWorkspace().frontmostApplication() else {
        return Frontmost::default();
    };
    Frontmost {
        bundle: app
            .bundleIdentifier()
            .map(|id| id.to_string())
            .unwrap_or_default(),
        pid: app.processIdentifier(),
    }
}

/// 枚举普通运行中应用的显示名和 Bundle ID。
pub(crate) fn running_apps() -> Vec<(String, String)> {
    let apps = NSWorkspace::sharedWorkspace().runningApplications();
    let mut rows = std::collections::BTreeSet::new();
    for app in apps.iter() {
        if app.activationPolicy() != objc2_app_kit::NSApplicationActivationPolicy::Regular {
            continue;
        }
        if let (Some(id), Some(name)) = (app.bundleIdentifier(), app.localizedName()) {
            rows.insert((name.to_string(), id.to_string()));
        }
    }
    rows.into_iter().collect()
}

/// 只向 macOS 提交固定的辅助功能设置地址，成功不代表已授权。
///
/// # Errors
/// 地址解析失败或系统拒绝打开时返回错误，不修改应用状态。
pub(crate) fn open_accessibility_settings() -> Result<(), &'static str> {
    // 目标限定为隐私与安全性中的辅助功能页，不接受前端传入的地址。
    let url = NSURL::URLWithString(&NSString::from_str(
        "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    ))
    .ok_or("Invalid Accessibility settings URL")?;
    if !NSWorkspace::sharedWorkspace().openURL(&url) {
        return Err("Could not open Accessibility settings");
    }
    Ok(())
}

/// 请求访达选中当前进程的应用包，供用户在辅助功能中重新添加。
/// 只使用系统提供的主包地址，不接受外部路径，不更改授权。
///
/// # Errors
/// 未从本地应用包启动时返回错误。访达不回传窗口显示结果。
pub(crate) fn reveal_application() -> Result<(), &'static str> {
    let url = NSBundle::mainBundle().bundleURL();
    if !url.isFileURL() || url.pathExtension().as_deref() != Some(&NSString::from_str("app")) {
        return Err("Launch Mouse Workbench from its .app bundle");
    }
    NSWorkspace::sharedWorkspace()
        .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    Ok(())
}

/// 不弹窗地检查用户已授予的辅助功能权限。
pub(crate) fn trusted() -> bool {
    // 系统函数不接收指针，不修改授权。
    unsafe { AXIsProcessTrusted() }
}

/// 限时拇指轮试用事件计数。输出计数是尝试投递，不代表目标应用收到。
#[derive(Default, serde::Serialize)]
pub(crate) struct ThumbTrialReport {
    reports: u32,
    queue_drops: u32,
    stale_reports: u32,
    planned_steps: u32,
    queued_steps: u32,
    dispatch_attempts: u32,
}

/// 明确启用当前选定设备的短暂拇指轮测试，不变更路由。
pub(crate) fn trial_thumb(engine: &Engine, id: u64) -> Result<ThumbTrialReport, String> {
    if !engine.enabled.load(Ordering::Acquire) || !engine.running.load(Ordering::Acquire) {
        return Err("Enable the input engine before trying thumbwheel rules".into());
    }
    let token = engine.thumb_sequence.fetch_add(1, Ordering::AcqRel);
    engine
        .thumb_session
        .compare_exchange(0, token, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| "A thumbwheel trial is already running".to_owned())?;
    let power = engine.power_epoch.load(Ordering::Acquire);
    let active =
        || thumb_trial_active(engine, token) && engine.power_epoch.load(Ordering::Acquire) == power;
    let mut acc = thumb_rules::Accumulator::default();
    let mut sequence = 0u32;
    let mut report = ThumbTrialReport::default();
    let attempts = Arc::new(AtomicU32::new(0));
    let outcome =
        crate::logitech_link::stream_thumb(id, Arc::clone(&engine.epoch), active, |motion| {
            report.reports = report.reports.saturating_add(1);
            if motion.sequence != sequence.wrapping_add(1) {
                acc = thumb_rules::Accumulator::default();
            }
            sequence = motion.sequence;
            if motion.observed.elapsed() >= Duration::from_millis(150) {
                report.stale_reports = report.stale_reports.saturating_add(1);
                acc = thumb_rules::Accumulator::default();
                return;
            }
            let (Ok(prefs), Ok(bundle)) = (engine.prefs.try_read(), engine.frontmost.try_read())
            else {
                acc = thumb_rules::Accumulator::default();
                return;
            };
            let epoch = engine.epoch.load(Ordering::Acquire);
            if motion.epoch != epoch {
                report.stale_reports = report.stale_reports.saturating_add(1);
                acc = thumb_rules::Accumulator::default();
                return;
            }
            let rules = prefs.active(&bundle.bundle);
            if let Some(plan) = acc.step(
                &rules.wheel.thumb,
                rules.bypass_scroll || bundle.bundle.is_empty(),
                epoch,
                motion.delta,
                motion.observed,
            ) {
                let steps = u32::from(plan.steps);
                report.planned_steps = report.planned_steps.saturating_add(steps);
                if engine
                    .output
                    .try_send(Job::Thumb(
                        plan,
                        epoch,
                        token,
                        power,
                        motion.observed,
                        Arc::clone(&attempts),
                    ))
                    .is_ok()
                {
                    report.queued_steps = report.queued_steps.saturating_add(steps);
                }
            }
        });
    let _ = engine
        .thumb_session
        .compare_exchange(token, 0, Ordering::AcqRel, Ordering::Acquire);
    report.queue_drops = outcome?;
    report.dispatch_attempts = attempts.load(Ordering::Acquire);
    Ok(report)
}

/// 停止短暂测试，同时使队列里尚未发送的动作失效。
pub(crate) fn stop_thumb_trial(engine: &Engine) {
    engine.thumb_session.store(0, Ordering::Release);
}

/// 只在已选的测试时段、引擎运行且系统未睡眠时允许动作。
fn thumb_trial_active(engine: &Engine, token: u64) -> bool {
    engine.thumb_session.load(Ordering::Acquire) == token
        && engine.enabled.load(Ordering::Acquire)
        && engine.running.load(Ordering::Acquire)
        && !engine.sleeping.load(Ordering::Acquire)
}

/// 只查询输入监控状态，不触发权限提示，也不将其等同于辅助功能。
pub(crate) fn can_listen() -> bool {
    unsafe { CGPreflightListenEventAccess() }
}

/// 输出线程输入；停用时清除未播放的平滑位移。
enum Job {
    Scroll(Output, u64, u64),
    Shortcut(u16, u64),
    Action(Action, Point, u64),
    CycleApp(u8, bool, u64, Instant, u64),
    FinishCycle(u8),
    Thumb(thumb_rules::Plan, u64, u64, u64, Instant, Arc<AtomicU32>),
    Reset,
}

/// 事件位置的屏幕坐标，单位为点。
#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

/// 读取当前屏幕光标坐标，不截取屏幕或生成实际输入。
/// 仅返回系统当前的大写锁定位。
pub(crate) fn caps_locked() -> bool {
    (unsafe { CGEventSourceFlagsState(1) }) & (1 << 16) != 0
}

pub(crate) fn physical_mods() -> u64 {
    (unsafe { CGEventSourceFlagsState(1) }) & bindings::MODS
}

pub(crate) fn current_pointer() -> Option<(f64, f64)> {
    unsafe {
        let event = CGEventCreate(ptr::null());
        if event.is_null() {
            return None;
        }
        let point = CGEventGetLocation(event);
        CFRelease(event);
        Some((point.x, point.y))
    }
}

/// 记录已由本应用接收的侧键按下及事件归属。
#[derive(Clone, Copy)]
struct Press {
    at: Instant,
    origin: Point,
    mods: u64,
    extra_mods: u64,
    epoch: u64,
    swallow: bool,
    wheeled: bool,
    cycle_wheel: bool,
    wheel_directions: u8,
    partner: Option<u8>,
    synchronized: Option<Chord>,
    original: OriginalClick,
    drag: Option<Trigger>,
    repeat: Option<Repeat>,
    repeated: bool,
    clickthrough_allowed: bool,
    pan: Option<DragMode>,
}

/// 连发节拍从下一次检查重新计时，阻塞后不补发一串动作。
#[derive(Clone, Copy)]
struct Repeat {
    next: Instant,
    every: Duration,
    action: Action,
    point: Point,
    passthrough: bool,
}

/// 按键平移累计小数位移，避免低倍率时每一帧都四舍五入为零。
#[derive(Clone, Copy)]
struct Pan {
    fraction_x: f64,
    fraction_y: f64,
    gain: f64,
}

impl Pan {
    fn step(&mut self, dx: f64, dy: f64) -> (i32, i32) {
        self.fraction_x += dx * self.gain;
        self.fraction_y += dy * self.gain;
        let x = self.fraction_x.trunc() as i32;
        let y = self.fraction_y.trunc() as i32;
        self.fraction_x -= f64::from(x);
        self.fraction_y -= f64::from(y);
        (x, y)
    }
}

#[derive(Clone, Copy)]
enum DragMode {
    Scroll(Pan),
    Zoom(ZoomPan),
}

/// 以纵向累计位移触发离散页面缩放；每个节拍最多发送一次。
#[derive(Clone, Copy)]
struct ZoomPan {
    pending: f64,
    gain: f64,
    next: Instant,
}

impl ZoomPan {
    fn step(&mut self, dy: f64, now: Instant) -> Option<Action> {
        const STEP: f64 = 32.;
        const INTERVAL: Duration = Duration::from_millis(55);
        self.pending = (self.pending + dy * self.gain).clamp(-STEP * 2., STEP * 2.);
        if now < self.next || self.pending.abs() < STEP {
            return None;
        }
        let zoom = if self.pending > 0. {
            Action::ZoomIn
        } else {
            Action::ZoomOut
        };
        self.pending -= self.pending.signum() * STEP;
        self.next = now + INTERVAL;
        Some(zoom)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonPhase {
    Down,
    Up,
    Drag,
}

/// 主鼠标键由事件类型直接确定，只有辅助键读取 buttonNumber。
fn button_phase(kind: u32, aux: i64) -> Option<(usize, ButtonPhase)> {
    use ButtonPhase::{Down, Drag, Up};
    match kind {
        1 => Some((0, Down)),
        2 => Some((0, Up)),
        6 => Some((0, Drag)),
        3 => Some((1, Down)),
        4 => Some((1, Up)),
        7 => Some((1, Drag)),
        25..=27 if (2..=7).contains(&aux) => {
            Some((aux as usize, [Down, Up, Drag][(kind - 25) as usize]))
        }
        _ => None,
    }
}

/// 更改当前键事件的虚拟键码及四个常规修饰位。
fn apply_chord(event: Ref, target: Chord) {
    unsafe {
        let flags = CGEventGetFlags(event);
        CGEventSetFlags(event, (flags & !MODS) | target.mods);
        CGEventSetIntegerValueField(event, 9, i64::from(target.key));
    }
}

/// 原始事件的独立副本，仅在当前 tap 线程的本次鼠标手势期间持有。
struct EventCopy(Ref);
impl EventCopy {
    fn new(event: Ref) -> Option<Self> {
        let raw = unsafe { CGEventCreateCopy(event) };
        (!raw.is_null()).then(|| Self(raw))
    }
    fn post(&self, proxy: Ref) {
        // Apple API 保证在返回本回调的事件前投递，且不会重新进入本 tap。
        unsafe { CGEventTapPostEvent(proxy, self.0) };
    }
}
impl Drop for EventCopy {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

/// 混合透传组要等识别手势才能决定。最多保留 24 个拖动样本，优先保留新位置。
struct DeferredButton {
    down: EventCopy,
    drag: std::collections::VecDeque<EventCopy>,
    last: Option<Instant>,
}
impl DeferredButton {
    fn new(event: Ref) -> Option<Self> {
        Some(Self {
            down: EventCopy::new(event)?,
            drag: std::collections::VecDeque::new(),
            last: None,
        })
    }
    fn append_drag(&mut self, event: Ref) {
        const MAX: usize = 24;
        const STEP: Duration = Duration::from_millis(8);
        let now = Instant::now();
        let Some(snapshot) = EventCopy::new(event) else {
            return;
        };
        if self.last.is_some_and(|old| now.duration_since(old) < STEP) {
            self.drag.pop_back();
        } else {
            self.last = Some(now);
            if self.drag.len() == MAX {
                self.drag.pop_front();
            }
        }
        self.drag.push_back(snapshot);
    }
    fn replay_down_and_drag(&self, proxy: Ref) {
        self.down.post(proxy);
        for event in &self.drag {
            event.post(proxy);
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TapInterruption {
    Timeout,
    Stopped,
}

fn tap_interruption(event_type: u32) -> Option<TapInterruption> {
    match event_type {
        0xffff_fffe => Some(TapInterruption::Timeout),
        0xffff_ffff => Some(TapInterruption::Stopped),
        _ => None,
    }
}

/// Tap 的线程私有状态；没有跨线程共享裸指针。
struct TapContext {
    engine: Arc<Engine>,
    tx: SyncSender<Job>,
    raise: SyncSender<window_raise::Request>,
    interruption: Option<TapInterruption>,
    power_epoch: u64,
    wheel_burst: wheel::Burst,
    line_carry: wheel::LineCarry,
    side_mask: u8,
    physical_mask: u8,
    remap: MappedKeys,
    held: [Option<Press>; 8],
    deferred: [Option<DeferredButton>; 8],
}

impl TapContext {
    /// 只在按住期间处理到期连发，不跨应用或配置版本。
    fn emit_repeats(&mut self) {
        let epoch = self.engine.epoch.load(Ordering::Acquire);
        let now = Instant::now();
        for press in self.held.iter_mut().flatten() {
            if press.epoch != epoch || press.wheeled || press.drag.is_some() {
                continue;
            }
            if let Some(repeat) = press.repeat.as_mut().filter(|r| now >= r.next) {
                repeat.next = now + repeat.every;
                if self
                    .tx
                    .try_send(Job::Action(repeat.action, repeat.point, epoch))
                    .is_ok()
                {
                    press.repeated = true;
                    press.original.complete_action(repeat.passthrough);
                }
            }
        }
    }
}

/// 在允许时创建事件 tap，退出时解除注册并释放两个 CF 对象。
fn tap_worker(
    engine: Arc<Engine>,
    tx: SyncSender<Job>,
    raise: SyncSender<window_raise::Request>,
    lock_path: PathBuf,
) {
    loop {
        if !engine.enabled.load(Ordering::Relaxed)
            || engine.sleeping.load(Ordering::Acquire)
            || !trusted()
        {
            thread::sleep(Duration::from_millis(160));
            continue;
        }
        let _lease = match crate::input_lease::acquire(&lock_path) {
            Ok(value) => value,
            Err(message) => {
                engine.enabled.store(false, Ordering::Release);
                engine.epoch.fetch_add(1, Ordering::AcqRel);
                if let Ok(mut error) = engine.error.lock() {
                    *error = Some(message);
                }
                continue;
            }
        };
        // IO 开销期间收到的停止命令优先，不创建不再需要的 tap。
        if !engine.enabled.load(Ordering::Acquire)
            || engine.sleeping.load(Ordering::Acquire)
            || !trusted()
        {
            continue;
        }
        let mut ctx = TapContext {
            engine: Arc::clone(&engine),
            tx: tx.clone(),
            raise: raise.clone(),
            interruption: None,
            power_epoch: engine.power_epoch.load(Ordering::Acquire),
            wheel_burst: wheel::Burst::default(),
            line_carry: wheel::LineCarry::default(),
            side_mask: 0,
            physical_mask: 0,
            remap: MappedKeys::default(),
            held: [None; 8],
            deferred: std::array::from_fn(|_| None),
        };
        // context 只在这一线程的 run loop 回调期间被访问；先移除回调，再销毁 context。
        unsafe {
            let tap = CGEventTapCreate(
                1,
                0,
                0,
                EVENT_MASK,
                callback,
                &mut ctx as *mut TapContext as Ref,
            );
            if !tap.is_null() {
                let src = CFMachPortCreateRunLoopSource(ptr::null(), tap, 0);
                if !src.is_null() {
                    let run = CFRunLoopGetCurrent();
                    CFRunLoopAddSource(run, src, kCFRunLoopDefaultMode);
                    CGEventTapEnable(tap, true);
                    engine.physical_buttons.store(0, Ordering::Release);
                    engine.running.store(true, Ordering::Release);
                    if let Ok(mut error) = engine.error.lock() {
                        *error = None;
                    }
                    while engine.enabled.load(Ordering::Acquire)
                        && !engine.sleeping.load(Ordering::Acquire)
                        && ctx.power_epoch == engine.power_epoch.load(Ordering::Acquire)
                        && ctx.interruption.is_none()
                        && trusted()
                    {
                        let tick = if ctx.held.iter().flatten().any(|p| p.repeat.is_some()) {
                            GESTURE_TICK
                        } else {
                            0.12
                        };
                        CFRunLoopRunInMode(kCFRunLoopDefaultMode, tick, true);
                        if ctx.interruption.is_none()
                            && ctx.power_epoch == engine.power_epoch.load(Ordering::Acquire)
                            && engine.enabled.load(Ordering::Acquire)
                        {
                            ctx.emit_repeats();
                        }
                    }
                    // 松开已改写的键，避免关闭引擎时目标键停在按下状态。
                    for target in ctx.remap.held_targets() {
                        emit_key_phase(target.key, target.mods, false);
                    }
                    engine.physical_buttons.store(0, Ordering::Release);
                    engine.running.store(false, Ordering::Release);
                    CFRunLoopRemoveSource(run, src, kCFRunLoopDefaultMode);
                    CFMachPortInvalidate(tap);
                    CFRelease(src);
                    CFRelease(tap);
                    let _ = tx.try_send(Job::Reset);
                    if ctx.interruption == Some(TapInterruption::Timeout) {
                        // 重建 tap 和会话，不延续中断前的手势；给系统短暂恢复时间。
                        thread::sleep(Duration::from_millis(180));
                    }
                    continue;
                }
                CFMachPortInvalidate(tap);
                CFRelease(tap);
            }
        }
        if let Ok(mut error) = engine.error.lock() {
            *error = Some("macOS could not create the input event tap".to_owned());
        }
        thread::sleep(Duration::from_millis(700));
    }
}

/// 回调只在 tap 线程运行，繁忙时透传原事件。
/// 连续输入或惯性阶段交还给系统，不进入离散轮与按键手势规则。
unsafe fn scroll_requires_native_delivery(event: Ref) -> bool {
    unsafe {
        CGEventGetIntegerValueField(event, SCROLL_IS_CONTINUOUS) != 0
            || CGEventGetIntegerValueField(event, SCROLL_MOMENTUM_PHASE) != 0
    }
}

extern "C" fn callback(proxy: Ref, kind: u32, event: Ref, opaque: Ref) -> Ref {
    if opaque.is_null() {
        return event;
    }
    // Core Graphics 在回调存续期间提供有效的 event 和同线程上下文引用。
    let ctx = unsafe { &mut *opaque.cast::<TapContext>() };
    // 即使睡眠与唤醒发生于同一轮等待，旧会话也不处理输入。
    if ctx.power_epoch != ctx.engine.power_epoch.load(Ordering::Acquire)
        || ctx.engine.sleeping.load(Ordering::Acquire)
    {
        return event;
    }
    if let Some(interruption) = tap_interruption(kind) {
        ctx.interruption = Some(interruption);
        ctx.engine.running.store(false, Ordering::Release);
        ctx.engine.epoch.fetch_add(1, Ordering::AcqRel);
        if interruption == TapInterruption::Stopped {
            // 系统或用户禁用输入接管时尊重停止，不自动重新启用。
            ctx.engine.enabled.store(false, Ordering::Release);
            if let Ok(mut error) = ctx.engine.error.try_lock() {
                *error = Some("macOS stopped the input engine. Enable it again when ready.".into());
            }
        }
        return event;
    }
    if event.is_null() || unsafe { CGEventGetIntegerValueField(event, SOURCE_USER_DATA) } == OWN_TAG
    {
        return event;
    }
    let key_index = if matches!(kind, 10 | 11) {
        usize::try_from(unsafe { CGEventGetIntegerValueField(event, KEY_CODE) })
            .ok()
            .filter(|k| *k < 128)
    } else {
        None
    };
    if let Some(key) = key_index {
        match ctx.remap.existing(key, kind == 11) {
            MappedEvent::Original => {}
            MappedEvent::Consumed => return ptr::null_mut(),
            MappedEvent::Rewrite(target) => {
                apply_chord(event, target);
                return event;
            }
        }
    }
    let button = button_phase(
        kind,
        if (25..=27).contains(&kind) {
            unsafe { CGEventGetIntegerValueField(event, MOUSE_BUTTON_NUMBER) }
        } else {
            0
        },
    );
    if let Some((i, phase)) = button {
        match phase {
            ButtonPhase::Down => ctx.physical_mask |= 1 << i,
            ButtonPhase::Up => ctx.physical_mask &= !(1 << i),
            ButtonPhase::Drag => {}
        }
    }
    if button.is_some_and(|(_, phase)| phase != ButtonPhase::Drag) {
        ctx.engine
            .physical_buttons
            .store(ctx.physical_mask, Ordering::Release);
    }
    let released = button
        .filter(|(_, phase)| *phase == ButtonPhase::Up)
        .and_then(|(i, _)| ctx.held[i].take());
    if released.is_some_and(|p| p.cycle_wheel) {
        if let Some((i, _)) = button {
            if ctx.tx.try_send(Job::FinishCycle(i as u8)).is_err() {
                ctx.engine.lost_cycle_release[i].fetch_add(1, Ordering::AcqRel);
            }
        }
    }
    let pending_click = button
        .filter(|(_, phase)| *phase == ButtonPhase::Up)
        .and_then(|(i, _)| ctx.deferred[i].take());
    // 已发出的目标按下不受焦点、配置变化或读取竞争影响，始终配对释放。
    if let Some((i, press)) = button
        .zip(released)
        .map(|((i, _), press)| (i, press))
        .filter(|(_, press)| press.synchronized.is_some())
    {
        if let MappedEvent::Rewrite(key) = ctx.remap.existing(bindings::mouse_key_source(i), true) {
            emit_key_phase(key.key, key.mods, false);
        }
        return if press.swallow {
            ptr::null_mut()
        } else {
            event
        };
    }
    if let Some((i @ (3 | 4), ButtonPhase::Up)) = button {
        let bit = 1 << (i - 3);
        if ctx.side_mask & bit != 0 {
            ctx.side_mask &= !bit;
            return ptr::null_mut();
        }
    }
    let fallback = if released.is_some_and(|p| p.swallow)
        || button.is_some_and(|(i, phase)| {
            phase == ButtonPhase::Drag && ctx.held[i].is_some_and(|p| p.swallow)
        }) {
        ptr::null_mut()
    } else {
        event
    };
    // 暂停后仍处理已开始的成对释放，但不会在 tap 清理前捕获新的动作。
    if !ctx.engine.enabled.load(Ordering::Acquire) {
        return fallback;
    }
    let Ok(prefs) = ctx.engine.prefs.try_read() else {
        return fallback;
    };
    let Ok(bundle) = ctx.engine.frontmost.try_read() else {
        return fallback;
    };
    if bundle.bundle == "local.mouse-workbench" && (button.is_some() || matches!(kind, 10 | 11)) {
        return fallback;
    }
    let active = prefs.active(&bundle.bundle);
    let epoch = ctx.engine.epoch.load(Ordering::Acquire);
    match kind {
        22 => {
            if unsafe { scroll_requires_native_delivery(event) } {
                ctx.wheel_burst = wheel::Burst::default();
                ctx.line_carry = wheel::LineCarry::default();
                return event;
            }
            let flags = unsafe { CGEventGetFlags(event) };
            let delta = |fixed, integer| {
                let v = unsafe { CGEventGetDoubleValueField(event, fixed) };
                if v.abs() > 0.0001 {
                    v
                } else {
                    (unsafe { CGEventGetIntegerValueField(event, integer) }) as f64
                }
            };
            let now = Instant::now();
            let dx = delta(94, HORIZONTAL_SCROLL_DELTA);
            let dy = delta(93, VERTICAL_SCROLL_DELTA);
            let direction = bindings::wheel_trigger(dx, dy);
            if let Some((trigger, direction_bit)) = direction.filter(|_| !active.bypass_buttons) {
                let point = unsafe { CGEventGetLocation(event) };
                let candidates = std::array::from_fn(|button| {
                    ctx.held[button]
                        .filter(|p| {
                            p.epoch == epoch
                                && p.pan.is_none()
                                && !p.repeated
                                && p.synchronized.is_none()
                        })
                        .map(|p| p.partner)
                });
                for button in bindings::wheel_button_order(candidates, ctx.physical_mask) {
                    if let Some(press) = ctx.held[button].as_mut() {
                        if let Some(mapping) = active.buttons.mouse_bindings.iter().find(|m| {
                            usize::from(m.button) == button
                                && m.mods == press.mods
                                && m.with_button == press.partner
                                && (m.wheel_multishot
                                    || press.wheel_directions & direction_bit == 0)
                                && m.trigger == trigger
                        }) {
                            let generation =
                                ctx.engine.lost_cycle_release[button].load(Ordering::Acquire);
                            let job = match mapping.action.with_extra_mods(press.extra_mods) {
                                Action::AppSwitch => {
                                    Job::CycleApp(button as u8, false, epoch, now, generation)
                                }
                                Action::AppSwitchPrevious => {
                                    Job::CycleApp(button as u8, true, epoch, now, generation)
                                }
                                other => Job::Action(other, point, epoch),
                            };
                            if mapping.action == Action::DoNothing || ctx.tx.try_send(job).is_ok() {
                                press.wheeled = true;
                                press.cycle_wheel |= matches!(
                                    mapping.action,
                                    Action::AppSwitch | Action::AppSwitchPrevious
                                );
                                press.original.complete_action(
                                    mapping.passthrough && press.clickthrough_allowed,
                                );
                                press.wheel_directions |= direction_bit;
                                if !mapping.passthrough {
                                    ctx.wheel_burst = wheel::Burst::default();
                                    ctx.line_carry = wheel::LineCarry::default();
                                    return ptr::null_mut();
                                }
                            }
                            break;
                        }
                    }
                }
            }
            if active.bypass_scroll {
                ctx.wheel_burst = wheel::Burst::default();
                ctx.line_carry = wheel::LineCarry::default();
                return event;
            }
            let (rapid, at_start) =
                ctx.wheel_burst
                    .record(now, epoch, flags & MODS, direction.map(|(_, bit)| bit));
            if at_start
                && active.wheel.scroll_raise
                && ctx.physical_mask == 0
                && flags & MODS == 0
                && (dy != 0.0 || dx != 0.0)
            {
                let point = unsafe { CGEventGetLocation(event) };
                let _ = ctx.raise.try_send(window_raise::Request {
                    x: point.x,
                    y: point.y,
                    epoch,
                    since: now,
                });
            }
            match wheel::route(dx, dy, flags, false, rapid, active.wheel) {
                wheel::Routed::Zoom(increase) => {
                    ctx.line_carry = wheel::LineCarry::default();
                    let action = if increase {
                        Action::ZoomIn
                    } else {
                        Action::ZoomOut
                    };
                    let point = unsafe { CGEventGetLocation(event) };
                    if ctx.tx.try_send(Job::Action(action, point, epoch)).is_ok() {
                        return ptr::null_mut();
                    }
                }
                wheel::Routed::Scroll(Output::Pass, outgoing) if outgoing != flags => {
                    ctx.line_carry = wheel::LineCarry::default();
                    // 保留原滚轮格式和小数位移，只移除已消耗的修饰键。
                    unsafe { CGEventSetFlags(event, outgoing) };
                    return event;
                }
                wheel::Routed::Scroll(output, outgoing) if output != Output::Pass => {
                    let integer = match output {
                        Output::Lines(x, y) => Some((f64::from(x), f64::from(y))),
                        Output::FractionalLines(x, y) => Some((x, y)),
                        _ => None,
                    };
                    let tx = &ctx.tx;
                    let handled = if let Some((x, y)) = integer {
                        ctx.line_carry
                            .try_dispatch(x, y, epoch, flags & MODS, |x, y| {
                                tx.try_send(Job::Scroll(Output::Lines(x, y), outgoing, epoch))
                                    .is_ok()
                            })
                    } else {
                        ctx.line_carry = wheel::LineCarry::default();
                        tx.try_send(Job::Scroll(output, outgoing, epoch)).is_ok()
                    };
                    if handled {
                        return ptr::null_mut();
                    }
                }
                _ => ctx.line_carry = wheel::LineCarry::default(),
            }
        }
        1..=4 | 6..=7 | 25..=27 => {
            if active.bypass_buttons {
                return fallback;
            }
            let rules = active.buttons;
            let Some((i, phase)) = button else {
                return event;
            };
            let flags = unsafe { CGEventGetFlags(event) } & MODS;
            let point = unsafe { CGEventGetLocation(event) };
            match phase {
                ButtonPhase::Down => {
                    if let Some(press) = ctx.held[i].filter(|press| press.synchronized.is_some()) {
                        return if press.swallow {
                            ptr::null_mut()
                        } else {
                            event
                        };
                    }
                    let partner = bindings::held_partner(
                        &rules.mouse_bindings,
                        i as u8,
                        flags,
                        ctx.physical_mask,
                    );
                    let (lookup_mods, extra_mods) =
                        bindings::button_mods(&rules.mouse_bindings, i as u8, partner, flags);
                    let mut group = rules
                        .mouse_bindings
                        .iter()
                        .filter(|m| {
                            usize::from(m.button) == i
                                && m.mods == lookup_mods
                                && m.with_button == partner
                        })
                        .peekable();
                    if group.peek().is_some() {
                        let now = Instant::now();
                        let mut press = Press {
                            at: now,
                            origin: point,
                            mods: lookup_mods,
                            extra_mods,
                            epoch,
                            swallow: false,
                            wheeled: false,
                            cycle_wheel: false,
                            wheel_directions: 0,
                            partner,
                            synchronized: None,
                            original: OriginalClick::default(),
                            drag: None,
                            repeat: None,
                            repeated: false,
                            clickthrough_allowed: active.keep_click(i as u8, flags, partner, true),
                            pan: None,
                        };
                        // 没有复合手势时，点击直接映射按下/抬起，而非释放时点按。
                        if let Some(m) = group
                            .peek()
                            .copied()
                            .filter(|first| first.trigger == Trigger::Click)
                        {
                            if rules
                                .mouse_bindings
                                .iter()
                                .filter(|b| {
                                    b.button == m.button
                                        && b.mods == m.mods
                                        && b.with_button == m.with_button
                                })
                                .count()
                                == 1
                            {
                                if let Action::Key { key, mods } =
                                    m.action.with_extra_mods(extra_mods)
                                {
                                    let target = Chord { key, mods };
                                    let source = bindings::mouse_key_source(i);
                                    let started = match ctx.remap.begin(source, target) {
                                        MappedEvent::Consumed => true,
                                        MappedEvent::Rewrite(_) => emit_key_phase(key, mods, true),
                                        MappedEvent::Original => false,
                                    };
                                    if started {
                                        press.synchronized = Some(target);
                                    } else {
                                        // 未能生成按下事件，不应留下任何待释放的目标。
                                        ctx.remap.existing(source, true);
                                    }
                                }
                            }
                        }
                        let mut any_passthrough = false;
                        for m in group {
                            let pass = m.passthrough && press.clickthrough_allowed;
                            any_passthrough |= pass;
                            press.swallow |= !pass;
                            match m.trigger {
                                Trigger::Pan => {
                                    press.pan = Some(if m.action == Action::PanZoom {
                                        DragMode::Zoom(ZoomPan {
                                            pending: 0.,
                                            next: now,
                                            gain: active.wheel.pan_gain
                                                * if active.wheel.invert_vertical {
                                                    -1.
                                                } else {
                                                    1.
                                                },
                                        })
                                    } else {
                                        DragMode::Scroll(Pan {
                                            fraction_x: 0.,
                                            fraction_y: 0.,
                                            gain: active.wheel.pan_gain
                                                * if active.wheel.pan_invert { -1. } else { 1. },
                                        })
                                    })
                                }
                                Trigger::Repeat => {
                                    press.repeat = Some(Repeat {
                                        next: now + Duration::from_millis(u64::from(rules.hold_ms)),
                                        every: Duration::from_millis(u64::from(rules.repeat_ms)),
                                        action: m.action.with_extra_mods(extra_mods),
                                        point,
                                        passthrough: pass,
                                    })
                                }
                                _ => {}
                            }
                        }
                        if any_passthrough && press.swallow {
                            ctx.deferred[i] = DeferredButton::new(event);
                            if ctx.deferred[i].is_none() {
                                // 内存不足时不吞掉真实输入，也不触发无法区分的映射。
                                return event;
                            }
                        }
                        ctx.held[i] = Some(press);
                        return if press.swallow {
                            ptr::null_mut()
                        } else {
                            event
                        };
                    }
                    if matches!(i, 3 | 4)
                        && rules.side_navigation
                        && ctx
                            .tx
                            .try_send(Job::Shortcut(if i == 3 { 33 } else { 30 }, epoch))
                            .is_ok()
                    {
                        ctx.side_mask |= 1 << (i - 3);
                        return ptr::null_mut();
                    }
                }
                ButtonPhase::Drag => {
                    if ctx.held[i].is_some_and(|p| p.epoch == epoch) {
                        if let Some(deferred) = &mut ctx.deferred[i] {
                            deferred.append_drag(event);
                        }
                    }
                    if let Some(press) = ctx.held[i].as_mut().filter(|p| p.epoch == epoch) {
                        if let Some(pan) = press.pan.as_mut() {
                            let dx = unsafe { CGEventGetIntegerValueField(event, 4) };
                            let dy = unsafe { CGEventGetIntegerValueField(event, 5) };
                            let x = -(dx.clamp(-500, 500) as f64);
                            let y = -(dy.clamp(-500, 500) as f64);
                            match pan {
                                DragMode::Scroll(pan) => {
                                    let (x, y) = pan.step(x, y);
                                    if x != 0 || y != 0 {
                                        let _ = ctx.tx.try_send(Job::Scroll(
                                            Output::Pixels(x, y, 0, 0),
                                            0,
                                            epoch,
                                        ));
                                    }
                                }
                                DragMode::Zoom(pan) => {
                                    if let Some(action) = pan.step(y, Instant::now()) {
                                        let _ = ctx.tx.try_send(Job::Action(action, point, epoch));
                                    }
                                }
                            }
                        } else if press.drag.is_none() {
                            press.drag = bindings::drag_trigger(
                                point.x - press.origin.x,
                                point.y - press.origin.y,
                            );
                        }
                    }
                    return fallback;
                }
                ButtonPhase::Up => {
                    if let Some(mut press) = released {
                        let mut after_replay = None;
                        if press.epoch == epoch
                            && !press.wheeled
                            && !press.repeated
                            && press.pan.is_none()
                        {
                            let trigger = press.drag.unwrap_or_else(|| {
                                bindings::release_trigger(
                                    point.x - press.origin.x,
                                    point.y - press.origin.y,
                                    press.at.elapsed().as_millis(),
                                    rules.hold_ms,
                                )
                            });
                            if let Some(mapping) = bindings::release_mapping(
                                &rules.mouse_bindings,
                                i as u8,
                                press.partner,
                                press.mods,
                                trigger,
                            ) {
                                let pass = mapping.passthrough && press.clickthrough_allowed;
                                if mapping.action == Action::DoNothing {
                                    press.original.complete_action(pass);
                                } else if pending_click.is_some() && pass {
                                    // 先把成对透传事件交给系统，避免映射动作抢先改变窗口。
                                    after_replay =
                                        Some(mapping.action.with_extra_mods(press.extra_mods));
                                } else if ctx
                                    .tx
                                    .try_send(Job::Action(
                                        mapping.action.with_extra_mods(press.extra_mods),
                                        point,
                                        epoch,
                                    ))
                                    .is_ok()
                                {
                                    press.original.complete_action(pass);
                                }
                            } else if i <= 1
                                && press.swallow
                                && press.drag.is_none()
                                && pending_click.is_none()
                            {
                                // 只映射长按时，让未命中的短按继续执行原点击。
                                let _ = ctx.tx.try_send(Job::Action(
                                    Action::Click {
                                        button: i as u8,
                                        mods: flags,
                                    },
                                    point,
                                    epoch,
                                ));
                            }
                        }
                        if let Some(deferred) = pending_click
                            .filter(|_| press.epoch == epoch && press.original.should_replay())
                        {
                            deferred.replay_down_and_drag(proxy);
                            if let Some(action) = after_replay {
                                unsafe {
                                    CGEventTapPostEvent(proxy, event);
                                }
                                let _ = ctx.tx.try_send(Job::Action(action, point, epoch));
                                return ptr::null_mut();
                            }
                            return event;
                        }
                        return fallback;
                    }
                }
            }
        }
        10 => {
            if active.bypass_keys {
                return event;
            }
            let rules = active.keys;
            if let Some(key) = key_index {
                let mods = unsafe { CGEventGetFlags(event) } & MODS;
                let autorepeat = unsafe { CGEventGetIntegerValueField(event, KEY_AUTOREPEAT) != 0 };
                let target = bindings::new_key_target(
                    &rules.key_bindings,
                    Chord {
                        key: key as u16,
                        mods,
                    },
                    autorepeat,
                    rules.f18_to_escape,
                );
                if let Some(chord) = target {
                    match ctx.remap.begin(key, chord) {
                        MappedEvent::Consumed => return ptr::null_mut(),
                        MappedEvent::Rewrite(target) => apply_chord(event, target),
                        MappedEvent::Original => {}
                    }
                }
            }
        }
        _ => {}
    }
    event
}

/// HID 读写在独立线程执行，避免慢设备阻塞滚轮动画。
fn toggle_ratchet(engine: &Arc<Engine>, epoch: u64) {
    let id = engine.ratchet_device.load(Ordering::Acquire);
    if id == 0 {
        if let Ok(mut error) = engine.error.try_lock() {
            *error = Some("Select a SmartShift mouse for gestures in the Mouse tab first".into());
        }
        return;
    }
    if engine.ratchet_busy.swap(true, Ordering::AcqRel) {
        return;
    }
    let engine = Arc::clone(engine);
    thread::spawn(move || {
        let active = || {
            engine.enabled.load(Ordering::Acquire)
                && engine.running.load(Ordering::Acquire)
                && engine.epoch.load(Ordering::Acquire) == epoch
                && engine.ratchet_device.load(Ordering::Acquire) == id
        };
        if active() {
            let result = crate::logitech_link::toggle_smartshift(id, active);
            if active() {
                if let Ok(mut error) = engine.error.try_lock() {
                    *error = result.err();
                }
            }
        }
        engine.ratchet_busy.store(false, Ordering::Release);
    });
}

/// 一段独立动画的累计位移与已发帧数。
struct Motion {
    x: i32,
    y: i32,
    applied: (i32, i32),
    started: Instant,
    duration: Duration,
    brake: u16,
    flags: u64,
    epoch: u64,
}

impl Motion {
    fn tick(&mut self, now: Instant) -> (i32, i32, bool) {
        let elapsed = now.saturating_duration_since(self.started);
        let t = elapsed.as_secs_f64() / self.duration.as_secs_f64();
        let target = (
            wheel::cumulative(self.x, t, self.brake),
            wheel::cumulative(self.y, t, self.brake),
        );
        let moved = (target.0 - self.applied.0, target.1 - self.applied.1);
        self.applied = target;
        (moved.0, moved.1, elapsed < self.duration)
    }
}

/// 同一渲染帧、相同修饰键和轴方向的连续位移合为一次系统输出。
/// 反向、轴变化和不同修饰键仍按原顺序独立投递，不相互抵消。
#[derive(Default)]
struct ScrollFrame(Option<(i32, i32, u64)>);

impl ScrollFrame {
    fn push(&mut self, x: i32, y: i32, flags: u64) -> Option<(i32, i32, u64)> {
        if x == 0 && y == 0 {
            return None;
        }
        let previous = self.0.replace((x, y, flags));
        match previous {
            Some((a, b, old_flags))
                if old_flags == flags && a.signum() == x.signum() && b.signum() == y.signum() =>
            {
                self.0 = Some((a.saturating_add(x), b.saturating_add(y), flags));
                None
            }
            other => other,
        }
    }

    fn take(&mut self) -> Option<(i32, i32, u64)> {
        self.0.take()
    }
}

/// 在专用线程生成滚轮和快捷键输出，动画并发数有上限。
fn output_worker(rx: Receiver<Job>, engine: Arc<Engine>) {
    let mut pending: Vec<Motion> = Vec::with_capacity(QUEUE);
    let mut app_switch = AppSwitch::default();
    let mut keyboard = SystemSwitchKeyboard;
    let mut pulse = FALLBACK_PULSE;
    let mut next_display_read = Instant::now();
    loop {
        let start = Instant::now();
        if start >= next_display_read {
            pulse = if engine.enabled.load(Ordering::Acquire) {
                display_interval()
            } else {
                FALLBACK_PULSE
            };
            next_display_read = start + Duration::from_secs(1);
        }
        app_switch.tick(
            engine.epoch.load(Ordering::Acquire),
            engine.enabled.load(Ordering::Acquire) && engine.running.load(Ordering::Acquire),
            start,
            engine.physical_buttons.load(Ordering::Acquire),
            &mut keyboard,
        );
        app_switch.reconcile_overflow(
            |owner| {
                engine
                    .lost_cycle_release
                    .get(usize::from(owner))
                    .map(|value| value.load(Ordering::Acquire))
            },
            &mut keyboard,
        );
        let wait_rx = if pending.is_empty() {
            Duration::from_millis(24)
        } else {
            pulse
        };
        let mut apply = |job| {
            let current = engine.epoch.load(Ordering::Acquire);
            if !engine.enabled.load(Ordering::Acquire) || !engine.running.load(Ordering::Acquire) {
                pending.clear();
                app_switch.finish(&mut keyboard);
                return;
            }
            match job {
                Job::Scroll(Output::Lines(x, y), flags, epoch) if current == epoch => {
                    emit_scroll(x, y, 1, flags)
                }
                Job::Scroll(Output::Pixels(x, y, n, brake), flags, epoch) if current == epoch => {
                    if n != 0 && pending.len() < QUEUE {
                        pending.push(Motion {
                            x,
                            y,
                            applied: (0, 0),
                            started: Instant::now(),
                            duration: Duration::from_millis(u64::from(n)),
                            brake,
                            flags,
                            epoch,
                        });
                    } else {
                        emit_scroll(x, y, 0, flags);
                    }
                }
                Job::Shortcut(k, epoch) if current == epoch => emit_shortcut(k),
                Job::Action(action, point, epoch) if current == epoch => match action {
                    Action::Key { key, mods } => emit_key(key, mods),
                    Action::Click { button, mods } => emit_click(button, mods, point),
                    Action::AppSwitch | Action::AppSwitchPrevious => {
                        app_switch.step(
                            u8::MAX,
                            epoch,
                            Instant::now(),
                            action == Action::AppSwitchPrevious,
                            &mut keyboard,
                        );
                        app_switch.finish(&mut keyboard);
                    }
                    Action::MissionControl => emit_key(126, CONTROL),
                    Action::PreviousSpace => emit_key(123, CONTROL),
                    Action::NextSpace => emit_key(124, CONTROL),
                    Action::ShowDesktop => emit_key(103, FUNCTION),
                    Action::AppExpose => emit_key(125, CONTROL),
                    Action::ScrollLeft | Action::ScrollRight => {
                        // 单独生成离散滚动；来源标记防止再次被手势拦截。
                        if let Some(dx) = action.horizontal_step() {
                            emit_scroll(dx, 0, 1, 0);
                        }
                    }
                    Action::ZoomIn | Action::ZoomOut => {
                        emit_key(if action == Action::ZoomIn { 24 } else { 27 }, COMMAND);
                    }
                    Action::ToggleRatchet => toggle_ratchet(&engine, epoch),
                    Action::ToggleMicMute => match crate::mic_mute::toggle() {
                        Ok(muted) => engine
                            .mic_notice
                            .store(if muted { 2 } else { 1 }, Ordering::Release),
                        Err(message) => {
                            if let Ok(mut error) = engine.error.try_lock() {
                                *error = Some(message);
                            }
                        }
                    },
                    Action::OpenTarget { slot } => {
                        let target = engine.prefs.read().ok().and_then(|cfg| {
                            cfg.launchers.get(usize::from(slot)).cloned().flatten()
                        });
                        if let Some(target) = target {
                            crate::launch_action::execute(target);
                        }
                    }
                    Action::Pan | Action::PanZoom | Action::DoNothing => {}
                },
                Job::CycleApp(owner, reverse, epoch, observed, generation)
                    if current == epoch
                        && engine.lost_cycle_release[usize::from(owner)]
                            .load(Ordering::Acquire)
                            == generation =>
                {
                    app_switch.step_queued(
                        owner,
                        epoch,
                        (observed, Instant::now(), generation),
                        reverse,
                        &mut keyboard,
                    );
                }
                Job::Thumb(plan, epoch, token, power, since, attempts)
                    if epoch == current
                        && thumb_trial_active(&engine, token)
                        && engine.power_epoch.load(Ordering::Acquire) == power
                        && since.elapsed() < Duration::from_millis(150) =>
                {
                    let count = i32::from(plan.steps) * if plan.negative { -1 } else { 1 };
                    match plan.action {
                        thumb_rules::ThumbAction::Horizontal => {
                            emit_scroll(count, 0, 1, 0);
                            attempts.fetch_add(u32::from(plan.steps), Ordering::Release);
                        }
                        thumb_rules::ThumbAction::Vertical => {
                            emit_scroll(0, count, 1, 0);
                            attempts.fetch_add(u32::from(plan.steps), Ordering::Release);
                        }
                        thumb_rules::ThumbAction::ZoomIn | thumb_rules::ThumbAction::ZoomOut => {
                            for _ in 0..plan.steps {
                                if !thumb_trial_active(&engine, token)
                                    || engine.epoch.load(Ordering::Acquire) != epoch
                                {
                                    break;
                                }
                                emit_key(
                                    if plan.action == thumb_rules::ThumbAction::ZoomIn {
                                        24
                                    } else {
                                        27
                                    },
                                    COMMAND,
                                );
                                attempts.fetch_add(1, Ordering::Release);
                            }
                        }
                        thumb_rules::ThumbAction::Ignore => {}
                    }
                }
                Job::FinishCycle(owner) => app_switch.release(owner, &mut keyboard),
                Job::Reset => {
                    pending.clear();
                    app_switch.finish(&mut keyboard);
                }
                _ => {}
            }
        };
        match rx.recv_timeout(wait_rx) {
            Ok(first) => apply(first),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                app_switch.finish(&mut keyboard);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        for job in rx.try_iter().take(QUEUE) {
            apply(job);
        }
        let wait = pulse.saturating_sub(start.elapsed());
        if !wait.is_zero() {
            thread::sleep(wait);
        }
        let epoch = engine.epoch.load(Ordering::Acquire);
        let now = Instant::now();
        let active = || {
            engine.enabled.load(Ordering::Acquire)
                && engine.running.load(Ordering::Acquire)
                && epoch == engine.epoch.load(Ordering::Acquire)
        };
        let mut frame = ScrollFrame::default();
        pending.retain_mut(|m| {
            if m.epoch != epoch || !active() {
                return false;
            }
            let (x, y, more) = m.tick(now);
            if let Some((x, y, flags)) = frame.push(x, y, m.flags) {
                if active() {
                    emit_scroll(x, y, 0, flags);
                }
            }
            more
        });
        if let Some((x, y, flags)) = frame.take() {
            if active() {
                emit_scroll(x, y, 0, flags);
            }
        }
    }
}

/// 与原生 Cmd-Tab 相同地发送 flagsChanged，而不仅给普通 Tab 加标志位。
struct SystemSwitchKeyboard;
impl Keyboard for SystemSwitchKeyboard {
    fn physical_command(&self) -> bool {
        // kCGEventSourceStateHIDSystemState：只检查 HID 层的物理修饰键。
        unsafe { CGEventSourceFlagsState(1) & COMMAND != 0 }
    }
    fn command(&mut self, down: bool) -> bool {
        let existing = unsafe { CGEventSourceFlagsState(1) };
        let flags = if down {
            existing | COMMAND
        } else {
            existing & !COMMAND
        };
        let Some(event) = key_event(55, flags, down) else {
            return false;
        };
        // Cmd-Tab 选择器必须接收真实类型的 flagsChanged，而不是普通键盘按下。
        unsafe { CGEventSetType(event.0, 12) };
        post_event(&event);
        true
    }
    fn tab(&mut self, reverse: bool) {
        emit_key(48, COMMAND | if reverse { 1 << 17 } else { 0 });
    }
}

/// 只接管刚创建、尚未共享的系统对象。标记防止输出再次被本应用处理。
fn tag_owned(event: Ref, flags: u64) -> Option<EventCopy> {
    if event.is_null() {
        return None;
    }
    unsafe {
        CGEventSetFlags(event, flags);
        CGEventSetIntegerValueField(event, SOURCE_USER_DATA, OWN_TAG);
    }
    Some(EventCopy(event))
}

fn post_event(event: &EventCopy) {
    unsafe { CGEventPost(1, event.0) };
}

fn scroll_event(x: i32, y: i32, unit: u32, flags: u64) -> Option<EventCopy> {
    if x == 0 && y == 0 {
        return None;
    }
    tag_owned(
        unsafe { CGEventCreateScrollWheelEvent2(ptr::null(), unit, 2, y, x, 0) },
        flags,
    )
}

fn emit_scroll(x: i32, y: i32, unit: u32, flags: u64) {
    if let Some(event) = scroll_event(x, y, unit, flags) {
        post_event(&event);
    }
}

/// 投递侧键绑定的浏览器快捷键，发送成对按下／抬起。
fn emit_shortcut(key: u16) {
    emit_key(key, COMMAND);
}

/// 投递指定修饰键与键码，不修改系统键位映射。
fn emit_key(key: u16, mods: u64) {
    for down in [true, false] {
        emit_key_phase(key, mods, down);
    }
}

fn key_event(key: u16, mods: u64, down: bool) -> Option<EventCopy> {
    tag_owned(
        unsafe { CGEventCreateKeyboardEvent(ptr::null(), key, down) },
        mods,
    )
}

/// 投递单个键事件，包含引擎暂停时的目标键释放。
fn emit_key_phase(key: u16, mods: u64, down: bool) -> bool {
    let Some(event) = key_event(key, mods, down) else {
        return false;
    };
    post_event(&event);
    true
}

fn click_pair(button: u8, mods: u64, point: Point) -> Option<[EventCopy; 2]> {
    let pair = match button {
        0 => [1, 2],
        1 => [3, 4],
        2 => [25, 26],
        _ => return None,
    };
    let make = |kind| {
        let event = tag_owned(
            unsafe { CGEventCreateMouseEvent(ptr::null(), kind, point, u32::from(button)) },
            mods,
        )?;
        unsafe { CGEventSetIntegerValueField(event.0, MOUSE_CLICK_COUNT, 1) };
        Some(event)
    };
    // 两个事件都创建后才投递，避免生成无法配对的按下。
    Some([make(pair[0])?, make(pair[1])?])
}

/// 在记录的位置投递单个成对合成点击。
fn emit_click(button: u8, mods: u64, point: Point) {
    if let Some(events) = click_pair(button, mods, point) {
        for event in &events {
            post_event(event);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 验证惯性标志独立于连续位：缺失连续标记的惯性事件也应完全透传。
    #[test]
    fn quartz_momentum_is_never_treated_as_a_discrete_notch() {
        let event = scroll_event(1, 1, 1, CONTROL).unwrap();
        unsafe {
            CGEventSetIntegerValueField(event.0, SCROLL_IS_CONTINUOUS, 0);
            CGEventSetIntegerValueField(event.0, SCROLL_MOMENTUM_PHASE, 0);
            assert!(!scroll_requires_native_delivery(event.0));
            CGEventSetIntegerValueField(event.0, SCROLL_MOMENTUM_PHASE, 2);
            assert!(scroll_requires_native_delivery(event.0));
            CGEventSetIntegerValueField(event.0, SCROLL_MOMENTUM_PHASE, 0);
            CGEventSetIntegerValueField(event.0, SCROLL_IS_CONTINUOUS, 1);
            assert!(scroll_requires_native_delivery(event.0));
        }
    }

    /// 方向拖动加载独立的目标修饰组合，并生成同一位置的按下与抬起。
    #[test]
    fn drag_modified_click_roundtrips_to_native_event_pair() {
        let target = COMMAND | CONTROL | (1 << 17) | (1 << 19);
        let json = format!(
            r#"{{"button":3,"mods":{CONTROL},"with_button":2,"trigger":"left","action":{{"kind":"click","button":1,"mods":{target}}},"passthrough":false}}"#
        );
        let mapping: bindings::MouseBinding = serde_json::from_str(&json).unwrap();
        let rules = [mapping];
        assert!(bindings::valid(&rules, &[]));
        let trigger = bindings::drag_trigger(-32., 7.).unwrap();
        assert!(bindings::release_mapping(&rules, 3, None, CONTROL, trigger).is_none());
        let caught = bindings::release_mapping(&rules, 3, Some(2), CONTROL, trigger).unwrap();
        let Action::Click { button, mods } = caught.action else {
            panic!("Expected modified click");
        };
        let point = Point { x: 12., y: 34. };
        let pair = click_pair(button, mods, point).unwrap();
        for (event, kind) in pair.iter().zip([3, 4]) {
            unsafe {
                assert_eq!(CGEventGetType(event.0), kind);
                assert_eq!(CGEventGetFlags(event.0) & MODS, target);
                let location = CGEventGetLocation(event.0);
                assert_eq!((location.x, location.y), (point.x, point.y));
            }
        }
    }

    #[test]
    fn quartz_outputs_keep_axes_and_modifiers_without_posting_events() {
        unsafe {
            let scroll = scroll_event(-2, 3, 1, CONTROL).unwrap();
            assert_eq!(
                CGEventGetIntegerValueField(scroll.0, HORIZONTAL_SCROLL_DELTA),
                -2
            );
            assert_eq!(
                CGEventGetIntegerValueField(scroll.0, VERTICAL_SCROLL_DELTA),
                3
            );
            assert_eq!(
                CGEventGetIntegerValueField(scroll.0, SOURCE_USER_DATA),
                OWN_TAG
            );
            assert_eq!(CGEventGetFlags(scroll.0) & MODS, CONTROL);
            assert!(scroll_event(0, 0, 1, 0).is_none());

            let pressed = key_event(6, COMMAND | CONTROL, true).unwrap();
            assert_eq!(CGEventGetIntegerValueField(pressed.0, KEY_CODE), 6);
            assert_eq!(CGEventGetFlags(pressed.0) & MODS, COMMAND | CONTROL);

            let point = Point { x: 12., y: 24. };
            let pair = click_pair(2, COMMAND, point).unwrap();
            for event in pair {
                assert_eq!(CGEventGetIntegerValueField(event.0, MOUSE_BUTTON_NUMBER), 2);
                assert_eq!(CGEventGetIntegerValueField(event.0, MOUSE_CLICK_COUNT), 1);
                assert_eq!(
                    CGEventGetIntegerValueField(event.0, SOURCE_USER_DATA),
                    OWN_TAG
                );
                assert_eq!(CGEventGetFlags(event.0) & MODS, COMMAND);
                let at = CGEventGetLocation(event.0);
                assert_eq!((at.x, at.y), (point.x, point.y));
            }
            assert!(click_pair(3, 0, point).is_none());
        }
    }

    #[test]
    fn elapsed_scroll_completes_after_delayed_tick_and_preserves_total() {
        let start = Instant::now();
        let mut m = Motion {
            x: -32,
            y: 57,
            applied: (0, 0),
            started: start,
            duration: Duration::from_millis(109),
            brake: 15,
            flags: 0,
            epoch: 0,
        };
        let (x0, y0, more) = m.tick(start + Duration::from_millis(19));
        assert!(more);
        let (x1, y1, more) = m.tick(start + Duration::from_millis(163));
        assert!(!more);
        assert_eq!((x0 + x1, y0 + y1), (-32, 57));
        assert_eq!(m.tick(start + Duration::from_millis(200)), (0, 0, false));
        assert_eq!(display_pulse(120.), Duration::from_secs_f64(1. / 120.));
        assert_eq!(display_pulse(0.), FALLBACK_PULSE);
    }

    #[test]
    fn distinguishes_recoverable_timeout_from_explicit_stop() {
        assert_eq!(
            tap_interruption(0xffff_fffe),
            Some(TapInterruption::Timeout)
        );
        assert_eq!(
            tap_interruption(0xffff_ffff),
            Some(TapInterruption::Stopped)
        );
        assert_eq!(tap_interruption(22), None);
    }

    /// 主按钮不依赖辅助按键编号且拖动、松开都匹配。
    #[test]
    fn mouse_phase() {
        use ButtonPhase::{Down, Drag, Up};
        assert!(button_phase(1, -1) == Some((0, Down)));
        assert!(button_phase(7, 7) == Some((1, Drag)));
        assert!(button_phase(26, 4) == Some((4, Up)));
        assert!(button_phase(25, 0).is_none());
    }

    #[test]
    fn zoom_pan_reverses_and_limits_output_rate() {
        let now = Instant::now();
        let mut z = ZoomPan {
            pending: 0.,
            gain: -1.,
            next: now,
        };
        assert_eq!(z.step(16., now), None);
        assert_eq!(z.step(16., now), Some(Action::ZoomOut));
        assert_eq!(z.step(-200., now), None);
        assert_eq!(
            z.step(0., now + Duration::from_millis(55)),
            Some(Action::ZoomIn)
        );
    }

    /// 小数余量逐帧保留，反向移动抵消余量。
    #[test]
    fn pan_preserves_fraction() {
        let mut p = Pan {
            fraction_x: 0.,
            fraction_y: 0.,
            gain: 0.25,
        };
        for _ in 0..3 {
            assert_eq!(p.step(-1., 1.), (0, 0));
        }
        assert_eq!(p.step(-1., 1.), (-1, 1));
        assert_eq!(p.step(1., -1.), (0, 0));
        assert_eq!(p.step(-1., 1.), (0, 0));
    }
}

#[cfg(test)]
#[test]
fn one_scroll_frame_coalesces_only_same_direction_axis_and_modifiers() {
    let mut frame = ScrollFrame::default();
    assert_eq!(frame.push(1, 2, COMMAND), None);
    assert_eq!(frame.push(4, 1, COMMAND), None);
    assert_eq!(frame.push(0, 0, 0), None);
    assert_eq!(frame.push(-1, 0, COMMAND), Some((5, 3, COMMAND)));
    assert_eq!(frame.push(-4, 0, 0), Some((-1, 0, COMMAND)));
    assert_eq!(frame.push(-1, 0, 0), None);
    assert_eq!(frame.take(), Some((-5, 0, 0)));
    assert_eq!(frame.take(), None);
}
