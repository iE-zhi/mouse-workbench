//! 按设备写入系统 HID 单键替换，不修改键盘固件，也不拦截或记录实际键盘输入。

use crate::pointer::{self, Cf, Owned};
use serde::{Deserialize, Serialize};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    ptr,
};

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataCreate(allocator: Cf, bytes: *const u8, len: isize) -> Cf;
    fn CFPropertyListCreateWithData(
        allocator: Cf,
        data: Cf,
        options: usize,
        format: *mut isize,
        error: *mut Cf,
    ) -> Cf;
    fn CFGetTypeID(value: Cf) -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(array: Cf) -> isize;
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Mapping {
    from: u16,
    to: u16,
}

#[derive(Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Status {
    Available,
    Active,
    Existing,
    Unavailable,
}

struct Session {
    _client: Owned,
    service: Owned,
    key: Owned,
    set_value: Owned,
    clear_value: Owned,
}

thread_local! { static SESSIONS: RefCell<BTreeMap<u64, Session>> = const { RefCell::new(BTreeMap::new()) }; }

fn allowed(key: u16) -> bool {
    matches!(key, 0x04..=0x65 | 0x67..=0x73 | 0xE0..=0xE7)
}

fn validate(rows: &[Mapping]) -> Result<(), String> {
    if rows.len() > 24 {
        return Err("Maximum 24 physical key substitutions".into());
    }
    let mut seen = BTreeSet::new();
    if !rows
        .iter()
        .all(|m| m.from != m.to && allowed(m.from) && allowed(m.to) && seen.insert(m.from))
    {
        return Err("Use defined keyboard usages and one destination per source".into());
    }
    Ok(())
}

fn count(value: &Owned) -> Option<isize> {
    unsafe { (CFGetTypeID(value.0) == CFArrayGetTypeID()).then(|| CFArrayGetCount(value.0)) }
}

/// 将标准键盘页和 usage 编码为系统所需的数组字典。
fn plist(rows: &[Mapping]) -> Result<Owned, String> {
    validate(rows)?;
    let mut body =
        String::from(r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><array>"#);
    for row in rows {
        let src = (0x07_u64 << 32) | u64::from(row.from);
        let dst = (0x07_u64 << 32) | u64::from(row.to);
        let _ = write!(body, "<dict><key>HIDKeyboardModifierMappingSrc</key><integer>{src}</integer><key>HIDKeyboardModifierMappingDst</key><integer>{dst}</integer></dict>");
    }
    body.push_str("</array></plist>");
    // 仅从已验证的数值构造 plist，无外部文件、命令或库加载。
    unsafe {
        let data = Owned::new(CFDataCreate(
            ptr::null(),
            body.as_ptr(),
            body.len() as isize,
        ))
        .ok_or("Could not allocate key map")?;
        Owned::new(CFPropertyListCreateWithData(
            ptr::null(),
            data.0,
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        ))
        .ok_or_else(|| "Could not encode key map".to_owned())
    }
}

fn is_empty(value: Option<Owned>) -> bool {
    value.as_ref().is_none_or(|v| count(v) == Some(0))
}

pub(crate) fn status(id: u64) -> Status {
    if SESSIONS.with(|sessions| {
        sessions.borrow().get(&id).is_some_and(|s| {
            pointer::copy(&s.service, &s.key)
                .is_some_and(|value| pointer::equals(&value, &s.set_value))
        })
    }) {
        return Status::Active;
    }
    let Ok((_client, service)) = pointer::connect_device(id, 6) else {
        return Status::Unavailable;
    };
    let Some(key) = pointer::key(c"UserKeyMapping") else {
        return Status::Unavailable;
    };
    if is_empty(pointer::copy(&service, &key)) {
        Status::Available
    } else {
        Status::Existing
    }
}

/// 只在用户显式要求时为指定键盘写入。未知设备、现有映射均维持不变。
pub(crate) fn apply(id: u64, rows: &[Mapping]) -> Result<Status, String> {
    if rows.is_empty() {
        return Err("Add at least one physical key substitution".into());
    }
    let set_value = plist(rows)?;
    let clear_value = plist(&[])?;
    reset(id)?;
    let (client, service) = pointer::connect_device(id, 6)?;
    let key = pointer::key(c"UserKeyMapping").ok_or("Could not allocate property key")?;
    if !is_empty(pointer::copy(&service, &key)) {
        return Err("This keyboard already has an external key map; it was not changed".into());
    }
    if !pointer::write(&service, &key, set_value.0) {
        return Err("macOS denied the key map; no permissions were changed".into());
    }
    if !pointer::copy(&service, &key).is_some_and(|v| pointer::equals(&v, &set_value)) {
        return Err(
            "macOS did not confirm the key map; no other map was overwritten for rollback".into(),
        );
    }
    SESSIONS.with(|sessions| {
        sessions.borrow_mut().insert(
            id,
            Session {
                _client: client,
                service,
                key,
                set_value,
                clear_value,
            },
        )
    });
    Ok(Status::Active)
}

/// 只撤销仍与本次应用一致的映射；保留之后由外部程序设置的值。
pub(crate) fn reset(id: u64) -> Result<(), String> {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        if let Some(s) = sessions.get(&id) {
            let matches = pointer::copy(&s.service, &s.key)
                .is_some_and(|value| pointer::equals(&value, &s.set_value));
            if matches
                && (!pointer::write(&s.service, &s.key, s.clear_value.0)
                    || !is_empty(pointer::copy(&s.service, &s.key)))
            {
                return Err("macOS did not confirm restoration".into());
            }
        }
        sessions.remove(&id);
        Ok(())
    })
}
pub(crate) fn reset_all() {
    let ids = SESSIONS.with(|s| s.borrow().keys().copied().collect::<Vec<_>>());
    for id in ids {
        let _ = reset(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_and_encodes_standard_keys() {
        let a = Mapping {
            from: 0xE4,
            to: 0xE6,
        };
        let b = Mapping {
            from: 0xE6,
            to: 0xE4,
        };
        assert_eq!(count(&plist(&[a, b]).unwrap()), Some(2));
        assert_eq!(count(&plist(&[]).unwrap()), Some(0));
        assert!(plist(&[a, a]).is_err());
        assert!(plist(&[Mapping { from: 0x66, to: 4 }]).is_err());
        assert!(plist(&[Mapping { from: 4, to: 4 }]).is_err());
    }
}
