use crate::cache::file_uri;
use crate::queue::Track;
use mpris_server::zbus::{self, fdo};
use mpris_server::{
    LoopStatus, Metadata, PlaybackRate, PlaybackStatus, PlayerInterface, Property, RootInterface,
    Server, Signal, Time, TrackId, Volume,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

const SUPPORTED_MIME_TYPES: &[&str] = &[
    "audio/mpeg",
    "audio/flac",
    "audio/ogg",
    "audio/wav",
    "audio/mp4",
    "audio/aac",
    "audio/x-opus+ogg",
    "audio/x-wav",
];

#[derive(Debug, Clone)]
pub(crate) enum MprisCommand {
    Raise,
    Quit,
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
    Seek(i64),
    SetPosition { track_id: String, position_us: i64 },
    OpenUri(String),
    SetLoopStatus(LoopStatus),
    SetShuffle(bool),
    SetVolume(f64),
    SetRate(f64),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct MprisTrack {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: f64,
    pub cover_path: Option<PathBuf>,
}

impl MprisTrack {
    pub(crate) fn from_track(track: &Track, duration_secs: f64) -> Self {
        Self {
            path: track.path.clone(),
            title: track.title.clone(),
            artist: track.artist.clone(),
            album: track.album.clone(),
            duration_secs,
            cover_path: track.cover_path.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct MprisSnapshot {
    pub playback_status: PlaybackStatus,
    pub loop_status: LoopStatus,
    pub shuffle: bool,
    pub volume: f64,
    pub rate: f64,
    pub position_secs: f64,
    pub track: Option<MprisTrack>,
    pub can_go_next: bool,
    pub can_go_previous: bool,
    pub can_play: bool,
    pub can_pause: bool,
    pub can_seek: bool,
}

#[derive(Debug, Clone)]
struct SharedState {
    playback_status: PlaybackStatus,
    loop_status: LoopStatus,
    shuffle: bool,
    volume: f64,
    rate: f64,
    position_us: i64,
    position_updated_at: Instant,
    track: Option<MprisTrack>,
    can_go_next: bool,
    can_go_previous: bool,
    can_play: bool,
    can_pause: bool,
    can_seek: bool,
}

impl Default for SharedState {
    fn default() -> Self {
        Self {
            playback_status: PlaybackStatus::Stopped,
            loop_status: LoopStatus::None,
            shuffle: false,
            volume: 0.75,
            rate: 1.0,
            position_us: 0,
            position_updated_at: Instant::now(),
            track: None,
            can_go_next: false,
            can_go_previous: false,
            can_play: false,
            can_pause: false,
            can_seek: false,
        }
    }
}

impl SharedState {
    fn current_position_us(&self) -> i64 {
        let mut pos = self.position_us;
        if self.playback_status == PlaybackStatus::Playing {
            let elapsed = self
                .position_updated_at
                .elapsed()
                .min(crate::mpv::MAX_INTERPOLATION);
            let elapsed_us = (elapsed.as_secs_f64() * self.rate * 1_000_000.0) as i64;
            pos = pos.saturating_add(elapsed_us);
        }
        if let Some(track) = &self.track {
            let max_us = secs_to_micros(track.duration_secs);
            if max_us > 0 {
                pos = pos.min(max_us);
            }
        }
        pos.max(0)
    }

    fn apply_snapshot(&mut self, snapshot: MprisSnapshot) -> Vec<Property> {
        let mut changed = Vec::new();
        let volume = snapshot.volume.clamp(0.0, 1.0);
        let rate = snapshot.rate.clamp(0.5, 2.0);

        if self.playback_status != snapshot.playback_status {
            self.playback_status = snapshot.playback_status;
            changed.push(Property::PlaybackStatus(self.playback_status));
        }
        if self.loop_status != snapshot.loop_status {
            self.loop_status = snapshot.loop_status;
            changed.push(Property::LoopStatus(self.loop_status));
        }
        if self.shuffle != snapshot.shuffle {
            self.shuffle = snapshot.shuffle;
            changed.push(Property::Shuffle(self.shuffle));
        }
        if (self.volume - volume).abs() > 1e-4 {
            self.volume = volume;
            changed.push(Property::Volume(self.volume));
        }
        if (self.rate - rate).abs() > 1e-4 {
            self.rate = rate;
            changed.push(Property::Rate(self.rate));
        }
        if self.track != snapshot.track {
            self.track = snapshot.track;
            changed.push(Property::Metadata(build_metadata(self.track.as_ref())));
        }
        if self.can_go_next != snapshot.can_go_next {
            self.can_go_next = snapshot.can_go_next;
            changed.push(Property::CanGoNext(self.can_go_next));
        }
        if self.can_go_previous != snapshot.can_go_previous {
            self.can_go_previous = snapshot.can_go_previous;
            changed.push(Property::CanGoPrevious(self.can_go_previous));
        }
        if self.can_play != snapshot.can_play {
            self.can_play = snapshot.can_play;
            changed.push(Property::CanPlay(self.can_play));
        }
        if self.can_pause != snapshot.can_pause {
            self.can_pause = snapshot.can_pause;
            changed.push(Property::CanPause(self.can_pause));
        }
        if self.can_seek != snapshot.can_seek {
            self.can_seek = snapshot.can_seek;
            changed.push(Property::CanSeek(self.can_seek));
        }

        self.position_us = secs_to_micros(snapshot.position_secs);
        self.position_updated_at = Instant::now();
        changed
    }
}

enum MprisEvent {
    Properties(Vec<Property>),
    Seeked(i64),
}

struct MprisBackend {
    state: Arc<Mutex<SharedState>>,
    command_tx: async_channel::Sender<MprisCommand>,
}

impl MprisBackend {
    fn send(&self, command: MprisCommand) {
        let _ = self.command_tx.try_send(command);
    }

    fn state(&self) -> MutexGuard<'_, SharedState> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl RootInterface for MprisBackend {
    async fn raise(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Raise);
        Ok(())
    }

    async fn quit(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Quit);
        Ok(())
    }

    async fn can_quit(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn set_fullscreen(&self, _fullscreen: bool) -> zbus::Result<()> {
        Ok(())
    }

    async fn can_set_fullscreen(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn can_raise(&self) -> fdo::Result<bool> {
        Ok(true)
    }

    async fn has_track_list(&self) -> fdo::Result<bool> {
        Ok(false)
    }

    async fn identity(&self) -> fdo::Result<String> {
        Ok("Veyra".to_string())
    }

    async fn desktop_entry(&self) -> fdo::Result<String> {
        Ok("veyra".to_string())
    }

    async fn supported_uri_schemes(&self) -> fdo::Result<Vec<String>> {
        Ok(vec!["file".to_string()])
    }

    async fn supported_mime_types(&self) -> fdo::Result<Vec<String>> {
        Ok(SUPPORTED_MIME_TYPES
            .iter()
            .map(|mime| (*mime).to_string())
            .collect())
    }
}

impl PlayerInterface for MprisBackend {
    async fn next(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Next);
        Ok(())
    }

    async fn previous(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Previous);
        Ok(())
    }

    async fn pause(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Pause);
        Ok(())
    }

    async fn play_pause(&self) -> fdo::Result<()> {
        self.send(MprisCommand::PlayPause);
        Ok(())
    }

    async fn stop(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Stop);
        Ok(())
    }

    async fn play(&self) -> fdo::Result<()> {
        self.send(MprisCommand::Play);
        Ok(())
    }

    async fn seek(&self, offset: Time) -> fdo::Result<()> {
        self.send(MprisCommand::Seek(offset.as_micros()));
        Ok(())
    }

    async fn set_position(&self, track_id: TrackId, position: Time) -> fdo::Result<()> {
        self.send(MprisCommand::SetPosition {
            track_id: track_id.to_string(),
            position_us: position.as_micros(),
        });
        Ok(())
    }

    async fn open_uri(&self, uri: String) -> fdo::Result<()> {
        self.send(MprisCommand::OpenUri(uri));
        Ok(())
    }

    async fn playback_status(&self) -> fdo::Result<PlaybackStatus> {
        Ok(self.state().playback_status)
    }

    async fn loop_status(&self) -> fdo::Result<LoopStatus> {
        Ok(self.state().loop_status)
    }

    async fn set_loop_status(&self, loop_status: LoopStatus) -> zbus::Result<()> {
        self.send(MprisCommand::SetLoopStatus(loop_status));
        Ok(())
    }

    async fn rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(self.state().rate)
    }

    async fn set_rate(&self, rate: PlaybackRate) -> zbus::Result<()> {
        if !rate.is_finite() {
            return Err(fdo::Error::InvalidArgs("Rate must be finite".into()).into());
        }
        self.send(if rate == 0.0 {
            MprisCommand::Pause
        } else {
            MprisCommand::SetRate(rate)
        });
        Ok(())
    }

    async fn shuffle(&self) -> fdo::Result<bool> {
        Ok(self.state().shuffle)
    }

    async fn set_shuffle(&self, shuffle: bool) -> zbus::Result<()> {
        self.send(MprisCommand::SetShuffle(shuffle));
        Ok(())
    }

    async fn metadata(&self) -> fdo::Result<Metadata> {
        let track = self.state().track.clone();
        Ok(build_metadata(track.as_ref()))
    }

    async fn volume(&self) -> fdo::Result<Volume> {
        Ok(self.state().volume)
    }

    async fn set_volume(&self, volume: Volume) -> zbus::Result<()> {
        if !volume.is_finite() {
            return Err(fdo::Error::InvalidArgs("Volume must be finite".into()).into());
        }
        self.send(MprisCommand::SetVolume(volume));
        Ok(())
    }

    async fn position(&self) -> fdo::Result<Time> {
        Ok(Time::from_micros(self.state().current_position_us()))
    }

    async fn minimum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(0.5)
    }

    async fn maximum_rate(&self) -> fdo::Result<PlaybackRate> {
        Ok(2.0)
    }

    async fn can_go_next(&self) -> fdo::Result<bool> {
        Ok(self.state().can_go_next)
    }

    async fn can_go_previous(&self) -> fdo::Result<bool> {
        Ok(self.state().can_go_previous)
    }

    async fn can_play(&self) -> fdo::Result<bool> {
        Ok(self.state().can_play)
    }

    async fn can_pause(&self) -> fdo::Result<bool> {
        Ok(self.state().can_pause)
    }

    async fn can_seek(&self) -> fdo::Result<bool> {
        Ok(self.state().can_seek)
    }

    async fn can_control(&self) -> fdo::Result<bool> {
        Ok(true)
    }
}

