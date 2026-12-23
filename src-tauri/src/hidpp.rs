//! Logitech HID++ 2.0 查询与明确允许的 DPI、滚轮设置。不发送配对或固件命令。

use serde::{Deserialize, Serialize};

const REPORT: u8 = 0x11;
const DIRECT: u8 = 0xff;
const FIRST_CLIENT: u8 = 8;

pub(crate) type Packet = [u8; 20];

#[derive(Clone, Copy)]
pub(crate) struct Request {
    pub(crate) report: Packet,
}

pub(crate) enum Match {
    Unrelated,
    Error(u8),
    Response([u8; 16]),
}

impl Request {
    /// IRoot 固定索引为 0；查询功能索引，不猜测各设备的动态索引。
    pub(crate) fn feature(id: u16, slot: u8) -> Self {
        let [msb, lsb] = id.to_be_bytes();
        let mut report = [0; 20];
        report[..6].copy_from_slice(&[
            REPORT,
            DIRECT,
            0,
            (FIRST_CLIENT - 1 + slot.min(14)) % 15 + 1,
            msb,
            lsb,
        ]);
        Self { report }
    }
    fn dpi(index: u8, function: u8, sensor: u8, target: Option<u16>, verify: bool) -> Self {
        let mut report = [0; 20];
        report[..5].copy_from_slice(&[
            REPORT,
            DIRECT,
            index,
            function << 4 | if verify { 0x0b } else { 0x0a },
            sensor,
        ]);
        if let Some(value) = target {
            report[5..7].copy_from_slice(&value.to_be_bytes());
        }
        Self { report }
    }
    /// IRoot 版本查询回显标记，确认当前端点执行的是 HID++ 2.x 请求。
    pub(super) fn ping(marker: u8) -> Self {
        Self::setting(0, 1, 7, &[0, 0, marker])
    }
    pub(super) fn valid_ping(reply: [u8; 16], marker: u8) -> bool {
        (2..=8).contains(&reply[0]) && reply[2] == marker
    }
    pub(super) fn setting(index: u8, function: u8, client: u8, params: &[u8]) -> Self {
        let mut report = [0; 20];
        report[..4].copy_from_slice(&[REPORT, DIRECT, index, (function << 4) | (client & 0x0f)]);
        report[4..4 + params.len()].copy_from_slice(params);
        Self { report }
    }
    /// 只接受目标和软件 ID/函数匹配的报文，过滤异步通知。
    pub(crate) fn matches(self, bytes: &[u8]) -> Match {
        if !matches!(
            (bytes.first(), bytes.len()),
            (Some(0x10), 7) | (Some(0x11), 20)
        ) || bytes[1] != self.report[1]
        {
            return Match::Unrelated;
        }
        if bytes[2] == 0xff && bytes[3] == self.report[2] && bytes[4] == self.report[3] {
            return Match::Error(bytes[5]);
        }
        if bytes[2..4] != self.report[2..4] {
            return Match::Unrelated;
        }
        let mut params = [0; 16];
        params[..bytes.len() - 4].copy_from_slice(&bytes[4..]);
        Match::Response(params)
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Feature {
    code: String,
    name: &'static str,
    supported: bool,
    version: Option<u8>,
}

pub(crate) fn probe(
    mut exchange: impl FnMut(Request) -> Result<[u8; 16], String>,
) -> Result<Vec<Feature>, String> {
    const FEATURES: [(u16, &str); 16] = [
        (0x2201, "Adjustable DPI"),
        (0x2202, "Extended Adjustable DPI"),
        (0x2110, "SmartShift"),
        (0x2111, "SmartShift Enhanced"),
        (0x2121, "Hi-Res Wheel"),
        (0x2150, "Thumbwheel"),
        (0x1981, "Keyboard Backlight Timer"),
        (0x1982, "Keyboard Backlight"),
        (0x40a0, "Fn Inversion"),
        (0x40a2, "Fn Inversion with Default"),
        (0x1b04, "Reprogrammable Controls"),
        (0x8100, "Onboard Profiles"),
        (0x8060, "Adjustable Report Rate"),
        (0x8061, "Extended Report Rate"),
        (0x1000, "Battery Level"),
        (0x1004, "Unified Battery"),
    ];
    FEATURES
        .into_iter()
        .enumerate()
        .map(|(slot, (id, name))| {
            let p = exchange(Request::feature(id, slot as u8))
                .map_err(|e| format!("Query 0x{id:04X}: {e}"))?;
            // GetFeature 的零索引表示不存在；标为过时或隐藏的功能不作为操作能力。
            let supported = p[0] != 0 && p[0] != 0xff && p[1] & 0xe0 == 0;
            Ok(Feature {
                code: format!("0x{id:04X}"),
                name,
                supported,
                version: supported.then_some(p[2]),
            })
        })
        .collect()
}

/// 设备针对首个传感器报告的当前 DPI 与可选抬升距离档位。
#[derive(Debug, Serialize, PartialEq, Eq)]
pub(crate) struct ExtendedDpi {
    /// 横向 DPI 和是否回退到设备默认值。
    x: (u16, bool),
    /// 支持独立纵向轴时的纵向 DPI 和默认值标记。
    y: Option<(u16, bool)>,
    /// 抬升距离档位，0/1/2 分别为低、中、高。
    lift_off: Option<u8>,
    /// X、Y 列表查询失败时保留独立错误，不把当前值当成可用列表。
    choices_x: Result<ExtendedDpiChoices, String>,
    choices_y: Option<Result<ExtendedDpiChoices, String>>,
}

/// 每个轴分页获取的 DPI 能力；区间按起始值、结束值、步进表示。
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
struct ExtendedDpiChoices {
    values: Vec<u16>,
    ranges: Vec<[u16; 3]>,
}

impl ExtendedDpiChoices {
    /// 检查目标是否为设备声明的离散值或区间内步进值。
    fn accepts(&self, dpi: u16) -> bool {
        self.values.contains(&dpi)
            || self
                .ranges
                .iter()
                .any(|&[lo, hi, step]| (lo..=hi).contains(&dpi) && (dpi - lo).is_multiple_of(step))
    }
}

/// 用户看到的设备状态，用于拒绝基于过期读数的写入。
#[derive(Clone, Copy, Deserialize)]
struct DpiBaseline {
    /// 横轴有效 DPI 和设备默认标记。
    x: (u16, bool),
    /// 纵轴有效 DPI 和设备默认标记。
    y: Option<(u16, bool)>,
    /// 当时显示的抬升档位。
    lift_off: Option<u8>,
}

/// 用户明确提交的 DPI；设备声明 Y 轴时必须同时提交。
#[derive(Clone, Copy, Deserialize)]
pub(crate) struct ExtendedDpiChange {
    /// 横向 DPI。
    x: u16,
    /// 支持独立纵轴时的新 DPI。
    y: Option<u16>,
    /// 未指定时保留当前档位；0/1/2 表示低、中、高。
    lift_off: Option<u8>,
    /// 本次修改前界面所显示的设备读数。
    expected: DpiBaseline,
}

/// 查询设备上报的某一轴列表，限制最多 16 页，不展开区间。
fn extended_choices(
    exchange: &mut impl FnMut(Request) -> Result<[u8; 16], String>,
    index: u8,
    axis: u8,
) -> Result<ExtendedDpiChoices, String> {
    let mut bytes = Vec::new();
    for page in 0u8..16 {
        let reply = exchange(Request::setting(
            index,
            2,
            (page % 15) + 1,
            &[0, axis, page],
        ))?;
        bytes.extend_from_slice(&reply[3..]);
        if bytes.as_chunks::<2>().0.contains(&[0, 0]) {
            return decode_extended_choices(&bytes);
        }
    }
    Err("The extended DPI list exceeded the page limit".into())
}

/// 从完整字节流解析普通 DPI 值与区间；页边界可以落在任意字节。
fn decode_extended_choices(bytes: &[u8]) -> Result<ExtendedDpiChoices, String> {
    let mut entries = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_be_bytes);
    let mut result = ExtendedDpiChoices::default();
    let mut previous = None;
    let mut terminated = false;
    while let Some(value) = entries.next() {
        match value {
            0 => {
                terminated = true;
                break;
            }
            1..=0xdfff => {
                result.values.push(value);
                previous = Some(value);
            }
            _ => {
                let low = previous.ok_or("DPI range has no lower bound")?;
                let step = value - 0xe000;
                let high = entries
                    .next()
                    .filter(|v| *v > low && *v < 0xe000)
                    .ok_or("DPI range has no valid upper bound")?;
                if step == 0 || high - low < step {
                    return Err("Invalid extended DPI step".into());
                }
                result.ranges.push([low, high, step]);
                previous = Some(high);
            }
        }
    }
    if !terminated || result.values.is_empty() {
        return Err("Incomplete or empty extended DPI list".into());
    }
    result.values.sort_unstable();
    result.values.dedup();
    Ok(result)
}

/// 查询传感器 0，或显式应用已核对的 DPI 与抬升档位；不切换模式。
pub(crate) fn extended_dpi(
    mut exchange: impl FnMut(Request) -> Result<[u8; 16], String>,
    desired: Option<ExtendedDpiChange>,
) -> Result<ExtendedDpi, String> {
    let root = exchange(Request::feature(0x2202, 0))?;
    let index = root[0];
    if index == 0 || index == 0xff || root[1] & 0xe0 != 0 {
        return Err("Extended Adjustable DPI 0x2202 is not available".into());
    }
    let features = exchange(Request::setting(index, 1, 9, &[0]))?;
    let read = |value: [u8; 16]| {
        if value[0] != 0 {
            return Err("Extended DPI response was for a different sensor");
        }
        let axis = |i: usize| {
            let current = u16::from_be_bytes([value[i], value[i + 1]]);
            let fallback = u16::from_be_bytes([value[i + 2], value[i + 3]]);
            let selected = if current == 0 { fallback } else { current };
            (selected > 0 && selected < 0xe000)
                .then_some((selected, current == 0))
                .ok_or("Invalid extended DPI value")
        };
        let x = axis(1)?;
        let y = (features[2] & 1 != 0).then(|| axis(5)).transpose()?;
        let lift_off = if features[2] & 2 == 0 {
            None
        } else if value[9] <= 2 {
            Some(value[9])
        } else {
            return Err("Unrecognized lift-off distance");
        };
        Ok((x, y, lift_off))
    };
    let (mut x, mut y, mut lift_off) = read(exchange(Request::setting(index, 5, 10, &[0]))?)?;
    let choices_x = extended_choices(&mut exchange, index, 0);
    let choices_y = y
        .is_some()
        .then(|| extended_choices(&mut exchange, index, 1));
    if let Some(target) = desired {
        let baseline = (
            target.expected.x,
            target.expected.y,
            target.expected.lift_off,
        );
        if (x, y, lift_off) != baseline {
            return Err("The device settings changed; read them again before applying".into());
        }
        if !choices_x.as_ref().is_ok_and(|l| l.accepts(target.x))
            || match (target.y, &choices_y) {
                (Some(v), Some(Ok(l))) => !l.accepts(v),
                (None, None) => false,
                _ => true,
            }
        {
            return Err("Submit supported values for all available DPI axes".into());
        }
        let next_lift_off = match target.lift_off {
            Some(level) if level <= 2 && lift_off.is_some() => Some(level),
            Some(_) => return Err("The selected lift-off setting is not supported".into()),
            None => lift_off,
        };
        if (x.0, y.map(|v| v.0), lift_off) != (target.x, target.y, next_lift_off) {
            let onboard = exchange(Request::feature(0x8100, 5))?;
            if onboard[0] != 0
                && (onboard[0] == 0xff
                    || onboard[1] & 0xe0 != 0
                    || exchange(Request::setting(onboard[0], 2, 12, &[]))?[0] != 2)
            {
                return Err("Host mode is required; onboard mode was left unchanged".into());
            }
            let before_write = read(exchange(Request::setting(index, 5, 11, &[0]))?)?;
            if before_write != baseline {
                return Err(
                    "The device settings changed during verification; no update was sent".into(),
                );
            }
            let [xh, xl] = target.x.to_be_bytes();
            let [yh, yl] = target.y.unwrap_or(0).to_be_bytes();
            exchange(Request::setting(
                index,
                6,
                13,
                &[0, xh, xl, yh, yl, next_lift_off.unwrap_or(0)],
            ))
            .map_err(|e| format!("Extended DPI change was not confirmed: {e}"))?;
            let (checked_x, checked_y, checked_lift_off) =
                exchange(Request::setting(index, 5, 14, &[0]))
                    .and_then(|reply| read(reply).map_err(str::to_owned))
                    .map_err(|e| format!("Extended DPI may have changed; readback failed: {e}"))?;
            if (checked_x.0, checked_y.map(|v| v.0), checked_lift_off)
                != (target.x, target.y, next_lift_off)
            {
                return Err("Device did not confirm the expected DPI and lift-off distance".into());
            }
            x = checked_x;
            y = checked_y;
            lift_off = checked_lift_off;
        }
    }
    Ok(ExtendedDpi {
        x,
        y,
        lift_off,
        choices_x,
        choices_y,
    })
}

/// 外设上报的标准 DPI 允许值：离散值及可选区间。
#[derive(Debug, Serialize, PartialEq, Eq)]
struct DpiValues {
    values: Vec<u16>,
    range: Option<[u16; 3]>,
}

impl DpiValues {
    fn from_report(raw: &[u8; 16], sensor: u8) -> Result<Self, String> {
        if raw[0] != sensor {
            return Err("DPI list was returned for a different sensor".into());
        }
        let mut values = Vec::new();
        let entries: Vec<_> = raw[1..]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_be_bytes)
            .take_while(|v| *v != 0)
            .collect();
        let mut range = None;
        let mut i = 0;
        while i < entries.len() {
            let value = entries[i];
            if value >= 0xe000 {
                let step = value - 0xe000;
                let Some((&low, &high)) = i
                    .checked_sub(1)
                    .and_then(|j| entries.get(j))
                    .zip(entries.get(i + 1))
                else {
                    return Err("Malformed DPI range".into());
                };
                if range.is_some() || step == 0 || low >= high || high >= 0xe000 {
                    return Err("Unsupported DPI range format".into());
                }
                range = Some([low, high, step]);
                values.push(high);
                i += 2;
            } else {
                values.push(value);
                i += 1;
            }
        }
        if values.is_empty() {
            return Err("Mouse did not advertise usable DPI settings".into());
        }
        values.sort_unstable();
        values.dedup();
        Ok(Self { values, range })
    }
    fn accepts(&self, dpi: u16) -> bool {
        self.values.contains(&dpi)
            || self.range.is_some_and(|[low, high, step]| {
                (low..=high).contains(&dpi) && (dpi - low).is_multiple_of(step)
            })
    }
}
#[derive(Debug, Serialize)]
pub(crate) struct Dpi {
    current: u16,
    #[serde(flatten)]
    allowed: DpiValues,
}

