use super::engine::{self, ActiveLine, MotionConfig};
use super::layout::{Bounds, place};
use super::text::{Sheet, Transform, Typesetter};
use super::{Entrance, Preferences};
use std::hash::{BuildHasher, RandomState};
use std::mem::size_of;
use std::sync::Once;
use windows::Win32::{
    Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::{
        Direct2D::{Common::*, *},
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        Gdi::*,
    },
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::GetDpiForSystem, WindowsAndMessaging::*},
};
use windows::core::w;
use windows_numerics::{Matrix3x2, Vector2};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Screen {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    dpi: u32,
}

impl Screen {
    fn primary() -> Option<Self> {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            GetMonitorInfoW(monitor, &mut info).ok().ok()?;
            let work = info.rcWork;
            Some(Self {
                left: work.left,
                top: work.top,
                width: work.right - work.left,
                height: work.bottom - work.top,
                dpi: GetDpiForSystem().max(96),
            })
        }
    }

    fn scale(self) -> f32 {
        self.dpi as f32 / 96.
    }
}

pub(super) struct Surface {
    pub(super) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    rect: RECT,
    bits: *mut std::ffi::c_void,
}

impl Surface {
    pub(super) fn pixels(&self) -> &[u32] {
        let count = self.rect.right as usize * self.rect.bottom as usize;
        unsafe { std::slice::from_raw_parts(self.bits.cast(), count) }
    }

    pub(super) fn new(bounds: Bounds) -> Option<Self> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bounds.width,
                biHeight: -bounds.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                let _ = DeleteObject(bitmap.into());
                return None;
            }
            let previous = SelectObject(dc, bitmap.into());
            Some(Self {
                bits,
                dc,
                bitmap,
                previous,
                rect: RECT {
                    right: bounds.width,
                    bottom: bounds.height,
                    ..Default::default()
                },
            })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Layer {
    hwnd: HWND,
    index: i32,
    bounds: Bounds,
    landing: Bounds,
    transform: Transform,
    surface: Surface,
    sheet: Sheet,
    visible: bool,
}

