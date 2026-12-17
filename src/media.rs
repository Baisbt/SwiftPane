//! Global System Media Transport Controls. Call from the WinRT worker, since
//! even a metadata lookup can wait for another application.
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSessionManager as SessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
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

pub struct Media {
    manager: SessionManager,
}

impl Media {
    pub fn new() -> Option<Self> {
        let manager = SessionManager::RequestAsync().ok()?.join().ok()?;
        Some(Self { manager })
    }

    pub fn read(&self) -> Option<Track> {
        let session = self.manager.GetCurrentSession().ok()?;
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
            .and_then(|p| {
                p.Artist()
                    .ok()
                    .filter(|s| !s.is_empty())
                    .or_else(|| p.AlbumArtist().ok())
            })
            .map(|s| s.to_string_lossy())
            .unwrap_or_default();
        // Read status last: a player may change it while metadata is in flight.
        let status = session.GetPlaybackInfo().ok()?.PlaybackStatus().ok()?;
        if status == PlaybackStatus::Closed {
            return None;
        }
        Some(Track {
            title,
            artist,
            playing: status == PlaybackStatus::Playing,
        })
    }

    pub fn control(&self, action: Action) -> bool {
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
