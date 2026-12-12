use super::*;
use std::collections::HashSet;

impl Model {
    fn job_id(&mut self) -> u64 {
        self.next_job_id += 1;
        self.next_job_id
    }

    pub(super) fn reindex_pending(&mut self) {
        if self.metadata_pending.is_empty() {
            return;
        }
        for (index, track) in self.tracks.iter().enumerate() {
            if let Some((_, hint)) = self.metadata_pending.get_mut(&track.path) {
                *hint = index;
            }
        }
    }

    pub(super) fn forget_track(&mut self, path: &Path) {
        self.metadata_pending.remove(path);
        self.metadata_ready.remove(path);
        self.manual_pending.remove(path);
        self.lyrics_pending.remove(path);
        self.lyrics_results.remove(path);
        self.cover_pending.remove(path);
        self.cover_attempted.remove(path);
        if self.pending_play.as_deref() == Some(path) {
            self.pending_play = None;
        }
    }
}

pub(super) fn open_paths(model: &Rc<RefCell<Model>>, paths: Vec<PathBuf>) {
    append_paths_inner(model, paths, true);
}

pub(super) fn append_paths(model: &Rc<RefCell<Model>>, paths: Vec<PathBuf>) {
    append_paths_inner(model, paths, false);
}

fn append_paths_inner(model: &Rc<RefCell<Model>>, paths: Vec<PathBuf>, play_first: bool) {
    let (epoch, id) = {
        let mut state = model.borrow_mut();
        let id = state.job_id();
        if play_first {
            state.last_open = id;
        }
        state.imports_pending += 1;
        state.updates.request();
        state.status = None;
        (state.import_epoch, id)
    };
    let task = gtk::gio::spawn_blocking(move || {
        let mut found = Vec::new();
        for path in paths {
            collect_audio(&path, &mut found);
        }
        found.sort();
        found.dedup();
        let total = found.len();
        // Session and mpv IPC use UTF-8 paths. Keep unsupported names out of saved queues.
        found.retain(|path| path.to_str().is_some());
        let unsupported = total - found.len();
        let previews = found.into_iter().map(preview_track).collect::<Vec<_>>();
        (previews, unsupported)
    });
    let weak = Rc::downgrade(model);
    glib::MainContext::default().spawn_local(async move {
        let result = task.await;
        let Some(model_result) = weak.upgrade() else {
            return;
        };
        let mut state = model_result.borrow_mut();
        if state.import_epoch != epoch {
            return;
        }
        state.imports_pending -= 1;
        state.updates.request();
        let Ok((paths, unsupported)) = result else {
            state.status = Some("Импорт прервался. Попробуй добавить файлы ещё раз.".into());
            return;
        };
        let stale = state.last_open > id;
        let play_first = play_first && !stale;
        let found = !paths.is_empty();
        let skipped = || format!("Пропущено файлов с именами вне UTF-8: {unsupported}.");
        let first_opened = paths.first().map(|t| t.path.clone());
        // The worker has already sorted and deduplicated this batch.
        let known: HashSet<_> = state.tracks.iter().map(|t| t.path.as_path()).collect();
        let mut paths = paths;
        paths.retain(|t| !known.contains(t.path.as_path()));
        drop(known);
        let fresh = paths.iter().map(|t| t.path.clone()).collect::<Vec<_>>();
        state.tracks.extend(paths);
        if fresh.is_empty() {
            if stale {
                return;
            }
            if play_first {
                if let Some(target_idx) = first_opened
                    .as_ref()
                    .and_then(|first| state.tracks.iter().position(|track| &track.path == first))
                {
                    drop(state);
                    play_index(&model_result, target_idx);
                    return;
                }
            }
            state.status = Some(if unsupported > 0 {
                skipped()
            } else if found {
                "Эти треки уже есть в очереди".into()
            } else {
                "Поддерживаемые аудиофайлы не найдены. Проверь папку и форматы файлов.".into()
            });
            return;
        }
        if !stale {
            state.status = None;
        }
        state.library_revision += 1;
        let target_index = if play_first {
            first_opened
                .as_ref()
                .and_then(|first| state.tracks.iter().position(|track| &track.path == first))
                .or(Some(0))
        } else if state.current.is_none() && state.pending_play.is_none() && state.last_open <= id {
            Some(0)
        } else {
            None
        };
        drop(state);
        save_session(&model_result);
        if let Some(index) = target_index {
            play_index(&model_result, index);
        } else {
            preload_next_track(&model_result);
            sync_mpris(&model_result);
        }
        if unsupported > 0 && !stale {
            model_result.borrow_mut().status = Some(skipped());
        }
        start_metadata_job(&model_result, fresh);
    });
}

