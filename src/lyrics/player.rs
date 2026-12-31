use windows::Media::MediaPlaybackType;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Player {
    Soda,
    NetEase,
    Qq,
    KuGou,
    KuWo,
    Other,
}

impl Player {
    pub fn identify(app: &str, kind: Option<MediaPlaybackType>) -> Option<Self> {
        if app.trim().is_empty()
            || matches!(
                kind,
                Some(MediaPlaybackType::Video | MediaPlaybackType::Image)
            )
        {
            return None;
        }
        let name = app.to_lowercase().replace([' ', '-', '_'], "");
        let matches = |markers: &[&str]| markers.iter().any(|marker| name.contains(marker));
        if matches(&[
            "browser",
            "msedge",
            "microsoftedge",
            "chrome",
            "chromium",
            "firefox",
            "opera",
            "brave",
            "vivaldi",
            "iexplore",
            "360se",
            "waterfox",
            "librewolf",
            "floorp",
            "浏览器",
        ]) || matches!(name.as_str(), "arc.exe" | "zen.exe")
        {
            return None;
        }
        if matches(&["soda", "汽水", "qishuimusic"]) {
            Some(Self::Soda)
        } else if matches(&[
            "cloudmusic",
            "neteasemusic",
            "网易云",
            "云音乐",
            "1f8b0f94.122165ae053f",
            "inflink",
        ]) {
            Some(Self::NetEase)
        } else if matches(&["qqmusic", "qq.music", "qq音乐"]) {
            Some(Self::Qq)
        } else if matches(&["kugou", "酷狗"]) {
            Some(Self::KuGou)
        } else if matches(&["kuwo", "kwmusic", "酷我"]) {
            Some(Self::KuWo)
        } else if kind == Some(MediaPlaybackType::Music)
            || matches(&[
                "music",
                "spotify",
                "itunes",
                "foobar",
                "aimp",
                "potplayer",
                "tidal",
                "deezer",
                "migu",
                "咪咕",
                "千千",
                "hyplayer",
                "lyricease",
                "winamp",
                "wmplayer",
                "qobuz",
                "椒盐",
                "落雪",
                "cider",
            ])
        {
            Some(Self::Other)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_ids_select_their_own_sources() {
        for (app, player) in [
            ("com.soda.music", Player::Soda),
            ("SodaMusic.exe", Player::Soda),
            ("网易云音乐", Player::NetEase),
            ("NetEase.CloudMusic", Player::NetEase),
            ("1F8B0F94.122165AE053F_j2p0p5q0044a6!App", Player::NetEase),
            ("QQ 音乐", Player::Qq),
            ("QQMusic.exe", Player::Qq),
            ("KuGou.exe", Player::KuGou),
            ("KwMusic.exe", Player::KuWo),
            ("AppleInc.AppleMusic_123!App", Player::Other),
            ("SpotifyAB.SpotifyMusic_x!Spotify", Player::Other),
            ("Microsoft.ZuneMusic_123!Microsoft.ZuneMusic", Player::Other),
            ("foobar2000.exe", Player::Other),
        ] {
            assert_eq!(Player::identify(app, None), Some(player), "{app}");
        }
        assert_eq!(
            Player::identify("custom.exe", Some(MediaPlaybackType::Music)),
            Some(Player::Other)
        );
        assert_eq!(Player::identify("custom.exe", None), None);
        assert_eq!(
            Player::identify("PotPlayer.exe", Some(MediaPlaybackType::Video)),
            None
        );
    }

    #[test]
    fn browsers_stay_excluded_even_for_music() {
        for app in [
            "MSEdge.123",
            "Microsoft.MicrosoftEdge_123!App",
            "Chrome.Spotify",
            "QQBrowser.exe",
            "Firefox",
            "360se.exe",
        ] {
            assert_eq!(Player::identify(app, Some(MediaPlaybackType::Music)), None);
        }
    }
}
