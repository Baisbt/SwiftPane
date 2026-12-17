use crate::panel::Curve;
use std::{cell::Cell, ptr::null};

use windows::{
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_FriendlyName,
        Media::Audio::{
            Endpoints::IAudioEndpointVolume, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
            eMultimedia, eRender,
        },
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ},
    },
    core::{PWSTR, Result},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sound {
    pub name: String,
    pub level: u8,
    pub gain: u32,
    pub range_db: u32,
    pub muted: bool,
}

// Relative dB is measured from this endpoint's maximum, not acoustic SPL.
fn range(v: &IAudioEndpointVolume) -> Option<(f32, f32)> {
    let (mut lo, mut hi, mut step) = (0., 0., 0.);
    unsafe { v.GetVolumeRange(&mut lo, &mut hi, &mut step) }.ok()?;
    (lo.is_finite() && hi.is_finite() && hi > lo).then_some((lo, hi))
}
fn gain_at(db: f32) -> u32 {
    (1e6 * 10f32.powf(db.min(0.) / 20.)).round() as u32
}
impl Sound {
    pub fn preview(&mut self, mode: Curve, n: u8) {
        if mode == Curve::System {
            self.level = n;
        } else {
            self.gain = if n == 0 {
                0
            } else {
                gain_at(target_db(mode, n, self.range_db as f32 / 1000.))
            };
        }
    }
    pub fn position(&self, mode: Curve) -> u8 {
        if mode == Curve::System || self.range_db == 0 {
            return self.level;
        }
        if self.gain == 0 {
            return 0;
        }
        let span = self.range_db as f32 / 1000.;
        let g = self.gain as f32 / 1e6;
        let x = if mode == Curve::Perceptual {
            let floor = 10f32.powf(-span / 20.);
            ((g - floor) / (1. - floor)).max(0.).sqrt()
        } else {
            1. + 20. * g.log10() / span.min(60.)
        };
        (x * 100.).round().clamp(1., 100.) as u8
    }
}
fn target_db(mode: Curve, n: u8, span: f32) -> f32 {
    let x = n.min(100) as f32 / 100.;
    if mode == Curve::Perceptual {
        let floor = 10f32.powf(-span / 20.);
        20. * (floor + (1. - floor) * x * x).log10()
    } else {
        (x - 1.) * span.min(60.)
    }
}
struct Endpoint {
    id: String,
    name: String,
    volume: IAudioEndpointVolume,
}

/// Created and used on the audio worker, after COM initialization.
pub struct Audio {
    devices: IMMDeviceEnumerator,
    cached: Cell<Option<Endpoint>>,
}

impl Audio {
    pub fn new() -> Option<Self> {
        Some(Self {
            devices: unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?,
            cached: Cell::new(None),
        })
    }

    // Check the current default for every operation, but only activate the
    // volume interface and open the property store when the device changes.
    fn with_default<T>(&self, op: impl FnOnce(&Endpoint) -> Result<T>) -> Option<T> {
        // Only put the interface back on success. Even with an unchanged ID,
        // the audio service may have restarted and invalidated the interface.
        let cached = self.cached.take();
        let (device, id) = default_output(&self.devices)?;
        let endpoint = match cached {
            Some(previous) if previous.id == id => previous,
            _ => Endpoint {
                id,
                name: friendly_name(&device).unwrap_or_else(|| "默认输出设备".into()),
                volume: unsafe { device.Activate(CLSCTX_ALL, None) }.ok()?,
            },
        };
        let value = op(&endpoint).ok()?;
        self.cached.set(Some(endpoint));
        Some(value)
    }

    pub fn read(&self) -> Option<Sound> {
        self.with_default(|endpoint| unsafe {
            let scalar = endpoint.volume.GetMasterVolumeLevelScalar()?;
            let (gain, range_db) = range(&endpoint.volume)
                .and_then(|(lo, hi)| {
                    let db = endpoint.volume.GetMasterVolumeLevel().ok()?;
                    Some((
                        if scalar <= 0. { 0 } else { gain_at(db - hi) },
                        ((hi - lo) * 1000.).round() as u32,
                    ))
                })
                .unwrap_or_default();
            Ok(Sound {
                gain,
                range_db,
                name: endpoint.name.clone(),
                level: (scalar.clamp(0.0, 1.0) * 100.0).round() as u8,
                muted: endpoint.volume.GetMute()?.as_bool(),
            })
        })
    }

    pub fn set(&self, percent: u8, mode: Curve) -> bool {
        self.with_default(|endpoint| unsafe {
            let level = f32::from(percent.min(100)) / 100.0;
            if mode != Curve::System
                && percent > 0
                && let Some((lo, hi)) = range(&endpoint.volume)
            {
                let db = (hi + target_db(mode, percent, hi - lo)).clamp(lo, hi);
                endpoint.volume.SetMasterVolumeLevel(db, null())?;
            } else {
                endpoint.volume.SetMasterVolumeLevelScalar(level, null())?;
            }
            if percent > 0 && endpoint.volume.GetMute()?.as_bool() {
                endpoint.volume.SetMute(false, null())?;
            }
            Ok(())
        })
        .is_some()
    }

    pub fn toggle(&self) -> bool {
        self.with_default(|endpoint| unsafe {
            let muted = endpoint.volume.GetMute()?.as_bool();
            endpoint.volume.SetMute(!muted, null())
        })
        .is_some()
    }
}

// Use the same playback role in the panel, mixer and device picker.
pub(crate) fn default_output(devices: &IMMDeviceEnumerator) -> Option<(IMMDevice, String)> {
    let device = unsafe { devices.GetDefaultAudioEndpoint(eRender, eMultimedia) }.ok()?;
    let id = device_id(&device)?;
    Some((device, id))
}

pub(crate) fn device_id(device: &IMMDevice) -> Option<String> {
    unsafe { task_string(device.GetId().ok()?) }
}

/// The pointer must be a COM-owned null-terminated string returned to the caller.
pub(crate) unsafe fn task_string(raw: PWSTR) -> Option<String> {
    if raw.is_null() {
        return None;
    }
    let text = unsafe { raw.to_string() };
    unsafe { CoTaskMemFree(Some(raw.0.cast())) };
    text.ok().filter(|s| !s.trim().is_empty())
}

pub(crate) fn friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let name = store.GetValue(&PKEY_Device_FriendlyName).ok()?.to_string();
        (!name.is_empty()).then_some(name)
    }
}
#[test]
fn master_curve_roundtrip() {
    for span in [42., 60., 96.] {
        for mode in [Curve::Perceptual, Curve::Log] {
            for n in 1..=100 {
                let db = target_db(mode, n, span);
                assert!(db >= -span && db <= 0.);
                let s = Sound {
                    name: String::new(),
                    muted: false,
                    level: 77,
                    gain: gain_at(db),
                    range_db: (span * 1000.) as u32,
                };
                assert_eq!(s.position(mode), n);
                assert_eq!(s.position(Curve::System), 77);
            }
        }
    }
}
