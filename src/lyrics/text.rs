use super::engine::{self, ActiveLine, GlyphNoise, LyricLine, MotionConfig, SCRAMBLE_CHARSET};
use super::layout::Bounds;
use super::overlay::Surface;
use super::particles::{self, ParticleField, SampleGlyph};
use super::{Entrance, Exit, Preferences, layout};
use std::collections::HashMap;
use windows::{
    Win32::{
        Foundation::{E_OUTOFMEMORY, RECT},
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::GdiFlush,
        },
    },
    core::{Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

const TRANSLATION_SCALE: f32 = 0.72;
const MEASURE_CACHE_LIMIT: usize = 256;

pub(super) struct Typesetter {
    factory: IDWriteFactory,
    primary: IDWriteTextFormat,
    translation: IDWriteTextFormat,
    measured: HashMap<(char, bool), Ink>,
    em: f32,
}

struct Letter {
    index: usize,
    total: usize,
    secondary: bool,
    center: Vector2,
    source: D2D_RECT_F,
    noise: GlyphNoise,
}

struct GlyphDraw {
    slot: usize,
    index: usize,
    secondary: bool,
    source: D2D_RECT_F,
    matrix: Matrix3x2,
    opacity: f32,
    glyph_opacity: f32,
    trail: (f32, f32),
    particle_enter: bool,
    particle_exit: bool,
    enter_progress: f32,
    exit_progress: f32,
}

#[derive(Clone)]
struct Ink {
    layout: IDWriteTextLayout,
    width: f32,
    height: f32,
    row_width: f32,
}

pub(super) struct Block {
    ink: Vec<Ink>,
    letters: Vec<Letter>,
    pub width: f32,
    pub height: f32,
    em: f32,
}

pub(super) struct Sheet {
    image: Option<ID2D1Bitmap>,
    gpu_image: Option<ID2D1Bitmap1>,
    letters: Vec<Letter>,
    symbols: Vec<Letter>,
    particles: ParticleField,
    particle_brush: Option<ID2D1SolidColorBrush>,
    draws: Vec<GlyphDraw>,
    sprite_rectangles: Vec<D2D_RECT_F>,
    sprite_colors: Vec<D2D1_COLOR_F>,
    sprite_counts: [u32; 2],
}

impl Typesetter {
    pub fn new(em: f32) -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |size| -> Result<IDWriteTextFormat> {
                let font = factory.CreateTextFormat(
                    w!("Microsoft YaHei UI"),
                    None,
                    DWRITE_FONT_WEIGHT_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("zh-CN"),
                )?;
                font.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                Ok(font)
            };
            Ok(Self {
                primary: format(em)?,
                translation: format(em * TRANSLATION_SCALE)?,
                factory,
                measured: HashMap::with_capacity(64),
                em,
            })
        }
    }

    fn measure(&mut self, letter: char, secondary: bool) -> Result<Ink> {
        let key = (letter, secondary);
        if let Some(ink) = self.measured.get(&key) {
            return Ok(ink.clone());
        }
        let format = if secondary {
            &self.translation
        } else {
            &self.primary
        };
        let mut units = [0; 2];
        let mut metrics = DWRITE_TEXT_METRICS::default();
        let layout = unsafe {
            let layout = self.factory.CreateTextLayout(
                letter.encode_utf16(&mut units),
                format,
                1024.,
                1024.,
            )?;
            layout.GetMetrics(&mut metrics)?;
            layout
        };
        let ink = Ink {
            layout,
            width: metrics.widthIncludingTrailingWhitespace.max(1.),
            height: metrics.height.max(1.),
            row_width: 0.,
        };
        if self.measured.len() >= MEASURE_CACHE_LIMIT {
            self.measured.clear();
        }
        self.measured.insert(key, ink.clone());
        Ok(ink)
    }

    pub fn arrange(&mut self, line: &LyricLine, max_width: f32, motion_seed: u32) -> Result<Block> {
        let mut block = Block {
            ink: Vec::new(),
            letters: Vec::new(),
            width: 0.,
            height: 0.,
            em: self.em,
        };
        for (text, secondary) in [(&line.primary_text, false), (&line.secondary_text, true)] {
            if text.is_empty() || (secondary && text.trim() == line.primary_text.trim()) {
                continue;
            }
            let tracking = self.em * if secondary { 0.04 } else { 0.055 };
            let mut glyphs = Vec::new();
            let mut advances = Vec::new();
            for letter in text.chars().take(512) {
                let ink = self.measure(letter, secondary)?;
                advances.push((letter, ink.width + tracking));
                glyphs.push(Some(ink));
            }
            let total = glyphs.len();
            let split = layout::row_break(&advances, max_width);
            for mut row in [0..split, split..total] {
                while !row.is_empty() && advances[row.start].0.is_whitespace() {
                    row.start += 1;
                }
                while !row.is_empty() && advances[row.end - 1].0.is_whitespace() {
                    row.end -= 1;
                }
                if row.is_empty() {
                    continue;
                }
                let width = advances[row.clone()].iter().map(|pair| pair.1).sum::<f32>() - tracking;
                let height = glyphs[row.clone()]
                    .iter()
                    .flatten()
                    .map(|ink| ink.height)
                    .fold(0., f32::max);
                if block.height > 0. {
                    block.height += self.em
                        * if secondary && row.start == 0 {
                            0.14
                        } else {
                            0.04
                        };
                }
                let mut left = -width * 0.5;
                for index in row {
                    if !advances[index].0.is_whitespace() {
                        let mut ink = glyphs[index].take().unwrap();
                        ink.row_width = width;
                        block.letters.push(Letter {
                            index,
                            total,
                            secondary,
                            center: Vector2 {
                                X: left + ink.width * 0.5,
                                Y: block.height + height * 0.5,
                            },
                            source: D2D_RECT_F::default(),
                            noise: GlyphNoise::new(motion_seed, index, secondary),
                        });
                        block.ink.push(ink);
                    }
                    left += advances[index].1;
                }
                block.width = block.width.max(width);
                block.height += height;
            }
        }
        for letter in &mut block.letters {
            letter.center.Y -= block.height * 0.5;
        }
        for (index, symbol) in SCRAMBLE_CHARSET.into_iter().enumerate() {
            block.ink.push(self.measure(symbol, false)?);
            block.letters.push(Letter {
                index,
                total: SCRAMBLE_CHARSET.len(),
                secondary: false,
                center: Vector2::default(),
                source: D2D_RECT_F::default(),
                noise: GlyphNoise::default(),
            });
        }
        Ok(block)
    }

    pub fn clear_cache(&mut self) {
        self.measured.clear();
    }
}

