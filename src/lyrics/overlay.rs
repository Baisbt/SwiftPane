use super::engine::{self, ActiveLine, MotionConfig};
use super::layout::{Bounds, place_avoiding};
use super::text::{Sheet, Transform, Typesetter};
use super::{Entrance, Exit, Preferences};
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
    UI::{
        Accessibility::{
            CUIAutomation8, IUIAutomation2, UIA_ComboBoxControlTypeId, UIA_EditControlTypeId,
        },
        HiDpi::GetDpiForSystem,
        WindowsAndMessaging::*,
    },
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

fn clipped_region(rect: RECT, screen: Screen, padding: i32) -> Option<Bounds> {
    let left = rect
        .left
        .saturating_sub(padding)
        .saturating_sub(screen.left)
        .clamp(0, screen.width);
    let top = rect
        .top
        .saturating_sub(padding)
        .saturating_sub(screen.top)
        .clamp(0, screen.height);
    let right = rect
        .right
        .saturating_add(padding)
        .saturating_sub(screen.left)
        .clamp(0, screen.width);
    let bottom = rect
        .bottom
        .saturating_add(padding)
        .saturating_sub(screen.top)
        .clamp(0, screen.height);
    (right > left && bottom > top).then_some(Bounds {
        left,
        top,
        width: right - left,
        height: bottom - top,
    })
}

fn pointer_region(screen: Screen, size: u8, point: POINT) -> Option<Bounds> {
    let x = point.x.checked_sub(screen.left)?;
    let y = point.y.checked_sub(screen.top)?;
    if x < 0 || y < 0 || x >= screen.width || y >= screen.height {
        return None;
    }
    let radius = ((f32::from(size) * 1.6).clamp(72., 160.) * screen.scale()).round() as i32;
    clipped_region(
        RECT {
            left: point.x.saturating_sub(radius),
            top: point.y.saturating_sub(radius),
            right: point.x.saturating_add(radius),
            bottom: point.y.saturating_add(radius),
        },
        screen,
        0,
    )
}

fn encloses(outer: RECT, inner: RECT) -> bool {
    let margin = (inner.bottom - inner.top).abs().max(8);
    inner.left >= outer.left - margin
        && inner.right <= outer.right + margin
        && inner.top >= outer.top - margin
        && inner.bottom <= outer.bottom + margin
}

fn caret_to_screen(origin: POINT, caret: RECT) -> RECT {
    RECT {
        left: caret.left.saturating_add(origin.x),
        top: caret.top.saturating_add(origin.y),
        right: caret.right.saturating_add(origin.x),
        bottom: caret.bottom.saturating_add(origin.y),
    }
}

unsafe fn caret_screen_rectangle(hwnd: HWND, caret: RECT) -> Option<RECT> {
    if hwnd.0.is_null() {
        return None;
    }
    let mut origin = POINT::default();
    unsafe { ClientToScreen(hwnd, &mut origin) }
        .as_bool()
        .then(|| caret_to_screen(origin, caret))
}

unsafe fn focused_edit_rectangle() -> Option<RECT> {
    let automation: IUIAutomation2 = unsafe {
        windows::Win32::System::Com::CoCreateInstance(
            &CUIAutomation8,
            None,
            windows::Win32::System::Com::CLSCTX_INPROC_SERVER,
        )
    }
    .ok()?;
    let _ = unsafe { automation.SetConnectionTimeout(80) };
    let _ = unsafe { automation.SetTransactionTimeout(120) };
    let element = unsafe { automation.GetFocusedElement() }.ok()?;
    let kind = unsafe { element.CurrentControlType() }.ok()?;
    if kind != UIA_EditControlTypeId && kind != UIA_ComboBoxControlTypeId {
        return None;
    }
    let rect = unsafe { element.CurrentBoundingRectangle() }.ok()?;
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

unsafe fn window_class_name(hwnd: HWND) -> Option<String> {
    let mut class = [0u16; 128];
    let length = unsafe { GetClassNameW(hwnd, &mut class) };
    if length <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&class[..length as usize]).to_ascii_lowercase())
}

fn native_edit_class(class: &str) -> bool {
    ["edit", "richedit", "scintilla"]
        .iter()
        .any(|name| class.contains(name))
}

