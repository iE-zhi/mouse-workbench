//! 通过 macOS 登录项服务管理当前应用，不安装辅助进程。

use objc2::{
    msg_send,
    rc::autoreleasepool,
    runtime::{AnyClass, AnyObject, Bool},
};
use objc2_foundation::NSError;
use serde::Serialize;
use std::{
    ffi::{c_char, c_void},
    ptr,
    sync::Once,
};

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
}

/// 只在首次显示登录项设置时加载系统框架，兼容没有 SMAppService 的系统。
static LOAD: Once = Once::new();

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum State {
    Disabled,
    Enabled,
    RequiresApproval,
    NotFound,
    Unavailable,
}

fn service_class() -> Option<&'static AnyClass> {
    LOAD.call_once(|| {
        let path = c"/System/Library/Frameworks/ServiceManagement.framework/ServiceManagement";
        // 保留系统框架句柄到进程结束；2 是 dlopen 的 RTLD_NOW。
        unsafe {
            dlopen(path.as_ptr(), 2);
        }
    });
    AnyClass::get(c"SMAppService")
}

unsafe fn read(service: *mut AnyObject) -> State {
    if service.is_null() {
        return State::Unavailable;
    }
    // SMAppServiceStatus 在 Apple 的头文件中是 NSInteger。
    match unsafe { msg_send![service, status] } {
        0isize => State::Disabled,
        1 => State::Enabled,
        2 => State::RequiresApproval,
        3 => State::NotFound,
        _ => State::Unavailable,
    }
}

/// 只查状态，不注册登录项。
pub(crate) fn status() -> State {
    autoreleasepool(|_| {
        let Some(class) = service_class() else {
            return State::Unavailable;
        };
        unsafe {
            let service: *mut AnyObject = msg_send![class, mainAppService];
            read(service)
        }
    })
}

/// 只响应设置页显式操作，并以系统返回的状态确认是否需要用户批准。
pub(crate) fn set(enabled: bool) -> Result<State, String> {
    autoreleasepool(|_| {
        let class = service_class().ok_or("Login launch requires macOS 13 or later")?;
        unsafe {
            let service: *mut AnyObject = msg_send![class, mainAppService];
            let state = read(service);
            if state == State::Unavailable {
                return Err(
                    "Login item is not available for this app location or signature".into(),
                );
            }
            if (enabled && state == State::Enabled)
                || (!enabled && matches!(state, State::Disabled | State::NotFound))
            {
                return Ok(state);
            }
            let mut error: *mut NSError = ptr::null_mut();
            let result: Bool = if enabled {
                msg_send![service, registerAndReturnError: &mut error as *mut *mut NSError]
            } else {
                msg_send![service, unregisterAndReturnError: &mut error as *mut *mut NSError]
            };
            let next = read(service);
            if result.as_bool() || (enabled && next == State::RequiresApproval) {
                Ok(next)
            } else if let Some(error) = error.as_ref() {
                Err(error.localizedDescription().to_string())
            } else {
                Err("Could not change login item registration".into())
            }
        }
    })
}