/// 只操作明确声明的普通 Adjustable DPI 0x2201；目前只支持单传感器设备。
pub(crate) fn dpi_control(
    mut exchange: impl FnMut(Request) -> Result<[u8; 16], String>,
    new: Option<u16>,
) -> Result<Dpi, String> {
    let root = exchange(Request::feature(0x2201, 0))?;
    let index = root[0];
    if index == 0 || index == 0xff || root[1] & 0xe0 != 0 {
        return Err("Adjustable DPI 0x2201 is not available".into());
    }
    if exchange(Request::dpi(index, 0, 0, None, false))?[0] != 1 {
        return Err("Only devices advertising one standard DPI sensor are supported".into());
    }
    let allowed = DpiValues::from_report(&exchange(Request::dpi(index, 1, 0, None, false))?, 0)?;
    let read = |p: [u8; 16]| {
        let dpi = u16::from_be_bytes([p[1], p[2]]);
        (p[0] == 0 && dpi > 0 && dpi < 0xe000)
            .then_some(dpi)
            .ok_or("Invalid current DPI response")
    };
    let mut current = read(exchange(Request::dpi(index, 2, 0, None, false))?)?;
    if let Some(target) = new {
        if !allowed.accepts(target) {
            return Err("Choose DPI from the supported values reported by this mouse".into());
        }
        if target != current {
            exchange(Request::dpi(index, 3, 0, Some(target), false))
                .map_err(|e| format!("DPI write not confirmed; read again before retrying: {e}"))?;
            current = exchange(Request::dpi(index, 2, 0, None, true))
                .and_then(|p| read(p).map_err(str::to_owned))
                .map_err(|e| format!("DPI may have changed, but readback failed: {e}"))?;
            if current != target {
                return Err(format!(
                    "Mouse reports {current} DPI instead of requested {target} DPI"
                ));
            }
        }
    }
    Ok(Dpi { current, allowed })
}

