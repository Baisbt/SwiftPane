//! Core Audio session mixer. All interfaces remain on the mixer MTA thread.
use crate::audio::{default_output, device_id, friendly_name, task_string};
use std::{
    cell::RefCell,
    collections::HashMap,
    ffi::c_void,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
    ptr::null,
};
use windows::{
    Win32::{
        Foundation::{CloseHandle, PROPERTYKEY, S_OK},
        Media::Audio::{
            AudioSessionStateActive, AudioSessionStateExpired, DEVICE_STATE_ACTIVE, ERole,
            IAudioSessionControl2, IAudioSessionManager2, IMMDevice, IMMDeviceEnumerator,
            ISimpleAudioVolume, MMDeviceEnumerator, eMultimedia, eRender,
        },
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance},
            Threading::{
                OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        UI::Shell::PropertiesSystem::{
            GPS_DEFAULT, IPropertyStore, PSGetPropertyKeyFromName,
            SHGetPropertyStoreFromParsingName,
        },
    },
    core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, PCWSTR, PWSTR, w},
};

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Mix {
    pub devices: Vec<Output>,
    pub sessions: Vec<Session>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub id: u64,
    pub name: String,
    pub current: bool,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub id: u64,
    pub name: String,
    pub path: String,
    pub level: u32,
    pub muted: bool,
    pub system: bool,
    pub active: bool,
}

pub struct Mixer {
    devices: IMMDeviceEnumerator,
    snapshot: RefCell<Snapshot>,
}

#[derive(Default)]
struct Snapshot {
    endpoint: String,
    outputs: HashMap<u64, String>,
    volumes: HashMap<u64, Vec<ISimpleAudioVolume>>,
    // Metadata is stable for the lifetime of a stream. Cache by instance, not
    // PID, because a process can exit and its PID be reused between polls.
    apps: HashMap<String, Session>,
}

impl Mixer {
    pub fn new() -> Option<Self> {
        Some(Self {
            devices: unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.ok()?,
            snapshot: RefCell::default(),
        })
    }

    pub fn read(&self) -> Option<Mix> {
        let mut previous = self.snapshot.take();
        let mut next = Snapshot::default();
        let current = default_output(&self.devices);
        let mut mix = Mix::default();
        next.endpoint = current.map(|(_, id)| id).unwrap_or_default();
        let mut secondary = Vec::new();
        let outputs = unsafe {
            self.devices
                .EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)
        }
        .ok()?;
        for i in 0..unsafe { outputs.GetCount() }.ok()? {
            let Ok(device) = (unsafe { outputs.Item(i) }) else {
                continue;
            };
            let Some(key) = device_id(&device) else {
                continue;
            };
            let id = stable_id(&key);
            let name = friendly_name(&device).unwrap_or_else(|| format!("播放设备 {}", i + 1));
            let rows = next
                .sessions(&device, &key, &mut previous.apps)
                .unwrap_or_default();
            if key == next.endpoint {
                mix.sessions = rows;
            } else {
                for mut row in rows {
                    row.name = format!("{} · {}", row.name, name);
                    secondary.push(row);
                }
            }
            mix.devices.push(Output {
                id,
                name,
                current: key == next.endpoint,
            });
            next.outputs.insert(id, key);
        }
        mix.devices
            .sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        secondary.sort_by_key(|s| s.id);
        mix.sessions.extend(secondary);
        collapse_idle(&mut mix.sessions);
        self.snapshot.replace(next);
        Some(mix)
    }

    fn update(&self, id: u64, apply: impl FnOnce(&[ISimpleAudioVolume]) -> bool) -> bool {
        let snapshot = self.snapshot.borrow();
        let Some(group) = snapshot.volumes.get(&id) else {
            return false;
        };
        // Never resolve an old row against a newly selected playback device.
        if !default_output(&self.devices).is_some_and(|(_, key)| key == snapshot.endpoint) {
            return false;
        }
        apply(group)
    }

    pub fn set(&self, id: u64, level: u32) -> bool {
        let gain = level.min(1_000_000) as f32 / 1_000_000.;
        self.update(id, |group| {
            let mut success = true;
            for volume in group {
                unsafe {
                    if volume.SetMasterVolume(gain, null()).is_err() {
                        success = false;
                    } else if level > 0 && volume.GetMute().is_ok_and(|m| m.as_bool()) {
                        success &= volume.SetMute(false, null()).is_ok();
                    }
                }
            }
            success
        })
    }

    pub fn toggle(&self, id: u64) -> bool {
        self.update(id, |group| {
            let muted = group
                .iter()
                .all(|v| unsafe { v.GetMute() }.is_ok_and(|v| v.as_bool()));
            let mut success = true;
            for volume in group {
                success &= unsafe { volume.SetMute(!muted, null()) }.is_ok();
            }
            success
        })
    }

    pub fn select(&self, id: u64) -> bool {
        let snapshot = self.snapshot.borrow();
        let Some(key) = snapshot.outputs.get(&id) else {
            return false;
        };
        let key = HSTRING::from(key.as_str());
        unsafe {
            let Ok(target) = self.devices.GetDevice(&key) else {
                return false;
            };
            if target.GetState().ok() != Some(DEVICE_STATE_ACTIVE) {
                return false;
            }
            let Ok(policy) = CoCreateInstance::<_, PolicyConfig>(&POLICY_CLIENT, None, CLSCTX_ALL)
            else {
                return false;
            };
            // The communications role belongs to voice-call apps. Leave it alone.
            (policy.vtable().set_default)(policy.as_raw(), PCWSTR(key.as_ptr()), eMultimedia)
                .is_ok()
        }
    }
}

