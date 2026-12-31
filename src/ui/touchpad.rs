//! Precision Touchpad の平行レポートから、2本指の ↓→ を検出する。
use windows::Win32::Devices::HumanInterfaceDevice::*;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetMessageTime};

const DIGITIZER: u16 = 0x0d;
const TOUCHPAD: u16 = 5;
const LEG_MM: f32 = 10.;
const STROKE_MS: u32 = 1500;
const LIFT_MS: u32 = 220;

#[derive(Default)]
pub(super) struct Touchpad {
    source: Option<HANDLE>,
    device: Option<Device>,
    gesture: Gesture,
}

impl Touchpad {
    pub(super) fn cancel(&mut self) {
        self.gesture = Gesture::default();
    }

    // WebView2 の子プロセスにフォーカスがある間も受け取る。非アクティブ時は登録解除。
    pub(super) fn activate(hwnd: HWND, active: bool) {
        let registration = RAWINPUTDEVICE {
            usUsagePage: DIGITIZER,
            usUsage: TOUCHPAD,
            dwFlags: if active {
                RIDEV_INPUTSINK | RIDEV_DEVNOTIFY
            } else {
                RIDEV_REMOVE
            },
            hwndTarget: if active { hwnd } else { HWND::default() },
        };
        unsafe {
            let _ = RegisterRawInputDevices(&[registration], size_of::<RAWINPUTDEVICE>() as u32);
        }
    }

