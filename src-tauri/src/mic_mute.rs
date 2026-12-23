//! 只切换默认麦克风原生静音属性，不打开麦克风流、不调整输入增益。

use std::{ffi::c_void, ptr};

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
const SYSTEM: u32 = 1;
const DEFAULT_INPUT: Address = Address {
    selector: u32::from_be_bytes(*b"dIn "),
    scope: u32::from_be_bytes(*b"glob"),
    element: 0,
};
const INPUT_MUTE: Address = Address {
    selector: u32::from_be_bytes(*b"mute"),
    scope: u32::from_be_bytes(*b"inpt"),
    element: 0,
};

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyData(
        object: u32,
        property: *const Address,
        qual_size: u32,
        qualifiers: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectHasProperty(object: u32, property: *const Address) -> u8;
    fn AudioObjectIsPropertySettable(
        object: u32,
        property: *const Address,
        settable: *mut u8,
    ) -> i32;
    fn AudioObjectSetPropertyData(
        object: u32,
        property: *const Address,
        qual_size: u32,
        qualifiers: *const c_void,
        size: u32,
        data: *const c_void,
    ) -> i32;
}

fn read(object: u32, property: &Address) -> Result<u32, String> {
    let mut size = 4_u32;
    let mut value = 0_u32;
    // 地址、长度和数据缓冲均匹配 CoreAudio 属性类型。
    let rc = unsafe {
        AudioObjectGetPropertyData(
            object,
            property,
            0,
            ptr::null(),
            &mut size,
            (&mut value as *mut u32).cast(),
        )
    };
    if rc != 0 || size != 4 {
        return Err(format!("CoreAudio property read unavailable ({rc})"));
    }
    Ok(value)
}

fn next_mute(old: u32) -> Option<u32> {
    match old {
        0 => Some(1),
        1 => Some(0),
        _ => None,
    }
}

pub(crate) fn toggle() -> Result<bool, String> {
    let device = read(SYSTEM, &DEFAULT_INPUT)?;
    let mut can_set = 0_u8;
    if device == 0
        || unsafe { AudioObjectHasProperty(device, &INPUT_MUTE) } == 0
        || unsafe { AudioObjectIsPropertySettable(device, &INPUT_MUTE, &mut can_set) } != 0
        || can_set == 0
    {
        return Err("Default microphone does not support a native mute switch".into());
    }
    let target =
        next_mute(read(device, &INPUT_MUTE)?).ok_or("Invalid native microphone mute status")?;
    if read(SYSTEM, &DEFAULT_INPUT)? != device {
        return Err("Default microphone changed; no setting was written".into());
    }
    // 只发给本次读取且仍为系统默认的输入设备；从不修改输出。
    let rc = unsafe {
        AudioObjectSetPropertyData(
            device,
            &INPUT_MUTE,
            0,
            ptr::null(),
            4,
            (&target as *const u32).cast(),
        )
    };
    if rc != 0 || read(device, &INPUT_MUTE)? != target {
        return Err(format!("Microphone mute change not confirmed ({rc})"));
    }
    Ok(target != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_mute_state_is_not_written() {
        assert_eq!(next_mute(0), Some(1));
        assert_eq!(next_mute(1), Some(0));
        assert_eq!(next_mute(2), None);
        assert_ne!(INPUT_MUTE.scope, DEFAULT_INPUT.scope);
    }
}