impl Snapshot {
    fn sessions(
        &mut self,
        device: &IMMDevice,
        endpoint: &str,
        cache: &mut HashMap<String, Session>,
    ) -> Option<Vec<Session>> {
        let manager: IAudioSessionManager2 = unsafe { device.Activate(CLSCTX_ALL, None) }.ok()?;
        let list = unsafe { manager.GetSessionEnumerator() }.ok()?;
        let mut rows = HashMap::<u64, Session>::new();
        for i in 0..unsafe { list.GetCount() }.ok()? {
            let Some(control) = (unsafe { list.GetSession(i) })
                .ok()
                .and_then(|s| s.cast::<IAudioSessionControl2>().ok())
            else {
                continue;
            };
            let state = unsafe { control.GetState() }.ok();
            let expired = state == Some(AudioSessionStateExpired);
            let Ok(volume) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            let (Ok(level), Ok(mute)) = (unsafe { volume.GetMasterVolume() }, unsafe {
                volume.GetMute()
            }) else {
                continue;
            };
            if expired && !mute.as_bool() && level > 0. {
                continue;
            }
            let instance = unsafe { control.GetSessionInstanceIdentifier() }
                .ok()
                .and_then(|v| unsafe { task_string(v) });
            let mut info = if let Some(instance) = instance {
                let key = format!("{endpoint}::{instance}");
                let info = cache
                    .remove(&key)
                    .unwrap_or_else(|| app_info(&control, endpoint, &instance));
                self.apps.insert(key, info.clone());
                info
            } else {
                let pid = unsafe { control.GetProcessId() }.unwrap_or_default();
                let fallback = unsafe { control.GetSessionIdentifier() }
                    .ok()
                    .and_then(|v| unsafe { task_string(v) })
                    .unwrap_or_else(|| format!("{pid}:{:p}", control.as_raw()));
                app_info(&control, endpoint, &fallback)
            };
            info.level = (level.clamp(0., 1.) * 1_000_000.).round() as u32;
            info.muted = mute.as_bool();
            info.active = state == Some(AudioSessionStateActive);
            self.volumes.entry(info.id).or_default().push(volume);
            // The first stream supplies the volume, like EarTrumpet. A mixed
            // mute state is audible, so the first click mutes the whole group.
            rows.entry(info.id)
                .and_modify(|row| {
                    row.muted &= info.muted;
                    row.active |= info.active;
                })
                .or_insert(info);
        }
        let mut rows: Vec<_> = rows.into_values().collect();
        rows.sort_by(|a, b| (!a.system, &a.name, a.id).cmp(&(!b.system, &b.name, b.id)));
        Some(rows)
    }
}

// Default endpoint rows come first. Keep each active route independently adjustable.
fn collapse_idle(rows: &mut Vec<Session>) {
    // Prefer the default endpoint's system session, falling back to the first available.
    let mut seen_system = false;
    let mut active = std::collections::HashSet::new();
    for row in rows.iter().filter(|s| s.active && !s.path.is_empty()) {
        active.insert(row.path.to_lowercase());
    }
    rows.retain(|s| {
        if s.system {
            return !std::mem::replace(&mut seen_system, true);
        }
        s.path.is_empty() || s.active || active.insert(s.path.to_lowercase())
    });
}