#[cfg(test)]
mod tests {
    use super::*;
    /// 只读扩展 DPI：当前横轴归零时取设备默认；独立纵轴和抬升档位按能力显示。
    #[test]
    fn extended_dpi_reads_default_x_and_independent_y_without_writing() {
        let exchanges = |q: Request| {
            let mut p = [0; 16];
            match (q.report[2], q.report[3] >> 4) {
                (0, 0) => {
                    assert_eq!(&q.report[4..6], &[0x22, 2]);
                    p[0] = 7;
                }
                (7, 1) => p[2] = 3,
                (7, 2) => {
                    assert_eq!(q.report[6], 0);
                    let dpi = if q.report[5] == 0 { 800u16 } else { 1200u16 };
                    p[3..5].copy_from_slice(&dpi.to_be_bytes());
                }
                (7, 5) => {
                    p[3..5].copy_from_slice(&800u16.to_be_bytes());
                    p[5..7].copy_from_slice(&1200u16.to_be_bytes());
                    p[9] = 2;
                }
                _ => panic!("Only queries allowed"),
            }
            Ok(p)
        };
        assert_eq!(
            extended_dpi(exchanges, None).unwrap(),
            ExtendedDpi {
                x: (800, true),
                y: Some((1200, false)),
                lift_off: Some(2),
                choices_x: Ok(ExtendedDpiChoices {
                    values: vec![800],
                    ranges: vec![]
                }),
                choices_y: Some(Ok(ExtendedDpiChoices {
                    values: vec![1200],
                    ranges: vec![]
                })),
            }
        );
    }

