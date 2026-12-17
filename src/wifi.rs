//! Native Wi-Fi. Only call this worker when the WLAN page is open. Listing
//! networks and scanning can require Windows location permission.
use std::{
    cmp::Reverse,
    hash::{DefaultHasher, Hash, Hasher},
    ptr::{addr_of, null_mut},
    slice,
};
use windows::{
    Win32::{
        Foundation::{ERROR_ACCESS_DENIED, ERROR_NDIS_DOT11_POWER_STATE_INVALID, HANDLE},
        NetworkManagement::WiFi::*,
    },
    core::{GUID, PCWSTR},
};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WifiInfo {
    pub enabled: bool,
    pub can_toggle: bool,
    pub denied: bool,
    pub networks: Vec<Network>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub id: u64,
    pub name: String,
    pub connected: bool,
    pub saved: bool,
    pub secure: bool,
    pub signal: u8,
}

// The WLAN service, not the Rust allocator, owns the returned arrays.
struct Allocation<T>(*mut T);

impl<T> Drop for Allocation<T> {
    fn drop(&mut self) {
        unsafe { WlanFreeMemory(self.0.cast()) };
    }
}

pub struct Wifi {
    handle: HANDLE,
}

impl Drop for Wifi {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.handle, None) };
    }
}

impl Wifi {
    pub fn new() -> Option<Self> {
        let mut handle = HANDLE::default();
        let mut version = 0;
        let status =
            unsafe { WlanOpenHandle(WLAN_API_VERSION_2_0, None, &mut version, &mut handle) };
        (status == 0).then(|| Self { handle })
    }

    fn adapter(&self) -> Option<GUID> {
        let mut raw = null_mut();
        unsafe {
            if WlanEnumInterfaces(self.handle, None, &mut raw) != 0 || raw.is_null() {
                return None;
            }
            let list = Allocation(raw);
            // Native flexible arrays are declared as [T; 1] in the bindings.
            let adapters = slice::from_raw_parts(
                addr_of!((*list.0).InterfaceInfo).cast::<WLAN_INTERFACE_INFO>(),
                (*list.0).dwNumberOfItems as usize,
            );
            adapters
                .iter()
                .min_by_key(|adapter| {
                    if adapter.isState == wlan_interface_state_connected {
                        0
                    } else if adapter.isState == wlan_interface_state_not_ready {
                        2
                    } else {
                        1
                    }
                })
                .map(|a| a.InterfaceGuid)
        }
    }

    fn radios(&self, guid: &GUID) -> Option<Vec<WLAN_PHY_RADIO_STATE>> {
        let mut raw = null_mut();
        let mut bytes = 0;
        unsafe {
            if WlanQueryInterface(
                self.handle,
                guid,
                wlan_intf_opcode_radio_state,
                None,
                &mut bytes,
                &mut raw,
                None,
            ) != 0
                || raw.is_null()
            {
                return None;
            }
            let data = Allocation(raw.cast::<WLAN_RADIO_STATE>());
            let header = std::mem::offset_of!(WLAN_RADIO_STATE, PhyRadioState);
            let space = (bytes as usize).checked_sub(header)?;
            let count = (*data.0).dwNumberOfPhys as usize;
            if count == 0 || count > space / size_of::<WLAN_PHY_RADIO_STATE>() {
                return None;
            }
            let ptr = addr_of!((*data.0).PhyRadioState).cast::<WLAN_PHY_RADIO_STATE>();
            Some(slice::from_raw_parts(ptr, count).to_vec())
        }
    }

    fn available(&self, guid: &GUID) -> Result<Vec<WLAN_AVAILABLE_NETWORK>, u32> {
        let mut raw = null_mut();
        unsafe {
            let status = WlanGetAvailableNetworkList(self.handle, guid, 0, None, &mut raw);
            if status != 0 || raw.is_null() {
                return Err(status);
            }
            let list = Allocation(raw);
            let ptr = addr_of!((*list.0).Network).cast::<WLAN_AVAILABLE_NETWORK>();
            Ok(slice::from_raw_parts(ptr, (*list.0).dwNumberOfItems as usize).to_vec())
        }
    }

    pub fn read(&self) -> Option<WifiInfo> {
        let guid = self.adapter()?;
        let mut info = WifiInfo::default();
        if let Some(radios) = self.radios(&guid) {
            for radio in radios {
                if radio.dot11HardwareRadioState != dot11_radio_state_off {
                    info.can_toggle |= radio.dot11SoftwareRadioState != dot11_radio_state_unknown;
                    info.enabled |= radio.dot11SoftwareRadioState == dot11_radio_state_on;
                }
            }
            if !info.enabled {
                return Some(info);
            }
        }
        match self.available(&guid) {
            Ok(entries) => {
                info.enabled = true;
                info.networks = entries.iter().filter_map(|e| network(&guid, e)).collect();
                info.networks
                    .sort_by_key(|n| (!n.connected, !n.saved, Reverse(n.signal), n.id));
            }
            Err(code) if code == ERROR_ACCESS_DENIED.0 => info.denied = true,
            Err(code) if code == ERROR_NDIS_DOT11_POWER_STATE_INVALID.0 => info.enabled = false,
            Err(_) => return None,
        }
        Some(info)
    }

