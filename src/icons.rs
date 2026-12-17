use crate::mixer::Mix;
use std::{collections::HashMap, sync::Arc};
use windows::{
    Win32::{
        Graphics::Gdi::HDC,
        UI::{
            Shell::ExtractIconExW,
            WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON},
        },
    },
    core::HSTRING,
};

// ExtractIconEx returns owned, immutable icons. The mixer worker populates the
// cache; the UI keeps the handle alive through the last draw of that snapshot.
#[derive(Debug, PartialEq, Eq)]
struct Icon(usize);
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyIcon(HICON(self.0 as _));
        }
    }
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Icons(HashMap<String, Option<Arc<Icon>>>);

impl Icons {
    pub fn update(&mut self, mix: &Mix) {
        self.0
            .retain(|path, _| mix.sessions.iter().any(|s| &s.path == path));
        for session in &mix.sessions {
            let path = &session.path;
            if session.system
                || path.is_empty()
                || self.0.contains_key(path)
                || path.starts_with(r"\\")
            {
                continue;
            }
            let mut handle = HICON::default();
            let n = unsafe { ExtractIconExW(&HSTRING::from(path), 0, Some(&mut handle), None, 1) };
            let icon = (n == 1 && !handle.is_invalid()).then(|| Arc::new(Icon(handle.0 as usize)));
            self.0.insert(path.clone(), icon);
        }
    }
    pub fn has(&self, path: &str) -> bool {
        self.0.get(path).is_some_and(Option::is_some)
    }
    pub fn draw(&self, path: &str, dc: HDC, scale: f32, x: f32, y: f32) {
        if let Some(Some(icon)) = self.0.get(path) {
            let px = |v: f32| (scale * v).round() as i32;
            unsafe {
                let _ = DrawIconEx(
                    dc,
                    px(x),
                    px(y),
                    HICON(icon.0 as _),
                    px(23.),
                    px(23.),
                    0,
                    None,
                    DI_NORMAL,
                );
            }
        }
    }
}
