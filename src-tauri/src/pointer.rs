//! 按单个 HID 事件服务调整系统指针参数；只在用户点应用后写入。

use serde::Serialize;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    ffi::{c_char, c_void, CStr},
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};
pub(super) type Cf = *const c_void;

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDEventSystemClientCreateSimpleClient(alloc: Cf) -> Cf;
    fn IOHIDEventSystemClientCopyServiceForRegistryID(client: Cf, id: u64) -> Cf;
    fn IOHIDServiceClientConformsTo(service: Cf, page: u32, usage: u32) -> u8;
    fn IOHIDServiceClientCopyProperty(service: Cf, key: Cf) -> Cf;
    fn IOHIDServiceClientSetProperty(service: Cf, key: Cf, value: Cf) -> u8;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(value: Cf);
    fn CFEqual(first: Cf, second: Cf) -> u8;
    fn CFGetTypeID(value: Cf) -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Cf) -> u8;
    static kCFBooleanTrue: Cf;
    static kCFBooleanFalse: Cf;
    fn CFNumberCreate(alloc: Cf, kind: isize, value: Cf) -> Cf;
    fn CFNumberGetValue(number: Cf, kind: isize, output: *mut c_void) -> bool;
    fn CFStringCreateWithCString(alloc: Cf, utf: *const c_char, encoding: u32) -> Cf;
}

const RESOLUTION: &CStr = c"HIDPointerResolution";
const LINEAR: &CStr = c"HIDUseLinearScalingMouseAcceleration";
const ACCEL: &CStr = c"HIDMouseAcceleration";
const SIGNED_64: isize = 4;
const FIXED: f64 = 65536.0;

