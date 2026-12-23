//! 使用公开 IOKit API 枚举 HID；主动测速期间仅统计鼠标报告时间。

use serde::Serialize;
use std::{
    ffi::{c_char, c_void, CStr},
    ptr,
};

type Cf = *const c_void;

/// 配置文件界面可展示的设备字段，省略序列号和设备路径。
#[derive(Serialize)]
pub(crate) struct Device {
    device_id: String,
    product: String,
    vendor_id: u64,
    product_id: u64,
    transport: String,
    usage: String,
}

#[link(name = "IOKit", kind = "framework")]
extern "C" {
    fn IOHIDManagerCreate(allocator: Cf, options: u32) -> Cf;
    fn IOHIDManagerSetDeviceMatching(manager: Cf, matching: Cf);
    fn IOHIDManagerCopyDevices(manager: Cf) -> Cf;
    fn IOHIDDeviceGetProperty(device: Cf, key: Cf) -> Cf;
    fn IOHIDDeviceConformsTo(device: Cf, page: u32, usage: u32) -> u8;
    fn IOHIDDeviceGetService(device: Cf) -> u32;
    fn IORegistryEntryGetRegistryEntryID(service: u32, id: *mut u64) -> i32;
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFSetGetCount(set: Cf) -> isize;
    fn CFSetGetValues(set: Cf, values: *mut Cf);
    fn CFGetTypeID(object: Cf) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFStringCreateWithCString(allocator: Cf, s: *const c_char, encoding: u32) -> Cf;
    fn CFStringGetCString(s: Cf, buffer: *mut c_char, count: isize, encoding: u32) -> bool;
    fn CFNumberGetValue(number: Cf, kind: isize, out: *mut c_void) -> bool;
    fn CFRelease(object: Cf);
}

/// CoreFoundation 的 UTF-8 编码常量。
const UTF8: u32 = 0x0800_0100;
/// CoreFoundation 的有符号 64 位数字类型。
const SIGNED_64: isize = 4;
/// Manager 对象和集合的拥有引用。
struct Owned(Cf);
impl Drop for Owned {
    /// 释放由 Create/Copy 返回的非空引用。
    fn drop(&mut self) {
        unsafe {
            CFRelease(self.0);
        }
    }
}

/// 枚举标准 Generic Desktop 鼠标和键盘，无权读取或无匹配时返回空表。
pub(crate) fn scan() -> Result<Vec<Device>, String> {
    with_devices(|devices| {
        // 借用设备引用只在容器及 HID 管理器仍然有效时使用。
        unsafe {
            let mut result = Vec::new();
            for device in devices.into_iter().filter(|p| !p.is_null()) {
                let usage = if is_mouse(device) {
                    "Mouse"
                } else if number(device, c"PrimaryUsagePage") == 1
                    && number(device, c"PrimaryUsage") == 6
                {
                    "Keyboard"
                } else {
                    continue;
                };
                let product = string(device, c"Product");
                let vendor_id = number(device, c"VendorID");
                let product_id = number(device, c"ProductID");
                let transport = string(device, c"Transport");
                if !product.is_empty() {
                    result.push(Device {
                        device_id: registry_id(device)
                            .map(|id| id.to_string())
                            .unwrap_or_default(),
                        product,
                        vendor_id,
                        product_id,
                        transport,
                        usage: usage.to_owned(),
                    });
                }
                if result.len() == 64 {
                    break;
                }
            }
            Ok(result)
        }
    })
}

/// 以内核本次枚举产生的 ID 区分同型号设备，不读取硬件序列号。
pub(super) unsafe fn registry_id(device: Cf) -> Option<u64> {
    let handle = IOHIDDeviceGetService(device);
    let mut id = 0;
    (handle != 0 && IORegistryEntryGetRegistryEntryID(handle, &mut id) == 0).then_some(id)
}

/// 对当前枚举列表运行同步访问，设备引用不能保存到闭包外。
pub(super) fn with_devices<T>(
    visit: impl FnOnce(Vec<Cf>) -> Result<T, String>,
) -> Result<T, String> {
    // 设备和集合引用在同一个线程使用，visit 返回之后再释放。
    unsafe {
        let manager = IOHIDManagerCreate(ptr::null(), 0);
        if manager.is_null() {
            return Err("IOHIDManager unavailable".to_owned());
        }
        let manager = Owned(manager);
        IOHIDManagerSetDeviceMatching(manager.0, ptr::null());
        let set = IOHIDManagerCopyDevices(manager.0);
        if set.is_null() {
            return visit(Vec::new());
        }
        let set = Owned(set);
        let n = CFSetGetCount(set.0);
        if !(0..=4096).contains(&n) {
            return Err("Invalid HID device count".to_owned());
        }
        let mut devices = vec![ptr::null(); n as usize];
        if n > 0 {
            CFSetGetValues(set.0, devices.as_mut_ptr());
        }
        visit(devices)
    }
}

/// 检测标准鼠标顶层集合，不接收标准键盘。
pub(super) unsafe fn is_mouse(device: Cf) -> bool {
    IOHIDDeviceConformsTo(device, 1, 2) != 0
        || (number(device, c"PrimaryUsagePage") == 1 && number(device, c"PrimaryUsage") == 2)
}

/// 获取借用的设备属性值；键由函数内持有。
unsafe fn property(device: Cf, key: &CStr) -> Cf {
    let raw = CFStringCreateWithCString(ptr::null(), key.as_ptr(), UTF8);
    if raw.is_null() {
        return ptr::null();
    }
    let key = Owned(raw);
    IOHIDDeviceGetProperty(device, key.0)
}

/// 读取正式的字符串属性，拒绝错误类型、长字符串和空引用。
pub(super) unsafe fn string(device: Cf, key: &CStr) -> String {
    let raw = property(device, key);
    if raw.is_null() || CFGetTypeID(raw) != CFStringGetTypeID() {
        return String::new();
    }
    let mut buf = [0u8; 256];
    if !CFStringGetCString(raw, buf.as_mut_ptr().cast(), buf.len() as isize, UTF8) {
        return String::new();
    }
    CStr::from_bytes_until_nul(&buf)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// 读取设备 ID 等 unsigned 元数据；负数和错误类型回退为零。
pub(super) unsafe fn number(device: Cf, key: &CStr) -> u64 {
    let raw = property(device, key);
    if raw.is_null() || CFGetTypeID(raw) != CFNumberGetTypeID() {
        return 0;
    }
    let mut out = 0i64;
    if !CFNumberGetValue(raw, SIGNED_64, (&mut out as *mut i64).cast()) {
        return 0;
    }
    u64::try_from(out).unwrap_or_default()
}
