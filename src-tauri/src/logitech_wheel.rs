//! 直连 Logitech 滚轮设置。保留其他设备位，不修改接收器或配对。

use crate::hidpp::Request;
use serde::{Deserialize, Serialize};

type Reply = [u8; 16];
type WireResult = Result<Reply, String>;

fn advertised(raw: Reply) -> Option<(u8, u8)> {
    (raw[0] != 0 && raw[0] != 0xff && raw[1] & 0xe0 == 0).then_some((raw[0], raw[2]))
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Mode {
    FreeSpin,
    Ratchet,
}
impl Mode {
    fn code(self) -> u8 {
        match self {
            Self::FreeSpin => 1,
            Self::Ratchet => 2,
        }
    }
    fn from_code(code: u8) -> Result<Self, String> {
        match code {
            1 => Ok(Self::FreeSpin),
            2 => Ok(Self::Ratchet),
            _ => Err("Unexpected SmartShift mode".into()),
        }
    }
}
#[derive(Debug, Serialize)]
pub(crate) struct SmartShift {
    mode: Mode,
    threshold: u8,
    enhanced: bool,
    torque: Option<u8>,
}
#[derive(Deserialize)]
pub(crate) struct SmartChange {
    mode: Option<Mode>,
    threshold: Option<u8>,
    torque: Option<u8>,
}

/// 先读取模式、阈值和设备声明的段落阻力，指令只写用户显式选择的字段，应用后重新读取。
pub(crate) fn smartshift(
    wire: impl FnMut(Request) -> WireResult,
    change: Option<SmartChange>,
) -> Result<SmartShift, String> {
    smartshift_operation(wire, |_| change, || true)
}

pub(crate) fn toggle_smartshift(
    wire: impl FnMut(Request) -> WireResult,
    allowed: impl FnOnce() -> bool,
) -> Result<SmartShift, String> {
    smartshift_operation(
        wire,
        |previous| {
            Some(SmartChange {
                mode: Some(match previous.mode {
                    Mode::Ratchet => Mode::FreeSpin,
                    Mode::FreeSpin => Mode::Ratchet,
                }),
                threshold: None,
                torque: None,
            })
        },
        allowed,
    )
}

fn smartshift_operation(
    mut wire: impl FnMut(Request) -> WireResult,
    change: impl FnOnce(&SmartShift) -> Option<SmartChange>,
    allowed: impl FnOnce() -> bool,
) -> Result<SmartShift, String> {
    let enhanced = advertised(wire(Request::feature(0x2111, 0))?);
    let (index, read, write) = if let Some((index, _)) = enhanced {
        (index, 1, 2)
    } else {
        let (index, _) =
            advertised(wire(Request::feature(0x2110, 1))?).ok_or("SmartShift is not supported")?;
        (index, 0, 1)
    };
    let tunable = if enhanced.is_some() {
        wire(Request::setting(index, 0, 9, &[]))?[0] & 1 != 0
    } else {
        false
    };
    let decode = |r: Reply| -> Result<SmartShift, String> {
        Ok(SmartShift {
            mode: Mode::from_code(r[0])?,
            threshold: r[1],
            enhanced: enhanced.is_some(),
            torque: (tunable && (1..=100).contains(&r[2])).then_some(r[2]),
        })
    };
    let current = decode(wire(Request::setting(index, read, 10, &[]))?)?;
    let Some(change) = change(&current) else {
        return Ok(current);
    };
    if change
        .threshold
        .is_some_and(|t| t == 0 || (t > 50 && t != 255))
    {
        return Err("SmartShift threshold must be 1–50 or 255 for locked ratchet".into());
    }
    if change
        .torque
        .is_some_and(|t| !(1..=100).contains(&t) || current.torque.is_none())
    {
        return Err(
            "Wheel torque must be 1–100 and supported by the connected SmartShift device".into(),
        );
    }
    if change.mode.is_none_or(|m| m == current.mode)
        && change.threshold.is_none_or(|t| t == current.threshold)
        && change.torque.is_none_or(|t| Some(t) == current.torque)
    {
        return Ok(current);
    }
    // 部分增强设备要求同时附带当前段落模式，阻力设置才会生效。
    let mode = change.mode.or_else(|| change.torque.map(|_| current.mode));
    let params = [
        mode.map_or(0, Mode::code),
        change.threshold.unwrap_or(0),
        change.torque.unwrap_or(0),
    ];
    let len = if enhanced.is_some() && change.torque.is_some() {
        3
    } else {
        2
    };
    if !allowed() {
        return Err("SmartShift gesture is no longer active; no setting was changed".into());
    }
    wire(Request::setting(index, write, 11, &params[..len]))
        .map_err(|e| format!("SmartShift write not confirmed; read again before retrying: {e}"))?;
    let checked = wire(Request::setting(index, read, 12, &[]))
        .and_then(decode)
        .map_err(|e| format!("SmartShift may have changed; readback failed: {e}"))?;
    if change.mode.is_some_and(|m| m != checked.mode)
        || change.threshold.is_some_and(|t| t != checked.threshold)
        || change.torque.is_some_and(|t| {
            Some(t) != checked.torque
                || checked.mode != change.mode.unwrap_or(current.mode)
                || checked.threshold != change.threshold.unwrap_or(current.threshold)
        })
    {
        return Err("Device readback did not match the requested SmartShift settings".into());
    }
    Ok(checked)
}
#[derive(Debug, Serialize)]
pub(crate) struct HiRes {
    pub(crate) enabled: bool,
    multiplier: u8,
    vendor_route: bool,
}

pub(crate) fn high_resolution(
    wire: impl FnMut(Request) -> WireResult,
    target: Option<bool>,
) -> Result<HiRes, String> {
    high_resolution_guarded(wire, target, None)
}
/// 仅在设备仍报告预期模式时执行请求。
pub(crate) fn high_resolution_guarded(
    wire: impl FnMut(Request) -> WireResult,
    target: Option<bool>,
    expected: Option<bool>,
) -> Result<HiRes, String> {
    high_resolution_if_current(wire, target, expected, || true)?
        .ok_or_else(|| "Hardware wheel update was cancelled".to_owned())
}

/// 在设备读取完成、发送写入前校验请求；取消时返回空值且不改变设备。
pub(crate) fn high_resolution_if_current(
    mut wire: impl FnMut(Request) -> WireResult,
    target: Option<bool>,
    expected: Option<bool>,
    is_current: impl FnOnce() -> bool,
) -> Result<Option<HiRes>, String> {
    const KEY: u8 = 0b10;
    let (index, _) = advertised(wire(Request::feature(0x2121, 0))?)
        .ok_or("Hardware Hi-Res Wheel is not supported")?;
    let multiplier = wire(Request::setting(index, 0, 9, &[]))?[0];
    if multiplier <= 1 {
        return Err("The connected device does not advertise higher wheel resolution".into());
    }
    let mut raw = wire(Request::setting(index, 1, 10, &[]))?[0];
    if !is_current() {
        return Ok(None);
    }
    if expected.is_some_and(|old| old != (raw & KEY != 0)) {
        return Err("Hardware wheel mode changed elsewhere; did not overwrite it".into());
    }
    if let Some(target) = target.filter(|t| *t != (raw & KEY != 0)) {
        let changed = (raw & !KEY) | if target { KEY } else { 0 };
        wire(Request::setting(index, 2, 11, &[changed])).map_err(|e| {
            format!("Hardware wheel write not confirmed; read again before retrying: {e}")
        })?;
        raw = wire(Request::setting(index, 1, 12, &[]))
            .map_err(|e| format!("Hardware wheel may have changed; readback failed: {e}"))?[0];
        if raw != changed {
            return Err("Device readback did not match hardware wheel settings".into());
        }
    }
    Ok(Some(HiRes {
        enabled: raw & KEY != 0,
        multiplier,
        vendor_route: raw & 1 != 0,
    }))
}

/// 拇指轮公开的常规报告设置；不启用私有事件接管。
#[derive(Debug, Serialize)]
pub(crate) struct Thumb {
    inverted: bool,
    diverted: bool,
    resolution: u16,
}

pub(crate) fn thumb(
    wire: impl FnMut(Request) -> WireResult,
    invert: Option<bool>,
) -> Result<Thumb, String> {
    thumb_setting(wire, invert, false)
}

/// 仅用于明确恢复标准横滚，不提供无接收端时开启独立设备报告的入口。
pub(crate) fn thumb_standard(wire: impl FnMut(Request) -> WireResult) -> Result<Thumb, String> {
    thumb_setting(wire, None, true)
}

fn thumb_setting(
    mut wire: impl FnMut(Request) -> WireResult,
    invert: Option<bool>,
    standard: bool,
) -> Result<Thumb, String> {
    let (index, _) = advertised(wire(Request::feature(0x2150, 0))?)
        .ok_or("This mouse does not advertise a thumb wheel")?;
    let info = wire(Request::setting(index, 0, 9, &[]))?;
    let resolution = u16::from_be_bytes([info[0], info[1]]);
    let decode = |p: Reply| -> Result<Thumb, String> {
        if p[0] > 1 {
            return Err("Unknown thumb wheel reporting mode".into());
        }
        Ok(Thumb {
            diverted: p[0] == 1,
            inverted: p[1] & 1 != 0,
            resolution,
        })
    };
    let raw = wire(Request::setting(index, 1, 10, &[]))?;
    let before = decode(raw)?;
    // 更新明确请求的那一位，保留方向和报告模式的其余位。
    let changed = [
        if standard { 0 } else { raw[0] },
        invert.map_or(raw[1], |reversed| (raw[1] & !1) | u8::from(reversed)),
    ];
    if raw[..2] == changed {
        return Ok(before);
    }
    wire(Request::setting(index, 2, 11, &changed))
        .map_err(|e| format!("Thumb wheel write not confirmed; read again before retrying: {e}"))?;
    let after = wire(Request::setting(index, 1, 12, &[]))
        .map_err(|e| format!("Thumb wheel may have changed; readback failed: {e}"))?;
    if after[..2] != changed {
        return Err(
            "Device readback did not preserve the requested direction, route and flags".into(),
        );
    }
    decode(after)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn smartshift_enhanced_updates_only_selected_field() {
        let mut writes = 0;
        let r = smartshift(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => {
                        assert_eq!(&q.report[4..6], &[0x21, 0x11]);
                        p[0] = 4;
                    }
                    (4, 0) => {}
                    (4, 1) => {
                        p[0] = 2;
                        p[1] = if writes == 0 { 25 } else { 30 };
                    }
                    (4, 2) => {
                        assert_eq!(&q.report[4..7], &[0, 30, 0]);
                        writes += 1;
                    }
                    _ => panic!("Unexpected request"),
                }
                Ok(p)
            },
            Some(SmartChange {
                mode: None,
                threshold: Some(30),
                torque: None,
            }),
        )
        .unwrap();
        assert!(r.enhanced);
        assert_eq!(r.threshold, 30);
        assert_eq!(writes, 1);
    }

    #[test]
    fn smartshift_torque_preserves_ratchet_and_threshold() {
        let mut value = 20;
        let reading = smartshift(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 3,
                    (3, 0) => p[0] = 1,
                    (3, 1) => p[..3].copy_from_slice(&[2, 25, value]),
                    (3, 2) => {
                        assert_eq!(q.report[4..7], [2, 0, 42]);
                        value = q.report[6];
                    }
                    _ => panic!("Unexpected torque request"),
                }
                Ok(p)
            },
            Some(SmartChange {
                mode: None,
                threshold: None,
                torque: Some(42),
            }),
        )
        .unwrap();
        assert_eq!(reading.mode, Mode::Ratchet);
        assert_eq!(reading.threshold, 25);
        assert_eq!(reading.torque, Some(42));
    }

    #[test]
    fn smartshift_toggle_rechecks_session_before_writing() {
        let mut written = None;
        let mut exchange = |q: Request| {
            let mut p = [0; 16];
            match (q.report[2], q.report[3] >> 4) {
                (0, 0) if q.report[5] == 0x10 => p[0] = 8,
                (0, 0) => (),
                (8, 0) => p[..2].copy_from_slice(&[written.unwrap_or(2), 28]),
                (8, 1) => {
                    assert_eq!(q.report[5], 0);
                    written = Some(q.report[4]);
                }
                _ => panic!("unexpected command"),
            }
            Ok(p)
        };
        assert!(toggle_smartshift(&mut exchange, || false).is_err());
        assert_eq!(
            toggle_smartshift(&mut exchange, || true).unwrap().mode,
            Mode::FreeSpin
        );
        assert_eq!(written, Some(1));
    }

    #[test]
    fn hardware_hires_preserves_route_and_inversion() {
        let mut raw = 0x05;
        let mut writes = 0;
        let v = high_resolution(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 6,
                    (6, 0) => p[0] = 8,
                    (6, 1) => p[0] = raw,
                    (6, 2) => {
                        raw = q.report[4];
                        writes += 1;
                    }
                    _ => panic!("Unexpected request"),
                }
                Ok(p)
            },
            Some(true),
        )
        .unwrap();
        assert_eq!(raw, 0x07);
        assert!(v.enabled && v.vendor_route);
        assert_eq!(writes, 1);
    }
    /// 设备读取完成后若用户已切换规则，只返回取消，不提交旧模式。
    #[test]
    fn stale_hires_request_leaves_device_unchanged() {
        let mut writes = 0;
        let result = high_resolution_if_current(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 7,
                    (7, 0) => p[0] = 8,
                    (7, 1) => p[0] = 0,
                    (7, 2) => writes += 1,
                    _ => panic!("Unexpected request"),
                }
                Ok(p)
            },
            Some(true),
            Some(false),
            || false,
        );
        assert!(result.unwrap().is_none());
        assert_eq!(writes, 0);
    }

    #[test]
    fn profile_restore_does_not_overwrite_external_wheel_change() {
        let mut writes = 0;
        let result = high_resolution_guarded(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 7,
                    (7, 0) => p[0] = 8,
                    (7, 1) => p[0] = 0,
                    (7, 2) => {
                        writes += 1;
                    }
                    _ => panic!("Unexpected request"),
                }
                Ok(p)
            },
            Some(false),
            Some(true),
        );
        assert!(result.unwrap_err().contains("changed elsewhere"));
        assert_eq!(writes, 0);
    }
    #[test]
    fn keeps_thumb_wheel_routing_and_checks_reported_direction() {
        let mut inverted = 0;
        let t = thumb(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 5,
                    (5, 0) => p[..2].copy_from_slice(&[1, 0]),
                    (5, 1) => {
                        p[0] = 1;
                        p[1] = inverted | 4;
                    }
                    (5, 2) => {
                        assert_eq!(&q.report[4..6], &[1, 5]);
                        inverted = q.report[5] & 1;
                    }
                    _ => panic!("unexpected operation"),
                }
                Ok(p)
            },
            Some(true),
        )
        .unwrap();
        assert!(t.inverted && t.diverted);
        assert_eq!(t.resolution, 256);
    }
    #[test]
    fn restoring_standard_thumb_routing_keeps_direction_and_other_bits() {
        let mut mode = 1;
        let mut writes = 0;
        let mut exchange = |q: Request| {
            let mut p = [0; 16];
            match (q.report[2], q.report[3] >> 4) {
                (0, 0) => p[0] = 5,
                (5, 0) => p[..2].copy_from_slice(&[1, 0]),
                (5, 1) => p[..2].copy_from_slice(&[mode, 7]),
                (5, 2) => {
                    assert_eq!(&q.report[4..6], &[0, 7]);
                    mode = 0;
                    writes += 1;
                }
                _ => panic!("unexpected operation"),
            }
            Ok(p)
        };
        let state = thumb_standard(&mut exchange).unwrap();
        assert!(state.inverted && !state.diverted);
        thumb_standard(exchange).unwrap();
        assert_eq!(writes, 1);
    }
}
