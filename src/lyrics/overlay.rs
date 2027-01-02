use super::engine::{self, ActiveLine, MotionConfig};
use super::layout::{Bounds, place_avoiding};
use super::text::{Sheet, Transform, Typesetter};
use super::{Entrance, Exit, Preferences};
use std::hash::{BuildHasher, RandomState};
use std::mem::size_of;
use std::sync::Once;
use windows::Win32::{
    Foundation::{COLORREF, HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::{
        Direct2D::{Common::*, *},
        Direct3D::D3D_DRIVER_TYPE_HARDWARE,
        Direct3D11::{
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
        },
        DirectComposition::{
            DCOMPOSITION_BORDER_MODE_HARD, DCompositionCreateDevice2, IDCompositionDesktopDevice,
            IDCompositionMatrixTransform, IDCompositionTarget, IDCompositionTransform,
            IDCompositionVisual, IDCompositionVisual3,
        },
        Dxgi::Common::{
            DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
        },
        Dxgi::{
            DXGI_ERROR_WAS_STILL_DRAWING, DXGI_PRESENT_DO_NOT_WAIT, DXGI_SCALING_STRETCH,
            DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIAdapter, IDXGIDevice, IDXGIFactory2,
            IDXGISurface, IDXGISwapChain1,
        },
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
use windows::core::{Interface, w};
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

struct HostWindow(HWND);

impl Drop for HostWindow {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

unsafe extern "system" fn composition_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_GETOBJECT => LRESULT(0),
        WM_ERASEBKGND => LRESULT(1),
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn particle_sprite_pixels() -> Vec<u32> {
    let mut pixels = Vec::with_capacity(32 * 32);
    for y in 0..32 {
        for x in 0..32 {
            let dx = x as f32 + 0.5 - 16.;
            let dy = y as f32 + 0.5 - 16.;
            let coverage = (15.5 - dx.hypot(dy)).clamp(0., 1.);
            let alpha = (coverage * 255.).round() as u32;
            pixels.push((alpha << 24) | (alpha << 16) | (alpha << 8) | alpha);
        }
    }
    pixels
}

struct Gpu {
    _device: ID3D11Device,
    factory: IDXGIFactory2,
    composition: IDCompositionDesktopDevice,
    context: ID2D1DeviceContext3,
    sprite_batches: [ID2D1SpriteBatch; 2],
    sprite_image: ID2D1Bitmap1,
}

impl Gpu {
    fn new() -> Option<Self> {
        unsafe {
            let mut device = None;
            let mut immediate = None;
            D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut immediate),
            )
            .ok()?;
            let device = device?;
            drop(immediate);
            let dxgi_device: IDXGIDevice = device.cast().ok()?;
            let adapter = dxgi_device.GetAdapter().ok()?;
            let factory: IDXGIFactory2 = adapter.GetParent().ok()?;
            let d2d_device = D2D1CreateDevice(
                &dxgi_device,
                Some(&D2D1_CREATION_PROPERTIES {
                    threadingMode: D2D1_THREADING_MODE_SINGLE_THREADED,
                    debugLevel: D2D1_DEBUG_LEVEL_NONE,
                    options: D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
                }),
            )
            .ok()?;
            let context = d2d_device
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
                .ok()?;
            let context: ID2D1DeviceContext3 = context.cast().ok()?;
            context.SetDpi(96., 96.);
            context.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            let sprite_batches = [
                context.CreateSpriteBatch().ok()?,
                context.CreateSpriteBatch().ok()?,
            ];
            let sprite_pixels = particle_sprite_pixels();
            let sprite_image = context
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: 32,
                        height: 32,
                    },
                    Some(sprite_pixels.as_ptr().cast()),
                    32 * 4,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        ..Default::default()
                    },
                )
                .ok()?;
            let composition: IDCompositionDesktopDevice =
                DCompositionCreateDevice2(&d2d_device).ok()?;
            Some(Self {
                _device: device,
                factory,
                composition,
                context,
                sprite_batches,
                sprite_image,
            })
        }
    }
}

struct GlyphVisual {
    visual: IDCompositionVisual3,
    transform: IDCompositionMatrixTransform,
    source: D2D_RECT_F,
    opacity: f32,
}

