//! Wakes only when the Bluetooth page is queried. All WinRT waits, device
//! enumeration, and driver calls run on this page's dedicated MTA worker.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    thread,
    time::Duration,
};
use windows::{
    Devices::{
        Bluetooth::{BluetoothDevice, BluetoothLEDevice},
        Enumeration::{
            DeviceInformation, DeviceInformationKind, DeviceInformationUpdate,
            DevicePairingResultStatus, DeviceUnpairingResultStatus, DeviceWatcher,
            DeviceWatcherStatus,
        },
        Radios::{Radio, RadioAccessStatus, RadioKind, RadioState},
    },
    Foundation::{IPropertyValue, TypedEventHandler},
    Win32::{
        Devices::FunctionDiscovery::PKEY_Device_ContainerId,
        Media::{
            Audio::{
                DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_UNPLUGGED, IDeviceTopology,
                IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
            },
            KernelStreaming::{
                IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0,
                KSPROPERTY_ONESHOT_DISCONNECT, KSPROPERTY_ONESHOT_RECONNECT,
                KSPROPERTY_TYPE_BASICSUPPORT, KSPROPERTY_TYPE_GET, KSPROPSETID_BtAudio,
            },
        },
        System::Com::{
            CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ,
            StructuredStorage::PropVariantToGUID,
        },
    },
    core::{GUID, HSTRING, Interface, PCWSTR},
};
use windows_collections::IIterable;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BluetoothInfo {
    pub enabled: bool,
    pub can_toggle: bool,
    pub scanning: bool,
    pub devices: Vec<Device>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Device {
    pub address: Option<u64>,
    pub id: u64,
    pub name: String,
    pub connected: bool,
    pub can_connect: bool,
    pub nearby: bool,
    pub battery: Option<u8>,
}

pub struct Bluetooth {
    scan: RefCell<Option<Discovery>>,
    active: Cell<bool>,
    rows: RefCell<HashMap<u64, DeviceInformation>>,
    radio: Radio,
    access: Cell<Option<RadioAccessStatus>>,
    targets: RefCell<HashMap<u64, GUID>>,
}

const ADDRESS: &str = "System.Devices.Aep.DeviceAddress";
fn address(d: &DeviceInformation) -> Option<u64> {
    let value = d.Properties().ok()?.Lookup(&HSTRING::from(ADDRESS)).ok()?
        .cast::<IPropertyValue>().ok()?.GetString().ok()?;
    crate::blocklist::address(&value.to_string_lossy())
}

impl Bluetooth {
    pub fn new() -> Option<Self> {
        let radio = Radio::GetRadiosAsync()
            .ok()?
            .join()
            .ok()?
            .into_iter()
            .find(|r| r.Kind().ok() == Some(RadioKind::Bluetooth))?;
        Some(Self {
            radio,
            scan: RefCell::default(),
            active: Cell::new(false),
            rows: RefCell::default(),
            access: Cell::new(None),
            targets: RefCell::default(),
        })
    }

    pub fn read(&self) -> Option<BluetoothInfo> {
        let state = self.radio.State().ok()?;
        let mut info = BluetoothInfo {
            enabled: state == RadioState::On,
            can_toggle: matches!(state, RadioState::On | RadioState::Off)
                && self
                    .access
                    .get()
                    .is_none_or(|v| v == RadioAccessStatus::Allowed),
            devices: Vec::new(),
            scanning: false,
        };
        let mut targets = self.targets.borrow_mut();
        targets.clear();
        if !info.enabled || !self.active.get() {
            self.scan.take();
        }
        if !info.enabled {
            return Some(info);
        }
        let mut rows = self.rows.borrow_mut();
        rows.clear();
        let mut paired = paired_devices(&mut rows);
        // A headset may have a BLE control link even when its audio profile
        // is disconnected. For controllable devices report the audio status.
        if !paired.is_empty() {
            for endpoint in
                audio_endpoints(|container| paired.contains_key(&Key::Container(container)))
            {
                if let Some(device) = paired.get_mut(&Key::Container(endpoint.container)) {
                    device.connected = endpoint.connected;
                    device.can_connect = true;
                    targets.insert(device.id, endpoint.container);
                }
            }
        }
        info.devices = paired.into_values().collect();
        info.devices.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
        if self.active.get() {
            let mut scan = self.scan.borrow_mut();
            let discovery = scan.get_or_insert_with(Discovery::start);
            info.scanning = discovery.running();
            let mut nearby = discovery.snapshot();
            nearby.sort_by_key(|d| d.Name().unwrap_or_default().to_string_lossy());
            for d in nearby {
                let Ok(name) = d.Name() else { continue };
                if name.is_empty()
                    || !d.Pairing().is_ok_and(|p| {
                        p.CanPair().unwrap_or(false) && !p.IsPaired().unwrap_or(true)
                    })
                {
                    continue;
                }
                let Ok(key) = d.Id() else { continue };
                let mut hash = DefaultHasher::new();
                Key::Association(key.to_string_lossy()).hash(&mut hash);
                let id = hash.finish();
                if rows.contains_key(&id) {
                    continue;
                }
                let address = address(&d);
                rows.insert(id, d);
                info.devices.push(Device {
                    address,
                    id,
                    name: name.to_string_lossy(),
                    nearby: true,
                    ..Default::default()
                });
            }
        }
        Some(info)
    }
    pub fn discover(&self, on: bool) -> bool {
        self.scan.take();
        self.active.set(on);
        true
    }
    pub fn pair(&self, id: u64, add: bool) -> bool {
        let rows = self.rows.borrow();
        let Some(row) = rows.get(&id) else {
            return false;
        };
        let Ok(pairing) = row.Pairing() else {
            return false;
        };
        self.scan.take();
        if add {
            pairing
                .PairAsync()
                .and_then(|op| op.join())
                .and_then(|r| r.Status())
                .is_ok_and(|s| {
                    matches!(
                        s,
                        DevicePairingResultStatus::Paired
                            | DevicePairingResultStatus::AlreadyPaired
                    )
                })
        } else {
            pairing
                .UnpairAsync()
                .and_then(|op| op.join())
                .and_then(|r| r.Status())
                .is_ok_and(|s| {
                    matches!(
                        s,
                        DeviceUnpairingResultStatus::Unpaired
                            | DeviceUnpairingResultStatus::AlreadyUnpaired
                    )
                })
        }
    }

    pub fn power(&self, on: bool) -> bool {
        let target = if on { RadioState::On } else { RadioState::Off };
        if self.radio.State().ok() == Some(target) {
            return true;
        }
        // The foreground window already requested radio access before dispatch.
        let status = self
            .radio
            .SetStateAsync(target)
            .and_then(|op| op.join())
            .ok();
        self.access.set(status);
        status == Some(RadioAccessStatus::Allowed)
            && wait_for(20, || self.radio.State().ok() == Some(target))
    }

    pub fn connect(&self, id: u64, on: bool) -> bool {
        let Some(container) = self.targets.borrow().get(&id).copied() else {
            return false;
        };
        // Revalidate by hardware identity, never by display name or row index.
        let Some(endpoint) = audio_endpoints(|c| c == container).pop() else {
            return false;
        };
        if endpoint.connected == on {
            return true;
        }
        let request = property(on, KSPROPERTY_TYPE_GET);
        let mut returned = 0;
        let accepted = unsafe {
            endpoint.driver.KsProperty(
                &request,
                size_of::<KSIDENTIFIER>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
            )
        }
        .is_ok();
        // A successful ONESHOT call means the driver only *started* the attempt.
        let expected = if on {
            DEVICE_STATE_ACTIVE
        } else {
            DEVICE_STATE_UNPLUGGED
        };
        accepted
            && wait_for(50, || unsafe {
                endpoint.device.GetState().ok() == Some(expected)
            })
    }
}

fn wait_for(tries: usize, ready: impl Fn() -> bool) -> bool {
    for _ in 0..tries {
        if ready() {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    ready()
}

#[derive(Hash, Eq, PartialEq)]
enum Key {
    Container(GUID),
    Association(String),
}

type Cache = std::sync::Arc<std::sync::Mutex<HashMap<HSTRING, DeviceInformation>>>;
struct Discovery {
    watchers: Vec<DeviceWatcher>,
    cache: Cache,
}
impl Discovery {
    fn start() -> Self {
        let mut out = Self {
            watchers: Vec::new(),
            cache: Cache::default(),
        };
        for filter in [
            BluetoothDevice::GetDeviceSelectorFromPairingState(false),
            BluetoothLEDevice::GetDeviceSelectorFromPairingState(false),
        ]
        .into_iter()
        .flatten()
        {
            if let Ok(w) = out.watch(&filter) {
                out.watchers.push(w);
            }
        }
        out
    }
    fn watch(&self, filter: &HSTRING) -> windows::core::Result<DeviceWatcher> {
        let props: IIterable<HSTRING> = vec![HSTRING::from("System.Devices.Aep.IsPresent"), HSTRING::from(ADDRESS)].into();
        let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(
            filter,
            &props,
            DeviceInformationKind::AssociationEndpoint,
        )?;
        let added = self.cache.clone();
        w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(
            move |_, row| {
                if let Some(d) = row.as_ref() {
                    let id = d.Id()?;
                    added.lock().unwrap().insert(id, d.clone());
                }
                Ok(())
            },
        ))?;
        let updated = self.cache.clone();
        w.Updated(
            &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, row| {
                if let Some(change) = row.as_ref() {
                    let id = change.Id()?;
                    let d = updated.lock().unwrap().get(&id).cloned();
                    if let Some(d) = d {
                        d.Update(change)?;
                    }
                }
                Ok(())
            }),
        )?;
        let removed = self.cache.clone();
        w.Removed(
            &TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, row| {
                if let Some(change) = row.as_ref() {
                    let id = change.Id()?;
                    removed.lock().unwrap().remove(&id);
                }
                Ok(())
            }),
        )?;
        w.Start()?;
        Ok(w)
    }
    fn running(&self) -> bool {
        self.watchers.iter().any(|w| {
            matches!(
                w.Status(),
                Ok(DeviceWatcherStatus::Started | DeviceWatcherStatus::EnumerationCompleted)
            )
        })
    }
    fn snapshot(&self) -> Vec<DeviceInformation> {
        self.cache.lock().unwrap().values().cloned().collect()
    }
}
impl Drop for Discovery {
    fn drop(&mut self) {
        for w in &self.watchers {
            let _ = w.Stop();
        }
    }
}
const BATTERY: &str = "{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2";
fn paired_devices(endpoints: &mut HashMap<u64, DeviceInformation>) -> HashMap<Key, Device> {
    let mut paired = HashMap::new();
    let props: IIterable<HSTRING> = vec![
        HSTRING::from("System.Devices.Aep.ContainerId"),
        HSTRING::from(BATTERY),
        HSTRING::from(ADDRESS),
        HSTRING::from("System.Devices.Aep.IsConnected"),
    ]
    .into();
    // Only ask for previously paired devices, never initiate a discovery scan.
    let queries = [
        BluetoothDevice::GetDeviceSelectorFromPairingState(true),
        BluetoothLEDevice::GetDeviceSelectorFromPairingState(true),
    ]
    .map(|query| {
        query.and_then(|q| {
            DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(
                &q,
                &props,
                DeviceInformationKind::AssociationEndpoint,
            )
        })
    });
    for query in queries {
        let rows = match query.and_then(|op| op.join()) {
            Ok(rows) => rows,
            Err(_e) => {
                #[cfg(test)]
                println!("Bluetooth paired-device query failed: {:?}", _e.code());
                continue;
            }
        };
        for row in rows {
            let Ok(name) = row.Name() else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let value = |key: &str| {
                row.Properties()
                    .ok()?
                    .Lookup(&HSTRING::from(key))
                    .ok()?
                    .cast::<IPropertyValue>()
                    .ok()
            };
            let key = match value("System.Devices.Aep.ContainerId").and_then(|v| v.GetGuid().ok()) {
                Some(id) if id != GUID::zeroed() => Key::Container(id),
                _ => match row.Id() {
                    Ok(id) => Key::Association(id.to_string_lossy()),
                    Err(_) => continue,
                },
            };
            let mut hash = DefaultHasher::new();
            key.hash(&mut hash);
            let entry = paired.entry(key).or_insert_with(|| Device {
                id: hash.finish(),
                name: name.to_string_lossy(),
                ..Device::default()
            });
            entry.address = entry.address.or_else(|| address(&row));
            endpoints.entry(entry.id).or_insert_with(|| row.clone());
            if let Some(n) = value(BATTERY)
                .and_then(|v| {
                    v.GetUInt8()
                        .ok()
                        .or_else(|| v.GetUInt32().ok()?.try_into().ok())
                })
                .filter(|n| *n <= 100)
            {
                entry.battery = Some(n);
            }
            entry.connected |= value("System.Devices.Aep.IsConnected")
                .and_then(|v| v.GetBoolean().ok())
                .unwrap_or(false);
        }
    }
    paired
}

