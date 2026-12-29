//! Device-specific classic Bluetooth authentication registrations. No global hook.
use std::{collections::BTreeMap, path::PathBuf};
use windows::{
    Win32::{Devices::Bluetooth::*, Foundation::*, UI::WindowsAndMessaging::*},
    core::{BOOL, HSTRING, w},
};

pub fn address(s: &str) -> Option<u64> {
    let hex = s.replace([':', '-'], "");
    if hex.len() != 12 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(&hex, 16)
        .ok()
        .filter(|&n| n != 0 && n != 0xffffffffffff)
}

fn response(
    expected: u64,
    p: &BLUETOOTH_AUTHENTICATION_CALLBACK_PARAMS,
) -> Option<BLUETOOTH_AUTHENTICATE_RESPONSE> {
    let remote = p.deviceInfo.Address;
    if expected == 0 || unsafe { remote.Anonymous.ullLong } != expected {
        return None;
    }
    Some(BLUETOOTH_AUTHENTICATE_RESPONSE {
        bthAddressRemote: remote,
        authMethod: p.authenticationMethod,
        negativeResponse: 1,
        ..Default::default()
    })
}

unsafe extern "system" fn reject(
    context: *const std::ffi::c_void,
    params: *const BLUETOOTH_AUTHENTICATION_CALLBACK_PARAMS,
) -> BOOL {
    let Some(p) = (unsafe { params.as_ref() }) else {
        return false.into();
    };
    let Some(reply) = response(context as u64, p) else {
        return false.into();
    };
    (unsafe { BluetoothSendAuthenticationResponseEx(None, &reply) } == 0).into()
}

struct Registration(isize);
impl Registration {
    fn new(mac: u64) -> Option<Self> {
        let mut device = BLUETOOTH_DEVICE_INFO {
            dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32,
            ..Default::default()
        };
        device.Address.Anonymous.ullLong = mac;
        let mut handle = 0;
        // The x64 context encodes only the address. No borrowed data crosses threads.
        let result = unsafe {
            BluetoothRegisterForAuthenticationEx(
                Some(&device),
                &mut handle,
                Some(reject),
                Some(mac as *const _),
            )
        };
        (result == 0).then(|| Self(handle))
    }
}
impl Drop for Registration {
    fn drop(&mut self) {
        unsafe {
            let _ = BluetoothUnregisterAuthentication(self.0);
        }
    }
}

#[derive(Default)]
pub struct Blocklist {
    path: Option<PathBuf>,
    entries: BTreeMap<u64, (String, Option<Registration>)>,
}

impl Blocklist {
    pub fn load(path: Option<&std::path::Path>) -> Self {
        let mut list = Self::default();
        let Some(path) = path.map(|p| p.with_file_name("blocked-bluetooth.txt")) else {
            return list;
        };
        let contents = match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => return list,
        };
        for line in contents.lines() {
            if let Some((mac, name)) = line.split_once('\t') {
                if let Some(mac) = address(mac) {
                    list.entries.insert(mac, (name.to_owned(), None));
                }
            }
        }
        list.path = Some(path);
        list.retry();
        list
    }

    pub fn retry(&mut self) {
        for (&mac, (_, reg)) in &mut self.entries {
            if reg.is_none() {
                *reg = Registration::new(mac);
            }
        }
    }

    pub fn contains(&self, mac: Option<u64>) -> bool {
        mac.is_some_and(|m| self.entries.contains_key(&m))
    }

    pub fn active(&self, mac: Option<u64>) -> bool {
        mac.and_then(|m| self.entries.get(&m))
            .is_some_and(|(_, r)| r.is_some())
    }

    pub fn choices(&self) -> Vec<(u64, String)> {
        self.entries
            .iter()
            .map(|(&mac, (name, r))| {
                (
                    mac,
                    if r.is_some() {
                        name.clone()
                    } else {
                        format!("{name}（拦截未启用）")
                    },
                )
            })
            .collect()
    }

    pub fn update(&mut self, mac: u64, name: String, remove: bool) -> &'static str {
        let Some(path) = self.path.as_ref() else {
            return "名单无法读取";
        };
        if self.entries.contains_key(&mac) != remove {
            return "名单已变化";
        }
        let reg = if remove {
            None
        } else {
            let Some(reg) = Registration::new(mac) else {
                return "拦截注册失败";
            };
            Some(reg)
        };
        let name = name.replace(['\r', '\n', '\t', '\0'], " ");
        let mut data = String::new();
        for (&id, (label, _)) in &self.entries {
            if id != mac {
                data.push_str(&format!("{id:012X}\t{label}\n"));
            }
        }
        if !remove {
            data.push_str(&format!("{mac:012X}\t{name}\n"));
        }
        let tmp = path.with_extension("tmp");
        if std::fs::create_dir_all(path.parent().unwrap())
            .and_then(|_| std::fs::write(&tmp, data))
            .and_then(|_| std::fs::rename(&tmp, path))
            .is_err()
        {
            return "名单保存失败";
        }
        if remove {
            self.entries.remove(&mac);
            "已解除拉黑"
        } else {
            self.entries.insert(mac, (name, reg));
            "已拉黑"
        }
    }
}

