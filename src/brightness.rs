//! Internal display brightness. Keep all WMI calls on the COM worker.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE,
            RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
        },
        Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE},
        Variant::VARIANT,
        Wmi::{
            IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_ENSURE_LOCATABLE,
            WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WbemLocator,
        },
    },
    core::{BSTR, PCWSTR, w},
};

pub struct Brightness {
    services: IWbemServices,
    monitor: BSTR,
    pub instance: String,
    methods: BSTR,
    inputs: IWbemClassObject,
    pending: Cell<Option<(u8, u8, Instant)>>,
}

impl crate::display_driver::BrightnessDriver for Brightness {
    fn read(&self) -> Option<u8> {
        Brightness::read(self)
    }
    fn set(&self, percent: u8) -> bool {
        Brightness::set(self, percent)
    }
}

impl Brightness {
    pub fn new() -> Option<Self> {
        unsafe {
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).ok()?;
            let empty = BSTR::new();
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"ROOT\WMI"),
                    &empty,
                    &empty,
                    &empty,
                    0,
                    &empty,
                    None,
                )
                .ok()?;
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .ok()?;

            let result = services
                .ExecQuery(
                    &BSTR::from("WQL"),
                    &BSTR::from("SELECT * FROM WmiMonitorBrightness WHERE Active = TRUE"),
                    WBEM_FLAG_FORWARD_ONLY
                        | WBEM_FLAG_RETURN_IMMEDIATELY
                        | WBEM_FLAG_ENSURE_LOCATABLE,
                    None,
                )
                .ok()?;
            let mut rows = [None];
            let mut count = 0;
            result.Next(1500, &mut rows, &mut count).ok().ok()?;
            let name = property(rows[0].as_ref()?, w!("InstanceName"))?;
            let instance = BSTR::try_from(&name).ok()?.to_string().to_ascii_uppercase();
            let path = property(rows[0].as_ref()?, w!("__RELPATH"))?;
            let monitor = BSTR::try_from(&path).ok()?;
            // Both classes use InstanceName as their key. Preserve WMI's escaping
            // and bind reads and writes to the same panel, even with multiple displays.
            let relative = monitor.to_string();
            let (_, key) = relative.split_once('.')?;
            let methods = BSTR::from(format!("WmiMonitorBrightnessMethods.{key}"));

            object(&services, &methods)?;
            let class = object(&services, &BSTR::from("WmiMonitorBrightnessMethods"))?;
            let mut signature = None;
            class
                .GetMethod(w!("WmiSetBrightness"), 0, &mut signature, &mut None)
                .ok()?;
            let inputs = signature?.SpawnInstance(0).ok()?;
            inputs.Put(w!("Timeout"), 0, &VARIANT::from(0i32), 0).ok()?;
            Some(Self {
                services,
                monitor,
                instance,
                methods,
                inputs,
                pending: Cell::new(None),
            })
        }
    }

    pub fn read(&self) -> Option<u8> {
        let level = self.current()?;
        if let Some((before, target, sent)) = self.pending.get() {
            if level != before || before == target {
                self.pending.set(None);
            } else if sent.elapsed() >= Duration::from_millis(800) {
                self.pending.set(None);
                // Ignore rounding to a neighbouring hardware brightness step.
                if target.abs_diff(before) >= 5 {
                    return None;
                }
            }
        }
        Some(level)
    }

    fn current(&self) -> Option<u8> {
        let screen = object(&self.services, &self.monitor)?;
        let value = property(&screen, w!("CurrentBrightness"))?;
        let percent = u32::try_from(&value).ok()?;
        (percent <= 100).then_some(percent as u8)
    }

    pub fn set(&self, percent: u8) -> bool {
        let before = self.current();
        let mut output = None;
        unsafe {
            let value = VARIANT::from(percent.min(100));
            if self.inputs.Put(w!("Brightness"), 0, &value, 0).is_err() {
                return false;
            }
            if self
                .services
                .ExecMethod(
                    &self.methods,
                    &BSTR::from("WmiSetBrightness"),
                    Default::default(),
                    None,
                    &self.inputs,
                    Some(&mut output),
                    None,
                )
                .is_err()
            {
                return false;
            }
        }
        // Some WMI providers define no output parameters.
        if let Some(value) = output.and_then(|out| property(&out, w!("ReturnValue"))) {
            if u32::try_from(&value).ok() != Some(0) {
                return false;
            }
        }
        self.pending
            .set(before.map(|v| (v, percent, Instant::now())));
        true
    }
}