pub(crate) struct MprisHandle {
    state: Arc<Mutex<SharedState>>,
    event_tx: async_channel::Sender<MprisEvent>,
}

impl MprisHandle {
    pub(crate) fn start(
        initial: MprisSnapshot,
        on_command: impl Fn(MprisCommand) + 'static,
    ) -> Self {
        let mut state = SharedState::default();
        let _ = state.apply_snapshot(initial);
        let shared = Arc::new(Mutex::new(state));
        let (command_tx, command_rx) = async_channel::unbounded::<MprisCommand>();
        let (event_tx, event_rx) = async_channel::unbounded::<MprisEvent>();

        let backend = MprisBackend {
            state: shared.clone(),
            command_tx,
        };

        glib::MainContext::default().spawn_local(async move {
            while let Ok(command) = command_rx.recv().await {
                on_command(command);
            }
        });

        glib::MainContext::default().spawn_local(async move {
            if cfg!(test) {
                drop(backend);
                drop(event_rx);
                return;
            }
            let server = match Server::new("veyra", backend).await {
                Ok(server) => server,
                Err(error) => {
                    eprintln!("MPRIS2 недоступен: {error}");
                    return;
                }
            };
            while let Ok(event) = event_rx.recv().await {
                let result = match event {
                    MprisEvent::Properties(properties) => {
                        server.properties_changed(properties).await
                    }
                    MprisEvent::Seeked(position_us) => {
                        server
                            .emit(Signal::Seeked {
                                position: Time::from_micros(position_us),
                            })
                            .await
                    }
                };
                if let Err(error) = result {
                    eprintln!("Не удалось отправить сигнал MPRIS2: {error}");
                }
            }
        });

        Self {
            state: shared,
            event_tx,
        }
    }