    /// 设备处于主机模式才写入；发出横纵两轴和原抬升值，回读不符报错。
    #[test]
    fn extended_write_validates_axes_and_preserves_lift_off() {
        for (mode, confirmed, requested, expected_writes) in [
            (1, true, 1200, 0),
            (2, true, 1300, 0),
            (2, false, 1200, 1),
            (2, true, 1200, 1),
        ] {
            let mut writes = 0;
            let result = extended_dpi(
                |q| {
                    let mut p = [0; 16];
                    match (q.report[2], q.report[3] >> 4) {
                        (0, 0) => p[0] = if q.report[4] == 0x81 { 8 } else { 7 },
                        (8, 2) => p[0] = mode,
                        (7, 1) => p[2] = 3,
                        (7, 2) => {
                            for (i, v) in [800u16, 1200].into_iter().enumerate() {
                                p[3 + i * 2..5 + i * 2].copy_from_slice(&v.to_be_bytes());
                            }
                        }
                        (7, 5) => {
                            p[1..3].copy_from_slice(&800u16.to_be_bytes());
                            p[5..7].copy_from_slice(
                                &(if writes > 0 && confirmed {
                                    1200u16
                                } else {
                                    800
                                })
                                .to_be_bytes(),
                            );
                            p[9] = 2;
                        }
                        (7, 6) => {
                            writes += 1;
                            assert_eq!(&q.report[4..10], &[0, 3, 32, 4, 176, 2]);
                        }
                        _ => panic!("Unexpected command"),
                    }
                    Ok(p)
                },
                Some(ExtendedDpiChange {
                    x: 800,
                    y: Some(requested),
                    lift_off: None,
                    expected: DpiBaseline {
                        x: (800, false),
                        y: Some((800, false)),
                        lift_off: Some(2),
                    },
                }),
            );
            assert_eq!(writes, expected_writes);
            assert_eq!(result.is_ok(), mode == 2 && confirmed && requested == 1200);
        }
    }