pub fn select(hwnd: HWND, choices: &[(u64, String)]) -> Option<usize> {
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for (idx, (mac, name)) in choices.iter().enumerate() {
            let label = format!(
                "解除拉黑  ·  {}  [{mac:012X}]",
                name.replace('&', "&&").replace(['\t', '\r', '\n'], " ")
            );
            let _ = AppendMenuW(menu, MF_STRING, idx + 1, &HSTRING::from(label));
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        )
        .0;
        let _ = DestroyMenu(menu);
        if id <= 0 {
            return None;
        }
        Some(id as usize - 1)
    }
}

pub fn confirm(hwnd: HWND, mac: u64, name: &str) -> bool {
    unsafe {
        let msg = HSTRING::from(format!(
            "拉黑「{name}」？\n地址：{mac:012X}\n\nSwiftPane 运行时会尝试拒绝该地址的配对请求。不会断开现有连接或删除配对。部分低功耗设备可能不受支持。"
        ));
        MessageBoxW(
            Some(hwnd),
            &msg,
            w!("拉黑蓝牙设备"),
            MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
        ) == IDYES
    }
}

#[test]
fn rejects_only_exact_address() {
    let mac = address("12:34:56:ab:cd:ef").unwrap();
    assert_eq!(address("123456ABCDEF"), Some(mac));
    assert_eq!(address("000000000000"), None);
    assert_eq!(address("not a device"), None);
    let mut p = BLUETOOTH_AUTHENTICATION_CALLBACK_PARAMS::default();
    p.deviceInfo.Address.Anonymous.ullLong = mac;
    assert!(response(mac + 1, &p).is_none());
    let reply = response(mac, &p).unwrap();
    assert_eq!(reply.negativeResponse, 1);
    assert_eq!(unsafe { reply.bthAddressRemote.Anonymous.ullLong }, mac);
}

#[test]
#[ignore = "Register and unregister a synthetic address without pairing or scanning"]
fn registration_smoke() {
    let path = std::env::temp_dir().join(format!("swiftpane-block-test-{}", std::process::id()));
    let pref = path.join("theme.txt");
    let mac = 0x020000000001;
    let mut list = Blocklist::load(Some(&pref));
    assert_eq!(list.update(mac, "Test".into(), false), "已拉黑");
    assert!(list.active(Some(mac)));
    drop(list);
    let mut list = Blocklist::load(Some(&pref));
    assert!(list.active(Some(mac)));
    assert_eq!(list.choices().len(), 1);
    assert_eq!(list.update(mac, "Test".into(), true), "已解除拉黑");
    assert!(Blocklist::load(Some(&pref)).choices().is_empty());
    let _ = std::fs::remove_file(path.join("blocked-bluetooth.txt"));
    let _ = std::fs::remove_dir(path);
}