    pub fn power(&self, on: bool) -> bool {
        let Some(guid) = self.adapter() else {
            return false;
        };
        let Some(radios) = self.radios(&guid) else {
            return false;
        };
        let target = if on {
            dot11_radio_state_on
        } else {
            dot11_radio_state_off
        };
        let mut supported = false;
        for mut phy in radios {
            if phy.dot11HardwareRadioState == dot11_radio_state_off
                || phy.dot11SoftwareRadioState == dot11_radio_state_unknown
            {
                continue;
            }
            supported = true;
            if phy.dot11SoftwareRadioState == target {
                continue;
            }
            phy.dot11SoftwareRadioState = target;
            let status = unsafe {
                WlanSetInterface(
                    self.handle,
                    &guid,
                    wlan_intf_opcode_radio_state,
                    size_of::<WLAN_PHY_RADIO_STATE>() as u32,
                    addr_of!(phy).cast(),
                    None,
                )
            };
            if status != 0 {
                return false;
            }
        }
        supported
    }

    pub fn scan(&self) -> bool {
        self.adapter()
            .is_some_and(|guid| unsafe { WlanScan(self.handle, &guid, None, None, None) == 0 })
    }

    // Commands are asynchronous. Re-check the adapter and the profile before
    // submitting so reordering the list cannot redirect a stale row click.
    pub fn connect(&self, id: u64, on: bool) -> bool {
        let Some(guid) = self.adapter() else {
            return false;
        };
        let Ok(entries) = self.available(&guid) else {
            return false;
        };
        for entry in &entries {
            let Some(row) = network(&guid, entry) else {
                continue;
            };
            if row.id != id {
                continue;
            }
            if !on {
                return row.connected && unsafe { WlanDisconnect(self.handle, &guid, None) == 0 };
            }
            if row.connected {
                return true;
            }
            if !row.saved || !entry.bNetworkConnectable.as_bool() {
                return false;
            }
            let params = WLAN_CONNECTION_PARAMETERS {
                wlanConnectionMode: wlan_connection_mode_profile,
                strProfile: PCWSTR(entry.strProfileName.as_ptr()),
                dot11BssType: entry.dot11BssType,
                ..Default::default()
            };
            return unsafe { WlanConnect(self.handle, &guid, &params, None) == 0 };
        }
        false
    }
}

fn network(guid: &GUID, entry: &WLAN_AVAILABLE_NETWORK) -> Option<Network> {
    let ssid = entry
        .dot11Ssid
        .ucSSID
        .get(..entry.dot11Ssid.uSSIDLength as usize)?;
    let end = entry.strProfileName.iter().position(|&c| c == 0)?;
    let profile = &entry.strProfileName[..end];
    let saved = !profile.is_empty() && entry.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0;
    let name = if !ssid.is_empty() {
        String::from_utf8_lossy(ssid).into_owned()
    } else if saved {
        String::from_utf16_lossy(profile)
    } else {
        return None;
    };
    let mut h = DefaultHasher::new();
    (
        guid,
        ssid,
        profile,
        entry.dot11BssType.0,
        entry.dot11DefaultAuthAlgorithm.0,
        entry.dot11DefaultCipherAlgorithm.0,
    )
        .hash(&mut h);
    Some(Network {
        id: h.finish(),
        name: name.replace(char::is_control, "�"),
        connected: entry.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
        saved,
        secure: entry.bSecurityEnabled.as_bool(),
        signal: entry.wlanSignalQuality.min(100) as u8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn row_identity_survives_signal_changes_but_not_profile_changes() {
        let mut input = WLAN_AVAILABLE_NETWORK::default();
        input.dot11Ssid.ucSSID[..3].copy_from_slice(b"abc");
        input.dot11Ssid.uSSIDLength = 3;
        let guid = GUID::zeroed();
        let base = network(&guid, &input).unwrap();
        assert!(!base.saved);
        input.wlanSignalQuality = 90;
        assert_eq!(network(&guid, &input).unwrap().id, base.id);
        input.dwFlags |= WLAN_AVAILABLE_NETWORK_HAS_PROFILE;
        input.strProfileName[0] = 65;
        let saved = network(&guid, &input).unwrap();
        assert!(saved.saved);
        assert_ne!(saved.id, base.id);
        input.dot11Ssid.uSSIDLength = 33;
        assert!(network(&guid, &input).is_none());
    }
}