    /// 仅支持时才可显式改变抬升档位，固定 DPI 不应被改动。
    #[test]
    fn extended_write_changes_lift_off_only_when_advertised() {
        for capability in [false, true] {
            let mut level = 2;
            let result = extended_dpi(
                |q| {
                    let mut p = [0; 16];
                    match (q.report[2], q.report[3] >> 4) {
                        (0, 0) => p[0] = if q.report[4] == 0x81 { 0 } else { 7 },
                        (7, 1) => p[2] = if capability { 2 } else { 0 },
                        (7, 2) => p[3..5].copy_from_slice(&800u16.to_be_bytes()),
                        (7, 5) => {
                            p[1..3].copy_from_slice(&800u16.to_be_bytes());
                            p[9] = level;
                        }
                        (7, 6) => {
                            assert_eq!(&q.report[4..10], &[0, 3, 32, 0, 0, 0]);
                            level = 0;
                        }
                        _ => panic!("Unexpected command"),
                    }
                    Ok(p)
                },
                Some(ExtendedDpiChange {
                    x: 800,
                    y: None,
                    lift_off: Some(0),
                    expected: DpiBaseline {
                        x: (800, false),
                        y: None,
                        lift_off: capability.then_some(2),
                    },
                }),
            );
            assert_eq!(level, if capability { 0 } else { 2 });
            if capability {
                assert_eq!(result.unwrap().lift_off, Some(0));
            } else {
                assert!(result.is_err());
            }
        }
    }