pub(super) struct Owned(pub(super) Cf);
impl Owned {
    pub(super) fn new(raw: Cf) -> Option<Self> {
        (!raw.is_null()).then(|| Self(raw))
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

struct Saved {
    // 事件客户端必须保留至还原；不会持久化到磁盘。
    _client: Owned,
    service: Owned,
    properties: Vec<Change>,
    refresh_pending: bool,
}
struct Change {
    key: Owned,
    before: Owned,
    after: Owned,
    attempted: bool,
}

thread_local! { static ACTIVE: RefCell<BTreeMap<u64, Saved>> = const { RefCell::new(BTreeMap::new()) }; }

#[derive(Serialize)]
pub(crate) struct Availability {
    speed: bool,
    acceleration: bool,
    custom: bool,
}

pub(super) fn key(name: &CStr) -> Option<Owned> {
    Owned::new(unsafe { CFStringCreateWithCString(ptr::null(), name.as_ptr(), 0x0800_0100) })
}
pub(super) fn copy(service: &Owned, key: &Owned) -> Option<Owned> {
    Owned::new(unsafe { IOHIDServiceClientCopyProperty(service.0, key.0) })
}
fn data(service: &Owned, name: &CStr) -> Option<(Owned, Owned)> {
    let k = key(name)?;
    let value = copy(service, &k)?;
    Some((k, value))
}
fn number(value: &Owned) -> Option<i64> {
    let mut result: i64 = 0;
    // CFNumberGetValue 只接受正确类型及足够大小的输出指针。
    unsafe {
        (CFGetTypeID(value.0) == CFNumberGetTypeID()
            && CFNumberGetValue(value.0, SIGNED_64, (&mut result as *mut i64).cast()))
        .then_some(result)
    }
}
fn boolean(value: &Owned) -> Option<bool> {
    unsafe {
        (CFGetTypeID(value.0) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(value.0) != 0)
    }
}
pub(super) fn equals(a: &Owned, b: &Owned) -> bool {
    unsafe { CFEqual(a.0, b.0) != 0 }
}
pub(super) fn write(service: &Owned, key: &Owned, value: Cf) -> bool {
    unsafe { IOHIDServiceClientSetProperty(service.0, key.0, value) != 0 }
}

fn connect(id: u64) -> Result<(Owned, Owned), String> {
    connect_device(id, 2).map_err(|e| e.to_owned())
}

pub(super) fn connect_device(id: u64, usage: u32) -> Result<(Owned, Owned), &'static str> {
    // 从本次扫描所得的精确 Registry ID 匹配，不猜测其他同型号设备。
    let client = Owned::new(unsafe { IOHIDEventSystemClientCreateSimpleClient(ptr::null()) })
        .ok_or("macOS HID event service unavailable")?;
    let service =
        Owned::new(unsafe { IOHIDEventSystemClientCopyServiceForRegistryID(client.0, id) })
            .ok_or("This device has no corresponding HID event service")?;
    if unsafe { IOHIDServiceClientConformsTo(service.0, 1, usage) } == 0 {
        return Err("The selected HID service does not match the device type");
    }
    Ok((client, service))
}

fn scaled(old: i64, factor: f64) -> Option<i64> {
    if !(0.5..=2.0).contains(&factor) || !(1..=16_384 * 65536).contains(&old) {
        return None;
    }
    let rate = (old as f64 / factor).round();
    (FIXED..=16_384.0 * FIXED)
        .contains(&rate)
        .then_some(rate as i64)
}

/// 单独验证速度、加速开关读数是否存在。缺少原值时不能安全恢复。
pub(crate) fn status(id: u64) -> Availability {
    let custom = ACTIVE.with(|states| states.borrow().contains_key(&id));
    let Ok((_client, service)) = connect(id) else {
        return Availability {
            speed: false,
            acceleration: false,
            custom,
        };
    };
    Availability {
        speed: data(&service, RESOLUTION)
            .and_then(|(_, v)| number(&v))
            .and_then(|v| scaled(v, 1.0))
            .is_some(),
        acceleration: data(&service, LINEAR)
            .and_then(|(_, v)| boolean(&v))
            .is_some(),
        custom,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Restore {
    RetryRead,
    Keep,
    WriteBaseline,
}

fn restore_action(read: Option<(bool, bool)>) -> Restore {
    match read {
        None => Restore::RetryRead,
        Some((false, true)) => Restore::WriteBaseline,
        // 当前是原值或外部值，无须写入。
        Some(_) => Restore::Keep,
    }
}

fn restore(saved: &mut Saved) -> bool {
    // 逆序撤销；无法读取或回读未确认的条目保留以供再次还原。
    for index in (0..saved.properties.len()).rev() {
        let c = &saved.properties[index];
        if !c.attempted {
            saved.properties.remove(index);
            continue;
        }
        let read = copy(&saved.service, &c.key)
            .map(|current| (equals(&current, &c.before), equals(&current, &c.after)));
        match restore_action(read) {
            Restore::RetryRead => continue,
            Restore::Keep => (),
            Restore::WriteBaseline => {
                saved.refresh_pending = true;
                if !write(&saved.service, &c.key, c.before.0)
                    || !copy(&saved.service, &c.key).is_some_and(|v| equals(&v, &c.before))
                {
                    continue;
                }
            }
        }
        saved.properties.remove(index);
    }
    if saved.refresh_pending && saved.properties.is_empty() {
        // 刷新时读取最新参数，不用会话开始时的快照覆盖外部设置。
        saved.refresh_pending = data(&saved.service, ACCEL)
            .filter(|(_, v)| number(v).is_some())
            .is_some_and(|(k, v)| !write(&saved.service, &k, v.0));
    }
    saved.properties.is_empty() && !saved.refresh_pending
}

/// 应用前保存原值，失败尝试撤销已完成的写入。
pub(crate) fn apply(
    id: u64,
    factor: f64,
    no_acceleration: Option<bool>,
) -> Result<Availability, String> {
    if !(0.5..=2.0).contains(&factor) {
        return Err("Mouse speed must be within 0.5–2.0×".into());
    }
    if CHORD.with(|slot| slot.borrow().as_ref().is_some_and(|s| s.id == id)) {
        return Err("Stop the modifier speed session on this device first".into());
    }
    reset(id)?;
    let (client, service) = connect(id)?;
    let mut saved = Saved {
        _client: client,
        service,
        properties: Vec::with_capacity(2),
        refresh_pending: false,
    };
    if (factor - 1.).abs() > 0.0001 {
        let (key, before) = data(&saved.service, RESOLUTION)
            .ok_or("Pointer speed not available for this device")?;
        let value = number(&before)
            .and_then(|v| scaled(v, factor))
            .ok_or("Pointer resolution outside supported range")?;
        let after = resolution(value)?;
        if !equals(&before, &after) {
            saved.properties.push(Change {
                key,
                before,
                after,
                attempted: false,
            });
        }
    }
    if let Some(disable) = no_acceleration {
        let (key, before) =
            data(&saved.service, LINEAR).ok_or("Pointer acceleration switch not readable")?;
        if boolean(&before).is_none() {
            return Err("Invalid pointer acceleration property".into());
        }
        let after = unsafe {
            extern "C" {
                fn CFRetain(value: Cf) -> Cf;
            }
            Owned::new(CFRetain(if disable {
                kCFBooleanTrue
            } else {
                kCFBooleanFalse
            }))
        }
        .ok_or("Cannot represent pointer acceleration switch")?;
        if !equals(&before, &after) {
            saved.properties.push(Change {
                key,
                before,
                after,
                attempted: false,
            });
        }
    }
    if saved.properties.is_empty() {
        return Ok(status(id));
    }
    // 同一个属性只能在仍等于快照时写入。将被尝试的写入记入回滚状态。
    let all_written = saved.properties.iter_mut().all(|c| {
        if !copy(&saved.service, &c.key).is_some_and(|current| equals(&current, &c.before)) {
            return false;
        }
        c.attempted = true;
        write(&saved.service, &c.key, c.after.0)
    });
    // 写回最新加速参数，通知系统重载速度。
    if !all_written
        || data(&saved.service, ACCEL)
            .filter(|(_, v)| number(v).is_some())
            .is_some_and(|(k, v)| !write(&saved.service, &k, v.0))
        || saved
            .properties
            .iter()
            .any(|c| !copy(&saved.service, &c.key).is_some_and(|actual| equals(&c.after, &actual)))
    {
        let complete = restore(&mut saved);
        if !complete {
            ACTIVE.with(|map| map.borrow_mut().insert(id, saved));
        }
        return Err(if complete {
            "macOS rejected or did not retain these pointer values"
        } else {
            "Some settings could not be restored; use Restore to retry"
        }
        .into());
    }
    if !saved.properties.is_empty() {
        ACTIVE.with(|states| states.borrow_mut().insert(id, saved));
    }
    Ok(status(id))
}

/// 只恢复当前进程修改过且未被其他程序再次改写的值。
pub(crate) fn reset(id: u64) -> Result<(), String> {
    ACTIVE.with(|states| {
        let mut states = states.borrow_mut();
        if states.get_mut(&id).is_some_and(|saved| !restore(saved)) {
            return Err("Could not restore this pointer's previous settings".into());
        }
        states.remove(&id);
        Ok(())
    })
}

/// 组合速度是显式选中的设备会话，不随启动自动接管。
struct SpeedChord {
    id: u64,
    mods: u64,
    requested: bool,
    applied: bool,
    saved: Saved,
}

thread_local! {
    static CHORD: RefCell<Option<SpeedChord>> = const { RefCell::new(None) };
    static CHORD_ISSUE: RefCell<Option<&'static str>> = const { RefCell::new(None) };
}
pub(crate) static WATCH_SPEED_MODS: AtomicBool = AtomicBool::new(false);

fn chord_matches(configured: u64, physical: u64, enabled: bool) -> bool {
    enabled && configured != 0 && physical & crate::bindings::MODS == configured
}

pub(crate) fn arm_speed_chord(id: u64, mods: u64, factor: f64) -> Result<(), String> {
    if mods == 0 || mods & !crate::bindings::MODS != 0 {
        return Err("Choose at least one of the four modifier keys".into());
    }
    if ACTIVE.with(|rows| rows.borrow().contains_key(&id)) {
        return Err("Restore the manual override on this device first".into());
    }
    stop_speed_chord()?;
    let (client, service) = connect(id)?;
    let (key, before) =
        data(&service, RESOLUTION).ok_or("Pointer speed not available for this device")?;
    let value = number(&before)
        .and_then(|v| scaled(v, factor))
        .ok_or("Unsupported speed multiplier or pointer resolution")?;
    let after = resolution(value)?;
    if equals(&before, &after) {
        return Err("Choose a speed modifier different from the current speed".into());
    }
    CHORD.with(|slot| {
        *slot.borrow_mut() = Some(SpeedChord {
            id,
            mods,
            applied: false,
            requested: false,
            saved: Saved {
                _client: client,
                service,
                properties: vec![Change {
                    key,
                    before,
                    after,
                    attempted: false,
                }],
                refresh_pending: false,
            },
        })
    });
    CHORD_ISSUE.with(|slot| *slot.borrow_mut() = None);
    WATCH_SPEED_MODS.store(true, Ordering::Release);
    Ok(())
}

fn resolution(value: i64) -> Result<Owned, String> {
    Owned::new(unsafe { CFNumberCreate(ptr::null(), SIGNED_64, (&value as *const i64).cast()) })
        .ok_or_else(|| "Cannot represent pointer resolution".to_owned())
}

fn refresh_cursor(service: &Owned) -> bool {
    data(service, ACCEL)
        .filter(|(_, v)| number(v).is_some())
        .is_none_or(|(k, v)| write(service, &k, v.0))
}

/// 只在组合状态变化时写；外部改动及失败均停止自动接管。
pub(crate) fn tick_speed_chord(flags: u64, enabled: bool) {
    let step = CHORD.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(s) = slot.as_mut() else {
            return Ok(());
        };
        let desired = chord_matches(s.mods, flags, enabled);
        if desired == s.requested {
            return Ok(());
        }
        s.requested = desired;
        let c = s
            .saved
            .properties
            .first_mut()
            .ok_or("Missing previous pointer value")?;
        let expected = if s.applied { &c.after } else { &c.before };
        let actual =
            copy(&s.saved.service, &c.key).ok_or("Pointer is disconnected or cannot be read")?;
        if !equals(&actual, expected) {
            return Err("Pointer setting changed outside this app; modifier control stopped");
        }
        let target = if desired { &c.after } else { &c.before };
        c.attempted = true;
        if !write(&s.saved.service, &c.key, target.0)
            || !refresh_cursor(&s.saved.service)
            || !copy(&s.saved.service, &c.key).is_some_and(|current| equals(&current, target))
        {
            return Err("macOS did not confirm the pointer speed; modifier control stopped");
        }
        s.applied = desired;
        c.attempted = desired;
        Ok(())
    });
    if let Err(issue) = step {
        let stopped = stop_speed_chord().is_ok();
        CHORD_ISSUE.with(|slot| {
            *slot.borrow_mut() = Some(if stopped {
                issue
            } else {
                "Pointer speed restore not yet verified. Use Stop and restore to retry."
            })
        });
    }
}

pub(crate) fn stop_speed_chord() -> Result<(), String> {
    WATCH_SPEED_MODS.store(false, Ordering::Release);
    CHORD.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(s) = slot.as_mut() {
            if !restore(&mut s.saved) {
                return Err("Pointer modifier restore could not be verified; retry Restore".into());
            }
        }
        *slot = None;
        CHORD_ISSUE.with(|issue| *issue.borrow_mut() = None);
        Ok(())
    })
}