impl GlyphVisual {
    fn update(&mut self, draw: Option<(usize, D2D_RECT_F, Matrix3x2, f32)>) -> bool {
        let opacity = draw.as_ref().map_or(0., |draw| draw.3);
        unsafe {
            if self.opacity != opacity {
                if self.visual.SetOpacity2(opacity).is_err() {
                    return false;
                }
                self.opacity = opacity;
            }
            if let Some((_, source, mut matrix, _)) = draw {
                let base: &IDCompositionVisual = &self.visual;
                if self.source != source {
                    if base.SetClip2(&source).is_err() {
                        return false;
                    }
                    self.source = source;
                }
                let center_x = (source.left + source.right) * 0.5;
                let center_y = (source.top + source.bottom) * 0.5;
                matrix.M31 -= center_x * matrix.M11 + center_y * matrix.M21;
                matrix.M32 -= center_x * matrix.M12 + center_y * matrix.M22;
                return self.transform.SetMatrix(&matrix).is_ok();
            }
        }
        true
    }
}

enum LayerOutput {
    Cpu {
        hwnd: HWND,
        surface: Surface,
        visible: bool,
    },
    Gpu {
        hwnd: HWND,
        visible: bool,
        swap_chain: IDXGISwapChain1,
        target: ID2D1Bitmap1,
        visual: IDCompositionVisual3,
        _target: IDCompositionTarget,
        _root: IDCompositionVisual3,
        composition: IDCompositionDesktopDevice,
    },
    GpuSurface {
        hwnd: HWND,
        visible: bool,
        glyphs: Vec<GlyphVisual>,
        _source: HostWindow,
        visual: IDCompositionVisual3,
        _target: IDCompositionTarget,
        composition: IDCompositionDesktopDevice,
    },
}

struct Layer {
    index: i32,
    bounds: Bounds,
    landing: Bounds,
    transform: Transform,
    sheet: Sheet,
    output: LayerOutput,
    settled: bool,
    dirty: bool,
    presented_opacity: Option<u8>,
}