    /// 分页查询期间另一个应用改了 DPI，最终写入前检测到并取消。
    #[test]
    fn extended_update_rechecks_baseline_after_options_query() {
        let mut reads = 0;
        let result = extended_dpi(
            |q| {
                let mut p = [0; 16];
                match (q.report[2], q.report[3] >> 4) {
                    (0, 0) => p[0] = if q.report[4] == 0x81 { 0 } else { 7 },
                    (7, 1) => {}
                    (7, 2) => {
                        p[3..5].copy_from_slice(&800u16.to_be_bytes());
                        p[5..7].copy_from_slice(&1200u16.to_be_bytes());
                    }
                    (7, 5) => {
                        reads += 1;
                        p[1..3].copy_from_slice(
                            &(if reads == 1 { 800u16 } else { 1000 }).to_be_bytes(),
                        );
                    }
                    _ => panic!("Changed baseline must send no write"),
                }
                Ok(p)
            },
            Some(ExtendedDpiChange {
                x: 1200,
                y: None,
                lift_off: None,
                expected: DpiBaseline {
                    x: (800, false),
                    y: None,
                    lift_off: None,
                },
            }),
        );
        assert_eq!(reads, 2);
        assert!(result.unwrap_err().contains("changed during verification"));
    }

    /// 13 字节分页可能切断一个 16 位值；解析后保留离散值和区间，不扩大支持范围。
    #[test]
    fn extended_options_join_odd_page_boundaries() {
        let mut data = vec![];
        for value in [400u16, 500, 600, 700, 800, 900, 0xe064, 1600, 0] {
            data.extend_from_slice(&value.to_be_bytes());
        }
        let mut requests = 0;
        let choices = extended_choices(
            &mut |q| {
                assert_eq!(q.report[6], requests);
                let offset = usize::from(requests) * 13;
                requests += 1;
                let mut p = [0; 16];
                let page = &data[offset..(offset + 13).min(data.len())];
                p[3..3 + page.len()].copy_from_slice(page);
                Ok(p)
            },
            7,
            0,
        )
        .unwrap();
        assert_eq!(requests, 2);
        assert_eq!(choices.ranges, [[900, 1600, 100]]);
        assert!(decode_extended_choices(&[0xe0, 0, 0, 0]).is_err());
    }