#[test]
fn idle_duplicates_do_not_hide_active_or_unique_muted_apps() {
    let row = |id, active, path: &str| Session {
        id,
        active,
        path: path.into(),
        muted: true,
        ..Default::default()
    };
    for (a, b, expected) in [
        (true, false, vec![1, 3]),
        (false, true, vec![2, 3]),
        (false, false, vec![1, 3]),
        (true, true, vec![1, 2, 3]),
    ] {
        let mut rows = vec![
            row(1, a, "Player.exe"),
            row(2, b, "player.exe"),
            row(3, false, "Other.exe"),
        ];
        collapse_idle(&mut rows);
        assert_eq!(rows.iter().map(|s| s.id).collect::<Vec<_>>(), expected);
    }
}
fn stable_id(key: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

fn session_id(endpoint: &str, system: bool, path: &str, instance: &str) -> u64 {
    if system {
        stable_id((endpoint, "system"))
    } else if path.is_empty() {
        stable_id((endpoint, "stream", instance))
    } else {
        stable_id((endpoint, "app", path.to_lowercase()))
    }
}

fn app_info(control: &IAudioSessionControl2, endpoint: &str, instance: &str) -> Session {
    let system = unsafe { control.IsSystemSoundsSession() } == S_OK;
    let mut path = String::new();
    let name = if system {
        "系统声音".to_owned()
    } else {
        let pid = unsafe { control.GetProcessId() }.unwrap_or_default();
        path = executable(pid).unwrap_or_default();
        unsafe { control.GetDisplayName() }
            .ok()
            .and_then(|value| unsafe { task_string(value) })
            .filter(|label| !label.trim().is_empty() && !label.starts_with('@'))
            .or_else(|| description(&path))
            .or_else(|| {
                Path::new(&path)
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| format!("应用 {pid}"))
    };
    Session {
        id: session_id(endpoint, system, &path, instance),
        path,
        name,
        system,
        ..Session::default()
    }
}

pub(crate) fn executable(pid: u32) -> Option<String> {
    let mut buf = vec![0u16; 32768];
    let mut len = buf.len() as u32;
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        result.ok()?;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

fn description(path: &str) -> Option<String> {
    if path.is_empty() || path.starts_with(r"\\") {
        return None;
    }
    unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(&HSTRING::from(path), None, GPS_DEFAULT).ok()?;
        let mut key = PROPERTYKEY::default();
        PSGetPropertyKeyFromName(w!("System.FileDescription"), &mut key).ok()?;
        let text = store.GetValue(&key).ok()?.to_string();
        (!text.trim().is_empty()).then_some(text)
    }
}

// The Windows SDK has no public setter. This is the Win7/Win11 IPolicyConfig
// ABI used by BetterEarTrumpet. CoCreateInstance requests this exact IID, so
// a missing interface simply disables switching instead of guessing a layout.
const POLICY_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
#[derive(Clone)]
#[repr(transparent)]
struct PolicyConfig(IUnknown);
#[repr(C)]
struct PolicyVtable {
    base: IUnknown_Vtbl,
    unused: [usize; 10],
    set_default: unsafe extern "system" fn(*mut c_void, PCWSTR, ERole) -> HRESULT,
}
unsafe impl Interface for PolicyConfig {
    type Vtable = PolicyVtable;
    const IID: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_first_system_session_survives_across_outputs() {
        let primary = Session { id: 1, system: true, ..Default::default() };
        let secondary = Session { id: 2, active: true, ..primary.clone() };
        let app = Session { id: 3, ..Default::default() };
        let mut rows = vec![primary.clone(), app.clone(), secondary];
        collapse_idle(&mut rows);
        assert_eq!(rows, [primary, app]);
    }
    #[test]
    fn app_groups_are_scoped_to_one_output() {
        let id = session_id("A", false, r"C:\Tools\Player.exe", "stream1");
        assert_eq!(
            id,
            session_id("A", false, r"c:\tools\PLAYER.EXE", "stream2")
        );
        assert_ne!(
            id,
            session_id("B", false, r"C:\Tools\Player.exe", "stream1")
        );
        assert_ne!(
            id,
            session_id("A", false, r"D:\Tools\Player.exe", "stream1")
        );
    }
    #[test]
    fn system_sounds_ignore_pid_but_unknown_apps_remain_separate() {
        assert_eq!(
            session_id("A", true, "", "1"),
            session_id("A", true, "", "2")
        );
        assert_ne!(
            session_id("A", false, "", "1"),
            session_id("A", false, "", "2")
        );
    }
}
