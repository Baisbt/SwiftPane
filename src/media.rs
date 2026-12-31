//! Global System Media Transport Controls. Call from the WinRT worker, since
//! even a metadata lookup can wait for another application.
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as SessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub source: String,
    pub art: Option<Art>,
    pub title: String,
    pub artist: String,
    pub playing: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Previous,
    Toggle,
    Next,
}

use std::sync::atomic::{AtomicBool, Ordering};
use windows::{
    Foundation::TypedEventHandler,
    Media::Control::{
        CurrentSessionChangedEventArgs, GlobalSystemMediaTransportControlsSession as Session,
        MediaPropertiesChangedEventArgs,
    },
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
};

pub const CHANGED: u32 = WM_APP + 42;

#[derive(Clone)]
struct Signal {
    hwnd: usize,
    dirty: Arc<AtomicBool>,
}
impl Signal {
    fn notify(&self) {
        if !self.dirty.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as _)), CHANGED, WPARAM(0), LPARAM(0));
            }
        }
    }
}

struct Subscription(Session, i64);
impl Drop for Subscription {
    fn drop(&mut self) {
        let _ = self.0.RemoveMediaPropertiesChanged(self.1);
    }
}

pub struct Media {
    signal: Option<Signal>,
    manager_token: Option<i64>,
    watched: RefCell<Option<Subscription>>,
    cache: RefCell<Option<Cached>>,
    manager: SessionManager,
}

impl Drop for Media {
    fn drop(&mut self) {
        if let Some(token) = self.manager_token.take() {
            let _ = self.manager.RemoveCurrentSessionChanged(token);
        }
    }
}

impl Media {
    pub fn watching(hwnd: usize) -> Option<Self> {
        let mut media = Self::new()?;
        let signal = Signal {
            hwnd,
            dirty: Arc::default(),
        };
        media.signal = Some(signal.clone());
        media.manager_token = media
            .manager
            .CurrentSessionChanged(&TypedEventHandler::<
                SessionManager,
                CurrentSessionChangedEventArgs,
            >::new(move |_, _| {
                signal.notify();
                Ok(())
            }))
            .ok();
        Some(media)
    }

    pub fn new() -> Option<Self> {
        let manager = SessionManager::RequestAsync().ok()?.join().ok()?;
        Some(Self {
            manager,
            signal: None,
            manager_token: None,
            watched: RefCell::default(),
            cache: RefCell::default(),
        })
    }

    pub fn read(&self) -> Option<Track> {
        let dirty = self
            .signal
            .as_ref()
            .is_some_and(|s| s.dirty.swap(false, Ordering::AcqRel));
        let session = self.manager.GetCurrentSession().ok();
        let mut watched = self.watched.borrow_mut();
        if watched.as_ref().map(|s| &s.0) != session.as_ref() || session.is_none() {
            *watched = None;
            if let (Some(session), Some(signal)) = (&session, self.signal.clone()) {
                let handler = TypedEventHandler::<Session, MediaPropertiesChangedEventArgs>::new(
                    move |_, _| {
                        signal.notify();
                        Ok(())
                    },
                );
                if let Ok(token) = session.MediaPropertiesChanged(&handler) {
                    *watched = Some(Subscription(session.clone(), token));
                }
            }
        }
        let session = session?;
        if dirty {
            self.invalidate();
        }
        // Some players support playback controls before publishing metadata.
        let properties = session
            .TryGetMediaPropertiesAsync()
            .and_then(|op| op.join())
            .ok();
        let title = properties
            .as_ref()
            .and_then(|p| p.Title().ok())
            .map(|s| s.to_string_lossy())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "未知曲目".into());
        let artist = properties
            .as_ref()
            .and_then(|p| {
                p.Artist()
                    .ok()
                    .filter(|s| !s.is_empty())
                    .or_else(|| p.AlbumArtist().ok())
            })
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        let source = session.SourceAppUserModelId().unwrap_or_default();
        let art = self.artwork(source.clone(), properties.as_ref(), &title, &artist);
        // Read status last: a player may change it while metadata is in flight.
        let status = session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?;
        if status == PlaybackStatus::Closed {
            return None;
        }
        Some(Track {
            source: source.to_string_lossy(),
            art,
            title,
            artist,
            playing: status == PlaybackStatus::Playing,
        })
    }

    fn invalidate(&self) {
        if let Some(c) = self.cache.borrow_mut().as_mut() {
            c.recheck = true;
        }
    }

    pub fn control(&self, action: Action) -> bool {
        if matches!(action, Action::Previous | Action::Next) {
            self.invalidate();
        }
        // The active player may have changed since the panel was last shown.
        let Ok(session) = self.manager.GetCurrentSession() else {
            return false;
        };
        let operation = match action {
            Action::Previous => session.TrySkipPreviousAsync(),
            Action::Toggle => session.TryTogglePlayPauseAsync(),
            Action::Next => session.TrySkipNextAsync(),
        };
        operation.and_then(|op| op.join()).unwrap_or(false)
    }
}
use std::{cell::RefCell, sync::Arc, time::Instant};
use windows::{
    ApplicationModel::AppInfo,
    Foundation::Size,
    Graphics::Imaging::*,
    Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
    Storage::Streams::IRandomAccessStreamReference,
    core::{HSTRING, Interface},
};