unsafe extern "system" fn lyric_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_GETOBJECT => return LRESULT(0),
        _ => {}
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

    fn cpu_output(bounds: Bounds) -> Option<LayerOutput> {
        Some(LayerOutput::Cpu {
            hwnd: Self::new_window()?,
            surface: Surface::new(bounds)?,
            visible: false,
        })
    }

    fn gpu_window(screen: Screen, bounds: Bounds) -> Option<HWND> {
        static REGISTER: Once = Once::new();
        let name = w!("SwiftPaneLyricsComposition");
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
            REGISTER.call_once(|| {
                let _ = RegisterClassW(&WNDCLASSW {
                    hInstance: instance,
                    lpszClassName: name,
                    lpfnWndProc: Some(composition_proc),
                    ..Default::default()
                });
            });
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                name,
                w!("SwiftPane Lyrics"),
                WS_POPUP,
                screen.left + bounds.left,
                screen.top + bounds.top,
                bounds.width,
                bounds.height,
                None,
                None,
                Some(instance),
                None,
            )
            .ok()?;
            let guard = HostWindow(hwnd);
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA).ok()?;
            std::mem::forget(guard);
            Some(hwnd)
        }
    }

    fn gpu_output(gpu: &Gpu, screen: Screen, bounds: Bounds) -> Option<LayerOutput> {
        unsafe {
            let hwnd = Self::gpu_window(screen, bounds)?;
            let guard = HostWindow(hwnd);
            let swap_chain = gpu
                .factory
                .CreateSwapChainForComposition(
                    &gpu._device,
                    &DXGI_SWAP_CHAIN_DESC1 {
                        Width: bounds.width as u32,
                        Height: bounds.height as u32,
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        Stereo: false.into(),
                        SampleDesc: DXGI_SAMPLE_DESC {
                            Count: 1,
                            Quality: 0,
                        },
                        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                        BufferCount: 3,
                        Scaling: DXGI_SCALING_STRETCH,
                        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                        Flags: 0,
                    },
                    None,
                )
                .ok()?;
            let surface: IDXGISurface = swap_chain.GetBuffer(0).ok()?;
            let target = gpu
                .context
                .CreateBitmapFromDxgiSurface(
                    &surface,
                    Some(&D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.,
                        dpiY: 96.,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                        ..Default::default()
                    }),
                )
                .ok()?;
            let visual: IDCompositionVisual3 = gpu.composition.CreateVisual().ok()?.cast().ok()?;
            visual.SetContent(&swap_chain).ok()?;
            visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_HARD).ok()?;
            let composition_target = gpu.composition.CreateTargetForHwnd(hwnd, true).ok()?;
            let root: IDCompositionVisual3 = gpu.composition.CreateVisual().ok()?.cast().ok()?;
            let root_base: &IDCompositionVisual = &root;
            composition_target.SetRoot(root_base).ok()?;
            let child: &IDCompositionVisual = &visual;
            root.AddVisual(child, false, None::<&IDCompositionVisual>)
                .ok()?;
            gpu.composition.Commit().ok()?;
            std::mem::forget(guard);
            Some(LayerOutput::Gpu {
                hwnd,
                visible: false,
                swap_chain,
                target,
                visual,
                _target: composition_target,
                _root: root,
                composition: gpu.composition.clone(),
            })
        }
    }

    fn gpu_surface_output(
        gpu: &Gpu,
        screen: Screen,
        bounds: Bounds,
        atlas: &Surface,
        count: usize,
    ) -> Option<LayerOutput> {
        unsafe {
            let source = HostWindow(Self::new_window()?);
            let size = SIZE {
                cx: atlas.rect.right,
                cy: atlas.rect.bottom,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            UpdateLayeredWindow(
                source.0,
                None,
                None,
                Some(&size),
                Some(atlas.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .ok()?;
            SetWindowPos(
                source.0,
                Some(HWND_BOTTOM),
                -30000,
                -30000,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
            .ok()?;
            let surface = gpu
                .composition
                .CreateSurfaceFromHwnd(source.0)
                .inspect_err(|_error| {
                    #[cfg(test)]
                    eprintln!("CreateSurfaceFromHwnd: {_error:?}");
                })
                .ok()?;
            let hwnd = Self::gpu_window(screen, bounds)?;
            let guard = HostWindow(hwnd);
            let root: IDCompositionVisual3 = gpu.composition.CreateVisual().ok()?.cast().ok()?;
            let composition_target = gpu.composition.CreateTargetForHwnd(hwnd, true).ok()?;
            let root_base: &IDCompositionVisual = &root;
            composition_target.SetRoot(root_base).ok()?;
            let mut glyphs = Vec::with_capacity(count);
            for _ in 0..count {
                let visual: IDCompositionVisual3 =
                    gpu.composition.CreateVisual().ok()?.cast().ok()?;
                visual.SetContent(&surface).ok()?;
                visual.SetBorderMode(DCOMPOSITION_BORDER_MODE_HARD).ok()?;
                visual.SetOpacity2(0.).ok()?;
                let child: &IDCompositionVisual = &visual;
                let transform = gpu.composition.CreateMatrixTransform().ok()?;
                let base: &IDCompositionTransform = &transform;
                child.SetTransform(base).ok()?;
                root.AddVisual(child, true, None::<&IDCompositionVisual>)
                    .ok()?;
                glyphs.push(GlyphVisual {
                    visual,
                    transform,
                    source: D2D_RECT_F::default(),
                    opacity: 0.,
                });
            }
            std::mem::forget(guard);
            Some(LayerOutput::GpuSurface {
                hwnd,
                visible: false,
                glyphs,
                _source: source,
                visual: root,
                _target: composition_target,
                composition: gpu.composition.clone(),
            })
        }
    }

    fn present(&mut self, screen: Screen, opacity: u8) -> Option<bool> {
        match &mut self.output {
            LayerOutput::Cpu {
                hwnd,
                surface,
                visible,
            } => {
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
                        *hwnd,
                        None,
                        Some(&dest),
                        Some(&size),
                        Some(surface.dc),
                        Some(&POINT::default()),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    )
                    .is_err()
                    {
                        return None;
                    }
                    if !*visible {
                        let _ = ShowWindow(*hwnd, SW_SHOWNOACTIVATE);
                        *visible = true;
                    }
                }
                Some(true)
            }
            LayerOutput::Gpu {
                hwnd,
                visible,
                swap_chain,
                visual,
                composition,
                ..
            } => {
                unsafe {
                    if self.presented_opacity != Some(opacity) {
                        if visual.SetOpacity2(f32::from(opacity) / 100.).is_err() {
                            return None;
                        }
                        if composition.Commit().is_err() {
                            return None;
                        }
                    }
                    let result = swap_chain.Present(0, DXGI_PRESENT_DO_NOT_WAIT);
                    if result == DXGI_ERROR_WAS_STILL_DRAWING {
                        return Some(false);
                    }
                    if result.is_err() {
                        return None;
                    }
                    if !*visible {
                        let _ = ShowWindow(*hwnd, SW_SHOWNOACTIVATE);
                        *visible = true;
                    }
                }
                Some(true)
            }
            LayerOutput::GpuSurface {
                hwnd,
                visible,
                visual,
                composition,
                ..
            } => {
                unsafe {
                    if self.presented_opacity != Some(opacity) {
                        visual.SetOpacity2(f32::from(opacity) / 100.).ok()?;
                    }
                    composition.Commit().ok()?;
                    if !*visible {
                        let _ = ShowWindow(*hwnd, SW_SHOWNOACTIVATE);
                        *visible = true;
                    }
                }
                Some(true)
            }
        }
    }

    #[cfg(test)]
    fn cpu_surface(&self) -> &Surface {
        match &self.output {
            LayerOutput::Cpu { surface, .. } => surface,
            LayerOutput::Gpu { .. } | LayerOutput::GpuSurface { .. } => {
                panic!("expected CPU lyric layer")
            }
        }
    }
}

impl Drop for LayerOutput {
    fn drop(&mut self) {
        match self {
            Self::Cpu { hwnd, .. } => unsafe {
                let _ = DestroyWindow(*hwnd);
            },
            Self::Gpu { hwnd, .. } | Self::GpuSurface { hwnd, .. } => unsafe {
                let _ = DestroyWindow(*hwnd);
            },
        }
    }
}

enum Backend {
    Cpu,
    Gpu(Gpu),
}

pub(super) struct Overlay {
    screen: Screen,
    target: ID2D1DCRenderTarget,
    text: Typesetter,
    layers: Vec<Layer>,
    active: Vec<i32>,
    backend: Backend,
}

impl Overlay {
    pub fn new(prefs: &Preferences) -> Option<Self> {
        let screen = Screen::primary()?;
        let text = Typesetter::new(f32::from(prefs.size) * screen.scale()).ok()?;
        let target = Self::dc_target()?;
        let backend = Gpu::new().map(Backend::Gpu).unwrap_or(Backend::Cpu);
        Some(Self {
            screen,
            target,
            text,
            layers: Vec::new(),
            active: Vec::new(),
            backend,
        })
    }

    #[cfg(test)]
    fn new_cpu(prefs: &Preferences) -> Option<Self> {
        let screen = Screen::primary()?;
        let text = Typesetter::new(f32::from(prefs.size) * screen.scale()).ok()?;
        Some(Self {
            screen,
            target: Self::dc_target()?,
            text,
            layers: Vec::new(),
            active: Vec::new(),
            backend: Backend::Cpu,
        })
    }

    fn dc_target() -> Option<ID2D1DCRenderTarget> {
        unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()?;
            Some(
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
                    .ok()?,
            )
        }
    }

    fn fallback_cpu(&mut self) -> bool {
        if matches!(self.backend, Backend::Cpu) {
            return false;
        }
        self.layers.clear();
        self.active.clear();
        self.backend = Backend::Cpu;
        self.text.clear_cache();
        true
    }

    #[cfg(test)]
    fn uses_gpu(&self) -> bool {
        matches!(&self.backend, Backend::Gpu(_))
    }

    #[cfg(test)]
    fn uses_gpu_surface(&self) -> bool {
        self.has_layers()
            && self
                .layers
                .iter()
                .all(|layer| matches!(layer.output, LayerOutput::GpuSurface { .. }))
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
        let sample_particles =
            config.entrance == Entrance::Particles || config.exit == Exit::Particles;
        let gpu_context = match &self.backend {
            Backend::Cpu => None,
            Backend::Gpu(gpu) => Some(&gpu.context),
        };
        let (sheet, output) = match &self.backend {
            Backend::Gpu(gpu)
                if !sample_particles
                    && !meteor
                    && block.glyph_count() <= 96
                    && !force_swap_chain() =>
            {
                let count = block.glyph_count();
                let (sheet, atlas) = block.rasterize_glyphs(&self.target, prefs).ok()?;
                let output = Layer::gpu_surface_output(gpu, self.screen, bounds, &atlas, count)?;
                (sheet, output)
            }
            backend => {
                let sheet = block
                    .rasterize(&self.target, gpu_context, prefs, sample_particles)
                    .ok()?;
                let output = match backend {
                    Backend::Cpu => Layer::cpu_output(bounds)?,
                    Backend::Gpu(gpu) => Layer::gpu_output(gpu, self.screen, bounds)?,
                };
                (sheet, output)
            }
        };
        self.layers.push(Layer {
            index: line.line_index,
            bounds,
            landing,
            output,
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
            settled: false,
            dirty: true,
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
            if !self.fallback_cpu() || !self.compose(position, active, config, prefs) {
                return false;
            }
        }
        if self.present_layers(prefs.opacity) {
            return true;
        }
        self.fallback_cpu()
            && self.compose(position, active, config, prefs)
            && self.present_layers(prefs.opacity)
    }

    fn present_layers(&mut self, opacity: u8) -> bool {
        for layer in &mut self.layers {
            if !layer.dirty && layer.presented_opacity == Some(opacity) {
                continue;
            }
            match layer.present(self.screen, opacity) {
                Some(presented) => {
                    layer.presented_opacity = Some(opacity);
                    if presented {
                        layer.dirty = false;
                    }
                }
                None => return false,
            }
        }
        true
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
        let backend = &self.backend;
        let target = &self.target;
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
            layer.dirty = true;
            match (backend, &mut layer.output) {
                (Backend::Cpu, LayerOutput::Cpu { surface, .. }) => unsafe {
                    if target.BindDC(surface.dc, &surface.rect).is_err() {
                        return false;
                    }
                    target.BeginDraw();
                    target.SetTransform(&Matrix3x2::identity());
                    target.Clear(Some(&D2D1_COLOR_F::default()));
                    layer
                        .sheet
                        .draw(target, &layer.transform, item, position, config);
                    if target.EndDraw(None, None).is_err() {
                        return false;
                    }
                },
                (
                    Backend::Gpu(gpu),
                    LayerOutput::Gpu {
                        target: layer_target,
                        ..
                    },
                ) => unsafe {
                    let image: &ID2D1Image = layer_target;
                    gpu.context.SetTarget(Some(image));
                    layer.sheet.prepare_gpu(
                        &gpu.sprite_batches,
                        &layer.transform,
                        item,
                        position,
                        config,
                    );
                    gpu.context.BeginDraw();
                    gpu.context.SetTransform(&Matrix3x2::identity());
                    gpu.context.Clear(Some(&D2D1_COLOR_F::default()));
                    layer.sheet.draw_gpu(
                        &gpu.context,
                        &gpu.sprite_batches,
                        &gpu.sprite_image,
                        &layer.transform,
                    );
                    if let Err(_error) = gpu.context.EndDraw(None, None) {
                        #[cfg(test)]
                        eprintln!("GPU EndDraw failed: {_error:?}");
                        return false;
                    }
                },
                (Backend::Gpu(_), LayerOutput::GpuSurface { glyphs, .. }) => {
                    let mut draws = layer
                        .sheet
                        .prepare_gpu_glyphs(&layer.transform, item, position, config)
                        .peekable();
                    for (slot, glyph) in glyphs.iter_mut().enumerate() {
                        let draw = draws.next_if(|draw| draw.0 == slot);
                        if !glyph.update(draw) {
                            return false;
                        }
                    }
                }
                _ => return false,
            }
        }
        true
    }
}

