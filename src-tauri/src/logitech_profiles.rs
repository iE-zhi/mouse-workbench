//! Logitech 0x8100 板载预设：读取有限目录、切换标准模式并选择已有启用项，不读写预设内容或宏。

use crate::hidpp::Request;
use serde::Serialize;

type Reply = Result<[u8; 16], String>;

#[derive(Serialize, Debug)]
pub(crate) struct Profile {
    sector: u16,
    enabled: bool,
}
#[derive(Serialize, Debug)]
pub(crate) struct Status {
    onboard: bool,
    active: Option<u16>,
    factory_directory: bool,
    profiles: Vec<Profile>,
}

fn directory(
    index: u8,
    max_count: u8,
    size: u16,
    mut wire: impl FnMut(Request) -> Reply,
) -> Result<(bool, Vec<Profile>), String> {
    let mut factory = false;
    let mut rows = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut offset = 0_u16;
    while rows.len() < usize::from(max_count) {
        if offset.saturating_add(16) > size {
            return Err("Profile directory exceeds the advertised sector".into());
        }
        let [hi, lo] = offset.to_be_bytes();
        let mut reply = wire(Request::setting(
            index,
            5,
            1 + ((offset / 16) as u8),
            &[u8::from(factory), 0, hi, lo],
        ))?;
        if offset == 0 && !factory && (reply[..4] == [0; 4] || reply[..4] == [0xff; 4]) {
            factory = true;
            reply = wire(Request::setting(index, 5, 12, &[1, 0, 0, 0]))?;
        }
        for &entry in reply.as_chunks::<4>().0 {
            let sector = u16::from_be_bytes([entry[0], entry[1]]);
            if sector == 0xffff {
                return Ok((factory, rows));
            }
            if sector == 0 || entry[2] > 1 || !seen.insert(sector) {
                return Err("Unsupported or invalid onboard profile directory".into());
            }
            rows.push(Profile {
                sector,
                enabled: entry[2] == 1,
            });
            if rows.len() == usize::from(max_count) {
                break;
            }
        }
        offset += 16;
    }
    Ok((factory, rows))
}