impl Block {
    fn pack(&mut self) -> D2D_SIZE_U {
        let pad = (self.em * 0.14).ceil().max(4.);
        let mut left = 0.;
        let mut top = 0.;
        let mut row_height = 0.;
        let mut max_right = 0.0f32;
        for (letter, ink) in self.letters.iter_mut().zip(&self.ink) {
            let width = ink.width.ceil() + pad * 2.;
            let height = ink.height.ceil() + pad * 2.;
            if left + width > 2048. {
                top += row_height;
                left = 0.;
                row_height = 0.;
            }
            letter.source = D2D_RECT_F {
                left,
                top,
                right: left + width,
                bottom: top + height,
            };
            left += width;
            max_right = max_right.max(left);
            row_height = row_height.max(height);
        }
        D2D_SIZE_U {
            width: max_right as u32,
            height: (top + row_height) as u32,
        }
    }

    pub fn glyph_count(&self) -> usize {
        self.letters.len().saturating_sub(SCRAMBLE_CHARSET.len())
    }

    pub fn rasterize_glyphs(mut self, target: &ID2D1DCRenderTarget, prefs: &Preferences) -> Result<(Sheet, Surface)> {
        let size = self.pack();
        let actual = self.glyph_count();
        let surface = Surface::new(Bounds {
            left: 0,
            top: 0,
            width: size.width as i32,
            height: size.height as i32,
        }).ok_or_else(|| windows::core::Error::from(E_OUTOFMEMORY))?;
        unsafe {
            let rect = RECT { right: size.width as i32, bottom: size.height as i32, ..Default::default() };
            target.BindDC(surface.dc, &rect)?;
            self.draw_atlas(target, prefs)?;
            let _ = GdiFlush();
        }
        Ok((Sheet {
            image: None,
            gpu_image: None,
            symbols: self.letters.split_off(actual),
            letters: self.letters,
            particles: ParticleField::empty(self.em),
            particle_brush: None,
            draws: Vec::new(),
            sprite_rectangles: Vec::new(),
            sprite_colors: Vec::new(),
            sprite_counts: [0; 2],
        }, surface))
    }

