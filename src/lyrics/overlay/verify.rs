use super::*;
use crate::lyrics::pump_messages;
use windows::Win32::{
    Graphics::Dwm::DwmFlush,
    UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
};

#[test]
#[ignore = "Compares a visible DirectComposition window against software pixels on a black backdrop"]
fn desktop_glyph_fidelity() {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let doc = engine::parse_lrc(
        "[00:00.00]We kept the moon in a paper cup\n[00:00.00]我们把月光装进纸杯\n[00:12.00]Next line",
    );
    let mut prefs = Preferences::default();
    let config = MotionConfig::default();
    let mut cpu = Overlay::new_cpu(&prefs).unwrap();
    let mut gpu = Overlay::new(&prefs).unwrap();
    let active = engine::evaluate(&doc, 0., &config);
    assert!(gpu.compose(0., &active, &config, &prefs));
    assert!(gpu.uses_gpu_surface());
    let bounds = gpu.layers[0].bounds;
    let origin = POINT {
        x: gpu.screen.left + bounds.left,
        y: gpu.screen.top + bounds.top,
    };
    let size = SIZE {
        cx: bounds.width,
        cy: bounds.height,
    };
    let backdrop = HostWindow(unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("BUTTON"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    });
    let sample = Surface::new(bounds).unwrap();
    unsafe {
        assert!(PatBlt(sample.dc, 0, 0, size.cx, size.cy, BLACKNESS).as_bool());
        UpdateLayeredWindow(
            backdrop.0,
            None,
            Some(&origin),
            Some(&size),
            Some(sample.dc),
            Some(&POINT::default()),
            COLORREF(0),
            None,
            ULW_OPAQUE,
        )
        .unwrap();
        let _ = ShowWindow(backdrop.0, SW_SHOWNOACTIVATE);
        let LayerOutput::GpuSurface { hwnd, .. } = &gpu.layers[0].output else {
            unreachable!()
        };
        SetWindowPos(
            *hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOMOVE | SWP_SHOWWINDOW,
        )
        .unwrap();
    }
    let mut worst = 0.0_f64;
    for (position, opacity) in [
        (320., 100),
        (1600., 100),
        (1760., 100),
        (1850., 55),
        (7360., 100),
        (7760., 100),
        (1590., 100),
        (30., 100),
    ] {
        prefs.opacity = opacity;
        let active = engine::evaluate(&doc, position, &config);
        assert!(cpu.compose(position, &active, &config, &prefs));
        assert!(gpu.render(position, &active, &config, &prefs));
        assert!(gpu.uses_gpu_surface());
        let Backend::Gpu(backend) = &gpu.backend else {
            unreachable!()
        };
        pump_messages();
        unsafe {
            backend.composition.WaitForCommitCompletion().unwrap();
            DwmFlush().unwrap();
            DwmFlush().unwrap();
            let desktop = GetDC(None);
            let captured = BitBlt(
                sample.dc,
                0,
                0,
                size.cx,
                size.cy,
                Some(desktop),
                origin.x,
                origin.y,
                SRCCOPY | CAPTUREBLT,
            );
            ReleaseDC(None, desktop);
            captured.unwrap();
            let _ = GdiFlush();
        }
        let pixels = cpu.layers[0].cpu_surface().pixels();
        for index in [
            0,
            pixels.iter().position(|pixel| pixel >> 24 != 0).unwrap(),
            pixels.len() - 1,
        ] {
            let point = POINT {
                x: origin.x + index as i32 % size.cx,
                y: origin.y + index as i32 / size.cx,
            };
            assert_eq!(
                unsafe { WindowFromPoint(point) },
                backdrop.0,
                "index {index} at {},{}",
                point.x,
                point.y
            );
        }
        assert_eq!(pixels.len(), sample.pixels().len());
        let mut total = 0_u64;
        let mut error = 0_u64;
        let mut measured = 0_u64;
        for (expected, actual) in pixels.iter().zip(sample.pixels()) {
            for shift in [0, 8, 16] {
                let channel = ((expected >> shift & 255u32) * u32::from(opacity) + 50) / 100;
                total += u64::from(channel);
                measured += u64::from(actual >> shift & 255u32);
                error += u64::from(channel.abs_diff(actual >> shift & 255u32));
            }
        }
        let relative = error as f64 / total.max(1) as f64;
        eprintln!(
            "{position:.0} ms at {opacity}%: error {relative:.3} signal {total} measured {measured}"
        );
        worst = worst.max(relative);
    }
    assert!(worst < 0.15, "high color error {worst:.3}");
}

#[test]
#[ignore = "Times complete, visible shake frames with the real frame pacer"]
fn paced_shake_benchmark() {
    use crate::lyrics::{FramePacer, FrameRate};
    use std::time::Instant;

    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let doc = engine::parse_lrc(
        "[00:00.00]We kept the moon in a paper cup\n[00:00.00]我们把月光装进纸杯\n[00:12.00]Next line",
    );
    let prefs = Preferences::default();
    let config = MotionConfig::default();
    let rates = [
        (FrameRate::Low, 30),
        (FrameRate::Standard, 60),
        (FrameRate::High, 120),
    ];
    let requested = std::env::var("SWIFTPANE_BENCH_HZ")
        .ok()
        .and_then(|v| v.parse().ok());
    let only = std::env::var("SWIFTPANE_BENCH_PATH").ok();
    for (rate, hz) in rates {
        if requested.is_some_and(|target: usize| target != hz) {
            continue;
        }
        for hardware in [false, true] {
            let path = if hardware { "gpu" } else { "cpu" };
            if only.as_ref().is_some_and(|name| name != path) {
                continue;
            }
            let mut view = if hardware {
                Overlay::new(&prefs)
            } else {
                Overlay::new_cpu(&prefs)
            }
            .unwrap();
            assert_eq!(hardware, view.uses_gpu());
            let mut timer = None;
            let mut pacer = FramePacer::default();
            let interval = rate.interval();
            let frames = hz * 3;
            let warmup = hz / 3;
            let mut samples = Vec::with_capacity(frames);
            let mut delayed = 0;
            let mut started = Instant::now();
            for index in 0..(frames + warmup) {
                let position = 1750. + index as f64 * interval.as_secs_f64() * 1000.;
                let before = Instant::now();
                if index == warmup {
                    started = before;
                }
                let active = engine::evaluate(&doc, position, &config);
                assert!(view.render(position, &active, &config, &prefs));
                pump_messages();
                let elapsed = before.elapsed();
                assert_eq!(view.uses_gpu(), hardware);
                assert_eq!(view.uses_gpu_surface(), hardware && !force_swap_chain());
                assert!(!view.is_static());
                if index >= warmup {
                    delayed += usize::from(view.layers.iter().any(|layer| layer.dirty));
                    samples.push(elapsed.as_secs_f64() * 1000.);
                }
                std::thread::sleep(pacer.wait_time(rate, interval, before, &mut timer));
            }
            let fps = frames as f64 / started.elapsed().as_secs_f64();
            samples.sort_by(f64::total_cmp);
            let mean = samples.iter().sum::<f64>() / frames as f64;
            let percentile = |percent: usize| samples[(percent * frames).div_ceil(100) - 1];
            let bounds = view.layers[0].bounds;
            eprintln!(
                "{path} hz={hz} size={}x{} frames={frames} fps={fps:.1} mean={mean:.4} p50={:.4} p95={:.4} p99={:.4} deferred={delayed}",
                bounds.width,
                bounds.height,
                percentile(50),
                percentile(95),
                percentile(99)
            );
            assert_eq!(delayed, 0);
        }
    }
}