fn needs_focused_uia(class: &str, has_caret: bool) -> bool {
    if native_edit_class(class) {
        return false;
    }
    has_caret
        || [
            "chrome",
            "chrome_widgetwin",
            "applicationframe",
            "mozilla",
            "cef",
            "electron",
            "webview",
            "windows.ui.core",
            "winuixaml",
            "xaml",
        ]
        .iter()
        .any(|name| class.contains(name))
}

unsafe fn editable_window_rectangle(hwnd: HWND) -> Option<RECT> {
    if !unsafe { window_class_name(hwnd) }.is_some_and(|class| native_edit_class(&class)) {
        return None;
    }
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
}

fn input_region(screen: Screen) -> Option<Bounds> {
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.0.is_null() {
            return None;
        }
        let scale = screen.scale();
        let padding = (12. * scale).round() as i32;
        let thread = GetWindowThreadProcessId(foreground, None);
        if thread == 0 {
            return None;
        }
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        GetGUIThreadInfo(thread, &mut info).ok()?;
        let caret_valid =
            info.rcCaret.right >= info.rcCaret.left && info.rcCaret.bottom > info.rcCaret.top;
        let caret = (caret_valid && !info.hwndCaret.0.is_null())
            .then(|| caret_screen_rectangle(info.hwndCaret, info.rcCaret))
            .flatten();
        if let Some(caret) = caret
            && !info.hwndCaret.0.is_null()
            && let Some(rect) =
                editable_window_rectangle(info.hwndCaret).filter(|rect| encloses(*rect, caret))
        {
            return clipped_region(rect, screen, padding);
        }
        let focus = if !info.hwndCaret.0.is_null() {
            info.hwndCaret
        } else if !info.hwndFocus.0.is_null() {
            info.hwndFocus
        } else {
            foreground
        };
        let focus_class = window_class_name(focus).unwrap_or_default();
        if needs_focused_uia(&focus_class, caret.is_some()) {
            if let Some(rect) = focused_edit_rectangle()
                && let Some(region) = clipped_region(rect, screen, padding)
            {
                return Some(region);
            }
        }
        if caret.is_some_and(|rect| clipped_region(rect, screen, 0).is_none()) {
            return None;
        }
        if let Some(caret) = caret {
            let horizontal = (160. * scale).round() as i32;
            let vertical =
                ((caret.bottom - caret.top).max(1) + (18. * scale).round() as i32).max(1);
            let rect = RECT {
                left: caret.right.saturating_sub(horizontal),
                right: caret.left.saturating_add(horizontal),
                top: caret.top.saturating_sub(vertical),
                bottom: caret.bottom.saturating_add(vertical),
            };
            return clipped_region(rect, screen, 0);
        }
    }
    None
}

