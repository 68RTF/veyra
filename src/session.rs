use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, OnceLock};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ReplayGainMode {
    #[default]
    Off,
    Track,
    Album,
}

impl ReplayGainMode {
    pub(crate) const ALL: [Self; 3] = [Self::Off, Self::Track, Self::Album];

    pub(crate) fn mpv_value(self) -> &'static str {
        match self {
            Self::Off => "no",
            Self::Track => "track",
            Self::Album => "album",
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Off => "Выкл",
            Self::Track => "Трек",
            Self::Album => "Альбом",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Session {
    #[serde(default)]
    pub appearance: Appearance,
    #[serde(default)]
    pub muted: bool,
    pub paths: Vec<PathBuf>,
    pub current_path: Option<PathBuf>,
    #[serde(default)]
    pub play_next: Option<PathBuf>,
    #[serde(default)]
    pub shuffle: bool,
    #[serde(default)]
    pub repeat: usize,
    #[serde(default = "default_online_covers")]
    pub online_covers: bool,
    #[serde(default = "default_volume")]
    pub volume: f64,
    #[serde(default = "default_speed")]
    pub speed: f64,
    #[serde(default)]
    pub replaygain: ReplayGainMode,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct Appearance {
    pub dynamic_background: bool,
    pub animations: bool,
    pub expanded_sidebar: bool,
    pub lyrics_seek_hint_seen: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            dynamic_background: true,
            animations: true,
            expanded_sidebar: false,
            lyrics_seek_hint_seen: false,
        }
    }
}

fn default_online_covers() -> bool {
    true
}

fn default_volume() -> f64 {
    75.0
}

fn default_speed() -> f64 {
    1.0
}

impl Default for Session {
    fn default() -> Self {
        Self {
            appearance: Appearance::default(),
            muted: false,
            paths: Vec::new(),
            current_path: None,
            play_next: None,
            shuffle: false,
            repeat: 0,
            online_covers: true,
            volume: default_volume(),
            speed: default_speed(),
            replaygain: ReplayGainMode::Off,
        }
    }
}

fn location() -> Option<PathBuf> {
    Some(crate::cache::data_root()?.join("session.json"))
}

pub(crate) fn load() -> io::Result<Session> {
    let path = location()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Не найден домашний каталог"))?;
    let result = read_from(&path);
    if result
        .as_ref()
        .is_err_and(|e| e.kind() == io::ErrorKind::InvalidData)
    {
        // Preserve the damaged document before a later save replaces the session.
        let backup = path.with_extension(format!("invalid-{}", std::process::id()));
        if let Err(error) = fs::hard_link(&path, backup) {
            eprintln!("Не удалось сохранить копию повреждённой сессии: {error}");
        }
    }
    result
}

enum WriteRequest {
    Save(PathBuf, Session),
    Offset(PathBuf, i64),
    Manual(PathBuf, String),
    Flush(mpsc::Sender<()>),
}

static WRITER: OnceLock<mpsc::Sender<WriteRequest>> = OnceLock::new();

pub(crate) fn save(session: Session) -> io::Result<()> {
    let path = location()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Не найден домашний каталог"))?;
    writer()
        .send(WriteRequest::Save(path, session))
        .map_err(|error| io::Error::new(io::ErrorKind::BrokenPipe, error))
}

pub(crate) fn save_manual(path: PathBuf, text: String) {
    if writer().send(WriteRequest::Manual(path, text)).is_err() {
        eprintln!("Не удалось передать текст на запись");
    }
}

pub(crate) fn save_offset(path: PathBuf, offset: i64) {
    if writer().send(WriteRequest::Offset(path, offset)).is_err() {
        eprintln!("Не удалось передать сдвиг на запись");
    }
}

fn writer() -> &'static mpsc::Sender<WriteRequest> {
    WRITER.get_or_init(|| {
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || write_sessions(&receiver));
        sender
    })
}

pub(crate) fn flush() {
    if let Some(writer) = WRITER.get() {
        let (sender, receiver) = mpsc::channel();
        if writer.send(WriteRequest::Flush(sender)).is_ok() {
            let _ = receiver.recv();
        }
    }
}

fn write_sessions(receiver: &mpsc::Receiver<WriteRequest>) {
    let mut next = None;
    while let Some(request) = next.take().or_else(|| receiver.recv().ok()) {
        match request {
            WriteRequest::Save(path, mut session) => {
                while let Ok(request) = receiver.try_recv() {
                    match request {
                        WriteRequest::Save(new_path, new_session) if new_path == path => {
                            session = new_session;
                        }
                        other => {
                            next = Some(other);
                            break;
                        }
                    }
                }
                if let Err(error) = write_to(&path, &session) {
                    eprintln!("Не удалось сохранить очередь: {error}");
                }
            }
            WriteRequest::Manual(path, text) => {
                if let Err(error) = crate::cache::write_manual_lyrics(&path, &text) {
                    eprintln!("Не удалось сохранить текст: {error}");
                }
            }
            WriteRequest::Offset(path, offset) => {
                if let Err(error) = crate::cache::write_lyrics_offset(&path, offset) {
                    eprintln!("Не удалось сохранить сдвиг: {error}");
                }
            }
            WriteRequest::Flush(done) => {
                let _ = done.send(());
            }
        }
    }
}