pub const SIDE: u32 = 156;
pub type Art = Arc<Vec<u8>>;

// A new title can arrive with the previous thumbnail. Verify even a successful
// decode during the first seconds, then return to the normal cache lifetime.
fn refresh_due(cover: bool, age_ms: u128, elapsed_ms: u128) -> bool {
    let ttl = match (cover, age_ms) {
        (false, 0..=3000) => 120,
        (true, 0..=3000) => 350,
        (false, _) => 1500,
        (true, _) => 30000,
    };
    elapsed_ms >= ttl
}

#[test]
fn delayed_artwork_retries_then_settles() {
    assert!(refresh_due(false, 160, 160));
    assert!(refresh_due(true, 500, 500));
    assert!(!refresh_due(true, 5000, 1500));
    assert!(refresh_due(true, 35000, 30000));
}

struct Cached {
    key: [String; 4],
    loaded: Instant,
    recheck: bool,
    since: Instant,
    cover: bool,
    art: Option<Art>,
}

fn decode(reference: IRandomAccessStreamReference) -> Option<Vec<u8>> {
    let stream = reference.OpenReadAsync().ok()?.join().ok()?;
    if stream.Size().ok()? > 16 * 1024 * 1024 {
        return None;
    }
    let decoder = BitmapDecoder::CreateAsync(&stream).ok()?.join().ok()?;
    let (w, h) = (decoder.PixelWidth().ok()?, decoder.PixelHeight().ok()?);
    let short = w.min(h);
    if short == 0 || w.checked_mul(h)? > 32_000_000 || w.max(h) > short * 12 {
        return None;
    }
    let scaled = |n| (n as u64 * SIDE as u64 / short as u64) as u32;
    let transform = BitmapTransform::new().ok()?;
    transform.SetScaledWidth(scaled(w)).ok()?;
    transform.SetScaledHeight(scaled(h)).ok()?;
    transform
        .SetBounds(BitmapBounds {
            X: (scaled(w) - SIDE) / 2,
            Y: (scaled(h) - SIDE) / 2,
            Width: SIDE,
            Height: SIDE,
        })
        .ok()?;
    let pixels = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Bgra8,
            BitmapAlphaMode::Premultiplied,
            &transform,
            ExifOrientationMode::IgnoreExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )
        .ok()?
        .join()
        .ok()?
        .DetachPixelData()
        .ok()?;
    (pixels.len() == (SIDE * SIDE * 4) as usize).then(|| pixels.to_vec())
}

fn rounded(mut pixels: Vec<u8>) -> Art {
    for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
        let edge = |v: usize| ((v as f32 + 0.5 - 78.).abs() - 39.).max(0.);
        let alpha = (39.5 - edge(i % 156).hypot(edge(i / 156))).clamp(0., 1.);
        for channel in pixel {
            *channel = (*channel as f32 * alpha).round() as u8;
        }
    }
    Arc::new(pixels)
}

#[derive(Debug, PartialEq, Eq)]
enum Site {
    Bili,
    Douyin,
}

fn site(source: &str, title: &str, artist: &str, subtitle: &str) -> Option<Site> {
    let app = source.to_ascii_lowercase();
    let browser = [
        "chrome", "edge", "firefox", "brave", "browser", "opera", "vivaldi",
    ]
    .iter()
    .any(|s| app.contains(s));
    for (kind, names) in [
        (Site::Bili, ["bilibili", "哔哩哔哩", "b站"]),
        (Site::Douyin, ["douyin", "抖音", "抖音网页版"]),
    ] {
        for name in names {
            if app.contains(name)
                || (browser
                    && [artist, subtitle, title].iter().any(|text| {
                        let text = text.trim().to_ascii_lowercase();
                        text == name
                            || text.ends_with(&format!(".{name}.com"))
                            || text == format!("{name}.com")
                            || [" - ", "_", " | ", "｜"]
                                .iter()
                                .any(|sep| text.ends_with(&format!("{sep}{name}")))
                    }))
            {
                return Some(kind);
            }
        }
    }
    None
}