    pub fn rasterize(
        mut self,
        target: &ID2D1DCRenderTarget,
        gpu: Option<&ID2D1DeviceContext3>,
        prefs: &Preferences,
        sample_particles: bool,
    ) -> Result<Sheet> {
        let size = self.pack();
        if size.width == 0 || size.height == 0 {
            return Err(windows::core::Error::from(E_OUTOFMEMORY));
        }
        let actual = self.letters.len().saturating_sub(SCRAMBLE_CHARSET.len());
        if gpu.is_none() && !sample_particles {
            let canvas = unsafe {
                target.CreateCompatibleRenderTarget(
                    None,
                    Some(&size),
                    None,
                    D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
                )?
            };
            self.draw_atlas(&canvas, prefs)?;
            return Ok(Sheet {
                image: Some(unsafe { canvas.GetBitmap()? }),
                gpu_image: None,
                symbols: self.letters.split_off(actual),
                letters: self.letters,
                particles: ParticleField::empty(self.em),
                particle_brush: None,
                draws: Vec::new(),
                sprite_rectangles: Vec::new(),
                sprite_colors: Vec::new(),
                sprite_counts: [0; 2],
            });
        }
        let surface = Surface::new(Bounds {
            left: 0,
            top: 0,
            width: size.width as i32,
            height: size.height as i32,
        })
        .ok_or_else(|| windows::core::Error::from(E_OUTOFMEMORY))?;
        unsafe {
            let rect = RECT {
                right: size.width as i32,
                bottom: size.height as i32,
                ..Default::default()
            };
            target.BindDC(surface.dc, &rect)?;
            self.draw_atlas(target, prefs)?;
            let _ = GdiFlush();
            let pixels = surface.pixels();
            let bitmap_properties = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.,
                dpiY: 96.,
            };
            let image = if gpu.is_none() {
                Some(target.CreateBitmap(
                    size,
                    Some(pixels.as_ptr().cast()),
                    size.width * 4,
                    &bitmap_properties,
                )?)
            } else {
                None
            };
            let gpu_image = gpu
                .map(|context| {
                    context.CreateBitmap(
                        size,
                        Some(pixels.as_ptr().cast()),
                        size.width * 4,
                        &D2D1_BITMAP_PROPERTIES1 {
                            pixelFormat: bitmap_properties.pixelFormat,
                            dpiX: bitmap_properties.dpiX,
                            dpiY: bitmap_properties.dpiY,
                            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                            ..Default::default()
                        },
                    )
                })
                .transpose()?;
            let (particles, particle_brush) = if sample_particles {
                let glyphs: Vec<_> = self.letters[..actual]
                    .iter()
                    .map(|letter| SampleGlyph {
                        source: letter.source,
                        index: letter.index,
                        secondary: letter.secondary,
                    })
                    .collect();
                let particles =
                    particles::sample(pixels, size.width, size.height, &glyphs, self.em);
                let brush = if gpu.is_none() {
                    target
                        .CreateSolidColorBrush(
                            &D2D1_COLOR_F {
                                r: 1.,
                                g: 1.,
                                b: 1.,
                                a: 1.,
                            },
                            None,
                        )
                        .ok()
                } else {
                    None
                };
                (particles, brush)
            } else {
                (ParticleField::empty(self.em), None)
            };
            let symbols = self.letters.split_off(actual);
            Ok(Sheet {
                image,
                gpu_image,
                letters: self.letters,
                symbols,
                particles,
                particle_brush,
                draws: Vec::new(),
                sprite_rectangles: Vec::new(),
                sprite_colors: Vec::new(),
                sprite_counts: [0; 2],
            })
        }
    }
    fn draw_atlas(&self, target: &ID2D1RenderTarget, prefs: &Preferences) -> Result<()> {
        unsafe {
            let fill = crate::render::gradient(
                target,
                prefs.gradient_colors(),
                Vector2::default(),
                (1., 0.),
            )?;
            let outline = target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.025,
                    g: 0.045,
                    b: 0.105,
                    a: 0.76,
                },
                None,
            )?;
            target.BeginDraw();
            target.SetTransform(&Matrix3x2::identity());
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.Clear(Some(&D2D1_COLOR_F::default()));
            for (letter, ink) in self.letters.iter().zip(&self.ink) {
                let source = letter.source;
                let center = Vector2 {
                    X: (source.left + source.right) * 0.5,
                    Y: (source.top + source.bottom) * 0.5,
                };
                let origin = Vector2 {
                    X: center.X - ink.width * 0.5,
                    Y: center.Y - ink.height * 0.5,
                };
                let width = ink.row_width.max(ink.width);
                let height = ink.height * 0.65;
                let start = Vector2 {
                    X: center.X - letter.center.X - width * 0.5,
                    Y: center.Y - height * 0.5,
                };
                let (dx, dy) = prefs.direction.vector(width, height);
                fill.SetStartPoint(start);
                fill.SetEndPoint(Vector2 {
                    X: start.X + dx,
                    Y: start.Y + dy,
                });
                let stroke = (ink.height * 0.03).clamp(1., 5.);
                let options = D2D1_DRAW_TEXT_OPTIONS_NO_SNAP;
                fill.SetOpacity(if letter.secondary { 0.18 } else { 0.24 });
                for (horizontal, vertical) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                    let halo = Vector2 {
                        X: origin.X + horizontal * stroke * 1.75,
                        Y: origin.Y + vertical * stroke * 1.75,
                    };
                    target.DrawTextLayout(halo, &ink.layout, &fill, options);
                }
                for (horizontal, vertical) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                    let border = Vector2 {
                        X: origin.X + horizontal * stroke,
                        Y: origin.Y + vertical * stroke,
                    };
                    target.DrawTextLayout(border, &ink.layout, &outline, options);
                }
                fill.SetOpacity(1.);
                target.DrawTextLayout(origin, &ink.layout, &fill, options);
            }
            target.EndDraw(None, None)?;
        }
        Ok(())
    }
}