unsafe extern "system" fn lyric_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCHITTEST {
        return LRESULT(HTTRANSPARENT as isize);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

impl Layer {
    fn new_window() -> Option<HWND> {
        static REGISTER: Once = Once::new();
        let name = w!("SwiftPaneLyricsOverlay");
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
            REGISTER.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: name,
                    lpfnWndProc: Some(lyric_proc),
                    ..Default::default()
                });
            });
            CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                name,
                w!("SwiftPane Lyrics"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
            .ok()
        }
    }

    fn present(&mut self, screen: Screen, opacity: u8) -> bool {
        let dest = POINT {
            x: screen.left + self.bounds.left,
            y: screen.top + self.bounds.top,
        };
        let size = SIZE {
            cx: self.bounds.width,
            cy: self.bounds.height,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: ((u16::from(opacity) * 255 + 50) / 100) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            if UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&dest),
                Some(&size),
                Some(self.surface.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_err()
            {
                return false;
            }
            if !self.visible {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.visible = true;
            }
            true
        }
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

pub(super) struct Overlay {
    screen: Screen,
    target: ID2D1DCRenderTarget,
    text: Typesetter,
    layers: Vec<Layer>,
    active: Vec<i32>,
    static_opacity: Option<u8>,
}

impl Overlay {
    pub fn new(prefs: &Preferences) -> Option<Self> {
        let screen = Screen::primary()?;
        let text = Typesetter::new(f32::from(prefs.size) * screen.scale()).ok()?;
        let target = unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            factory
                .CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                    ..Default::default()
                })
                .ok()?
        };
        Some(Self {
            screen,
            target,
            text,
            layers: Vec::new(),
            active: Vec::new(),
            static_opacity: None,
        })
    }

    pub fn screen_changed(&self) -> bool {
        Screen::primary().is_some_and(|current| self.screen != current)
    }

    pub fn hide(&mut self) {
        self.active.clear();
        self.static_opacity = None;
        self.layers.clear();
        self.text.clear_cache();
    }

    pub fn has_layers(&self) -> bool {
        !self.layers.is_empty()
    }

    fn enter(
        &mut self,
        item: &ActiveLine,
        config: &MotionConfig,
        prefs: &Preferences,
    ) -> Option<()> {
        let work = self.screen;
        let line = item.line;
        let meteor = config.entrance == Entrance::Meteor;
        let motion_seed = if meteor {
            RandomState::new().hash_one(line.deterministic_seed) as u32
        } else {
            line.deterministic_seed
        };
        let block = self
            .text
            .arrange(line, work.width as f32 * 0.72, motion_seed)
            .ok()?;
        let seed = line.deterministic_seed;
        let tilt = ((seed % 1001) as f32 / 1000. - 0.5) * 0.10;
        let (sine, cosine) = tilt.abs().sin_cos();
        let scale = work.scale();
        let edge = (f32::from(prefs.size) * 0.32 + 6.) * scale;
        let tail = config.fall_distance_px * scale;
        let side = if meteor {
            engine::METEOR_DRIFT * 1.2
        } else {
            15.
        };
        let head = if meteor {
            engine::METEOR_HEIGHT * 1.2 * scale
        } else {
            0.
        };
        let width = block.width * cosine + block.height * sine + (edge + side * scale) * 2.;
        let height = block.height * cosine + block.width * sine + 2. * edge + tail;
        let fit = (work.width as f32 * 0.9 / width)
            .min(work.height as f32 * 0.36 / height)
            .min(1.);
        let head = (head * fit).ceil() as i32;
        let extra = ((side - 15.) * scale * fit).floor() as i32;
        let size = (
            (width * fit).ceil() as i32 - 2 * extra,
            (height * fit).ceil() as i32,
        );
        let space = (work.width - 2 * extra, work.height - head);
        let landing = loop {
            let occupied: Vec<_> = self.layers.iter().map(|layer| layer.landing).collect();
            if let Some(bounds) = place(space, size, seed, &occupied) {
                break bounds;
            }
            if self.layers.is_empty() {
                return None;
            }
            self.layers.remove(0);
        };
        let bounds = Bounds {
            width: landing.width + 2 * extra,
            height: landing.height + head,
            ..landing
        };
        let surface = Surface::new(bounds)?;
        unsafe {
            self.target.BindDC(surface.dc, &surface.rect).ok()?;
        }
        let sheet = block.rasterize(&self.target, prefs).ok()?;
        self.layers.push(Layer {
            hwnd: Layer::new_window()?,
            index: line.line_index,
            bounds,
            landing,
            surface,
            sheet,
            transform: Transform {
                center: Vector2 {
                    X: bounds.width as f32 * 0.5,
                    Y: head as f32 + (size.1 as f32 - tail * fit) * 0.5,
                },
                tilt,
                fit,
                motion_scale: scale * fit,
            },
            visible: false,
        });
        Some(())
    }

    fn same_lines(&self, active: &[ActiveLine]) -> bool {
        self.active
            .iter()
            .copied()
            .eq(active.iter().map(|item| item.line.line_index))
    }

    pub fn render(
        &mut self,
        position: f64,
        active: &[ActiveLine],
        config: &MotionConfig,
        prefs: &Preferences,
    ) -> bool {
        let still = engine::hold_is_static(active, position, config).then_some(prefs.opacity);
        if still.is_some() && still == self.static_opacity && self.same_lines(active) {
            return true;
        }
        if !self.compose(position, active, config, prefs) {
            return false;
        }
        self.static_opacity = still;
        self.layers
            .iter_mut()
            .all(|layer| layer.present(self.screen, prefs.opacity))
    }

    fn compose(
        &mut self,
        position: f64,
        active: &[ActiveLine],
        config: &MotionConfig,
        prefs: &Preferences,
    ) -> bool {
        let limit = config.max_concurrent_lines.max(1) as usize + 1;
        let active = &active[active.len().saturating_sub(limit)..];
        if active.last().map(|item| item.line.line_index) < self.active.last().copied() {
            self.hide();
        }
        if !self.same_lines(active) {
            self.layers.retain(|layer| {
                active
                    .iter()
                    .any(|item| item.line.line_index == layer.index)
            });
            for item in active {
                if !self.active.contains(&item.line.line_index)
                    && self.enter(item, config, prefs).is_none()
                {
                    return false;
                }
            }
            self.active.clear();
            self.active
                .extend(active.iter().map(|item| item.line.line_index));
        }
        for layer in &mut self.layers {
            let Some(item) = active
                .iter()
                .find(|item| item.line.line_index == layer.index)
            else {
                continue;
            };
            unsafe {
                if self
                    .target
                    .BindDC(layer.surface.dc, &layer.surface.rect)
                    .is_err()
                {
                    return false;
                }
                self.target.BeginDraw();
                self.target.SetTransform(&Matrix3x2::identity());
                self.target.Clear(Some(&D2D1_COLOR_F::default()));
                layer
                    .sheet
                    .draw(&self.target, &layer.transform, item, position, config);
                if self.target.EndDraw(None, None).is_err() {
                    return false;
                }
            }
        }
        true
    }
}