fn read_from(path: &Path) -> io::Result<Session> {
    let contents = fs::read(path)?;
    serde_json::from_slice(&contents)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

fn write_to(path: &Path, session: &Session) -> io::Result<()> {
    crate::cache::write_atomic_with(path, |file| {
        let mut writer = io::BufWriter::new(file);
        serde_json::to_writer_pretty(&mut writer, session)?;
        writer.write_all(b"\n")?;
        writer.flush()
    })
}

#[cfg(test)]
mod tests {
    use super::{read_from, write_to, Session};
    use std::path::PathBuf;

    #[test]
    fn round_trip_preserves_queue_order_and_selection() {
        let directory =
            std::env::temp_dir().join(format!("own-player-session-test-{}", std::process::id()));
        let path = directory.join("session.json");
        let data = Session {
            paths: vec![PathBuf::from("/music/b.mp3"), PathBuf::from("/music/a.mp3")],
            current_path: Some(PathBuf::from("/music/a.mp3")),
            play_next: Some(PathBuf::from("/music/b.mp3")),
            shuffle: true,
            repeat: 2,
            online_covers: true,
            volume: 62.0,
            speed: 1.25,
            muted: true,
            replaygain: super::ReplayGainMode::Album,
            appearance: super::Appearance {
                dynamic_background: false,
                animations: false,
                expanded_sidebar: true,
                lyrics_seek_hint_seen: true,
            },
        };
        write_to(&path, &data).unwrap();
        let restored = read_from(&path).unwrap();
        assert_eq!(restored.paths, data.paths);
        assert_eq!(restored.current_path, data.current_path);
        assert_eq!(restored.play_next, data.play_next);
        assert!(restored.shuffle);
        assert_eq!(restored.repeat, 2);
        assert!(restored.muted);
        assert!(!restored.appearance.dynamic_background);
        assert!(!restored.appearance.animations);
        assert!(restored.appearance.expanded_sidebar);
        assert!(restored.appearance.lyrics_seek_hint_seen);
        assert!(restored.online_covers);
        assert!((restored.volume - 62.0).abs() < f64::EPSILON);
        assert!((restored.speed - 1.25).abs() < f64::EPSILON);
        assert_eq!(restored.replaygain, super::ReplayGainMode::Album);
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn reads_queues_saved_with_download_settings() {
        let old = r#"{"paths":["/music/song.mp3"],"current_path":"/music/song.mp3","shuffle":false,"repeat":0,"soundcloud_dir":"/music/downloads"}"#;
        let restored: Session = serde_json::from_str(old).unwrap();

        assert_eq!(restored.paths, [PathBuf::from("/music/song.mp3")]);
        assert_eq!(
            restored.current_path,
            Some(PathBuf::from("/music/song.mp3"))
        );
        assert!(serde_json::to_value(restored)
            .unwrap()
            .get("soundcloud_dir")
            .is_none());
    }

    #[test]
    fn old_session_enables_online_covers_by_default() {
        let old = r#"{"paths":[],"current_path":null,"shuffle":false,"repeat":0}"#;
        let restored: Session = serde_json::from_str(old).unwrap();
        assert!(restored.online_covers);
        assert!((restored.volume - 75.0).abs() < f64::EPSILON);
        assert!((restored.speed - 1.0).abs() < f64::EPSILON);
        assert_eq!(restored.replaygain, super::ReplayGainMode::Off);
    }

    #[test]
    fn replaygain_mode_maps_to_mpv_values_and_round_trips() {
        use super::ReplayGainMode;

        assert_eq!(ReplayGainMode::Off.mpv_value(), "no");
        assert_eq!(ReplayGainMode::Track.mpv_value(), "track");
        assert_eq!(ReplayGainMode::Album.mpv_value(), "album");
        for mode in ReplayGainMode::ALL {
            let encoded = serde_json::to_string(&mode).unwrap();
            let decoded: ReplayGainMode = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, mode);
        }
    }

    #[test]
    fn failed_save_preserves_previous_session_and_removes_partial_output() {
        use std::os::unix::ffi::OsStringExt;
        use std::os::unix::fs::PermissionsExt;
        let dir = glib::mkdtemp(std::env::temp_dir().join("veyra-save-XXXXXX")).unwrap();
        let path = dir.join("session.json");
        write_to(&path, &Session::default()).unwrap();
        let before = std::fs::read(&path).unwrap();
        let invalid = Session {
            paths: vec![std::ffi::OsString::from_vec(vec![255]).into()],
            ..Session::default()
        };
        assert!(write_to(&path, &invalid).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(&path, b"{").unwrap();
        assert_eq!(
            read_from(&path).unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_session_writes_leave_one_complete_document() {
        let dir = glib::mkdtemp(std::env::temp_dir().join("veyra-parallel-XXXXXX")).unwrap();
        let path = dir.join("session.json");
        std::thread::scope(|scope| {
            for n in 1..=8 {
                let target = &path;
                scope.spawn(move || {
                    let data = Session {
                        volume: n as f64,
                        paths: vec![PathBuf::from("a"); n],
                        ..Session::default()
                    };
                    write_to(target, &data).unwrap();
                });
            }
        });
        let saved = read_from(&path).unwrap();
        assert_eq!(saved.paths.len(), saved.volume as usize);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