pub(super) struct Transform {
    pub center: Vector2,
    pub tilt: f32,
    pub fit: f32,
    pub motion_scale: f32,
}

impl Sheet {
    fn prepare_draws(
        &mut self,
        transform: &Transform,
        item: &ActiveLine,
        position: f64,
        config: &MotionConfig,
    ) {
        self.draws.clear();
        let (sine, cosine) = transform.tilt.sin_cos();
        for (slot, letter) in self.letters.iter().enumerate() {
            let state = engine::glyph_state_with_noise(
                position,
                item,
                config,
                letter.index,
                letter.total,
                letter.secondary,
                &letter.noise,
            );
            if state.opacity <= 0.004 {
                continue;
            }
            let glyph_opacity = state.glyph_opacity.clamp(0., 1.);
            let particle_enter = config.entrance == Entrance::Particles
                && state.enter_progress > 0.
                && state.enter_progress < 1.;
            let particle_exit = config.exit == Exit::Particles
                && state.exit_progress > 0.
                && state.exit_progress < 1.;
            if !particle_enter && !particle_exit && glyph_opacity <= 0.004 {
                continue;
            }
            let mut scale = state.scale * transform.fit;
            let source = if state.is_scrambled {
                if letter.secondary {
                    scale *= TRANSLATION_SCALE;
                }
                let index = SCRAMBLE_CHARSET
                    .iter()
                    .position(|&symbol| symbol == state.scramble_char)
                    .unwrap_or(0);
                self.symbols[index].source
            } else {
                letter.source
            };
            let (sin_rot, cos_rot) = (transform.tilt + state.rotation_deg.to_radians()).sin_cos();
            let center = letter.center;
            let matrix = Matrix3x2 {
                M11: scale * cos_rot,
                M12: scale * sin_rot,
                M21: -scale * sin_rot,
                M22: scale * cos_rot,
                M31: transform.center.X
                    + (cosine * center.X - sine * center.Y) * transform.fit
                    + state.offset_x * transform.motion_scale,
                M32: transform.center.Y
                    + (sine * center.X + cosine * center.Y) * transform.fit
                    + state.offset_y * transform.motion_scale,
            };
            self.draws.push(GlyphDraw {
                slot,
                index: letter.index,
                secondary: letter.secondary,
                source,
                matrix,
                opacity: state.opacity,
                glyph_opacity,
                trail: state.trail,
                particle_enter,
                particle_exit,
                enter_progress: state.enter_progress,
                exit_progress: state.exit_progress,
            });
        }
    }