pub(super) fn restore_session(model: &Rc<RefCell<Model>>) {
    let saved = match session::load() {
        Ok(saved) => saved,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => {
            eprintln!("Не удалось восстановить очередь: {error}");
            return;
        }
    };
    let mut state = model.borrow_mut();
    let mut seen = std::collections::HashSet::new();
    let mut paths = Vec::with_capacity(saved.paths.len());
    for path in saved.paths {
        if seen.insert(path.clone()) {
            state.tracks.push(preview_track(path.clone()));
            paths.push(path);
        }
    }
    state.current = saved
        .current_path
        .and_then(|path| state.tracks.iter().position(|track| track.path == path));
    state.play_next = saved.play_next.filter(|path| {
        state.tracks.iter().any(|track| &track.path == path)
            && state
                .current
                .is_none_or(|index| &state.tracks[index].path != path)
    });
    state.shuffle = saved.shuffle;
    state.repeat = saved.repeat.min(2);
    state.online_covers = saved.online_covers;
    state.muted = saved.muted;
    state.appearance = saved.appearance;
    state.volume = saved.volume.clamp(0.0, 100.0);
    state.speed = saved.speed.clamp(0.5, 2.0);
    state.replaygain = saved.replaygain;
    state.library_revision += 1;
    let current_path = state
        .current
        .and_then(|index| state.tracks.get(index))
        .map(|track| track.path.clone());
    drop(state);
    if let Some(path) = current_path {
        if let Some(position) = paths.iter().position(|item| item == &path) {
            paths.swap(0, position);
        }
        start_cover_job(model, path);
    }
    if !paths.is_empty() {
        start_metadata_job(model, paths);
    }
}

pub(super) fn start_metadata_job(model: &Rc<RefCell<Model>>, mut paths: Vec<PathBuf>) {
    let id = {
        let mut state = model.borrow_mut();
        let id = state.job_id();
        // Restores and imports follow queue order. Verify the hint before use.
        let mut hint = state.tracks.len().saturating_sub(paths.len());
        state.metadata_pending.reserve(paths.len());
        paths.retain(|p| {
            let index = hint;
            hint += 1;
            if let std::collections::hash_map::Entry::Vacant(slot) =
                state.metadata_pending.entry(p.clone())
            {
                slot.insert((id, index));
                true
            } else {
                false
            }
        });
        id
    };
    if paths.is_empty() {
        return;
    }
    let (sender, receiver) = async_channel::bounded(64);
    let epoch = model.borrow().import_epoch;
    let weak = Rc::downgrade(model);
    std::thread::spawn(move || {
        for path in paths {
            if sender.is_closed() {
                break;
            }
            let result = if path.is_file() {
                Ok(read_track(path))
            } else {
                Err(path)
            };
            if sender.send_blocking(result).is_err() {
                break;
            }
        }
    });
    glib::MainContext::default().spawn_local(async move {
        let mut deadline = Instant::now() + Duration::from_millis(4);
        while let Ok(result) = receiver.recv().await {
            let Some(model) = weak.upgrade() else { break };
            {
                let mut state = model.borrow_mut();
                if state.import_epoch != epoch {
                    break;
                }
                match result {
                    Ok(track) => {
                        let selected = state
                            .current
                            .and_then(|i| state.tracks.get(i))
                            .filter(|t| t.path == track.path)
                            .map(|t| t.path.clone());
                        let accepted = merge_metadata(&mut state, id, track);
                        drop(state);
                        if let Some(path) = selected.filter(|_| accepted) {
                            start_cover_job(&model, path);
                            start_lyrics_job(&model, false);
                            sync_mpris(&model);
                        }
                    }
                    Err(path) => {
                        if state
                            .metadata_pending
                            .get(&path)
                            .is_some_and(|(job, _)| *job == id)
                        {
                            state.metadata_pending.remove(&path);
                        }
                        drop(state);
                    }
                }
            }
            if Instant::now() >= deadline {
                glib::timeout_future(Duration::from_millis(1)).await;
                deadline = Instant::now() + Duration::from_millis(4);
            }
        }
    });
}