#[test]
#[ignore = "Render bilingual lyrics into hidden Win32 surfaces"]
fn bilingual_frame_is_stable_and_seeks() {
    let doc = engine::parse_lrc(
        "[00:00.00]We kept the moon in a paper cup\n[00:00.00]我们把月光装进纸杯\n\
         [00:02.50]夜風が街の灯を揺らす\n[00:02.50]晚风轻轻摇动万家灯火\n\
         [00:05.00]Somewhere beyond the blue\n[00:05.00]在那片蔚蓝的尽头\n[00:07.50]听海浪拍响岸边的风铃",
    );
    let config = MotionConfig::default();
    let prefs = Preferences::default();
    let mut view = Overlay::new(&prefs).unwrap();
    view.screen = Screen {
        left: 0,
        top: 0,
        width: 1440,
        height: 860,
        dpi: 96,
    };
    view.text = Typesetter::new(40.).unwrap();
    let draw = |view: &mut Overlay, position| {
        let active = engine::evaluate(&doc, position, &config);
        assert!(view.compose(position, &active, &config, &prefs));
        assert!(
            view.layers
                .iter()
                .any(|layer| layer.index == active.last().unwrap().line.line_index)
        );
    };
    let snapshot = |view: &Overlay| {
        view.layers
            .iter()
            .map(|layer| {
                let bounds = layer.bounds;
                let length = (bounds.width * bounds.height * 4) as usize;
                let pixels = unsafe {
                    let _ = GdiFlush();
                    std::slice::from_raw_parts(layer.surface.bits.cast::<u8>(), length)
                };
                assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] > 128));
                (bounds, engine::fnv1a32(pixels))
            })
            .collect::<Vec<_>>()
    };
    for position in [1300., 3990., 6200.] {
        draw(&mut view, position);
    }
    let paused = snapshot(&view);
    assert_eq!(paused.len(), 2);
    draw(&mut view, 6200.);
    assert_eq!(snapshot(&view), paused);
    draw(&mut view, 7800.);
    draw(&mut view, 2400.);
    assert_eq!(view.layers.len(), 1);
    view.hide();
    let meteor = MotionConfig {
        entrance: Entrance::Meteor,
        ..config
    };
    let active = engine::evaluate(&doc, 150., &meteor);
    assert!(view.compose(150., &active, &meteor, &prefs));
    let first = snapshot(&view);
    assert!(view.compose(150., &active, &meteor, &prefs));
    assert_eq!(first, snapshot(&view));
    view.hide();
    assert!(view.compose(150., &active, &meteor, &prefs));
    assert_ne!(first, snapshot(&view));
}