    pub fn draw(
        &mut self,
        target: &ID2D1RenderTarget,
        transform: &Transform,
        item: &ActiveLine,
        position: f64,
        config: &MotionConfig,
    ) {
        self.prepare_draws(transform, item, position, config);
        let seed = u64::from(item.line.deterministic_seed);
        for draw in &self.draws {
            if draw.particle_enter
                && let Some(brush) = &self.particle_brush
            {
                particles::draw(
                    &self.particles,
                    target,
                    brush,
                    draw.slot,
                    &draw.matrix,
                    seed,
                    draw.index,
                    draw.secondary,
                    true,
                    draw.enter_progress,
                    draw.opacity,
                );
            }
            if let Some(image) = &self.image {
                Self::draw_bitmap(target, image, transform, draw, Vector2::default());
            }
            if draw.particle_exit
                && let Some(brush) = &self.particle_brush
            {
                particles::draw(
                    &self.particles,
                    target,
                    brush,
                    draw.slot,
                    &draw.matrix,
                    seed,
                    draw.index,
                    draw.secondary,
                    false,
                    draw.exit_progress,
                    draw.opacity,
                );
            }
        }
    }

    pub fn prepare_gpu_glyphs(
        &mut self,
        transform: &Transform,
        item: &ActiveLine,
        position: f64,
        config: &MotionConfig,
    ) -> impl Iterator<Item = (usize, D2D_RECT_F, Matrix3x2, f32)> {
        self.prepare_draws(transform, item, position, config);
        self.draws.iter().map(|draw| (draw.slot, draw.source, draw.matrix, draw.glyph_opacity))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_gpu(
        &mut self,
        sprite_batches: &[ID2D1SpriteBatch; 2],
        transform: &Transform,
        item: &ActiveLine,
        position: f64,
        config: &MotionConfig,
    ) {
        self.prepare_draws(transform, item, position, config);
        let seed = u64::from(item.line.deterministic_seed);
        for (pass, entering) in [true, false].into_iter().enumerate() {
            self.sprite_rectangles.clear();
            self.sprite_colors.clear();
            for draw in &self.draws {
                if (entering && !draw.particle_enter) || (!entering && !draw.particle_exit) {
                    continue;
                }
                particles::append(
                    &self.particles,
                    &mut self.sprite_rectangles,
                    &mut self.sprite_colors,
                    draw.slot,
                    &draw.matrix,
                    seed,
                    draw.index,
                    draw.secondary,
                    entering,
                    if entering {
                        draw.enter_progress
                    } else {
                        draw.exit_progress
                    },
                    draw.opacity,
                );
            }
            let count = self.sprite_rectangles.len();
            self.sprite_counts[pass] = count as u32;
            if count == 0 {
                continue;
            }
            let sprite_batch = &sprite_batches[pass];
            unsafe {
                sprite_batch.Clear();
                match sprite_batch.AddSprites(
                    count as u32,
                    self.sprite_rectangles.as_ptr(),
                    None,
                    Some(self.sprite_colors.as_ptr()),
                    None,
                    std::mem::size_of::<D2D_RECT_F>() as u32,
                    0,
                    std::mem::size_of::<D2D1_COLOR_F>() as u32,
                    0,
                ) {
                    Ok(()) => {}
                    Err(_error) => {
                        #[cfg(test)]
                        eprintln!("AddSprites failed: {_error:?}");
                        self.sprite_counts[pass] = 0;
                    }
                }
            }
        }
    }

    pub fn draw_gpu(
        &self,
        target: &ID2D1DeviceContext3,
        sprite_batches: &[ID2D1SpriteBatch; 2],
        sprite: &ID2D1Bitmap,
        transform: &Transform,
    ) {
        Self::draw_sprite_batch(target, &sprite_batches[0], self.sprite_counts[0], sprite);
        self.draw_gpu_glyphs(target, transform, Vector2::default());
        Self::draw_sprite_batch(target, &sprite_batches[1], self.sprite_counts[1], sprite);
    }

    pub fn draw_gpu_glyphs(
        &self,
        target: &ID2D1DeviceContext,
        transform: &Transform,
        offset: Vector2,
    ) {
        let Some(image) = &self.gpu_image else {
            return;
        };
        let render: &ID2D1RenderTarget = target;
        for draw in &self.draws {
            Self::draw_bitmap(render, image, transform, draw, offset);
        }
    }

    fn draw_sprite_batch(
        target: &ID2D1DeviceContext3,
        sprite_batch: &ID2D1SpriteBatch,
        count: u32,
        sprite: &ID2D1Bitmap,
    ) {
        if count == 0 {
            return;
        }
        unsafe {
            target.SetTransform(&Matrix3x2::identity());
            target.DrawSpriteBatch(
                sprite_batch,
                0,
                count,
                sprite,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                D2D1_SPRITE_OPTIONS_NONE,
            );
        }
    }

    fn draw_bitmap(
        target: &ID2D1RenderTarget,
        image: &ID2D1Bitmap,
        transform: &Transform,
        draw: &GlyphDraw,
        offset: Vector2,
    ) {
        if draw.glyph_opacity <= 0.004 {
            return;
        }
        let half_width = (draw.source.right - draw.source.left) * 0.5;
        let half_height = (draw.source.bottom - draw.source.top) * 0.5;
        let dest = D2D_RECT_F {
            left: -half_width,
            top: -half_height,
            right: half_width,
            bottom: half_height,
        };
        unsafe {
            let mut matrix = draw.matrix;
            matrix.M31 += offset.X;
            matrix.M32 += offset.Y;
            if draw.trail.1 < 0. {
                for step in [3., 2., 1.] {
                    let mut ghost = matrix;
                    ghost.M31 += draw.trail.0 * step * transform.motion_scale;
                    ghost.M32 += draw.trail.1 * step * transform.motion_scale;
                    target.SetTransform(&ghost);
                    target.DrawBitmap(
                        image,
                        Some(&dest),
                        draw.glyph_opacity * (4. - step) * 0.09 * (-draw.trail.1 / 6.).min(1.),
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        Some(&draw.source),
                    );
                }
            }
            target.SetTransform(&matrix);
            target.DrawBitmap(
                image,
                Some(&dest),
                draw.glyph_opacity,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                Some(&draw.source),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    #[ignore = "Renders bilingual particle frames into hidden DIB surfaces"]
    fn bilingual_particle_frames_render_and_settle() {
        let doc = engine::parse_lrc(
            "[00:00.00]We kept the moon in a paper cup\n[00:00.00]我们把月光装进纸杯\n\
             [00:03.00]夜風が街の灯を揺らす\n[00:03.00]晚风轻轻摇动万家灯火",
        );
        let prefs = Preferences::default();
        let config = MotionConfig {
            entrance: Entrance::Particles,
            exit: Exit::Particles,
            ..Default::default()
        };
        let mut text = Typesetter::new(f32::from(prefs.size)).unwrap();
        let target = unsafe {
            let factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).unwrap();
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
                .unwrap()
        };
        let line = &doc.lines[0];
        let block = text.arrange(line, 1200., line.deterministic_seed).unwrap();
        let started = Instant::now();
        let mut sheet = block.rasterize(&target, None, &prefs, true).unwrap();
        let raster_ms = started.elapsed().as_secs_f32() * 1000.;
        assert!(sheet.particle_brush.is_some());
        assert!(sheet.letters.iter().any(|letter| letter.secondary));
        assert!(sheet.particles.len() > 0);
        assert!(sheet.particles.len() <= 1200);
        let plain = text
            .arrange(line, 1200., line.deterministic_seed)
            .unwrap()
            .rasterize(&target, None, &prefs, false)
            .unwrap();
        assert_eq!(plain.particles.len(), 0);
        assert!(plain.particle_brush.is_none());

        let (width, height) = (1440i32, 520i32);
        let surface = Surface::new(Bounds {
            left: 0,
            top: 0,
            width,
            height,
        })
        .unwrap();
        let rect = RECT {
            right: width,
            bottom: height,
            ..Default::default()
        };
        let transform = Transform {
            center: Vector2 {
                X: width as f32 * 0.5,
                Y: height as f32 * 0.5,
            },
            tilt: 0.,
            fit: 1.,
            motion_scale: 1.,
        };
        let active = engine::evaluate(&doc, 150., &config);
        let item = *active
            .iter()
            .find(|item| item.line.line_index == line.line_index)
            .unwrap();
        let mut render = |position: f64| -> Vec<u32> {
            unsafe {
                target.BindDC(surface.dc, &rect).unwrap();
                target.BeginDraw();
                target.SetTransform(&Matrix3x2::identity());
                target.Clear(Some(&D2D1_COLOR_F::default()));
                sheet.draw(&target, &transform, &item, position, &config);
                target.EndDraw(None, None).unwrap();
                let _ = GdiFlush();
            }
            surface.pixels().to_vec()
        };
        let lit = |pixels: &[u32]| pixels.iter().filter(|pixel| (**pixel >> 24) > 0).count();
        let entering = render(item.line.start_ms + 130.);
        let settled = render((item.hold_end_ms - 300.).max(item.line.start_ms + 1800.));
        let exiting = render(item.hold_end_ms + 300.);
        let faded = render(item.visible_end_ms + 1.);
        let frame_started = Instant::now();
        assert_eq!(
            settled,
            render((item.hold_end_ms - 300.).max(item.line.start_ms + 1800.))
        );
        let hold_ms = frame_started.elapsed().as_secs_f32() * 1000.;
        let mut benchmark = |position: f64, frames: usize| -> f32 {
            let started = Instant::now();
            for _ in 0..frames {
                unsafe {
                    target.BindDC(surface.dc, &rect).unwrap();
                    target.BeginDraw();
                    target.SetTransform(&Matrix3x2::identity());
                    target.Clear(Some(&D2D1_COLOR_F::default()));
                    sheet.draw(&target, &transform, &item, position, &config);
                    target.EndDraw(None, None).unwrap();
                }
            }
            started.elapsed().as_secs_f32() * 1000. / frames as f32
        };
        let entry_ms = benchmark(item.line.start_ms + 380., 60);
        let exit_ms = benchmark(item.hold_end_ms + 300., 60);
        assert!(lit(&entering) > 0, "entry particles were not visible");
        assert!(
            lit(&settled) > 0,
            "settled bilingual glyphs were not visible"
        );
        assert!(lit(&exiting) > 0, "exit particles were not visible");
        assert_eq!(lit(&faded), 0, "finished line left pixels behind");
        assert_ne!(entering, settled);
        assert_ne!(exiting, settled);
        eprintln!(
            "particle sheet: {} glyphs, {} particles, raster {raster_ms:.1} ms, 2 hold frames {hold_ms:.1} ms, entry {entry_ms:.2} ms/frame, exit {exit_ms:.2} ms/frame",
            sheet.letters.len(),
            sheet.particles.len()
        );
    }
}