pub(super) fn merge_metadata(state: &mut Model, id: u64, mut track: Track) -> bool {
    let Some(&(job, hint)) = state.metadata_pending.get(&track.path) else {
        return false;
    };
    if job != id {
        return false;
    }
    state.metadata_pending.remove(&track.path);
    let index = Some(hint)
        .filter(|&index| {
            state
                .tracks
                .get(index)
                .is_some_and(|existing| existing.path == track.path)
        })
        .or_else(|| {
            state
                .tracks
                .iter()
                .position(|existing| existing.path == track.path)
        });
    if let Some(index) = index {
        let existing = &mut state.tracks[index];
        track.cover_path = existing.cover_path.take();
        if track.cover_path.is_none() && state.online_covers {
            state.cover_attempted.remove(&track.path);
        }
        if !existing.lyrics.is_empty() {
            track.lyrics = std::mem::take(&mut existing.lyrics);
            track.lyrics_offset_ms = existing.lyrics_offset_ms;
        }
        state.metadata_ready.insert(track.path.clone());
        *existing = track;
        if state.current == Some(index) {
            state.lyrics_revision += 1;
        }
        state.queue_metadata_changed.insert(index);
        state.updates.request();
        return true;
    }
    false
}

/// At most two requests at once; results belong to the file, never to the open view.
pub(super) fn start_lyrics_job(model: &Rc<RefCell<Model>>, retry: bool) {
    let (track, id) = {
        let mut state = model.borrow_mut();
        let Some(path) = state
            .current
            .and_then(|i| state.tracks.get(i))
            .map(|track| track.path.clone())
        else {
            return;
        };
        if retry {
            state.lyrics_results.remove(&path);
        }
        let track = &state.tracks[state.current.unwrap()];
        if !state.metadata_ready.contains(&path)
            || !track.lyrics.is_empty()
            || state.lyrics_pending.contains_key(&path)
            || state.lyrics_results.contains_key(&path)
            || state.lyrics_pending.len() >= 2
        {
            return;
        }
        let track = track.clone();
        let id = state.job_id();
        state.lyrics_pending.insert(path, id);
        state.updates.request();
        (track, id)
    };
    let path = track.path.clone();
    let task = gtk::gio::spawn_blocking(move || online_lyrics(&track));
    let model = Rc::downgrade(model);
    glib::MainContext::default().spawn_local(async move {
        let result = task
            .await
            .unwrap_or_else(|_| Err("Поиск прервался. Нажми «Искать снова».".into()));
        let Some(model) = model.upgrade() else { return };
        let mut state = model.borrow_mut();
        if state.lyrics_pending.get(&path) != Some(&id) {
            return;
        }
        state.lyrics_pending.remove(&path);
        state.updates.request();
        let message = match result {
            Ok((lines, offset)) if !lines.is_empty() => {
                if let Some(track) = state.tracks.iter_mut().find(|track| track.path == path) {
                    if track.lyrics.is_empty() {
                        track.lyrics = lines;
                        track.lyrics_offset_ms = offset;
                        if state
                            .current
                            .and_then(|i| state.tracks.get(i))
                            .is_some_and(|t| t.path == path)
                        {
                            state.lyrics_revision += 1;
                        }
                    }
                }
                "Текст найден".into()
            }
            Ok(_) => "Текст пока не найден. Можно попробовать ещё раз.".into(),
            Err(error) => error,
        };
        state.lyrics_results.insert(path.clone(), message);
        drop(state);
        start_lyrics_job(&model, false);
    });
}