struct AudioEndpoint {
    container: GUID,
    connected: bool,
    device: IMMDevice,
    driver: IKsControl,
}

fn audio_endpoints(wanted: impl Fn(GUID) -> bool) -> Vec<AudioEndpoint> {
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return Vec::new();
        };
        let states = DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0);
        let Ok(list) = enumerator.EnumAudioEndpoints(eRender, states) else {
            return Vec::new();
        };
        let mut endpoints: Vec<AudioEndpoint> = (0..list.GetCount().unwrap_or(0))
            .filter_map(|index| {
                let device = list.Item(index).ok()?;
                let store = device.OpenPropertyStore(STGM_READ).ok()?;
                let container =
                    PropVariantToGUID(&store.GetValue(&PKEY_Device_ContainerId).ok()?).ok()?;
                if !wanted(container) {
                    return None;
                }
                let connected = device.GetState().ok()? == DEVICE_STATE_ACTIVE;
                let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).ok()?;
                let filter_id = topology
                    .GetConnector(0)
                    .ok()?
                    .GetDeviceIdConnectedTo()
                    .ok()?;
                let filter = enumerator.GetDevice(PCWSTR(filter_id.0));
                CoTaskMemFree(Some(filter_id.0.cast()));
                let driver: IKsControl = filter.ok()?.Activate(CLSCTX_ALL, None).ok()?;
                // Probe the operation's support flags without issuing the operation.
                let probe = property(!connected, KSPROPERTY_TYPE_BASICSUPPORT);
                let mut flags = 0u32;
                let mut returned = 0;
                driver
                    .KsProperty(
                        &probe,
                        size_of::<KSIDENTIFIER>() as u32,
                        std::ptr::from_mut(&mut flags).cast(),
                        4,
                        &mut returned,
                    )
                    .ok()?;
                (returned >= 4 && flags & KSPROPERTY_TYPE_GET != 0).then_some(AudioEndpoint {
                    container,
                    connected,
                    device,
                    driver,
                })
            })
            .collect();
        // Prefer an active endpoint if the same headset exposes multiple profiles.
        endpoints.sort_by_key(|d| d.connected);
        endpoints
    }
}