    pub(crate) fn sync(&self, snapshot: MprisSnapshot) {
        let changed = match self.state.lock() {
            Ok(mut guard) => guard.apply_snapshot(snapshot),
            Err(_) => return,
        };
        if !changed.is_empty() {
            let _ = self.event_tx.try_send(MprisEvent::Properties(changed));
        }
    }

    pub(crate) fn emit_seeked(&self, position_secs: f64) {
        let position_us = secs_to_micros(position_secs);
        if let Ok(mut guard) = self.state.lock() {
            guard.position_us = position_us;
            guard.position_updated_at = Instant::now();
        }
        let _ = self.event_tx.try_send(MprisEvent::Seeked(position_us));
    }
}

pub(crate) fn repeat_to_loop_status(repeat: usize) -> LoopStatus {
    match repeat {
        1 => LoopStatus::Playlist,
        2 => LoopStatus::Track,
        _ => LoopStatus::None,
    }
}

pub(crate) fn loop_status_to_repeat(status: LoopStatus) -> usize {
    match status {
        LoopStatus::Playlist => 1,
        LoopStatus::Track => 2,
        LoopStatus::None => 0,
    }
}

pub(crate) fn track_id_for_path(path: &Path) -> String {
    let hash = crate::cache::fnv1a_64(path.to_string_lossy().as_bytes());
    format!("/org/mpris/MediaPlayer2/veyra/track_{hash:016x}")
}