pub(super) fn start_cover_job(model: &Rc<RefCell<Model>>, path: PathBuf) {
    let (title, artist, online, id) = {
        let mut state = model.borrow_mut();
        if state.cover_pending.len() >= 6
            || state.cover_attempted.contains(&path)
            || state.cover_pending.contains_key(&path)
        {
            return;
        }
        let Some(track) = state
            .current
            .and_then(|i| state.tracks.get(i))
            .filter(|t| t.path == path)
            .or_else(|| state.tracks.iter().find(|t| t.path == path))
        else {
            return;
        };
        if track.cover_path.is_some() {
            return;
        }
        let title = track.title.clone();
        let artist = track.artist.clone();
        let online = state.online_covers && state.metadata_ready.contains(&path);
        let id = state.job_id();
        state.cover_pending.insert(path.clone(), id);
        state.cover_attempted.insert(path.clone());
        state.updates.request();
        (title, artist, online, id)
    };
    let source = path.clone();
    let task = gtk::gio::spawn_blocking(move || {
        let local = extract_cover(&source);
        if local.is_some() || !online {
            return (local, false);
        }
        (cover_art::online_cover(&title, &artist), true)
    });
    let model = Rc::downgrade(model);
    glib::MainContext::default().spawn_local(async move {
        let result = task.await;
        let Some(model) = model.upgrade() else { return };
        let mut state = model.borrow_mut();
        if state.cover_pending.get(&path) != Some(&id) {
            return;
        }
        state.cover_pending.remove(&path);
        state.updates.request();
        let Ok((cover, remote)) = result else {
            state.cover_attempted.remove(&path);
            return;
        };
        let allow_online = state.online_covers;
        let retry =
            cover.is_none() && !online && allow_online && state.metadata_ready.contains(&path);
        if let Some(track) = state.tracks.iter_mut().find(|t| t.path == path) {
            if !remote || allow_online {
                track.cover_path = cover;
            }
        }
        if retry {
            state.cover_attempted.remove(&path);
            drop(state);
            start_cover_job(&model, path);
        } else {
            state.cover_attempted.insert(path);
            let waiting = state
                .current
                .and_then(|i| state.tracks.get(i))
                .filter(|t| t.cover_path.is_none() && !state.cover_attempted.contains(&t.path))
                .map(|t| t.path.clone());
            drop(state);
            if let Some(selected) = waiting {
                start_cover_job(&model, selected);
            }
            sync_mpris(&model);
        }
    });
}

pub(super) fn load_manual(model: &Rc<RefCell<Model>>, path: PathBuf, source: PathBuf) {
    let id = {
        let mut state = model.borrow_mut();
        let id = state.job_id();
        state.manual_pending.insert(path.clone(), id);
        id
    };
    let task = gtk::gio::spawn_blocking(move || {
        let text = cache::read_lyrics_file(&source).ok()?;
        let (lines, offset) = library::parse_lyrics_full(&text);
        (!lines.is_empty()).then_some((text, lines, offset))
    });
    let weak = Rc::downgrade(model);
    glib::MainContext::default().spawn_local(async move {
        let result = task.await.ok().flatten();
        let Some(model) = weak.upgrade() else { return };
        let mut state = model.borrow_mut();
        if state.manual_pending.get(&path) != Some(&id) {
            return;
        }
        state.manual_pending.remove(&path);
        state.updates.request();
        let Some((text, lines, offset)) = result else {
            state.status =
                Some("Не удалось прочитать текст. Выбери непустой файл UTF-8 до 4 МиБ.".into());
            return;
        };
        let Some(index) = state.tracks.iter().position(|t| t.path == path) else {
            return;
        };
        let track = &mut state.tracks[index];
        track.lyrics = lines;
        track.lyrics_offset_ms = offset;
        state.lyrics_results.remove(&path);
        state.lyrics_pending.remove(&path);
        if state.current == Some(index) {
            state.lyrics_revision += 1;
        }
        session::save_manual(path, text);
    });
}
