use super::engine::{self, PARTICLES_PER_GLYPH};
use windows::Win32::Graphics::Direct2D::{Common::*, *};
use windows_numerics::{Matrix3x2, Vector2};

const MIN_GLYPH_ALPHA: u32 = 72;
const MAX_PARTICLES_PER_LINE: usize = 1200;

#[derive(Clone, Copy, Debug)]
pub(super) struct SampleGlyph {
    pub source: D2D_RECT_F,
    pub index: usize,
    pub secondary: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Particle {
    x2: i16,
    y2: i16,
    color: u32,
    alpha: u8,
}

#[derive(Debug)]
pub(super) struct ParticleField {
    particles: Vec<Particle>,
    ranges: Vec<(u32, u16)>,
    em: f32,
}

impl ParticleField {
    pub(super) fn empty(em: f32) -> Self {
        Self {
            particles: Vec::new(),
            ranges: Vec::new(),
            em,
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.particles.len()
    }
}

fn hash64(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^ (value >> 31)
}

fn sample_particle(
    pixels: &[u32],
    width: usize,
    x: usize,
    y: usize,
    center_x: f32,
    center_y: f32,
) -> Particle {
    let pixel = pixels[y * width + x];
    let alpha = (pixel >> 24) as u8;
    let unpremultiply = |channel: u32| {
        let value = (channel * 255 + u32::from(alpha) / 2) / u32::from(alpha).max(1);
        value.min(255)
    };
    Particle {
        x2: ((x as f32 + 0.5 - center_x) * 2.).round() as i16,
        y2: ((y as f32 + 0.5 - center_y) * 2.).round() as i16,
        color: (unpremultiply((pixel >> 16) & 255) << 16)
            | (unpremultiply((pixel >> 8) & 255) << 8)
            | unpremultiply(pixel & 255),
        alpha,
    }
}

pub(super) fn sample(
    pixels: &[u32],
    width: u32,
    height: u32,
    glyphs: &[SampleGlyph],
    em: f32,
) -> ParticleField {
    let width = width as usize;
    let height = height as usize;
    if width == 0 || height == 0 || pixels.len() < width.saturating_mul(height) {
        return ParticleField::empty(em);
    }
    let per_glyph = if glyphs.is_empty() {
        0
    } else {
        (MAX_PARTICLES_PER_LINE / glyphs.len()).clamp(1, PARTICLES_PER_GLYPH)
    };
    let mut particles = Vec::with_capacity(glyphs.len() * per_glyph);
    let mut ranges = Vec::with_capacity(glyphs.len());
    for glyph in glyphs {
        let start = particles.len() as u32;
        let left = glyph.source.left.floor().max(0.) as usize;
        let top = glyph.source.top.floor().max(0.) as usize;
        let right = (glyph.source.right.ceil().max(0.) as usize).min(width);
        let bottom = (glyph.source.bottom.ceil().max(0.) as usize).min(height);
        let center_x = (glyph.source.left + glyph.source.right) * 0.5;
        let center_y = (glyph.source.top + glyph.source.bottom) * 0.5;
        let seed = hash64(
            (glyph.index as u64).rotate_left(17)
                ^ u64::from(glyph.secondary)
                ^ (left as u64).rotate_left(41),
        );
        let mut reservoir = [Particle::default(); PARTICLES_PER_GLYPH];
        let mut seen = 0usize;
        for y in top..bottom {
            for x in left..right {
                let pixel = pixels[y * width + x];
                if pixel >> 24 < MIN_GLYPH_ALPHA {
                    continue;
                }
                if seen < per_glyph {
                    reservoir[seen] = sample_particle(pixels, width, x, y, center_x, center_y);
                } else {
                    let slot = (hash64(seed ^ seen as u64) % (seen as u64 + 1)) as usize;
                    if slot < per_glyph {
                        reservoir[slot] = sample_particle(pixels, width, x, y, center_x, center_y);
                    }
                }
                seen += 1;
            }
        }
        if seen == 0 {
            ranges.push((start, 0));
            continue;
        }
        let unique = seen.min(per_glyph);
        for index in 0..per_glyph {
            let mut particle = reservoir[index % unique];
            if index >= unique {
                let jitter = hash64(seed ^ (index as u64).wrapping_mul(0x9E37_79B9));
                let dx = ((jitter & 3) as i16 - 1) * 2;
                let dy = (((jitter >> 2) & 3) as i16 - 1) * 2;
                particle.x2 = particle.x2.saturating_add(dx);
                particle.y2 = particle.y2.saturating_add(dy);
            }
            particles.push(particle);
        }
        ranges.push((start, per_glyph as u16));
    }
    ParticleField {
        particles,
        ranges,
        em,
    }
}

fn transformed_point(matrix: &Matrix3x2, local_x: f32, local_y: f32) -> (f32, f32) {
    (
        matrix.M31 + matrix.M11 * local_x + matrix.M21 * local_y,
        matrix.M32 + matrix.M12 * local_x + matrix.M22 * local_y,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    field: &ParticleField,
    target: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    slot: usize,
    matrix: &Matrix3x2,
    seed: u64,
    glyph_index: usize,
    secondary: bool,
    entering: bool,
    progress: f32,
    envelope: f32,
) {
    let Some(&(start, count)) = field.ranges.get(slot) else {
        return;
    };
    let scale = matrix.M11.hypot(matrix.M12);
    unsafe {
        target.SetTransform(&Matrix3x2::identity());
    }
    for index in 0..usize::from(count) {
        let (dx_em, dy_em, motion_alpha, radius_em) =
            engine::particle_motion(seed, glyph_index, index, entering, progress, secondary);
        let particle = field.particles[start as usize + index];
        let alpha = envelope * motion_alpha * f32::from(particle.alpha) / 255.;
        if alpha <= 0.004 {
            continue;
        }
        let (x, y) = transformed_point(
            matrix,
            f32::from(particle.x2) * 0.5 + dx_em * field.em,
            f32::from(particle.y2) * 0.5 + dy_em * field.em,
        );
        let radius = (radius_em * field.em * scale).max(0.45);
        let color = D2D1_COLOR_F {
            r: f32::from((particle.color >> 16) as u8) / 255.,
            g: f32::from((particle.color >> 8) as u8) / 255.,
            b: f32::from(particle.color as u8) / 255.,
            a: alpha.clamp(0., 1.),
        };
        unsafe {
            brush.SetColor(&color);
            target.FillEllipse(
                &D2D1_ELLIPSE {
                    point: Vector2 { X: x, Y: y },
                    radiusX: radius,
                    radiusY: radius,
                },
                brush,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn append(
    field: &ParticleField,
    rectangles: &mut Vec<D2D_RECT_F>,
    colors: &mut Vec<D2D1_COLOR_F>,
    slot: usize,
    matrix: &Matrix3x2,
    seed: u64,
    glyph_index: usize,
    secondary: bool,
    entering: bool,
    progress: f32,
    envelope: f32,
) {
    let Some(&(start, count)) = field.ranges.get(slot) else {
        return;
    };
    let scale = matrix.M11.hypot(matrix.M12);
    for index in 0..usize::from(count) {
        let (dx_em, dy_em, motion_alpha, radius_em) =
            engine::particle_motion(seed, glyph_index, index, entering, progress, secondary);
        let particle = field.particles[start as usize + index];
        let alpha = envelope * motion_alpha * f32::from(particle.alpha) / 255.;
        if alpha <= 0.004 {
            continue;
        }
        let (x, y) = transformed_point(
            matrix,
            f32::from(particle.x2) * 0.5 + dx_em * field.em,
            f32::from(particle.y2) * 0.5 + dy_em * field.em,
        );
        let radius = (radius_em * field.em * scale).max(0.45);
        rectangles.push(D2D_RECT_F {
            left: x - radius,
            top: y - radius,
            right: x + radius,
            bottom: y + radius,
        });
        colors.push(D2D1_COLOR_F {
            r: f32::from((particle.color >> 16) as u8) / 255.,
            g: f32::from((particle.color >> 8) as u8) / 255.,
            b: f32::from(particle.color as u8) / 255.,
            a: alpha.clamp(0., 1.),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samples_glyph_pixels_into_a_bounded_compact_particle_field() {
        let width = 20usize;
        let mut pixels = vec![0u32; width * 20];
        for y in 3..15 {
            for x in 2..18 {
                pixels[y * width + x] = 0xFF_FF8040;
            }
        }
        let glyph = SampleGlyph {
            source: D2D_RECT_F {
                left: 0.,
                top: 0.,
                right: 20.,
                bottom: 18.,
            },
            index: 0,
            secondary: false,
        };
        let first = sample(&pixels, width as u32, 20, &[glyph], 40.);
        let second = sample(&pixels, width as u32, 20, &[glyph], 40.);
        assert_eq!(first.ranges.len(), 1);
        assert_eq!(first.len(), PARTICLES_PER_GLYPH);
        assert_eq!(first.particles, second.particles);
        for particle in &first.particles {
            assert!(particle.x2 >= -20 && particle.x2 <= 20);
            assert!(particle.y2 >= -20 && particle.y2 <= 20);
            assert_eq!(particle.color, 0xFF8040);
            assert_eq!(particle.alpha, 255);
        }
    }

    #[test]
    fn thin_glyphs_still_get_the_full_particle_budget() {
        let mut pixels = vec![0u32; 16];
        pixels[2 * 4 + 1] = 0x80_402010;
        let glyph = SampleGlyph {
            source: D2D_RECT_F {
                left: 0.,
                top: 0.,
                right: 4.,
                bottom: 4.,
            },
            index: 3,
            secondary: true,
        };
        let field = sample(&pixels, 4, 4, &[glyph], 28.);
        assert_eq!(field.len(), PARTICLES_PER_GLYPH);
        let origin = field.particles[0];
        assert!(field.particles.iter().all(|particle| {
            particle.x2.abs_diff(origin.x2) <= 4 && particle.y2.abs_diff(origin.y2) <= 4
        }));
        let blank = sample(&[0; 16], 4, 4, &[glyph], 28.);
        assert_eq!(blank.len(), 0);
        assert_eq!(blank.ranges, vec![(0, 0)]);
    }

    #[test]
    fn long_lines_share_a_hard_particle_budget() {
        let mut pixels = vec![0u32; 16];
        pixels[2 * 4 + 1] = 0xFF_808080;
        let glyph = SampleGlyph {
            source: D2D_RECT_F {
                left: 0.,
                top: 0.,
                right: 4.,
                bottom: 4.,
            },
            index: 0,
            secondary: false,
        };
        for glyph_count in [60usize, 100, 200, 1220] {
            let glyphs: Vec<_> = (0..glyph_count)
                .map(|index| SampleGlyph { index, ..glyph })
                .collect();
            let field = sample(&pixels, 4, 4, &glyphs, 32.);
            let expected = (MAX_PARTICLES_PER_LINE / glyph_count).clamp(1, PARTICLES_PER_GLYPH);
            assert_eq!(field.len(), glyph_count * expected);
            assert!(
                field
                    .ranges
                    .iter()
                    .all(|&(_, count)| count as usize == expected),
                "glyph_count={glyph_count}"
            );
            if glyph_count <= MAX_PARTICLES_PER_LINE {
                assert!(field.len() <= MAX_PARTICLES_PER_LINE);
            }
        }
    }

    #[test]
    fn particle_transform_uses_letter_matrix_and_scale() {
        let angle = 0.5f32;
        let scale = 1.5f32;
        let (sine, cosine) = angle.sin_cos();
        let matrix = Matrix3x2 {
            M11: scale * cosine,
            M12: scale * sine,
            M21: -scale * sine,
            M22: scale * cosine,
            M31: 100.,
            M32: 50.,
        };
        let (x, y) = transformed_point(&matrix, 4., -2.);
        assert!((x - (100. + 4. * matrix.M11 - 2. * matrix.M21)).abs() < 1e-4);
        assert!((y - (50. + 4. * matrix.M12 - 2. * matrix.M22)).abs() < 1e-4);
    }

    #[test]
    fn gpu_sprites_match_sampled_particles_and_keep_finite_bounds() {
        let mut pixels = vec![0u32; 16 * 16];
        for y in 2..14 {
            for x in 2..14 {
                pixels[y * 16 + x] = 0xFF_00C0FF;
            }
        }
        let glyph = SampleGlyph {
            source: D2D_RECT_F {
                left: 0.,
                top: 0.,
                right: 16.,
                bottom: 16.,
            },
            index: 0,
            secondary: false,
        };
        let field = sample(&pixels, 16, 16, &[glyph], 32.);
        let matrix = Matrix3x2 {
            M11: 1.,
            M12: 0.,
            M21: 0.,
            M22: 1.,
            M31: 120.,
            M32: 80.,
        };
        let mut rectangles = Vec::new();
        let mut colors = Vec::new();
        append(
            &field,
            &mut rectangles,
            &mut colors,
            0,
            &matrix,
            7,
            0,
            false,
            false,
            0.45,
            0.8,
        );
        assert!(!rectangles.is_empty());
        assert_eq!(rectangles.len(), colors.len());
        assert!(rectangles.len() <= field.len());
        let reach = field.em * 8.;
        for (rectangle, color) in rectangles.iter().zip(&colors) {
            assert!(rectangle.left.is_finite() && rectangle.right.is_finite());
            assert!(rectangle.top.is_finite() && rectangle.bottom.is_finite());
            assert!(rectangle.right > rectangle.left && rectangle.bottom > rectangle.top);
            assert!(rectangle.left >= 120. - reach && rectangle.right <= 120. + reach);
            assert!(rectangle.top >= 80. - reach && rectangle.bottom <= 80. + reach);
            assert!((0. ..=1.).contains(&color.r));
            assert!((0. ..=1.).contains(&color.g));
            assert!((0. ..=1.).contains(&color.b));
            assert!((0. ..=1.).contains(&color.a));
        }
    }
}
