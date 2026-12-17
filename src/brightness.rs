//! Internal display brightness. Keep all WMI calls on the COM worker.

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
    methods: BSTR,
    inputs: IWbemClassObject,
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
            let path = property(rows[0].as_ref()?, w!("__RELPATH"))?;
            let monitor = BSTR::try_from(&path).ok()?;
            // Both classes use InstanceName as their key. Preserve WMI's escaping
            // and bind reads and writes to the same panel, even with multiple displays.
            let relative = monitor.to_string();
            let (_, key) = relative.split_once('.')?;
            let methods = BSTR::from(format!("WmiMonitorBrightnessMethods.{key}"));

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
                methods,
                inputs,
            })
        }
    }

    pub fn read(&self) -> Option<u8> {
        let screen = object(&self.services, &self.monitor)?;
        let value = property(&screen, w!("CurrentBrightness"))?;
        let percent = u32::try_from(&value).ok()?;
        (percent <= 100).then_some(percent as u8)
    }

    pub fn set(&self, percent: u8) -> bool {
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
        output
            .and_then(|out| property(&out, w!("ReturnValue")))
            .and_then(|v| u32::try_from(&v).ok())
            == Some(0)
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