fn object(services: &IWbemServices, path: &BSTR) -> Option<IWbemClassObject> {
    let mut out = None;
    unsafe { services.GetObject(path, Default::default(), None, Some(&mut out), None) }.ok()?;
    out
}

fn property(obj: &IWbemClassObject, name: PCWSTR) -> Option<VARIANT> {
    let mut value = VARIANT::default();
    unsafe { obj.Get(name, 0, &mut value, None, None) }.ok()?;
    Some(value)
}

use windows::Win32::{Devices::Display::*, Foundation::HANDLE, Graphics::Gdi::HMONITOR};

struct Physical(HANDLE);

impl Drop for Physical {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitor(self.0);
        }
    }
}

impl Physical {
    fn open(monitor: HMONITOR) -> Option<Self> {
        let mut count = 0;
        let mut monitors = [PHYSICAL_MONITOR::default()];
        unsafe {
            GetNumberOfPhysicalMonitorsFromHMONITOR(monitor, &mut count).ok()?;
            if count != 1 {
                return None;
            }
            GetPhysicalMonitorsFromHMONITOR(monitor, &mut monitors).ok()?;
        }
        Some(Self(monitors[0].hPhysicalMonitor))
    }

    fn vcp(&self) -> Option<(u32, u32)> {
        let (mut value, mut max) = (0, 0);
        let ok = unsafe {
            GetVCPFeatureAndVCPFeatureReply(self.0, 0x10, None, &mut value, Some(&mut max))
        };
        (ok != 0 && max > 0 && value <= max).then_some((value, max))
    }

    fn levels(&self) -> Option<(u32, u32, u32)> {
        let (mut min, mut now, mut max) = (0, 0, 0);
        let ok = unsafe { GetMonitorBrightness(self.0, &mut min, &mut now, &mut max) };
        (ok != 0 && min < max && (min..=max).contains(&now)).then_some((min, now, max))
    }
}

use crate::profiles::{self, Mode, Profile};
enum Backend {
    Custom(Box<dyn crate::display_driver::BrightnessDriver>),
    Vcp(Physical, u32),
    Hardware(Physical, u32, u32),
    Internal(Box<dyn crate::display_driver::BrightnessDriver>),
}

pub struct Screen {
    pub instance: String,
    backend: Backend,
    profile: Profile,
}

impl Screen {
    pub fn open(id: usize) -> Option<Self> {
        if id == 0 {
            return None;
        }
        let monitor = HMONITOR(id as _);
        let instance = crate::window::display_instance(monitor)?;
        let profile = profiles::resolve(&instance).ok()?;
        let backend = Self::detect(monitor, &instance, profile.mode)?;
        Some(Self {
            instance,
            backend,
            profile,
        })
    }

    fn detect(monitor: HMONITOR, instance: &str, mode: Mode) -> Option<Backend> {
        if mode == Mode::Custom {
            return crate::display_driver::open(profiles::model(instance)?, instance, monitor)
                .map(Backend::Custom);
        }
        if matches!(mode, Mode::Auto | Mode::Ddc | Mode::Vcp) {
            if let Some(d) = Physical::open(monitor) {
                if mode != Mode::Vcp {
                    if let Some((min, _, max)) = d.levels() {
                        return Some(Backend::Hardware(d, min, max));
                    }
                }
                if mode != Mode::Ddc {
                    if let Some((_, max)) = d.vcp() {
                        return Some(Backend::Vcp(d, max));
                    }
                }
            }
        }
        if matches!(mode, Mode::Auto | Mode::Wmi) {
            return Brightness::new()
                .filter(|b| b.instance == instance)
                .map(|b| Backend::Internal(Box::new(b)));
        }
        None
    }

