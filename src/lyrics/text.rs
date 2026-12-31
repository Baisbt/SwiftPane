use super::engine::{self, ActiveLine, GlyphNoise, LyricLine, MotionConfig, SCRAMBLE_CHARSET};
use super::{Preferences, layout};
use std::collections::HashMap;
use windows::{
    Win32::Graphics::{
        Direct2D::{Common::*, *},
        DirectWrite::*,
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
    image: ID2D1Bitmap,
    letters: Vec<Letter>,
    symbols: Vec<Letter>,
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

    pub fn rasterize(mut self, target: &ID2D1RenderTarget, prefs: &Preferences) -> Result<Sheet> {
        let size = self.pack();
        unsafe {
            let canvas = target.CreateCompatibleRenderTarget(
                None,
                Some(&size),
                None,
                D2D1_COMPATIBLE_RENDER_TARGET_OPTIONS_NONE,
            )?;
            let fill = crate::render::gradient(
                &canvas,
                prefs.gradient_colors(),
                Vector2::default(),
                (1., 0.),
            )?;
            let outline = canvas.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 0.025,
                    g: 0.045,
                    b: 0.105,
                    a: 0.76,
                },
                None,
            )?;
            canvas.BeginDraw();
            canvas.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            canvas.Clear(Some(&D2D1_COLOR_F::default()));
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
                    canvas.DrawTextLayout(halo, &ink.layout, &fill, options);
                }
                for (horizontal, vertical) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
                    let border = Vector2 {
                        X: origin.X + horizontal * stroke,
                        Y: origin.Y + vertical * stroke,
                    };
                    canvas.DrawTextLayout(border, &ink.layout, &outline, options);
                }
                fill.SetOpacity(1.);
                canvas.DrawTextLayout(origin, &ink.layout, &fill, options);
            }
            canvas.EndDraw(None, None)?;
            let symbols = self
                .letters
                .split_off(self.letters.len() - SCRAMBLE_CHARSET.len());
            Ok(Sheet {
                image: canvas.GetBitmap()?,
                letters: self.letters,
                symbols,
            })
        }
    }
}

pub(super) struct Transform {
    pub center: Vector2,
    pub tilt: f32,
    pub fit: f32,
    pub motion_scale: f32,
}

impl Sheet {
    pub fn draw(
        &self,
        target: &ID2D1RenderTarget,
        transform: &Transform,
        item: &ActiveLine,
        position: f64,
        config: &MotionConfig,
    ) {
        let (sine, cosine) = transform.tilt.sin_cos();
        for letter in &self.letters {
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
            let half_width = (source.right - source.left) * 0.5;
            let half_height = (source.bottom - source.top) * 0.5;
            let dest = D2D_RECT_F {
                left: -half_width,
                top: -half_height,
                right: half_width,
                bottom: half_height,
            };
            unsafe {
                if state.trail.1 < 0. {
                    for step in [3., 2., 1.] {
                        let mut ghost = matrix;
                        ghost.M31 += state.trail.0 * step * transform.motion_scale;
                        ghost.M32 += state.trail.1 * step * transform.motion_scale;
                        target.SetTransform(&ghost);
                        target.DrawBitmap(
                            &self.image,
                            Some(&dest),
                            state.opacity * (4. - step) * 0.09 * (-state.trail.1 / 6.).min(1.),
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            Some(&source),
                        );
                    }
                }
                target.SetTransform(&matrix);
                target.DrawBitmap(
                    &self.image,
                    Some(&dest),
                    state.opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    Some(&source),
                );
            }
        }
    }
}
