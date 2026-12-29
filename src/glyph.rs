// Shared by the tray and the executable's Windows icon resources.
pub const BLUE: u32 = 0x315FD5;

pub fn pixels(size: usize, color: u32) -> Vec<u32> {
    let mut pixels = vec![0; size * size];
    for y in 0..size {
        for x in 0..size {
            let scale = 32.0 / size as f32;
            let u = (x as f32 + 0.5) * scale;
            let v = (y as f32 + 0.5) * scale;
            for (cx, cy) in [(9.5, 10.5), (22.5, 21.5)] {
                let r = (u - cx).powi(2) + (v - cy).powi(2);
                if r <= 22.0 || ((u - cx).abs() <= 1.5 && (3.0..29.0).contains(&v) && r > 36.0) {
                    pixels[(size - 1 - y) * size + x] = 0xff000000 | color;
                }
            }
        }
    }
    pixels
}
