#[path = "src/glyph.rs"]
mod glyph;

// Write a Win32 .res directly so portable builds need no resource compiler.
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for word in [0xffff, kind, 0xffff, id, 0, 0, if kind == 0 { 0 } else { 0x30 }, 0, 0, 0, 0, 0] {
        out.extend(word.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

fn main() {
    println!("cargo:rerun-if-changed=src/glyph.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let mut res = Vec::new();
    resource(&mut res, 0, 0, &[]);
    let sizes = [16usize, 24, 32, 48, 64, 128, 256];
    let mut group = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    for (i, n) in sizes.into_iter().enumerate() {
        let id = i as u16 + 1;
        let pixels = glyph::pixels(n, glyph::BLUE);
        let stride = n.div_ceil(32) * 4;
        let mut mask = vec![0u8; stride * n];
        let mut dib = Vec::new();
        // BITMAPINFOHEADER includes both the color bitmap and the AND mask.
        for field in [40u32, n as u32, 2 * n as u32, 0x00200001, 0, 0, 0, 0, 0, 0] {
            dib.extend(field.to_le_bytes());
        }
        for (j, pixel) in pixels.into_iter().enumerate() {
            dib.extend(pixel.to_le_bytes());
            if pixel == 0 {
                mask[j / n * stride + (j % n) / 8] |= 0x80 >> (j % 8);
            }
        }
        dib.extend(mask);
        resource(&mut res, 3, id, &dib);
        group.extend([n as u8, n as u8, 0, 0, 1, 0, 32, 0]);
        group.extend((dib.len() as u32).to_le_bytes());
        group.extend(id.to_le_bytes());
    }
    resource(&mut res, 14, 1, &group);
    let path = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&path, res).unwrap();
    println!("cargo:rustc-link-arg-bins={}", path.display());
}