// Local badges: never send a track title or browsing history to an icon service.
fn badge(kind: Site) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (x, y) = (x as f32 / 3., y as f32 / 3.);
            let rgb: u32 = match kind {
                Site::Bili => {
                    let d = (x - 26.).abs();
                    let tv = (d - 12.).max(0.).hypot(((y - 29.).abs() - 8.).max(0.));
                    if (2.0..=5.5).contains(&tv)
                        || ((d - 6.).abs() < 1.8 && (y - 29.).abs() < 3.5)
                        || ((9.0..17.).contains(&y) && (d + y - 19.).abs() < 2.)
                    {
                        0xffffff
                    } else {
                        0xfb7299
                    }
                }
                Site::Douyin => {
                    let note = |x: f32, y: f32| {
                        let r = (x - 20.).hypot(y - 32.);
                        (r <= 10. && r >= 4. && !(x > 21. && x < 24. && y < 32.))
                            || ((24.0..30.).contains(&x) && (9.0..33.).contains(&y))
                            || (x >= 29.
                                && x <= 40.
                                && y >= 9.
                                && (10.0..16.).contains(&(x - 40.).hypot(y - 9.)))
                    };
                    if note(x, y) {
                        0xffffff
                    } else if note(x + 2., y + 2.) {
                        0x25f4ee
                    } else if note(x - 2., y - 2.) {
                        0xfe2c55
                    } else {
                        0x101014
                    }
                }
            };
            pixels.extend((rgb | 0xff000000).to_le_bytes());
        }
    }
    pixels
}

impl Media {
    fn artwork(
        &self,
        source: HSTRING,
        properties: Option<&Properties>,
        title: &str,
        artist: &str,
    ) -> Option<Art> {
        let subtitle = properties
            .and_then(|p| p.Subtitle().ok())
            .unwrap_or_default()
            .to_string_lossy();
        let key = [
            source.to_string_lossy(),
            title.to_owned(),
            artist.to_owned(),
            subtitle,
        ];
        let mut cache = self.cache.borrow_mut();
        let old = cache.as_ref().filter(|c| c.key == key);
        if let Some(c) = old {
            if !c.recheck
                && !refresh_due(
                    c.cover,
                    c.since.elapsed().as_millis(),
                    c.loaded.elapsed().as_millis(),
                )
            {
                return c.art.clone();
            }
        }
        let image = properties.and_then(|p| p.Thumbnail().ok()).and_then(decode);
        let since = old
            .filter(|c| !c.recheck)
            .map_or_else(Instant::now, |c| c.since);
        let cover = image.is_some();
        let art = image
            .map(rounded)
            .or_else(|| old.and_then(|c| c.art.clone()))
            .or_else(|| site(&key[0], title, artist, &key[3]).map(|s| rounded(badge(s))))
            .or_else(|| {
                let logo = AppInfo::GetFromAppUserModelId(&source)
                    .ok()?
                    .DisplayInfo()
                    .ok()?
                    .GetLogo(Size {
                        Width: 156.,
                        Height: 156.,
                    })
                    .ok()?;
                decode(logo.cast().ok()?).map(rounded)
            });
        *cache = Some(Cached {
            key,
            loaded: Instant::now(),
            recheck: false,
            since,
            cover,
            art: art.clone(),
        });
        art
    }
}

#[cfg(test)]
pub fn preview_badge(bili: bool) -> Art {
    rounded(badge(if bili { Site::Bili } else { Site::Douyin }))
}

#[test]
#[ignore = "Read only the active media artwork without logging playback metadata"]
fn active_artwork() {
    use windows::Win32::System::WinRT::*;
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
    {
        let media = Media::watching(0).unwrap();
        assert!(media.manager_token.is_some());
        let track = media.read();
        if track.is_some() {
            assert!(media.watched.borrow().is_some());
        }
        println!(
            "active session: {}, artwork: {}, thumbnail: {}",
            track.is_some(),
            track.and_then(|t| t.art).is_some(),
            media.cache.borrow().as_ref().is_some_and(|c| c.cover)
        );
    }
    unsafe { RoUninitialize() };
}

#[test]
fn browser_badges_require_site_metadata() {
    assert_eq!(site("MSEdge", "直播_哔哩哔哩", "", ""), Some(Site::Bili));
    assert_eq!(
        site("Chrome", "视频", "www.douyin.com", ""),
        Some(Site::Douyin)
    );
    assert_eq!(site("Music", "抖音", "", ""), None);
    assert_eq!(site("Chrome", "其他视频", "", ""), None);
    for s in [Site::Bili, Site::Douyin] {
        let art = rounded(badge(s));
        assert_eq!(art.len(), 156 * 156 * 4);
        assert_eq!(art[3], 0);
        assert_eq!(art[(78 * 156 + 78) * 4 + 3], 255);
    }
}

#[test]
fn rounded_reuses_decoded_pixel_storage() {
    let pixels = vec![0u8; (SIDE * SIDE * 4) as usize];
    let address = pixels.as_ptr();
    let art = rounded(pixels);
    assert!(std::ptr::eq(art.as_ptr(), address));
}