fn property(connect: bool, flags: u32) -> KSIDENTIFIER {
    KSIDENTIFIER {
        Anonymous: KSIDENTIFIER_0 {
            Anonymous: KSIDENTIFIER_0_0 {
                Set: KSPROPSETID_BtAudio,
                Id: if connect {
                    KSPROPERTY_ONESHOT_RECONNECT
                } else {
                    KSPROPERTY_ONESHOT_DISCONNECT
                }
                .0 as u32,
                Flags: flags,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Briefly discover Bluetooth devices without pairing"]
    fn scan_lifecycle() {
        use windows::Win32::System::WinRT::*;
        unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
        let b = Bluetooth::new().unwrap();
        b.discover(true);
        let info = b.read().unwrap();
        if info.enabled {
            assert!(info.scanning);
            thread::sleep(Duration::from_secs(4));
            let snapshot = b.read().unwrap();
            let scan = b.scan.borrow();
            let scanner = scan.as_ref().unwrap();
            println!(
                "Watchers: {}, endpoints: {}, pairable: {}",
                scanner.watchers.len(),
                scanner.snapshot().len(),
                snapshot.devices.iter().filter(|d| d.nearby).count()
            );
            assert!(scanner.running());
        }
        b.discover(false);
        assert!(b.scan.borrow().is_none());
        drop(b);
        unsafe { RoUninitialize() };
    }

    #[test]
    fn support_queries_are_separate_from_connection_requests() {
        for (connect, id) in [
            (true, KSPROPERTY_ONESHOT_RECONNECT),
            (false, KSPROPERTY_ONESHOT_DISCONNECT),
        ] {
            let probe = property(connect, KSPROPERTY_TYPE_BASICSUPPORT);
            let request = property(connect, KSPROPERTY_TYPE_GET);
            // property() initialized this union's KSIDENTIFIER_0_0 member.
            let (probe, request) =
                unsafe { (probe.Anonymous.Anonymous, request.Anonymous.Anonymous) };
            assert_eq!(probe.Flags & KSPROPERTY_TYPE_GET, 0);
            assert_eq!(probe.Id, request.Id);
            assert_eq!(request.Id, id.0 as u32);
            assert_eq!(request.Set, KSPROPSETID_BtAudio);
            assert_eq!(request.Flags, KSPROPERTY_TYPE_GET);
        }
    }
}
