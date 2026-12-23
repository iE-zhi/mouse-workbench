//! 有线 Logitech 键盘的 Fn 和背光设置，不变更主机连接、配对或固件。

use crate::hidpp::Request;
use serde::{Deserialize, Serialize};
type Wire = Result<[u8; 16], String>;

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Control {
    Fn,
    BacklightTimer,
    BacklightLevel,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub(crate) struct Reading {
    pub(crate) value: u8,
    pub(crate) values: Vec<u8>,
    pub(crate) writable: bool,
}

fn lookup(wire: &mut impl FnMut(Request) -> Wire, ids: &[u16]) -> Result<(u8, u8), String> {
    for (slot, &id) in ids.iter().enumerate() {
        let p = wire(Request::feature(id, slot as u8))?;
        if p[0] != 0 && p[0] != 0xff && p[1] & 0xe0 == 0 {
            return Ok((p[0], p[2]));
        }
    }
    Err("The requested Logitech keyboard capability is not supported".into())
}

pub(crate) fn run(
    mut wire: impl FnMut(Request) -> Wire,
    control: Control,
    target: Option<u8>,
) -> Result<Reading, String> {
    let codes: &[u16] = match control {
        Control::Fn => &[0x40a2, 0x40a0],
        Control::BacklightTimer => &[0x1981],
        Control::BacklightLevel => &[0x1982],
    };
    let (index, version) = lookup(&mut wire, codes)?;
    let before = wire(Request::setting(index, 0, 10, &[]))?;
    let (field, values, writable) = match control {
        Control::Fn => (0, vec![0, 1], true),
        Control::BacklightTimer => (0, vec![0, 2, 5, 10, 20, 60, 180], true),
        Control::BacklightLevel => {
            if version < 3 {
                return Err("This backlight protocol version is read-only in this app".into());
            }
            let n = wire(Request::setting(index, 2, 11, &[]))?[0];
            if !(2..=100).contains(&n) {
                return Err("Invalid or unsupported number of backlight levels".into());
            }
            let manual = before[0] == 1 && before[2] & 0x20 != 0 && (before[1] >> 3) & 3 == 3;
            (5, (0..n).collect(), manual)
        }
    };
    if !values.contains(&before[field]) {
        return Err("The keyboard reported an unrecognized value".into());
    }
    let Some(target) = target.filter(|t| *t != before[field]) else {
        return Ok(Reading {
            value: before[field],
            values,
            writable,
        });
    };
    if !writable {
        return Err("Keyboard illumination must already be enabled and in manual mode".into());
    }
    if !values.contains(&target) {
        return Err("Requested value is not supported by this keyboard".into());
    }
    let mut params = vec![target];
    if matches!(control, Control::BacklightLevel) {
        // 保持已启用标志、原模式、计时参数。0xff 表示不要更改光效。
        params = vec![before[0], before[1], 0xff, target];
        params.extend_from_slice(&before[6..12]);
    }
    wire(Request::setting(index, 1, 12, &params))
        .map_err(|e| format!("Keyboard write not confirmed; read again before retrying: {e}"))?;
    let after = wire(Request::setting(index, 0, 13, &[]))
        .map_err(|e| format!("Setting may have changed, but readback failed: {e}"))?;
    if after[field] != target {
        return Err("Keyboard readback did not match the requested value".into());
    }
    Ok(Reading {
        value: after[field],
        values,
        writable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn current_fn_state_preserves_unrelated_default_and_reads_back() {
        let mut current = 0;
        let result = run(
            |q| {
                let mut r = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => {
                        assert_eq!(&q.report[4..6], &[0x40, 0xa2]);
                        r[0] = 7;
                    }
                    (7, 0) => {
                        r[0] = current;
                        r[1] = 1;
                    }
                    (7, 1) => {
                        current = q.report[4];
                        assert_eq!(q.report[5], 0);
                    }
                    _ => panic!("unexpected command"),
                }
                Ok(r)
            },
            Control::Fn,
            Some(1),
        )
        .unwrap();
        assert_eq!(result.value, 1);
    }

    #[test]
    fn manual_backlight_writes_only_level() {
        let mut current = 1;
        let mut writes = 0;
        let r = run(
            |q| {
                let mut r = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => r[..3].copy_from_slice(&[9, 0, 3]),
                    (9, 0) => {
                        r[..12].copy_from_slice(&[1, 0x1d, 0x20, 0, 0, current, 1, 0, 2, 0, 3, 0])
                    }
                    (9, 2) => r[0] = 6,
                    (9, 1) => {
                        assert_eq!(&q.report[4..14], &[1, 0x1d, 0xff, 4, 1, 0, 2, 0, 3, 0]);
                        current = q.report[7];
                        writes += 1;
                    }
                    _ => panic!("unexpected command"),
                }
                Ok(r)
            },
            Control::BacklightLevel,
            Some(4),
        )
        .unwrap();
        assert_eq!(r.value, 4);
        assert_eq!(writes, 1);
    }
}