pub(crate) fn run(
    mut wire: impl FnMut(Request) -> Reply,
    target: Option<u16>,
    mode_target: Option<bool>,
) -> Result<Status, String> {
    if target.is_some() && mode_target.is_some() {
        return Err("Change the wheel profile mode and slot separately".into());
    }
    let root = wire(Request::feature(0x8100, 0))?;
    if root[0] == 0 || root[0] == 0xff || root[1] & 0xe0 != 0 {
        return Err("Standard onboard profiles are not available".into());
    }
    let index = root[0];
    let caps = wire(Request::setting(index, 0, 9, &[]))?;
    let count = caps[3];
    let size = u16::from_be_bytes([caps[7], caps[8]]);
    if caps[0] != 1 || !(1..=32).contains(&count) || !(16..=4096).contains(&size) {
        return Err("Unsupported onboard profile directory format".into());
    }
    let mode = wire(Request::setting(index, 2, 10, &[]))?[0];
    let mut onboard = match mode {
        1 => true,
        2 => false,
        _ => return Err("Unexpected onboard profile mode".into()),
    };
    let (factory_directory, profiles) = directory(index, count, size, &mut wire)?;
    if let Some(new_mode) = mode_target.filter(|value| *value != onboard) {
        if new_mode && !profiles.iter().any(|p| p.enabled) {
            return Err(
                "Device has no enabled onboard preset; host mode was left unchanged".into(),
            );
        }
        let code = if new_mode { 1 } else { 2 };
        wire(Request::setting(index, 1, 7, &[code]))
            .map_err(|e| format!("Mode switch not confirmed; read before retrying: {e}"))?;
        let mode = wire(Request::setting(index, 2, 8, &[]))
            .map_err(|e| format!("Profile mode may have changed; readback failed: {e}"))?[0];
        if mode != code {
            return Err("Device did not confirm the requested profile mode".into());
        }
        onboard = new_mode;
    }
    let active_sector = |r: [u8; 16]| {
        let n = u16::from_be_bytes([r[0], r[1]]);
        (n != 0 && n != 0xffff).then_some(n)
    };
    let mut active = if onboard {
        active_sector(wire(Request::setting(index, 4, 11, &[]))?)
    } else {
        None
    };
    if let Some(chosen) = target.filter(|value| Some(*value) != active) {
        if !onboard || !profiles.iter().any(|p| p.sector == chosen && p.enabled) {
            return Err(
                "Select an existing enabled slot while the device is already in onboard mode"
                    .into(),
            );
        }
        wire(Request::setting(index, 3, 13, &chosen.to_be_bytes()))
            .map_err(|e| format!("Profile switch not confirmed; refresh before retrying: {e}"))?;
        active = active_sector(
            wire(Request::setting(index, 4, 14, &[]))
                .map_err(|e| format!("Profile may have changed; readback failed: {e}"))?,
        );
        if active != Some(chosen) {
            return Err("Device did not confirm the selected profile".into());
        }
    }
    Ok(Status {
        onboard,
        active,
        factory_directory,
        profiles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_lists_factory_slots_but_never_changes_mode() {
        let mut active = 0x0101_u16;
        let mut writes = 0;
        let result = run(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 3,
                    (3, 0) => {
                        p[0] = 1;
                        p[3] = 3;
                        p[8] = 255;
                    }
                    (3, 2) => p[0] = 1,
                    (3, 5) if q.report[4] == 0 => p.fill(0xff),
                    (3, 5) => {
                        p[..12].copy_from_slice(&[1, 1, 1, 0xff, 1, 2, 1, 0xff, 0xff, 0xff, 0, 0])
                    }
                    (3, 4) => p[..2].copy_from_slice(&active.to_be_bytes()),
                    (3, 3) => {
                        active = u16::from_be_bytes([q.report[4], q.report[5]]);
                        writes += 1;
                    }
                    _ => panic!("Unexpected profile operation"),
                }
                Ok(p)
            },
            Some(0x0102),
            None,
        )
        .unwrap();
        assert!(result.onboard && result.factory_directory);
        assert_eq!(result.active, Some(0x0102));
        assert_eq!(result.profiles.len(), 2);
        assert_eq!(writes, 1);
    }
    #[test]
    fn changes_only_mode_and_checks_readback() {
        let mut mode = 1;
        let result = run(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = 3,
                    (3, 0) => {
                        p[0] = 1;
                        p[3] = 1;
                        p[8] = 32;
                    }
                    (3, 1) => {
                        assert_eq!(q.report[4], 2);
                        mode = 2;
                    }
                    (3, 2) => p[0] = mode,
                    (3, 5) => p[..4].copy_from_slice(&[1, 1, 1, 0xff]),
                    _ => panic!("unexpected profile request"),
                }
                Ok(p)
            },
            None,
            Some(false),
        )
        .unwrap();
        assert!(!result.onboard && result.active.is_none());
        assert!(run(
            |_| panic!("must reject both targets before first request"),
            Some(1),
            Some(true)
        )
        .is_err());
    }

    #[test]
    fn invalid_disabled_or_host_profile_is_not_written() {
        for mode in [1, 2] {
            let answer = run(
                |q| {
                    let mut p = [0; 16];
                    match (q.report[2], q.report[3] >> 4) {
                        (0, 0) => p[0] = 3,
                        (3, 0) => {
                            p[0] = 1;
                            p[3] = 1;
                            p[8] = 32;
                        }
                        (3, 2) => p[0] = mode,
                        (3, 5) => p[..4].copy_from_slice(&[0, 1, 0, 0xff]),
                        (3, 4) => p[1] = 2,
                        _ => panic!("Disabled slot or host mode must not send any write"),
                    }
                    Ok(p)
                },
                Some(1),
                None,
            );
            assert!(answer.is_err());
        }
    }
}