fn force_swap_chain() -> bool {
    cfg!(test) && std::env::var_os("SWIFTPANE_BENCH_SWAP").is_some()
}

#[cfg(test)]
mod verify;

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
fn lyric_windows_pass_mouse_input_through() {
    let bounds = Bounds {
        left: 0,
        top: 0,
        width: 64,
        height: 64,
    };
    for window in [
        HostWindow(Layer::new_window().unwrap()),
        HostWindow(Layer::gpu_window(Screen::primary().unwrap(), bounds).unwrap()),
    ] {
        unsafe {
            let required = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
            assert_eq!(
                GetWindowLongW(window.0, GWL_EXSTYLE) as u32 & required.0,
                required.0
            );
            for (message, expected) in [
                (WM_NCHITTEST, HTTRANSPARENT as isize),
                (WM_MOUSEACTIVATE, MA_NOACTIVATE as isize),
                (WM_GETOBJECT, 0),
            ] {
                assert_eq!(
                    SendMessageW(window.0, message, None, Some(LPARAM(-4))).0,
                    expected
                );
            }
        }
    }
}

#[test]
fn particle_sprite_texture_is_a_premultiplied_antialiased_circle() {
    let pixels = particle_sprite_pixels();
    assert_eq!(pixels.len(), 32 * 32);
    assert_eq!(pixels[16 * 32 + 16], 0xFFFF_FFFF);
    assert_eq!(pixels[0], 0);
    for &pixel in &pixels {
        let alpha = pixel >> 24;
        assert_eq!(pixel & 0xFF, alpha);
        assert_eq!((pixel >> 8) & 0xFF, alpha);
        assert_eq!((pixel >> 16) & 0xFF, alpha);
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
    let mut view = Overlay::new_cpu(&prefs).unwrap();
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
                    std::slice::from_raw_parts(layer.cpu_surface().bits.cast::<u8>(), length)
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
        assert_eq!(first.dirty, position != 2600.);
        first.dirty = false;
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
    let mut view = Overlay::new_cpu(&prefs).unwrap();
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
            layer.cpu_surface().pixels()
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

#[test]
#[ignore = "Benchmarks full overlay composition and transparent layer upload"]
fn full_overlay_frame_benchmark() {
    use std::time::Instant;

    #[derive(Clone, Copy)]
    struct Timing {
        mean_ms: f64,
        median_ms: f64,
        p95_ms: f64,
    }

    let doc = engine::parse_lrc(
        "[00:00.00]We kept the moon in a paper cup\n[00:00.00]我们把月光装进纸杯\n\
         [00:12.00]Somewhere beyond the blue\n[00:12.00]在那片蔚蓝的尽头",
    );
    let prefs = Preferences::default();
    let measure = |gpu: bool,
                   with_present: bool,
                   config: MotionConfig,
                   start: f64,
                   step: f64,
                   frames: usize|
     -> Option<Timing> {
        let mut view = if gpu {
            Overlay::new(&prefs)
        } else {
            Overlay::new_cpu(&prefs)
        }
        .unwrap();
        if gpu && !view.uses_gpu() {
            return None;
        }
        view.screen = Screen {
            left: -10000,
            top: -10000,
            width: 1920,
            height: 1080,
            dpi: 96,
        };
        view.text = Typesetter::new(f32::from(prefs.size)).unwrap();
        for index in 0..8 {
            let position = start + index as f64 * step;
            let active = engine::evaluate(&doc, position, &config);
            assert!(!active.is_empty());
            assert!(!view.is_static());
            if with_present {
                assert!(view.render(position, &active, &config, &prefs));
            } else {
                assert!(view.compose(position, &active, &config, &prefs));
            }
        }
        if gpu {
            let layer = view.layers.first().unwrap();
            eprintln!(
                "  surface {}x{} ({})\n",
                layer.bounds.width,
                layer.bounds.height,
                if with_present { "present" } else { "compose" }
            );
        }
        let mut samples = Vec::with_capacity(frames);
        for index in 0..frames {
            let position = start + index as f64 * step;
            let active = engine::evaluate(&doc, position, &config);
            assert!(!active.is_empty());
            assert!(!view.is_static());
            let started = Instant::now();
            if with_present {
                assert!(view.render(position, &active, &config, &prefs));
            } else {
                assert!(view.compose(position, &active, &config, &prefs));
            }
            samples.push(started.elapsed().as_secs_f64() * 1000.);
        }
        if gpu {
            assert!(view.uses_gpu(), "GPU composition fell back to CPU");
        }
        samples.sort_by(f64::total_cmp);
        let mean_ms = samples.iter().sum::<f64>() / frames as f64;
        let median_ms = samples[frames / 2];
        let p95_ms = samples[(frames * 95).div_ceil(100).saturating_sub(1)];
        Some(Timing {
            mean_ms,
            median_ms,
            p95_ms,
        })
    };
    let shake = MotionConfig::default();
    let particle = MotionConfig {
        entrance: Entrance::Particles,
        exit: Exit::Particles,
        movement: crate::lyrics::Movement::Still,
        shake_frequency: 0.,
        ..shake
    };
    let hold_end = engine::evaluate(&doc, 0., &particle)
        .last()
        .unwrap()
        .hold_end_ms;
    for (name, config, start, step, frames) in [
        ("shake", shake, 2000., 8.333, 240),
        ("particle entry", particle, 80., 8.333, 120),
        (
            "particle exit",
            particle,
            hold_end + particle.exit_duration_ms() * 0.18,
            8.333,
            60,
        ),
    ] {
        let cpu_draw = measure(false, false, config, start, step, frames).unwrap();
        let cpu_frame = measure(false, true, config, start, step, frames).unwrap();
        match (
            measure(true, false, config, start, step, frames),
            measure(true, true, config, start, step, frames),
        ) {
            (Some(gpu_draw), Some(gpu_frame)) => eprintln!(
                "{name}: draw mean {:.3} -> {:.3} ms ({:.1}x), median {:.3} -> {:.3} ms ({:.1}x), p95 {:.3} -> {:.3} ms ({:.1}x); frame mean {:.3} -> {:.3} ms ({:.1}x), median {:.3} -> {:.3} ms ({:.1}x), p95 {:.3} -> {:.3} ms ({:.1}x)",
                cpu_draw.mean_ms,
                gpu_draw.mean_ms,
                cpu_draw.mean_ms / gpu_draw.mean_ms,
                cpu_draw.median_ms,
                gpu_draw.median_ms,
                cpu_draw.median_ms / gpu_draw.median_ms,
                cpu_draw.p95_ms,
                gpu_draw.p95_ms,
                cpu_draw.p95_ms / gpu_draw.p95_ms,
                cpu_frame.mean_ms,
                gpu_frame.mean_ms,
                cpu_frame.mean_ms / gpu_frame.mean_ms,
                cpu_frame.median_ms,
                gpu_frame.median_ms,
                cpu_frame.median_ms / gpu_frame.median_ms,
                cpu_frame.p95_ms,
                gpu_frame.p95_ms,
                cpu_frame.p95_ms / gpu_frame.p95_ms,
            ),
            _ => eprintln!("{name}: GPU composition unavailable"),
        }
    }
}

#[test]
#[ignore = "Show a GPU-composited bilingual lyric sample on the desktop for a few seconds"]
fn gpu_overlay_preview() {
    use std::time::{Duration, Instant};

    let doc = engine::parse_lrc(
        "[00:00.00]SwiftPane GPU lyrics\n[00:00.00]硬件合成双语歌词\n\
         [00:02.40]Next line follows\n[00:02.40]下一句随之而来",
    );
    let prefs = Preferences {
        entrance: Entrance::Particles,
        exit: Exit::Particles,
        ..Default::default()
    };
    let config = MotionConfig {
        entrance: prefs.entrance,
        movement: crate::lyrics::Movement::Still,
        shake_frequency: 0.,
        exit: prefs.exit,
        ..Default::default()
    };
    let mut view = Overlay::new(&prefs).unwrap();
    if !view.uses_gpu() {
        eprintln!("DirectComposition GPU backend unavailable");
        return;
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(4) {
        let position = started.elapsed().as_secs_f64() * 1000.;
        let active = engine::evaluate(&doc, position, &config);
        if active.is_empty() {
            view.hide();
        } else {
            assert!(view.render(position, &active, &config, &prefs));
            assert!(view.uses_gpu(), "GPU preview fell back to CPU");
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    view.hide();
}

#[test]
#[ignore = "Show the SHAKE rendering surface on the desktop for a few seconds"]
fn gpu_surface_overlay_preview() {
    use std::time::{Duration, Instant};

    let doc = engine::parse_lrc(
        "[00:00.00]SwiftPane surface lyrics\n[00:00.00]单表面硬件合成双语歌词\n\
         [00:02.40]Next line follows\n[00:02.40]下一句随之而来",
    );
    let prefs = Preferences::default();
    let config = MotionConfig::default();
    let mut view = Overlay::new(&prefs).unwrap();
    if !view.uses_gpu() {
        eprintln!("DirectComposition GPU backend unavailable");
        return;
    }
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(4) {
        let position = started.elapsed().as_secs_f64() * 1000.;
        let active = engine::evaluate(&doc, position, &config);
        if active.is_empty() {
            view.hide();
        } else {
            assert!(view.render(position, &active, &config, &prefs));
            assert!(view.uses_gpu(), "GPU preview fell back to CPU");
            assert!(
                view.uses_gpu_surface(),
                "ordinary motion should use the direct surface path"
            );
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    view.hide();
}