    pub fn sample(&self) -> Option<(u8, String, Mode, u8)> {
        let raw = self.read()?;
        let mode = match self.backend {
            Backend::Custom(_) => Mode::Custom,
            Backend::Internal(_) => Mode::Wmi,
            Backend::Hardware(..) => Mode::Ddc,
            Backend::Vcp(..) => Mode::Vcp,
        };
        Some((self.profile.position(raw), self.instance.clone(), mode, raw))
    }

    pub fn read(&self) -> Option<u8> {
        match &self.backend {
            Backend::Custom(b) | Backend::Internal(b) => b.read().filter(|v| *v <= 100),
            Backend::Vcp(d, _) => {
                let (value, max) = d.vcp()?;
                Some((value as f64 * 100. / max as f64).round() as u8)
            }
            Backend::Hardware(d, ..) => {
                let (min, now, max) = d.levels()?;
                Some(((now - min) as f64 * 100. / (max - min) as f64).round() as u8)
            }
        }
    }

    pub fn set(&self, percent: u8) -> bool {
        let percent = self.profile.output(percent);
        match &self.backend {
            Backend::Vcp(d, max) => unsafe {
                SetVCPFeature(
                    d.0,
                    0x10,
                    (*max as f64 * percent as f64 / 100.).round() as u32,
                ) != 0
            },
            Backend::Custom(b) | Backend::Internal(b) => b.set(percent),
            Backend::Hardware(d, min, max) => {
                let raw =
                    min + ((max - min) as f64 * percent.min(100) as f64 / 100.).round() as u32;
                unsafe { SetMonitorBrightness(d.0, raw) != 0 }
            }
        }
    }
}

#[test]
#[ignore = "Temporarily change primary display brightness, then restore it"]
fn hardware_roundtrip() {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    let monitor = unsafe { MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY) };
    let screen = Screen::open(monitor.0 as usize).unwrap();
    let Backend::Hardware(ref d, _, _) = screen.backend else {
        panic!("No DDC")
    };
    let (_, raw, _) = d.levels().unwrap();
    assert_eq!((screen.profile.min, screen.profile.max), (0, 100));
    let old = screen.read().unwrap();
    let target = if old >= 20 { old - 10 } else { old + 10 };
    let sent = screen.set(target);
    std::thread::sleep(Duration::from_millis(650));
    let result = screen.read();
    let restored = unsafe { SetMonitorBrightness(d.0, raw) };
    std::thread::sleep(Duration::from_millis(500));
    let after = screen.read();
    println!("DDC {old} -> {result:?} -> {after:?}");
    assert_ne!(restored, 0);
    assert_eq!(after, Some(old));
    assert!(sent && result == Some(target));
}

#[test]
fn custom_driver_uses_profile_limits() {
    struct Fake(std::cell::Cell<u8>);
    impl crate::display_driver::BrightnessDriver for Fake {
        fn read(&self) -> Option<u8> {
            Some(self.0.get())
        }
        fn set(&self, n: u8) -> bool {
            self.0.set(n);
            true
        }
    }
    let screen = Screen {
        instance: "test".into(),
        backend: Backend::Custom(Box::new(Fake(std::cell::Cell::new(10)))),
        profile: Profile {
            min: 10,
            max: 90,
            mode: Mode::Custom,
            ..Default::default()
        },
    };
    assert!(screen.set(100));
    assert_eq!(screen.read(), Some(90));
    assert_eq!(
        screen.sample(),
        Some((100, "test".into(), Mode::Custom, 90))
    );
}

#[test]
#[ignore = "Read primary display profile and brightness without changing it"]
fn inspect_primary() {
    use windows::Win32::{
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        System::WinRT::*,
    };
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
    {
        let monitor = unsafe { MonitorFromPoint(Default::default(), MONITOR_DEFAULTTOPRIMARY) };
        let instance = crate::window::display_instance(monitor).unwrap();
        let sample = Screen::open(monitor.0 as usize).and_then(|s| s.sample());
        println!(
            "model {:?}, backend and brightness {:?}",
            profiles::model(&instance),
            sample.map(|(_, _, m, n)| (m, n))
        );
    }
    unsafe { RoUninitialize() };
}
