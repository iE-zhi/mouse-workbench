//! 读取直连设备标准电池功能；不改写充电模式，不用离散电量猜百分比。

use crate::hidpp::Request;
use serde::Serialize;
type Reply = Result<[u8; 16], String>;

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Charge {
    Discharging,
    Charging,
    Full,
    Error,
    Unknown,
}
#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    Critical,
    Low,
    Good,
    Full,
}

#[derive(Debug, Serialize)]
pub(crate) struct Battery {
    percent: Option<u8>,
    level: Option<Level>,
    charge: Charge,
}

fn unified(cap: [u8; 16], state: [u8; 16]) -> Battery {
    let charge = match state[2] {
        0 => Charge::Discharging,
        1 | 2 => Charge::Charging,
        3 => Charge::Full,
        4 => Charge::Error,
        _ => Charge::Unknown,
    };
    let percent_supported = cap[1] & 2 != 0;
    let percent = (percent_supported && state[0] <= 100).then_some(state[0]);
    let level = if percent.is_some() {
        None
    } else {
        match state[1] & cap[0] & 0x0f {
            1 => Some(Level::Critical),
            2 => Some(Level::Low),
            4 => Some(Level::Good),
            8 => Some(Level::Full),
            _ => None,
        }
    };
    Battery {
        percent,
        level,
        charge,
    }
}

fn legacy(cap: [u8; 16], state: [u8; 16]) -> Battery {
    let charge = match state[2] {
        0 => Charge::Discharging,
        1 | 2 | 4 => Charge::Charging,
        3 => Charge::Full,
        5..=7 => Charge::Error,
        _ => Charge::Unknown,
    };
    let percent = if charge == Charge::Full {
        Some(100)
    } else if charge == Charge::Discharging && cap[0] >= 10 && cap[1] & 2 != 0 && state[0] <= 100 {
        Some(state[0])
    } else {
        None
    };
    Battery {
        percent,
        level: None,
        charge,
    }
}

pub(crate) fn read(mut send: impl FnMut(Request) -> Reply) -> Result<Battery, String> {
    let visible = |p: [u8; 16]| p[0] != 0 && p[0] != 0xff && p[1] & 0xe0 == 0;
    let current = send(Request::feature(0x1004, 1))?;
    if visible(current) {
        let cap = send(Request::setting(current[0], 0, 2, &[]))?;
        let status = send(Request::setting(current[0], 1, 3, &[]))?;
        return Ok(unified(cap, status));
    }
    let previous = send(Request::feature(0x1000, 4))?;
    if visible(previous) {
        let cap = send(Request::setting(previous[0], 1, 5, &[]))?;
        let status = send(Request::setting(previous[0], 0, 6, &[]))?;
        return Ok(legacy(cap, status));
    }
    Err("This device supplies no supported battery status".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn level_only_and_legacy_charging_never_show_fake_percent() {
        let mut cap = [0; 16];
        let mut s = [0; 16];
        cap[0] = 15;
        s[1] = 2;
        let discrete = unified(cap, s);
        assert_eq!(discrete.level, Some(Level::Low));
        assert_eq!(discrete.percent, None);
        cap[1] = 2;
        s[0] = 48;
        assert_eq!(unified(cap, s).percent, Some(48));
        s[0] = 255;
        assert_eq!(unified(cap, s).percent, None);
        s[0] = 0;
        s[2] = 1;
        assert_eq!(legacy(cap, s).percent, None);
        assert_eq!(legacy(cap, s).charge, Charge::Charging);
        s[2] = 3;
        assert_eq!(legacy(cap, s).percent, Some(100));
    }
}