    pub(super) fn input(&mut self, hwnd: HWND, raw: LPARAM, tab: (u64, u64)) -> bool {
        if unsafe { GetForegroundWindow() } != hwnd {
            self.gesture = Gesture::default();
            return false;
        }
        // RAWINPUTHEADER + RAWHID。バッファを超える入力や不完全なフレームは捨てる。
        #[repr(C)]
        struct Packet {
            header: RAWINPUTHEADER,
            size: u32,
            count: u32,
            data: [u8; 1024],
        }
        let mut packet: Packet = unsafe { std::mem::zeroed() };
        let mut len = size_of::<Packet>() as u32;
        let n = unsafe {
            GetRawInputData(
                HRAWINPUT(raw.0 as _),
                RID_INPUT,
                Some((&raw mut packet).cast()),
                &mut len,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        let size = packet.size as usize;
        let bytes = size.saturating_mul(packet.count as usize);
        if n == u32::MAX
            || packet.header.dwType != RIM_TYPEHID.0
            || bytes == 0
            || bytes > packet.data.len()
            || std::mem::offset_of!(Packet, data) + bytes > n as usize
        {
            self.gesture = Gesture::Blocked;
            return false;
        }
        let handle = packet.header.hDevice;
        if self.source != Some(handle) {
            self.source = Some(handle);
            self.gesture = Gesture::default();
            self.device = Device::resolve(handle);
        }
        let Some(device) = &self.device else {
            return false;
        };
        let now = unsafe { GetMessageTime() } as u32;
        for report in packet.data[..bytes].chunks_exact_mut(size) {
            let frame = device.decode(report);
            if self.gesture.update(frame, tab, now) {
                return true;
            }
        }
        false
    }
}

struct Device {
    report_size: usize,
    // HID パーサー用データを初回だけ取得し、DWORD 境界に保持。
    descriptor: Vec<u32>,
    scale: [f32; 2],
}

impl Device {
    // RAWINPUTHEADER.hDevice は Precision Touchpad で NULL になり得る。
    // 対象が1台に特定できる場合だけ補完。失敗も機器変更・再アクティブ化までキャッシュする。
    fn resolve(handle: HANDLE) -> Option<Self> {
        if !handle.0.is_null() {
            return Self::open(handle);
        }
        unsafe {
            let size = size_of::<RAWINPUTDEVICELIST>() as u32;
            let mut count = 0;
            if GetRawInputDeviceList(None, &mut count, size) != 0 {
                return None;
            }
            let mut list = vec![RAWINPUTDEVICELIST::default(); count as usize];
            let n = GetRawInputDeviceList(Some(list.as_mut_ptr()), &mut count, size);
            let mut pads = list
                .get(..n as usize)?
                .iter()
                .filter(|entry| entry.dwType == RIM_TYPEHID)
                .filter_map(|entry| Self::open(entry.hDevice));
            let only = pads.next()?;
            pads.next().is_none().then_some(only)
        }
    }

    fn open(handle: HANDLE) -> Option<Self> {
        unsafe {
            let mut len = 0;
            if handle.is_invalid()
                || GetRawInputDeviceInfoW(Some(handle), RIDI_PREPARSEDDATA, None, &mut len) != 0
                || !(1..=65536).contains(&len)
            {
                return None;
            }
            let mut descriptor = vec![0u32; (len as usize).div_ceil(4)];
            if GetRawInputDeviceInfoW(
                Some(handle),
                RIDI_PREPARSEDDATA,
                Some(descriptor.as_mut_ptr().cast()),
                &mut len,
            ) == u32::MAX
            {
                return None;
            }
            let pp = PHIDP_PREPARSED_DATA(descriptor.as_ptr() as isize);
            let mut caps = HIDP_CAPS::default();
            if HidP_GetCaps(pp, &mut caps) != HIDP_STATUS_SUCCESS
                || (caps.UsagePage, caps.Usage) != (DIGITIZER, TOUCHPAD)
            {
                return None;
            }
            let mut scale = [0.; 2];
            for (axis, factor) in scale.iter_mut().enumerate() {
                let mut cap = HIDP_VALUE_CAPS::default();
                let mut count = 1;
                if HidP_GetSpecificValueCaps(
                    HidP_Input,
                    Some(1),
                    Some(1),
                    Some(0x30 + axis as u16),
                    &mut cap,
                    &mut count,
                    pp,
                ) != HIDP_STATUS_SUCCESS
                    || cap.LogicalMin != 0
                    || cap.LogicalMax <= 0
                {
                    return None;
                }
                // HID の長さ単位 (cm/inch) と符号付き4ビット指数を mm に変換。
                let unit = match cap.Units {
                    0x11 => 10.,
                    0x13 => 25.4,
                    _ => return None,
                };
                let exp = ((cap.UnitsExp as i32) << 28) >> 28;
                let span =
                    (cap.PhysicalMax as f32 - cap.PhysicalMin as f32) * unit * 10f32.powi(exp);
                if !(30.0..=400.0).contains(&span) {
                    return None;
                }
                *factor = span / cap.LogicalMax as f32;
            }
            Some(Self {
                report_size: caps.InputReportByteLength as usize,
                descriptor,
                scale,
            })
        }
    }

    fn decode(&self, report: &mut [u8]) -> Option<Frame> {
        if report.len() != self.report_size {
            return None;
        }
        let pp = PHIDP_PREPARSED_DATA(self.descriptor.as_ptr() as isize);
        let value = |page, link, usage, buf: &[u8]| {
            let mut v = 0;
            (unsafe { HidP_GetUsageValue(HidP_Input, page, link, usage, &mut v, pp, buf) }
                == HIDP_STATUS_SUCCESS)
                .then_some(v)
        };
        let count = value(DIGITIZER, None, 0x54, report)?;
        if count > 2 {
            return None;
        }
        let mut frame = Frame::default();
        for link in 1..=count as u16 {
            let mut flags = [0u16; 8];
            let mut len = flags.len() as u32;
            if unsafe {
                HidP_GetUsages(
                    HidP_Input,
                    DIGITIZER,
                    Some(link),
                    flags.as_mut_ptr(),
                    &mut len,
                    pp,
                    report,
                )
            } != HIDP_STATUS_SUCCESS
            {
                return None;
            }
            let flags = flags.get(..len as usize)?;
            // Contact Count は離れた指も含む。Tip Switch が立った指だけを追跡。
            if !flags.contains(&0x42) {
                continue;
            }
            if !flags.contains(&0x47) {
                return None;
            }
            if count == 2 {
                let get = |page, usage| value(page, Some(link), usage, report);
                frame.ids[frame.tips] = get(DIGITIZER, 0x51)?;
                let x = get(1, 0x30)? as f32 * self.scale[0];
                let y = get(1, 0x31)? as f32 * self.scale[1];
                frame.x += x * 0.5;
                frame.y += y * 0.5;
                frame.dx += if link == 1 { x } else { -x };
                frame.dy += if link == 1 { y } else { -y };
            }
            frame.tips += 1;
        }
        if frame.tips == 2 {
            if frame.ids[0] == frame.ids[1] {
                return None;
            }
            if frame.ids[0] > frame.ids[1] {
                frame.ids.swap(0, 1);
                frame.dx = -frame.dx;
                frame.dy = -frame.dy;
            }
        }
        Some(frame)
    }
}

#[derive(Default, Clone, Copy)]
struct Frame {
    tips: usize,
    ids: [u32; 2],
    x: f32,
    y: f32,
    dx: f32,
    dy: f32,
}

// 指を離すまで、同じタブ・同じ2本の指での1ストロークだけを許可。
#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    Blocked,
    Tracking {
        tab: (u64, u64),
        start: u32,
        first: Frame,
        corner: Frame,
        right: f32,
        lifting: Option<u32>,
    },
}

impl Gesture {
    fn update(&mut self, frame: Option<Frame>, target: (u64, u64), now: u32) -> bool {
        let Some(f) = frame else {
            *self = Self::Blocked;
            return false;
        };
        let Self::Tracking {
            tab,
            start,
            first,
            corner,
            right,
            lifting,
        } = self
        else {
            if f.tips == 0 {
                *self = Self::Idle;
            } else if f.tips == 2 && matches!(self, Self::Idle) {
                *self = Self::Tracking {
                    tab: target,
                    start: now,
                    first: f,
                    corner: f,
                    right: 0.,
                    lifting: None,
                };
            }
            return false;
        };
        let elapsed = now.wrapping_sub(*start);
        if f.tips == 0 {
            let close = target == *tab
                && *right >= LEG_MM
                && (80..=STROKE_MS).contains(&elapsed)
                && lifting.is_none_or(|t| now.wrapping_sub(t) <= LIFT_MS);
            *self = Self::Idle;
            return close;
        }
        if target != *tab || elapsed > STROKE_MS {
            *self = Self::Blocked;
        } else if f.tips == 1 {
            lifting.get_or_insert(now);
        } else if lifting.is_some()
            || f.ids != first.ids
            || (f.dx - first.dx).abs() > 9.
            || (f.dy - first.dy).abs() > 9.
        {
            *self = Self::Blocked;
        } else {
            let travel = f.x - corner.x;
            let drift = f.y - corner.y;
            let down = corner.y - first.y;
            // 斜めに丸く曲がる場合も、横移動が優勢になった地点から右の距離を数える。
            if *right == 0. && (down < LEG_MM || travel < 3. || drift > travel.abs()) {
                let vertical = f.y - first.y;
                if drift < -4. || (f.x - first.x).abs() > (vertical * 0.5).clamp(4., 9.) {
                    *self = Self::Blocked;
                } else if drift > 0. && (down < LEG_MM || drift > travel.abs()) {
                    *corner = f;
                }
            } else if travel < *right - 3. || drift.abs() > (travel * 0.5 + 1.).clamp(4., 8.) {
                *self = Self::Blocked;
            } else {
                *right = right.max(travel);
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stroke(path: &[(f32, f32)]) -> Gesture {
        let mut g = Gesture::default();
        for (i, &(x, y)) in path.iter().enumerate() {
            assert!(!g.update(
                Some(Frame {
                    tips: 2,
                    ids: [1, 2],
                    x,
                    y,
                    ..Frame::default()
                }),
                (1, 1),
                i as u32 * 50
            ));
        }
        g
    }
    const L: &[(f32, f32)] = &[(0., 0.), (1., 8.), (2., 17.), (9., 18.), (21., 19.)];

    #[test]
    fn close_once_after_both_lift() {
        let mut g = stroke(L);
        assert!(!g.update(
            Some(Frame {
                tips: 1,
                ..Frame::default()
            }),
            (1, 1),
            220
        ));
        assert!(g.update(Some(Frame::default()), (1, 1), 250));
        assert!(!g.update(Some(Frame::default()), (1, 1), 260));
    }

    #[test]
    fn ignore_scroll_swipe_diagonal_short_and_reversal() {
        for path in [
            &[(0., 0.), (0., 20.), (0., 40.)][..],
            &[(0., 0.), (20., 0.), (40., 0.)],
            &[(0., 0.), (10., 10.), (20., 20.)],
            &[(0., 0.), (3., 8.), (6., 16.), (10., 25.), (14., 33.)],
            &[(0., 0.), (1., 15.), (5., 18.), (13., 27.)],
            &[(0., 0.), (0., 18.), (6., 18.), (9., 18.)],
            &[(0., 0.), (0., 9.), (20., 9.)],
            &[(0., 0.), (0., 20.), (-20., 20.)],
            &[(0., 0.), (0., 20.), (20., 20.), (10., 20.)],
        ] {
            assert!(!stroke(path).update(Some(Frame::default()), (1, 1), 250));
        }
    }

    #[test]
    fn reject_switch_timeout_pinch_and_interruption() {
        for (target, t) in [((2, 2), 250), ((1, 3), 250), ((1, 1), STROKE_MS + 1)] {
            assert!(!stroke(L).update(Some(Frame::default()), target, t));
        }
        for bad in [
            None,
            Some(Frame {
                tips: 2,
                ids: [1, 3],
                ..Frame::default()
            }),
            Some(Frame {
                tips: 2,
                ids: [1, 2],
                x: 21.,
                y: 19.,
                dx: 12.,
                ..Frame::default()
            }),
        ] {
            let mut g = stroke(L);
            assert!(!g.update(bad, (1, 1), 230));
            assert!(!g.update(Some(Frame::default()), (1, 1), 250));
        }
    }
    #[test]
    fn rounded_corner_and_staggered_release() {
        for path in [
            &[
                (0., 0.),
                (1., 10.),
                (2., 17.),
                (5., 18.),
                (10., 19.),
                (18., 20.),
            ][..],
            &[(0., 0.), (1., 8.), (2., 12.), (7., 13.), (13., 14.)],
            &[
                (0., 0.),
                (2., 8.),
                (4., 16.),
                (6., 20.),
                (10., 21.),
                (20., 22.),
            ],
        ] {
            assert!(
                stroke(path).update(Some(Frame::default()), (1, 1), 350),
                "{path:?}"
            );
        }
        let mut g = stroke(L);
        assert!(!g.update(
            Some(Frame {
                tips: 1,
                ..Default::default()
            }),
            (1, 1),
            1030
        ));
        assert!(g.update(Some(Frame::default()), (1, 1), 1210));
    }
}