    #[test]
    fn root_report_and_response_validation() {
        let d = Request::feature(0x2201, 4);
        let other = Request::feature(0x2110, 5);
        assert!(matches!(
            other.matches(&[0x10, 0xff, 0, 0x0c, 7, 0, 2]),
            Match::Unrelated
        ));
        assert_eq!(&d.report[..6], &[0x11, 0xff, 0, 0x0c, 0x22, 0x01]);
        assert!(
            matches!(d.matches(&[0x10,0xff,0,0x0c,7,0,2]), Match::Response(p) if p[..3] == [7,0,2])
        );
        assert!(matches!(
            d.matches(&[0x10, 0xff, 0xff, 0, 0x0c, 2, 0]),
            Match::Error(2)
        ));
        for packet in [
            [0x10, 1, 0, 0x0c, 7, 0, 2],
            [0x10, 0xff, 0, 0, 7, 0, 2],
            [0x10, 0xff, 1, 0x0c, 7, 0, 2],
        ] {
            assert!(matches!(d.matches(&packet), Match::Unrelated));
        }
        assert!(matches!(
            d.matches(&[0x11, 0xff, 0, 0x0c]),
            Match::Unrelated
        ));
    }

    #[test]
    fn capability_probe_distinguishes_absent_obsolete_and_io_failure() {
        let features = probe(|q| {
            let mut p = [0; 16];
            match &q.report[4..6] {
                [0x22, 0x01] => p[..3].copy_from_slice(&[8, 0, 2]),
                [0x21, 0x10] => p[..3].copy_from_slice(&[9, 0x80, 1]),
                _ => {}
            }
            Ok(p)
        })
        .unwrap();
        assert!(features[0].supported);
        assert_eq!(features[0].version, Some(2));
        assert!(!features[1].supported);
        assert!(!features[2].supported);
        assert!(probe(|_| Err("timeout".into()))
            .unwrap_err()
            .contains("0x2201"));
    }
    #[test]
    fn dpi_requires_advertised_value_and_exact_readback() {
        let check = |target, readback, wanted_writes| {
            let mut writes = 0;
            let result = dpi_control(
                |req| {
                    let mut r = [0; 16];
                    match (req.report[2], req.report[3] >> 4) {
                        (0, 0) => r[0] = 9,
                        (9, 0) => r[0] = 1,
                        (9, 1) => r[..7].copy_from_slice(&[0, 1, 144, 0xe0, 100, 12, 128]),
                        (9, 2) => r[1..3].copy_from_slice(
                            &(if writes == 0 { 800u16 } else { readback }).to_be_bytes(),
                        ),
                        (9, 3) => {
                            assert_eq!(&req.report[5..7], &1200u16.to_be_bytes());
                            writes += 1;
                        }
                        _ => panic!("wrong query"),
                    }
                    Ok(r)
                },
                target,
            );
            assert_eq!(writes, wanted_writes);
            result
        };
        assert_eq!(check(Some(1200), 1200, 1).unwrap().current, 1200);
        assert!(check(Some(1200), 1000, 1).is_err());
        assert!(check(Some(1250), 0, 0).is_err());
        assert_eq!(check(None, 0, 0).unwrap().current, 800);
    }
    #[test]
    fn verifies_root_protocol_version_and_echo() {
        let req = Request::ping(0xa7);
        assert_eq!(&req.report[..7], &[0x11, 0xff, 0, 0x17, 0, 0, 0xa7]);
        let mut response = [0; 16];
        response[..3].copy_from_slice(&[4, 5, 0xa7]);
        assert!(Request::valid_ping(response, 0xa7));
        assert!(!Request::valid_ping(response, 0xa6));
        response[0] = 0x8f;
        assert!(!Request::valid_ping(response, 0xa7));
    }
}
