//! 将设备自己声明的轮询周期转换为微秒；与 macOS 观测帧率分离。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum RateKind {
    Standard,
    Extended,
}

impl RateKind {
    pub(crate) fn functions(self) -> (u8, u8, u8) {
        match self {
            Self::Standard => (0, 1, 2),
            Self::Extended => (1, 2, 3),
        }
    }
    const EXT_US: [u16; 7] = [8000, 4000, 2000, 1000, 500, 250, 125];
    pub(crate) fn period(self, code: u8) -> Option<u16> {
        match self {
            Self::Standard => (1..=8).contains(&code).then(|| u16::from(code) * 1000),
            Self::Extended => Self::EXT_US.get(usize::from(code)).copied(),
        }
    }
    pub(crate) fn choices(self, response: &[u8]) -> Option<Vec<(u8, u16)>> {
        let (mask, origin, n) = match self {
            Self::Standard => (u16::from(*response.first()?), 1, 8),
            Self::Extended => (
                u16::from_be_bytes(response.get(..2)?.try_into().ok()?),
                0,
                7,
            ),
        };
        let choices: Vec<_> = (0..n)
            .filter(|bit| mask & (1 << bit) != 0)
            .filter_map(|bit| {
                let code = origin + bit;
                Some((code, self.period(code)?))
            })
            .collect();
        (!choices.is_empty()).then_some(choices)
    }
}

#[cfg(test)]
mod tests {
    use super::RateKind::*;
    #[test]
    fn capability_masks_are_distinct_and_bounded() {
        assert_eq!(Standard.choices(&[0x81]), Some(vec![(1, 1000), (8, 8000)]));
        assert_eq!(
            Extended.choices(&[0x85, 0x48]),
            Some(vec![(3, 1000), (6, 125)])
        );
        assert_eq!(Extended.period(0), Some(8000));
        assert_eq!(Standard.period(0), None);
        assert_eq!(Extended.choices(&[0x48]), None);
        assert_eq!(Extended.choices(&[0xff, 0x80]), None);
    }
}

use crate::hidpp::Request;
use serde::Serialize;
type Reply = Result<[u8; 16], String>;

#[derive(Debug, Serialize)]
pub(crate) struct Rate {
    current_us: u16,
    choices_us: Vec<u16>,
    writable: bool,
}

pub(crate) fn run(
    mut send: impl FnMut(Request) -> Reply,
    target_us: Option<u16>,
) -> Result<Rate, String> {
    let accessible = |root: [u8; 16]| root[0] != 0 && root[0] != 0xff && root[1] & 0xe0 == 0;
    let ext = send(Request::feature(0x8061, 1))?;
    let (index, kind) = if accessible(ext) {
        (ext[0], RateKind::Extended)
    } else {
        let base = send(Request::feature(0x8060, 2))?;
        if !accessible(base) {
            return Err("Adjustable report rate is not available".into());
        }
        (base[0], RateKind::Standard)
    };
    let (caps_fn, read_fn, write_fn) = kind.functions();
    let choices = kind
        .choices(&send(Request::setting(index, caps_fn, 3, &[]))?)
        .ok_or("No recognized report rate intervals advertised")?;
    let mut current = send(Request::setting(index, read_fn, 4, &[]))?[0];
    let onboard = send(Request::feature(0x8100, 5))?;
    let writable = if onboard[0] == 0 {
        true
    } else if accessible(onboard) {
        send(Request::setting(onboard[0], 2, 6, &[]))?[0] == 2
    } else {
        false
    };
    if let Some(period) = target_us {
        let code = choices
            .iter()
            .find_map(|&(code, us)| (period == us).then_some(code))
            .ok_or("Choose an interval advertised by this device")?;
        if code != current {
            if !writable {
                return Err(
                    "Host mode is required for this change; onboard mode was left unchanged".into(),
                );
            }
            send(Request::setting(index, write_fn, 7, &[code]))
                .map_err(|e| format!("Report rate update not confirmed: {e}"))?;
            current = send(Request::setting(index, read_fn, 8, &[]))
                .map_err(|e| format!("Report rate may have changed; readback failed: {e}"))?[0];
            if current != code {
                return Err("Device did not confirm the requested interval".into());
            }
        }
    }
    Ok(Rate {
        current_us: kind
            .period(current)
            .ok_or("Unrecognized current report rate")?,
        choices_us: choices.into_iter().map(|(_, us)| us).collect(),
        writable,
    })
}

#[cfg(test)]
mod exercise {
    use super::*;
    #[test]
    fn refuses_to_change_onboard_mode_and_requires_readback() {
        let mut log = vec![];
        let mut wire = |step: Request, mode: u8, confirmed: bool| {
            let f = step.report[3] >> 4;
            let i = step.report[2];
            log.push((i, f));
            let mut r = [0; 16];
            match (i, f) {
                (0, 0) if step.report[4] == 0x80 => r[0] = 9,
                (0, 0) if step.report[4] == 0x81 => r[0] = 10,
                (9, 1) => r[1] = 0x48,
                (9, 2) if step.report[3] & 0xf == 8 && confirmed => r[0] = 6,
                (9, 2) => r[0] = 3,
                (10, 2) => r[0] = mode,
                (9, 3) => assert_eq!(step.report[4], 6),
                _ => panic!("unexpected wire request"),
            }
            Ok(r)
        };
        assert!(run(|q| wire(q, 1, true), Some(125))
            .unwrap_err()
            .contains("Host mode"));
        assert!(run(|q| wire(q, 2, false), Some(125))
            .unwrap_err()
            .contains("did not confirm"));
        assert_eq!(
            run(|q| wire(q, 2, true), Some(125)).unwrap().current_us,
            125
        );
        assert_eq!(log.iter().filter(|&&x| x == (9, 3)).count(), 2);
    }
}