fn avoidance_regions(screen: Screen, prefs: &Preferences) -> Vec<Bounds> {
    let mut regions = Vec::with_capacity(2);
    let mut cursor = POINT::default();
    if unsafe { GetCursorPos(&mut cursor) }.is_ok()
        && let Some(region) = pointer_region(screen, prefs.size, cursor)
    {
        regions.push(region);
    }
    if let Some(region) = input_region(screen) {
        regions.push(region);
    }
    regions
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
    settled: bool,
    presented_opacity: Option<u8>,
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
        })
    }

    pub fn screen_changed(&self) -> bool {
        Screen::primary().is_some_and(|current| self.screen != current)
    }

    pub fn hide(&mut self) {
        self.active.clear();
        self.layers.clear();
        self.text.clear_cache();
    }

    pub fn has_layers(&self) -> bool {
        !self.layers.is_empty()
    }

    pub fn is_static(&self) -> bool {
        self.has_layers() && self.layers.iter().all(|layer| layer.settled)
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
        let tail = if config.exit == Exit::Fall {
            config.fall_distance_px * scale
        } else {
            0.
        };
        let side = if meteor {
            engine::METEOR_DRIFT * 1.2
        } else {
            15.
        };
        let head = if meteor {
            engine::METEOR_HEIGHT * 1.2 * scale
        } else if config.exit == Exit::Rise {
            config.fall_distance_px * scale
        } else {
            0.
        };
        let em = f32::from(prefs.size);
        let (side, head, tail) = match (
            config.entrance == Entrance::Particles,
            config.exit == Exit::Particles,
        ) {
            (false, false) => (side, head, tail),
            (entering, exiting) => {
                let reach_in = if entering {
                    engine::PARTICLE_MAX_IN_EM * em
                } else {
                    0.
                };
                let reach_right = if exiting {
                    engine::PARTICLE_MAX_OUT_RIGHT_EM.max(engine::PARTICLE_MAX_OUT_LEFT_EM) * em
                } else {
                    0.
                };
                let reach_up = if exiting {
                    engine::PARTICLE_MAX_OUT_UP_EM * em
                } else {
                    0.
                };
                let reach_down = if exiting {
                    engine::PARTICLE_MAX_OUT_DOWN_EM * em
                } else {
                    0.
                };
                (
                    side.max(15. + reach_in.max(reach_right)),
                    head.max((reach_in.max(reach_up)) * scale),
                    tail.max((reach_in.max(reach_down)) * scale),
                )
            }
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
        let avoid: Vec<_> = avoidance_regions(work, prefs)
            .into_iter()
            .map(|region| Bounds {
                left: region.left.saturating_sub(2 * extra),
                top: region.top.saturating_sub(head),
                width: region.width.saturating_add(2 * extra),
                height: region.height.saturating_add(head),
            })
            .collect();
        let landing = loop {
            let occupied: Vec<_> = self.layers.iter().map(|layer| layer.landing).collect();
            if let Some(bounds) = place_avoiding(space, size, seed, &occupied, &avoid) {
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
        let sample_particles =
            config.entrance == Entrance::Particles || config.exit == Exit::Particles;
        let sheet = block
            .rasterize(&self.target, prefs, sample_particles)
            .ok()?;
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
            settled: false,
            presented_opacity: None,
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
        if !self.compose(position, active, config, prefs) {
            return false;
        }
        self.layers.iter_mut().all(|layer| {
            if layer.presented_opacity == Some(prefs.opacity) {
                return true;
            }
            if !layer.present(self.screen, prefs.opacity) {
                return false;
            }
            layer.presented_opacity = Some(prefs.opacity);
            true
        })
    }

    fn compose(
        &mut self,
        position: f64,
        active: &[ActiveLine],
        config: &MotionConfig,
        prefs: &Preferences,
    ) -> bool {
        let limit = config.max_concurrent_lines.max(1) as usize;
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
            let settled = engine::hold_is_static(std::slice::from_ref(item), position, config);
            if settled && layer.settled {
                continue;
            }
            layer.settled = settled;
            layer.presented_opacity = None;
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
fn avoidance_regions_are_local_clipped_and_ignore_other_monitors() {
    let screen = Screen {
        left: -1920,
        top: 40,
        width: 1920,
        height: 1000,
        dpi: 120,
    };
    let pointer = pointer_region(screen, 40, POINT { x: -1900, y: 70 }).unwrap();
    assert_eq!((pointer.left, pointer.top), (0, 0));
    assert!(pointer.width > 100 && pointer.height > 100);
    assert!(pointer_region(screen, 40, POINT { x: 0, y: 70 }).is_none());
    assert!(pointer_region(screen, 40, POINT { x: -1900, y: 1040 }).is_none());
    let control = clipped_region(
        RECT {
            left: -1910,
            top: 60,
            right: -1700,
            bottom: 100,
        },
        screen,
        6,
    )
    .unwrap();
    assert_eq!((control.left, control.top), (4, 14));
    assert_eq!((control.width, control.height), (222, 52));
    assert!(
        clipped_region(
            RECT {
                left: 10,
                top: 10,
                right: 40,
                bottom: 40,
            },
            screen,
            0,
        )
        .is_none()
    );
}

#[test]
fn caret_client_coordinates_convert_to_screen_before_clipping() {
    let screen = Screen {
        left: -1920,
        top: 40,
        width: 1920,
        height: 1000,
        dpi: 96,
    };
    let origin = POINT { x: -1926, y: 44 };
    let client_caret = RECT {
        left: 2,
        top: 2,
        right: 3,
        bottom: 22,
    };
    let screen_caret = caret_to_screen(origin, client_caret);
    assert_eq!(
        (
            screen_caret.left,
            screen_caret.top,
            screen_caret.right,
            screen_caret.bottom
        ),
        (-1924, 46, -1923, 66)
    );
    let region = clipped_region(screen_caret, screen, 6).unwrap();
    assert_eq!(
        (region.left, region.top, region.width, region.height),
        (0, 0, 3, 32)
    );
    assert!(encloses(
        RECT {
            left: -1940,
            top: 30,
            right: -1900,
            bottom: 80,
        },
        screen_caret
    ));
    assert!(!encloses(
        RECT {
            left: 0,
            top: 0,
            right: 100,
            bottom: 100,
        },
        screen_caret
    ));
    assert!(unsafe { caret_screen_rectangle(HWND::default(), client_caret) }.is_none());
    assert!(
        unsafe { caret_screen_rectangle(HWND(1usize as *mut std::ffi::c_void), client_caret) }
            .is_none()
    );
}

#[test]
fn native_edit_controls_skip_uia_while_custom_surfaces_keep_it_available() {
    assert!(native_edit_class("edit"));
    assert!(native_edit_class("richeditd2dpt"));
    assert!(native_edit_class("scintilla"));
    assert!(!needs_focused_uia("richedit20w", true));
    assert!(needs_focused_uia("chrome_widgetwin_1", false));
    assert!(needs_focused_uia("chrome_widgetwin_1", true));
    assert!(needs_focused_uia("somecustomframe", true));
    assert!(!needs_focused_uia("unitywndclass", false));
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
    view.hide();
    let still = MotionConfig {
        shake_frequency: 0.,
        ..config
    };
    for position in [2200., 2600., 3700.] {
        let active = engine::evaluate(&doc, position, &still);
        assert!(view.compose(position, &active, &still, &prefs));
        assert_eq!(view.is_static(), position == 2200.);
        let first = &mut view.layers[0];
        assert_eq!(first.index, doc.lines[0].line_index);
        assert_eq!(first.presented_opacity.is_some(), position == 2600.);
        first.presented_opacity = Some(prefs.opacity);
    }
}

#[test]
#[ignore = "Render particle layers into hidden Win32 surfaces"]
fn particle_layers_stay_inside_their_allocated_surfaces() {
    use crate::lyrics::Movement;

    let doc =
        engine::parse_lrc("[00:00.00]Particles gather in the night\n[00:00.00]粒子在夜色中汇聚\n");
    let config = MotionConfig {
        entrance: Entrance::Particles,
        movement: Movement::Still,
        shake_frequency: 0.,
        exit: Exit::Particles,
        ..Default::default()
    };
    let prefs = Preferences::default();
    let mut view = Overlay::new(&prefs).unwrap();
    view.screen = Screen {
        left: 0,
        top: 0,
        width: 1280,
        height: 720,
        dpi: 96,
    };
    view.text = Typesetter::new(40.).unwrap();
    let hold_end = engine::evaluate(&doc, 0., &config)[0].hold_end_ms;
    for position in [220., hold_end + 420.] {
        let active = engine::evaluate(&doc, position, &config);
        assert!(view.compose(position, &active, &config, &prefs));
        assert_eq!(view.layers.len(), 1);
        let layer = &view.layers[0];
        let width = layer.bounds.width as usize;
        let height = layer.bounds.height as usize;
        let pixels = unsafe {
            let _ = GdiFlush();
            layer.surface.pixels()
        };
        assert!(pixels.iter().any(|pixel| pixel >> 24 > 0));
        for x in 0..width {
            assert_eq!(pixels[x] >> 24, 0, "top border clipped at {x}");
            assert_eq!(pixels[(height - 1) * width + x] >> 24, 0);
        }
        for y in 0..height {
            assert_eq!(pixels[y * width] >> 24, 0, "left border clipped at {y}");
            assert_eq!(pixels[y * width + width - 1] >> 24, 0);
        }
    }
    let ended = hold_end + config.exit_duration_ms() + 1.;
    let active = engine::evaluate(&doc, ended, &config);
    assert!(active.is_empty());
    assert!(view.compose(ended, &active, &config, &prefs));
    assert!(view.layers.is_empty());
}