pub(crate) fn speed_chord_device() -> Option<String> {
    CHORD.with(|slot| slot.borrow().as_ref().map(|s| s.id.to_string()))
}

#[derive(Serialize)]
pub(crate) struct ChordState {
    device_id: Option<String>,
    watching: bool,
    applied: bool,
    issue: Option<&'static str>,
}

pub(crate) fn speed_chord_state() -> ChordState {
    ChordState {
        device_id: speed_chord_device(),
        watching: WATCH_SPEED_MODS.load(Ordering::Acquire),
        applied: CHORD.with(|slot| slot.borrow().as_ref().is_some_and(|s| s.applied)),
        issue: CHORD_ISSUE.with(|slot| *slot.borrow()),
    }
}

/// 正常退出时恢复本次运行期间改动过的鼠标。
pub(crate) fn reset_all() {
    let _ = stop_speed_chord();
    let ids = ACTIVE.with(|states| states.borrow().keys().copied().collect::<Vec<_>>());
    for id in ids {
        let _ = reset(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn speed_modifier_starts_unselected_and_does_not_require_device_access() {
        let current = speed_chord_state();
        assert!(current.device_id.is_none());
        assert!(!current.watching && !current.applied && current.issue.is_none());
    }
    #[test]
    fn speed_modifier_matches_exact_combination_and_respects_pause() {
        let c = (1 << 17) | (1 << 19);
        assert!(chord_matches(c, c | (1 << 16), true));
        assert!(!chord_matches(c, c | (1 << 20), true));
        assert!(!chord_matches(c, 1 << 17, true));
        assert!(!chord_matches(c, c, false));
        assert!(!chord_matches(0, 0, true));
    }
    #[test]
    fn restore_only_writes_values_still_owned_by_session() {
        assert_eq!(restore_action(None), Restore::RetryRead);
        assert_eq!(restore_action(Some((false, true))), Restore::WriteBaseline);
        assert_eq!(restore_action(Some((true, false))), Restore::Keep);
        assert_eq!(restore_action(Some((false, false))), Restore::Keep);
        assert_eq!(restore_action(Some((true, true))), Restore::Keep);
    }

    #[test]
    fn device_speed_is_relative_to_original_resolution() {
        assert_eq!(scaled(800 * 65536, 2.0), Some(400 * 65536));
        assert_eq!(scaled(800 * 65536, 0.5), Some(1600 * 65536));
        assert_eq!(scaled(800 * 65536, f64::NAN), None);
        assert_eq!(scaled(0, 1.0), None);
        assert!(Owned::new(ptr::null()).is_none());
    }
}