fn secs_to_micros(seconds: f64) -> i64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    (seconds * 1_000_000.0).round() as i64
}

fn build_metadata(track: Option<&MprisTrack>) -> Metadata {
    let Some(track) = track else {
        return Metadata::new();
    };
    let track_id = TrackId::try_from(track_id_for_path(&track.path)).unwrap_or(TrackId::NO_TRACK);
    let mut builder = Metadata::builder().trackid(track_id).title(&track.title);
    if !track.artist.is_empty() {
        builder = builder.artist([&track.artist]);
    }
    if !track.album.is_empty() {
        builder = builder.album(&track.album);
    }
    let length_us = secs_to_micros(track.duration_secs);
    if length_us > 0 {
        builder = builder.length(Time::from_micros(length_us));
    }
    if let Some(uri) = file_uri(&track.path) {
        builder = builder.url(uri);
    }
    if let Some(cover) = track
        .cover_path
        .as_deref()
        .filter(|path| path.is_file())
        .and_then(file_uri)
    {
        builder = builder.art_url(cover);
    }
    builder.build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_numbers_never_reach_the_model_and_zero_rate_pauses() {
        let (command_tx, commands) = async_channel::unbounded();
        let backend = MprisBackend {
            state: Arc::default(),
            command_tx,
        };
        glib::MainContext::new().block_on(async {
            for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
                assert!(backend.set_rate(value).await.is_err());
                assert!(backend.set_volume(value).await.is_err());
            }
            backend.set_rate(0.0).await.unwrap();
        });
        assert!(matches!(commands.try_recv(), Ok(MprisCommand::Pause)));
        assert!(commands.is_empty());
    }

    #[test]
    fn a_stalled_player_cannot_advance_mpris_forever() {
        let mut state = SharedState {
            playback_status: PlaybackStatus::Playing,
            position_us: 4_000_000,
            position_updated_at: Instant::now() - std::time::Duration::from_secs(30),
            rate: 2.0,
            ..Default::default()
        };
        assert_eq!(state.current_position_us(), 5_000_000);
        state.playback_status = PlaybackStatus::Paused;
        assert_eq!(state.current_position_us(), 4_000_000);
    }

    #[test]
    fn metadata_includes_title_artist_album_length_and_cover_uri() {
        let dir = std::env::temp_dir().join(format!("veyra-mpris-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cover = dir.join("Обложка #1.jpg");
        std::fs::write(&cover, b"jpg").unwrap();

        let track = Track {
            path: dir.join("song.flac"),
            title: "Midnight".into(),
            artist: "Veyra Band".into(),
            album: "Night Album".into(),
            track_number: Some(1),
            duration: 185.5,
            cover_path: Some(cover.clone()),
            lyrics: Vec::new(),
            lyrics_offset_ms: 0,
        };
        let mpris_track = MprisTrack::from_track(&track, track.duration);

        let meta = build_metadata(Some(&mpris_track));
        assert_eq!(meta.title(), Some("Midnight"));
        assert_eq!(meta.artist(), Some(vec!["Veyra Band".to_string()]));
        assert_eq!(meta.album(), Some("Night Album"));
        assert_eq!(meta.length(), Some(Time::from_micros(185_500_000)));
        let art = meta.art_url().expect("artUrl should be present");
        assert!(art.starts_with("file://"));
        assert!(art.contains("%20%231.jpg"));
        assert_eq!(glib::filename_from_uri(&art).unwrap().0, cover);

        let no_cover_track = MprisTrack {
            cover_path: None,
            ..mpris_track.clone()
        };
        assert_eq!(build_metadata(Some(&no_cover_track)).art_url(), None);

        let missing_cover_track = MprisTrack {
            cover_path: Some(dir.join("missing.jpg")),
            ..mpris_track
        };
        assert_eq!(build_metadata(Some(&missing_cover_track)).art_url(), None);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn snapshot_diff_emits_only_changed_properties() {
        let mut state = SharedState::default();
        let track = MprisTrack {
            path: PathBuf::from("/music/a.mp3"),
            title: "Song A".into(),
            artist: "Artist A".into(),
            album: String::new(),
            duration_secs: 120.0,
            cover_path: None,
        };
        let snapshot = MprisSnapshot {
            playback_status: PlaybackStatus::Playing,
            loop_status: LoopStatus::Playlist,
            shuffle: true,
            volume: 0.5,
            rate: 1.0,
            position_secs: 10.0,
            track: Some(track.clone()),
            can_go_next: true,
            can_go_previous: true,
            can_play: true,
            can_pause: true,
            can_seek: true,
        };

        let first = state.apply_snapshot(snapshot.clone());
        assert!(!first.is_empty());

        let second = state.apply_snapshot(snapshot);
        assert!(second.is_empty());

        let paused = MprisSnapshot {
            playback_status: PlaybackStatus::Paused,
            loop_status: LoopStatus::Playlist,
            shuffle: true,
            volume: 0.5,
            rate: 1.0,
            position_secs: 12.0,
            track: Some(track),
            can_go_next: true,
            can_go_previous: true,
            can_play: true,
            can_pause: true,
            can_seek: true,
        };
        let third = state.apply_snapshot(paused);
        assert_eq!(
            third,
            vec![Property::PlaybackStatus(PlaybackStatus::Paused)]
        );
    }

    #[test]
    fn repeat_and_loop_status_round_trip() {
        for repeat in 0..=2 {
            assert_eq!(loop_status_to_repeat(repeat_to_loop_status(repeat)), repeat);
        }
    }
}
