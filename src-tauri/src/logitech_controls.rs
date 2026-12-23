//! 枚举 0x1b04 控件；只允许两种标准侧键的原生功能映射，不接管 HID 通知。

use crate::hidpp::Request;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Reply = Result<[u8; 16], String>;
const BACK: u16 = 0x53;
const FORWARD: u16 = 0x56;

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Change {
    source: u16,
    target: u16,
}

#[derive(Debug, Serialize)]
pub(crate) struct Control {
    id: u16,
    task: u16,
    mouse: bool,
    programmable: bool,
    virtual_control: bool,
    position: u8,
    group: u8,
    groups: u8,
}

#[derive(Debug, Serialize)]
pub(crate) struct Mapping {
    source: u16,
    current: u16,
    choices: Vec<u16>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Controls {
    controls: Vec<Control>,
    mappings: Vec<Mapping>,
}

fn permitted(id: u16) -> bool {
    matches!(id, BACK | FORWARD)
}

fn parse_entry(r: [u8; 16]) -> Control {
    Control {
        id: u16::from_be_bytes([r[0], r[1]]),
        task: u16::from_be_bytes([r[2], r[3]]),
        mouse: r[4] & 1 != 0,
        programmable: r[4] & 0x10 != 0,
        virtual_control: r[4] & 0x80 != 0,
        position: r[5],
        group: r[6],
        groups: r[7],
    }
}

fn choices(source: &Control, controls: &[Control]) -> Vec<u16> {
    if !permitted(source.id) || !source.mouse || !source.programmable || source.virtual_control {
        return Vec::new();
    }
    controls
        .iter()
        .filter(|c| {
            c.id == source.id
                || (permitted(c.id)
                    && c.mouse
                    && !c.virtual_control
                    && (1..=8).contains(&c.group)
                    && source.groups & (1 << (c.group - 1)) != 0)
        })
        .map(|c| c.id)
        .collect()
}

fn report(
    index: u8,
    id: u16,
    client: u8,
    send: &mut impl FnMut(Request) -> Reply,
) -> Result<(u8, u16), String> {
    let r = send(Request::setting(index, 2, client, &id.to_be_bytes()))?;
    if r[..2] != id.to_be_bytes() {
        return Err("Device sent an unexpected control ID".into());
    }
    let mapped = u16::from_be_bytes([r[3], r[4]]);
    Ok((r[2], if mapped == 0 { id } else { mapped }))
}

pub(crate) fn run(
    mut send: impl FnMut(Request) -> Reply,
    change: Option<Change>,
) -> Result<Controls, String> {
    if change.is_some_and(|c| !permitted(c.source) || !permitted(c.target)) {
        return Err("Only the Back and Forward side buttons can be modified".into());
    }
    let root = send(Request::feature(0x1b04, 1))?;
    let index = root[0];
    if index == 0 || index == 0xff || root[1] & 0xe0 != 0 {
        return Err("This device does not expose reprogrammable controls".into());
    }
    let n = send(Request::setting(index, 0, 2, &[]))?[0];
    if n > 96 {
        return Err("Control count exceeds the supported limit".into());
    }
    let mut controls = Vec::with_capacity(n.into());
    let mut ids = BTreeSet::new();
    for entry in 0..n {
        let control = parse_entry(send(Request::setting(index, 1, 3 + entry % 10, &[entry]))?);
        if control.id == 0 || control.group > 8 || !ids.insert(control.id) {
            return Err("Device returned an invalid control directory".into());
        }
        controls.push(control);
    }
    let mut mappings = Vec::new();
    let mut changed = change.is_none();
    for c in &controls {
        let list = choices(c, &controls);
        if list.is_empty() {
            continue;
        }
        let (flags, mut current) = report(index, c.id, 4, &mut send)?;
        // 维持外部软件设定的重定向或特殊功能，不尝试覆盖。
        let editable = flags == 0 && list.contains(&current);
        if let Some(set) = change.filter(|set| set.source == c.id) {
            if !editable || !list.contains(&set.target) {
                return Err("Device mapping is not editable or target is incompatible".into());
            }
            if current != set.target {
                let [a, b] = c.id.to_be_bytes();
                let [x, y] = set.target.to_be_bytes();
                let payload = [a, b, 0, x, y];
                let echo = send(Request::setting(index, 3, 5, &payload))?;
                if echo[..5] != payload {
                    return Err("Side button update not confirmed; reread before retrying".into());
                }
                let (next_flags, next) = report(index, c.id, 6, &mut send)?;
                if next_flags != flags || next != set.target {
                    return Err("Device reread did not confirm the side button change".into());
                }
                current = next;
            }
            changed = true;
        }
        mappings.push(Mapping {
            source: c.id,
            current,
            choices: if editable { list } else { Vec::new() },
        });
    }
    if !changed {
        return Err("Selected side button was not reported as editable".into());
    }
    Ok(Controls { controls, mappings })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_primary_buttons_and_write_preserves_diversion() {
        assert!(run(
            |_| panic!("must fail before I/O"),
            Some(Change {
                source: 1,
                target: BACK
            })
        )
        .is_err());
        let mut just_changed = false;
        let mut r = run(
            |q| {
                let mut r = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => r[0] = 9,
                    (9, 0) => r[0] = 2,
                    (9, 1) => {
                        let cid = if q.report[4] == 0 { BACK } else { FORWARD };
                        r[..2].copy_from_slice(&cid.to_be_bytes());
                        r[4] = 0x11;
                        r[6] = 1;
                        r[7] = 1;
                    }
                    (9, 2) => {
                        r[..2].copy_from_slice(&q.report[4..6]);
                        if just_changed && q.report[5] == BACK as u8 {
                            r[3..5].copy_from_slice(&FORWARD.to_be_bytes());
                        }
                    }
                    (9, 3) => {
                        assert_eq!(q.report[4..9], [0, BACK as u8, 0, 0, FORWARD as u8]);
                        r[..5].copy_from_slice(&q.report[4..9]);
                        just_changed = true;
                    }
                    _ => panic!("unexpected request"),
                }
                Ok(r)
            },
            Some(Change {
                source: BACK,
                target: FORWARD,
            }),
        )
        .unwrap();
        assert_eq!(r.mappings.remove(0).current, FORWARD);
        assert!(just_changed);
    }
}
