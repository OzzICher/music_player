#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod library;
mod media_tools;
mod youtube;

use eframe::egui;
use rodio::{Decoder, OutputStream, Sink, Source};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

enum PlayerEvent {
    TrackChanged {
        generation: u64,
        path: String,
        duration: f64,
    },
    PlaylistEnded {
        generation: u64,
    },
}

enum UpdateEvent {
    CheckFinished(Result<Option<String>, String>),
    InstallFinished(Result<(), String>),
}
enum YouTubeSearchEvent {
    Finished(Result<Vec<youtube::YouTubeTrack>, String>),
}
enum LibraryImportEvent {
    Finished(library::ImportReport),

    // Завершено перемещение файлов между плейлистами.
    MoveFinished(Vec<(std::path::PathBuf, Result<std::path::PathBuf, String>)>),
}
enum MediaPrepareEvent {
    Finished {
        request_id: u64,
        original_path: String,
        auto_play: bool,
        result: Result<std::path::PathBuf, String>,
        thumbnail_path: Option<std::path::PathBuf>,
    },

    // Новый кадр для анимированной обложки.
    ThumbnailFrameReady {
        thumbnail_id: u64,
        original_path: String,
        frame_index: u64,
        result: Result<std::path::PathBuf, String>,
    },
}

enum UpdateState {
    DisabledInDebug,
    Checking,
    Available(String),
    UpToDate,
    Installing,
    Message(String),
}
#[derive(Clone, Copy)]
enum SoundEvent {
    UpdatesOpened,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftTab {
    MyMusic,
    OnlineSearch,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum OnlineSearchTab {
    YouTube,
    SoundCloudAudius,
}
// Состояние воспроизведения отдельного плейлиста.
#[derive(Default)]
struct PlaylistShuffleState {
    enabled: bool,
    queue: Vec<String>,
}

type PlaylistShuffleMap = Arc<Mutex<std::collections::HashMap<String, PlaylistShuffleState>>>;
// Общие параметры оформления окон приложения.
#[derive(Clone, Copy)]
struct AppWindowStyle {
    corner_radius: egui::Rounding,
    shadow_expand: f32,
    shadow_offset: egui::Vec2,
    shadow_color: egui::Color32,
}

// Стандартное оформление окон.
impl Default for AppWindowStyle {
    fn default() -> Self {
        Self {
            corner_radius: egui::Rounding::ZERO,
            shadow_expand: 10.0,
            shadow_offset: egui::vec2(0.0, 12.0),
            shadow_color: egui::Color32::from_black_alpha(77),
        }
    }
}

struct MusicPlayerApp {
    current_file_path: Option<String>,
    // Композиции, выделенные пользователем в библиотеке.
    selected_library_tracks: Vec<std::path::PathBuf>,
    selection_anchor: Option<std::path::PathBuf>,
    sink: Option<Arc<Sink>>,
    current_position: f64,
    total_duration: f64,
    _stream: OutputStream,
    is_playing: bool,
    music_dir: std::path::PathBuf,
    volume: f32,
    ticker_text: String,
    ticker_event_rx: mpsc::Receiver<String>,
    total_listened: f64,
    track_event_tx: mpsc::Sender<PlayerEvent>,
    track_event_rx: mpsc::Receiver<PlayerEvent>,
    track_generation: Arc<AtomicU64>,
    track_gate: Arc<Mutex<()>>,
    // Отдельный режим перемешивания для каждого плейлиста.
    playlist_shuffle_states: PlaylistShuffleMap,
    update_event_tx: mpsc::Sender<UpdateEvent>,
    update_event_rx: mpsc::Receiver<UpdateEvent>,
    update_state: UpdateState,
    settings_open: bool,
    additional_sounds: bool,
    sound_volume: f32,
    selected_sound_pack: String,
    soundpacks: Vec<String>,
    soundpack_import_message: Option<String>,
    updates_open: bool,
    active_tab: LeftTab,
    // Внутренние вкладки онлайн-поиска.
    online_search_tab: OnlineSearchTab,
    soundcloud_audius_query: String,

    // Онлайн-поиск YouTube
    youtube_search_query: String,
    youtube_search_results: Vec<youtube::YouTubeTrack>,
    youtube_search_loading: bool,
    youtube_search_message: Option<String>,
    selected_youtube_track_id: Option<String>,
    current_online_track: Option<youtube::YouTubeTrack>,
    // Подготовка локальных аудиофайлов.
    media_prepare_event_tx: mpsc::Sender<MediaPrepareEvent>,
    media_prepare_event_rx: mpsc::Receiver<MediaPrepareEvent>,
    // Импорт файлов в музыкальную библиотеку.
    library_import_event_tx: mpsc::Sender<LibraryImportEvent>,
    library_import_event_rx: mpsc::Receiver<LibraryImportEvent>,
    library_import_loading: bool,
    library_import_message: Option<String>,
    media_prepare_request_id: u64,
    media_prepare_loading: bool,
    media_prepare_message: Option<String>,
    current_playback_temp: Option<std::path::PathBuf>,
    // Обложка текущего локального видео.
    // Динамические обложки MP4.
    current_local_thumbnail: Option<egui::TextureHandle>,
    next_local_thumbnail: Option<egui::TextureHandle>,

    thumbnail_request_id: u64,
    thumbnail_loading: bool,
    thumbnail_next_frame_index: u64,

    thumbnail_last_change_time: f64,
    thumbnail_transition_started: Option<f64>,

    thumbnail_was_minimized: bool,
    youtube_search_event_tx: mpsc::Sender<YouTubeSearchEvent>,
    youtube_search_event_rx: mpsc::Receiver<YouTubeSearchEvent>,

    window_style: AppWindowStyle,
}

impl MusicPlayerApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        ensure_default_soundpack();
        let mut fonts = egui::FontDefinitions::default();

        // Шрифты
        if let Ok(font_data) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
            fonts
                .font_data
                .insert("segoe".to_owned(), egui::FontData::from_owned(font_data));
            fonts
                .families
                .get_mut(&egui::FontFamily::Proportional)
                .unwrap()
                .insert(0, "segoe".to_owned());
            fonts
                .families
                .get_mut(&egui::FontFamily::Monospace)
                .unwrap()
                .insert(0, "segoe".to_owned());
        }
        if let Ok(font_data) = std::fs::read("C:\\Windows\\Fonts\\msgothic.ttc") {
            fonts
                .font_data
                .insert("msgothic".to_owned(), egui::FontData::from_owned(font_data));
            fonts
                .families
                .get_mut(&egui::FontFamily::Proportional)
                .unwrap()
                .push("msgothic".to_owned());
            fonts
                .families
                .get_mut(&egui::FontFamily::Monospace)
                .unwrap()
                .push("msgothic".to_owned());
        }
        cc.egui_ctx.set_fonts(fonts);
        // Подключаем асинхронную загрузку изображений.
        egui_extras::install_image_loaders(&cc.egui_ctx);
        // Настраиваем тень окон.
        cc.egui_ctx.style_mut(|style| {
            // Единый стиль: все углы острые.
            style.visuals.window_rounding = egui::Rounding::ZERO;
            style.visuals.menu_rounding = egui::Rounding::ZERO;

            style.visuals.widgets.noninteractive.rounding = egui::Rounding::ZERO;
            style.visuals.widgets.inactive.rounding = egui::Rounding::ZERO;
            style.visuals.widgets.hovered.rounding = egui::Rounding::ZERO;
            style.visuals.widgets.active.rounding = egui::Rounding::ZERO;
            style.visuals.widgets.open.rounding = egui::Rounding::ZERO;

            style.visuals.window_shadow = egui::epaint::Shadow::NONE;
        });

        let _stream = rodio::OutputStreamBuilder::open_default_stream()
            .expect("Не удалось открыть аудио-устройство");

        // Загружаем текст бегущей строки в фоновом потоке.
        let doc_url = "https://docs.google.com/document/d/1OzwXUWevX2lR5hBnWlhTgPY5b12vYJXhVI7bpbp3nLk/export?format=txt";

        let ticker_text = "Загрузка текста...".to_string();

        let (ticker_event_tx, ticker_event_rx) = mpsc::channel();

        std::thread::spawn(move || {
            let result = reqwest::blocking::Client::builder()
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(6))
                .build()
                .and_then(|client| client.get(doc_url).send())
                .and_then(|response| response.error_for_status())
                .and_then(|response| response.text());

            let new_text = match result {
                Ok(text)
                    if !text.trim().is_empty()
                        && !text.to_lowercase().contains("<html")
                        && !text.to_lowercase().contains("<!doctype") =>
                {
                    text.lines()
                        .filter(|line| !line.trim().is_empty())
                        .collect::<Vec<_>>()
                        .join(" • ")
                }

                Ok(_) => "Ошибка: документ недоступен или вернул пустой ответ.".to_string(),

                Err(error) => {
                    eprintln!("Ошибка загрузки бегущей строки: {error}");
                    "Текст временно недоступен • U ARE DREAMING".to_string()
                }
            };

            let _ = ticker_event_tx.send(new_text);
        });

        let (track_event_tx, track_event_rx) = mpsc::channel();
        let track_generation = Arc::new(AtomicU64::new(0));
        let track_gate = Arc::new(Mutex::new(()));
        let (update_event_tx, update_event_rx) = mpsc::channel();
        let (youtube_search_event_tx, youtube_search_event_rx) = mpsc::channel();
        let (media_prepare_event_tx, media_prepare_event_rx) = mpsc::channel();
        let (library_import_event_tx, library_import_event_rx) = mpsc::channel();
        let additional_sounds = load_additional_sounds();
        let sound_volume = load_sound_volume();
        let soundpacks = available_soundpacks();

        let selected_sound_pack = load_selected_sound_pack(&soundpacks);

        let mut app = Self {
            current_file_path: None,
            selected_library_tracks: Vec::new(),
            selection_anchor: None,
            sink: None,
            current_position: 0.0,
            total_duration: 0.0,
            _stream,
            is_playing: false,
            music_dir: dirs::audio_dir().unwrap_or_else(|| std::path::PathBuf::from("C:\\")),
            volume: 1.0,
            ticker_text,
            ticker_event_rx,
            total_listened: 0.0,
            track_event_tx,
            track_event_rx,
            library_import_event_tx,
            library_import_event_rx,
            library_import_loading: false,
            library_import_message: None,
            track_generation,
            track_gate,
            playlist_shuffle_states: Arc::new(Mutex::new(std::collections::HashMap::new())),
            update_event_tx,
            update_event_rx,
            update_state: if cfg!(debug_assertions) {
                UpdateState::DisabledInDebug
            } else {
                UpdateState::Checking
            },
            settings_open: false,
            window_style: AppWindowStyle::default(),
            additional_sounds,
            sound_volume,
            selected_sound_pack,
            soundpacks,
            soundpack_import_message: None,
            updates_open: false,
            active_tab: LeftTab::MyMusic,
            online_search_tab: OnlineSearchTab::YouTube,
            soundcloud_audius_query: String::new(),
            youtube_search_query: String::new(),
            youtube_search_results: Vec::new(),
            youtube_search_loading: false,
            youtube_search_message: None,
            youtube_search_event_tx,
            youtube_search_event_rx,
            selected_youtube_track_id: None,
            current_online_track: None,
            media_prepare_event_tx,
            media_prepare_event_rx,
            media_prepare_request_id: 0,
            media_prepare_loading: false,
            media_prepare_message: None,
            current_playback_temp: None,
            current_local_thumbnail: None,
            next_local_thumbnail: None,

            thumbnail_request_id: 0,
            thumbnail_loading: false,
            thumbnail_next_frame_index: 1,

            thumbnail_last_change_time: 0.0,
            thumbnail_transition_started: None,

            thumbnail_was_minimized: false,
        };

        // В обычной (release) версии проверяем обновления не чаще одного раза в сутки.
        if !cfg!(debug_assertions) && should_check_updates_today() {
            app.start_update_check();
        } else if !cfg!(debug_assertions) {
            app.update_state = UpdateState::Message(
                "Сегодня проверка уже выполнялась. Можно проверить вручную.".to_string(),
            );
        }

        app
    }

    fn start_library_import(
        &mut self,
        sources: Vec<std::path::PathBuf>,
        destination: std::path::PathBuf,
    ) {
        if sources.is_empty() {
            return;
        }

        if self.library_import_loading {
            self.library_import_message =
                Some("Дождитесь окончания предыдущего импорта.".to_string());
            return;
        }

        self.library_import_loading = true;
        self.library_import_message = None;

        let tx = self.library_import_event_tx.clone();

        // Копирование выполняется в отдельном потоке.
        std::thread::spawn(move || {
            let report = library::copy_files_into_folder(sources, destination);

            let _ = tx.send(LibraryImportEvent::Finished(report));
        });
    }
    fn start_library_move(
        &mut self,
        sources: Vec<std::path::PathBuf>,
        destination: std::path::PathBuf,
    ) {
        if sources.is_empty() {
            return;
        }

        if self.library_import_loading {
            self.library_import_message =
                Some("Дождитесь завершения предыдущей операции.".to_string());
            return;
        }
        self.library_import_loading = true;
        self.library_import_message = None;

        let tx = self.library_import_event_tx.clone();

        // Файлы перемещаются в отдельном потоке.
        std::thread::spawn(move || {
            let results = sources
                .into_iter()
                .map(|source| {
                    let result = library::move_file_into_folder(&source, &destination);

                    (source, result)
                })
                .collect();

            let _ = tx.send(LibraryImportEvent::MoveFinished(results));
        });
    }

    fn start_youtube_search(&mut self) {
        let query = self.youtube_search_query.trim().to_string();

        if query.is_empty() || self.youtube_search_loading {
            return;
        }

        // Очищаем предыдущие результаты.
        self.youtube_search_results.clear();
        self.selected_youtube_track_id = None;
        self.youtube_search_message = None;
        self.youtube_search_loading = true;

        // Находим yt-dlp в пользовательской папке приложения.
        let app_data = match std::env::var_os("APPDATA") {
            Some(path) => std::path::PathBuf::from(path),
            None => {
                self.youtube_search_loading = false;
                self.youtube_search_message = Some("Не удалось найти папку AppData.".to_string());
                return;
            }
        };

        let yt_dlp_path = app_data
            .join("music_player")
            .join("tools")
            .join("yt-dlp.exe");

        let tx = self.youtube_search_event_tx.clone();

        // Выполняем поиск в отдельном потоке,
        // чтобы интерфейс не зависал.
        std::thread::spawn(move || {
            let result = youtube::search_youtube(&query, 5, &yt_dlp_path);

            let _ = tx.send(YouTubeSearchEvent::Finished(result));
        });
    }

    fn start_update_check(&mut self) {
        if cfg!(debug_assertions) {
            self.update_state = UpdateState::DisabledInDebug;
            return;
        }

        self.update_state = UpdateState::Checking;
        let tx = self.update_event_tx.clone();
        std::thread::spawn(move || {
            let result = check_for_update();
            let _ = tx.send(UpdateEvent::CheckFinished(result));
        });
    }

    fn start_update_install(&mut self) {
        if cfg!(debug_assertions) {
            self.update_state = UpdateState::DisabledInDebug;
            return;
        }

        self.update_state = UpdateState::Installing;
        let tx = self.update_event_tx.clone();
        std::thread::spawn(move || {
            let result = install_update();
            let _ = tx.send(UpdateEvent::InstallFinished(result));
        });
    }

    fn play_sound(&self, event: SoundEvent) {
        // Обычное воспроизведение учитывает настройку пользователя.
        if !self.additional_sounds {
            return;
        }

        self.play_sound_file(event);
    }

    // Предпрослушивание работает даже при выключенных доп. звуках.
    fn preview_sound(&self, event: SoundEvent) {
        self.play_sound_file(event);
    }

    // Общая функция воспроизведения звука.
    fn play_sound_file(&self, event: SoundEvent) {
        let file_name = match event {
            SoundEvent::UpdatesOpened => "pda.mp3",
        };

        let Some(soundpacks_path) = soundpacks_dir() else {
            return;
        };

        let sound_path = soundpacks_path
            .join(&self.selected_sound_pack)
            .join(file_name);

        if !sound_path.is_file() {
            return;
        }

        let audio_data = match std::fs::read(&sound_path) {
            Ok(data) => data,
            Err(error) => {
                eprintln!("Ошибка загрузки звука: {error}");
                return;
            }
        };

        let cursor = std::io::Cursor::new(audio_data);

        let source = match Decoder::new_mp3(cursor) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("Ошибка декодирования звука: {error}");
                return;
            }
        };

        let sound_sink = Sink::connect_new(self._stream.mixer());

        // Используем громкость из настроек.
        sound_sink.set_volume(self.sound_volume);

        sound_sink.append(source);
        sound_sink.detach();
    }

    fn load_and_play(&mut self, path: String, auto_play: bool) {
        // Каждая новая команда отменяет устаревшие результаты
        // предыдущих конвертаций.
        self.media_prepare_request_id = self.media_prepare_request_id.wrapping_add(1);

        let request_id = self.media_prepare_request_id;

        self.media_prepare_loading = false;
        self.media_prepare_message = None;

        let is_mp4 = std::path::Path::new(&path)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"));

        if is_mp4 {
            self.media_prepare_loading = true;

            let tx = self.media_prepare_event_tx.clone();

            // FFmpeg работает в отдельном потоке.
            // Существующая музыка продолжает играть во время подготовки.
            std::thread::spawn(move || {
                let input_path = std::path::Path::new(&path);

                // Обложка — дополнительная функция.
                // Если её не получилось получить, аудио всё равно конвертируем.
                let thumbnail_path = media_tools::extract_video_thumbnail(input_path).ok();

                let result = media_tools::convert_to_wav(input_path);

                let _ = tx.send(MediaPrepareEvent::Finished {
                    request_id,
                    original_path: path,
                    auto_play,
                    result,
                    thumbnail_path,
                });
            });

            return;
        }

        // Остальные форматы открываем обычным способом.
        let playback_path = std::path::PathBuf::from(&path);

        self.load_prepared_and_play(path, playback_path, None, auto_play);
    }

    // Запускает уже подготовленный аудиофайл.
    fn load_prepared_and_play(
        &mut self,
        original_path: String,
        playback_path: std::path::PathBuf,
        temp_path: Option<std::path::PathBuf>,
        auto_play: bool,
    ) {
        let was_converted = temp_path.is_some();
        let file = match std::fs::File::open(&playback_path) {
            Ok(file) => file,
            Err(error) => {
                if let Some(path) = temp_path {
                    let _ = std::fs::remove_file(path);
                }

                self.media_prepare_message = Some(format!("Ошибка открытия аудио: {error}"));
                return;
            }
        };

        let len = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);

        let is_m4a = playback_path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("m4a"));

        let mut decoder_builder = Decoder::builder()
            .with_data(file)
            .with_byte_len(len)
            .with_seekable(true);

        if is_m4a {
            decoder_builder = decoder_builder.with_mime_type("audio/mp4");
        }

        let source = match decoder_builder.build() {
            Ok(source) => source,
            Err(error) => {
                if let Some(path) = temp_path {
                    let _ = std::fs::remove_file(path);
                }

                self.media_prepare_message = Some(format!("Ошибка декодирования: {error}"));
                return;
            }
        };

        let duration = source
            .total_duration()
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);

        // Останавливаем старый трек только после успешной подготовки
        // нового.
        let generation;

        {
            let _guard = self.track_gate.lock().unwrap();

            generation = self.track_generation.fetch_add(1, Ordering::SeqCst) + 1;

            if let Some(sink) = &self.sink {
                sink.stop();
            }
        }

        // Убираем временный WAV предыдущей композиции.
        if let Some(old_temp) = self.current_playback_temp.take() {
            let _ = std::fs::remove_file(old_temp);
        }

        self.current_playback_temp = temp_path;
        self.current_online_track = None;
        // При успешной загрузке обычного локального файла
        // старая обложка от предыдущего MP4 больше не нужна.
        self.current_local_thumbnail = None;
        // Начинаем новую последовательность кадров.
        self.thumbnail_request_id = self.thumbnail_request_id.wrapping_add(1);

        self.thumbnail_loading = false;
        self.next_local_thumbnail = None;

        self.thumbnail_next_frame_index = 1;
        self.thumbnail_transition_started = None;
        self.thumbnail_last_change_time = 0.0;
        self.media_prepare_message = if was_converted {
            Some(if auto_play {
                "Готово! Аудио подготовлено и воспроизводится.".to_string()
            } else {
                "Конвертация завершена! Нажми Play, чтобы слушать.".to_string()
            })
        } else {
            None
        };

        self.total_duration = duration;

        let sink = Sink::connect_new(self._stream.mixer());
        sink.set_volume(self.volume);
        sink.append(source);

        if auto_play {
            sink.play();
            self.is_playing = true;
        } else {
            sink.pause();
            self.is_playing = false;
        }

        let sink = Arc::new(sink);
        self.sink = Some(Arc::clone(&sink));

        // В интерфейсе сохраняется путь к исходному файлу,
        // а не к временному WAV.
        self.current_file_path = Some(original_path.clone());
        // Если пользователь вручную выбрал трек,
        // удаляем его из случайной очереди этого плейлиста.
        if let Some(parent) = std::path::Path::new(&original_path).parent() {
            let folder_key = parent.to_string_lossy().to_string();

            if let Ok(mut states) = self.playlist_shuffle_states.lock() {
                if let Some(state) = states.get_mut(&folder_key) {
                    state.queue.retain(|path| path != &original_path);
                }
            }
        }
        self.current_position = 0.0;

        self.start_auto_next_worker(sink, original_path, generation);
    }

    // Перемотка текущего трека на указанное количество секунд.
    // Положительное значение перематывает вперёд, отрицательное — назад.
    fn seek_by(&mut self, seconds: f64) {
        let Some(sink) = self.sink.as_ref() else {
            return;
        };

        if sink.empty() {
            return;
        }

        let current_position = sink.get_pos().as_secs_f64();
        let mut target_position = (current_position + seconds).max(0.0);

        // Если длительность известна, не позволяем перемотать за конец трека.
        if self.total_duration > 0.0 {
            target_position = target_position.min(self.total_duration);
        }

        if sink
            .try_seek(Duration::from_secs_f64(target_position))
            .is_ok()
        {
            self.current_position = target_position;
        }
    }

    fn start_auto_next_worker(&self, sink: Arc<Sink>, current_path: String, generation: u64) {
        let Some(parent_dir) = std::path::Path::new(&current_path)
            .parent()
            .map(|path| path.to_path_buf())
        else {
            return;
        };

        let files = playlist_audio_files(&parent_dir);

        let Some(initial_index) = files.iter().position(|path| path == &current_path) else {
            return;
        };

        let folder_key = parent_dir.to_string_lossy().to_string();

        let generation_counter = Arc::clone(&self.track_generation);
        let track_gate = Arc::clone(&self.track_gate);
        let shuffle_states = Arc::clone(&self.playlist_shuffle_states);
        let event_tx = self.track_event_tx.clone();

        std::thread::spawn(move || {
            let mut current_path = current_path;
            let mut sequential_index = initial_index;

            loop {
                if generation_counter.load(Ordering::SeqCst) != generation {
                    return;
                }

                // Дожидаемся окончания текущей композиции.
                sink.sleep_until_end();

                if generation_counter.load(Ordering::SeqCst) != generation {
                    return;
                }

                let mut next_loaded = false;

                // Если один файл повреждён, пробуем остальные.
                for _ in 0..files.len() {
                    let next_path = {
                        let mut states = match shuffle_states.lock() {
                            Ok(states) => states,
                            Err(_) => return,
                        };

                        let state = states.entry(folder_key.clone()).or_default();

                        if state.enabled {
                            // Убираем отсутствующие файлы и текущую композицию.
                            state.queue.retain(|candidate| {
                                files.contains(candidate) && candidate != &current_path
                            });

                            // Если случайная очередь закончилась,
                            // начинаем новый цикл без немедленного повтора.
                            if state.queue.is_empty() {
                                let mut candidates: Vec<String> = files
                                    .iter()
                                    .filter(|candidate| candidate.as_str() != current_path.as_str())
                                    .cloned()
                                    .collect();

                                // Для плейлиста из одного файла
                                // разрешаем повтор этого файла.
                                if candidates.is_empty() {
                                    candidates = files.clone();
                                }

                                shuffle_playlist_paths(&mut candidates);
                                state.queue = candidates;
                            }

                            if state.queue.is_empty() {
                                None
                            } else {
                                Some(state.queue.remove(0))
                            }
                        } else {
                            // Выключили перемешивание:
                            // возвращаемся к сортированному порядку
                            // после текущей композиции.
                            state.queue.clear();

                            sequential_index = (sequential_index + 1) % files.len();

                            Some(files[sequential_index].clone())
                        }
                    };

                    let Some(next_path) = next_path else {
                        continue;
                    };

                    let file = match std::fs::File::open(&next_path) {
                        Ok(file) => file,
                        Err(_) => continue,
                    };

                    let len = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);

                    let source = match Decoder::builder()
                        .with_data(file)
                        .with_byte_len(len)
                        .with_seekable(true)
                        .build()
                    {
                        Ok(source) => source,
                        Err(_) => continue,
                    };

                    let duration = source
                        .total_duration()
                        .map(|duration| duration.as_secs_f64())
                        .unwrap_or(0.0);

                    {
                        // Не позволяем старому потоку добавить трек
                        // после ручного выбора другой композиции.
                        let _guard = track_gate.lock().unwrap();

                        if generation_counter.load(Ordering::SeqCst) != generation {
                            return;
                        }

                        sink.append(source);

                        let _ = event_tx.send(PlayerEvent::TrackChanged {
                            generation,
                            path: next_path.clone(),
                            duration,
                        });
                    }

                    current_path = next_path;

                    if let Some(index) = files.iter().position(|path| path == &current_path) {
                        sequential_index = index;
                    }

                    next_loaded = true;
                    break;
                }

                if !next_loaded {
                    let _ = event_tx.send(PlayerEvent::PlaylistEnded { generation });

                    return;
                }
            }
        });
    }
}

// Конфигурация GitHub Releases. Для обновления в Release нужно прикреплять ZIP,
// внутри которого music_player.exe лежит в корне архива.
fn build_github_updater() -> Result<self_update::backends::github::Update, String> {
    let mut builder = self_update::backends::github::Update::configure();
    builder
        .repo_owner("OzzICher")
        .repo_name("music_player-releases")
        .bin_name("music_player")
        .bin_path_in_archive("music_player.exe")
        .current_version(env!("CARGO_PKG_VERSION"))
        .check_install_path_writable(true)
        .no_confirm(true)
        .show_output(false)
        .timeout(Duration::from_secs(120))
        .retries(2);

    builder.build().map_err(|error| error.to_string())
}

fn check_for_update() -> Result<Option<String>, String> {
    let updater = build_github_updater()?;
    let available = updater
        .is_update_available()
        .map_err(|error| error.to_string())?;

    Ok(available.map(|release| release.version().to_string()))
}

fn install_update() -> Result<(), String> {
    let updater = build_github_updater()?;
    let status = updater.update().map_err(|error| error.to_string())?;

    if status.is_updated() {
        // После замены exe запускаем новую версию и закрываем старый процесс.
        self_update::restart::restart().map_err(|error| error.to_string())?;
    }

    Ok(())
}

fn should_check_updates_today() -> bool {
    let Some(mut config_dir) = dirs::config_dir() else {
        return true;
    };

    config_dir.push("music_player");
    if std::fs::create_dir_all(&config_dir).is_err() {
        return true;
    }

    let stamp_path = config_dir.join("last_update_check.txt");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    if let Ok(contents) = std::fs::read_to_string(&stamp_path) {
        if let Ok(last_check) = contents.trim().parse::<u64>() {
            if now.saturating_sub(last_check) < 24 * 60 * 60 {
                return false;
            }
        }
    }

    let _ = std::fs::write(stamp_path, now.to_string());
    true
}

fn user_settings_path() -> Option<std::path::PathBuf> {
    let mut path = dirs::config_dir()?;
    path.push("music_player");
    path.push("settings.txt");
    Some(path)
}

// Возвращает путь к папке со всеми звуковыми наборами.
fn soundpacks_dir() -> Option<std::path::PathBuf> {
    let mut path = dirs::config_dir()?;
    path.push("music_player");
    path.push("soundpacks");
    Some(path)
}

// Создаёт встроенный набор Default при первом запуске.
fn ensure_default_soundpack() {
    let Some(soundpacks_path) = soundpacks_dir() else {
        eprintln!("Не удалось определить папку AppData.");
        return;
    };

    let default_path = soundpacks_path.join("Default");

    // Создаём папку, если её ещё нет.
    if let Err(error) = std::fs::create_dir_all(&default_path) {
        eprintln!("Не удалось создать Default: {error}");
        return;
    }

    let pda_path = default_path.join("pda.mp3");

    // Копируем встроенный звук только при отсутствии файла.
    if !pda_path.exists() {
        let embedded_sound = include_bytes!("../assets/pda.mp3");

        if let Err(error) = std::fs::write(&pda_path, embedded_sound) {
            eprintln!("Не удалось установить звук КПК: {error}");
        }
    }
}

// Получаем список всех доступных звуковых наборов.
fn available_soundpacks() -> Vec<String> {
    let Some(path) = soundpacks_dir() else {
        return vec!["Default".to_string()];
    };

    let mut packs = Vec::new();

    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.filter_map(|e| e.ok()) {
            if entry.path().is_dir() {
                if let Some(name) = entry.file_name().to_str() {
                    packs.push(name.to_string());
                }
            }
        }
    }

    // Сортируем названия по алфавиту.
    packs.sort_by_key(|name| name.to_lowercase());

    if !packs.iter().any(|name| name == "Default") {
        packs.push("Default".to_string());
    }

    packs
}

fn import_soundpack_zip(zip_path: &std::path::Path) -> Result<String, String> {
    const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
    const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;
    const MAX_ENTRIES: usize = 64;

    // Имена файлов, которые понимает наша звуковая система.
    // Некоторые из них пока ещё не подключены к событиям.
    const ALLOWED_FILES: &[&str] = &[
        "pda.mp3",
        "play.mp3",
        "pause.mp3",
        "next.mp3",
        "previous.mp3",
        "update_available.mp3",
        "update_installed.mp3",
        "startup.mp3",
    ];

    // Получаем название набора из имени ZIP.
    let raw_name = zip_path
        .file_stem()
        .and_then(|name| name.to_str())
        .ok_or("Не удалось определить название набора.")?;

    let pack_name = raw_name
        .trim()
        .trim_end_matches(|c| c == ' ' || c == '.')
        .to_string();

    // Проверяем название, чтобы оно было безопасным для Windows.
    if pack_name.is_empty()
        || pack_name.chars().count() > 40
        || pack_name.starts_with('.')
        || !pack_name
            .chars()
            .all(|c| c.is_alphanumeric() || c == ' ' || c == '_' || c == '-' || c == '.')
    {
        return Err("Название набора содержит недопустимые символы.".to_string());
    }

    let upper_name = pack_name.to_ascii_uppercase();

    let reserved_name = matches!(upper_name.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ["COM", "LPT"].iter().any(|prefix| {
            upper_name.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(suffix, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9")
            })
        });

    if reserved_name {
        return Err("Это название зарезервировано Windows.".to_string());
    }

    // Получаем папку со всеми наборами.
    let base_dir = soundpacks_dir().ok_or("Не удалось определить папку AppData.")?;

    std::fs::create_dir_all(&base_dir)
        .map_err(|e| format!("Не удалось создать папку наборов: {e}"))?;

    let final_dir = base_dir.join(&pack_name);

    // Запрещаем перезапись существующего набора.
    if final_dir.exists() {
        return Err(format!("Набор «{pack_name}» уже существует."));
    }

    // Временная папка. В неё попадут файлы до завершения импорта.
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();

    let staging_dir = base_dir.join(format!(".import-{}-{}", std::process::id(), nonce));

    std::fs::create_dir(&staging_dir)
        .map_err(|e| format!("Не удалось создать временную папку: {e}"))?;

    // Весь импорт выполняем во временной папке.
    let import_result = (|| -> Result<usize, String> {
        let archive_file =
            std::fs::File::open(zip_path).map_err(|e| format!("Не удалось открыть ZIP: {e}"))?;

        let mut archive = zip::ZipArchive::new(archive_file)
            .map_err(|e| format!("Повреждённый или неподдерживаемый ZIP: {e}"))?;

        if archive.is_empty() {
            return Err("ZIP-архив пуст.".to_string());
        }

        if archive.len() > MAX_ENTRIES {
            return Err("В архиве слишком много файлов.".to_string());
        }

        let mut imported_count = 0usize;
        let mut total_bytes = 0u64;

        let mut seen_files = std::collections::HashSet::new();

        // Запоминаем структуру ZIP:
        // файлы должны находиться в корне или в одной общей папке.
        let mut archive_layout: Option<bool> = None;
        let mut wrapper_folder: Option<String> = None;

        for index in 0..archive.len() {
            let entry = archive
                .by_index(index)
                .map_err(|e| format!("Ошибка чтения записи ZIP: {e}"))?;

            // Символические ссылки запрещены.
            if entry.is_symlink() {
                return Err("Архив содержит запрещённую символическую ссылку.".to_string());
            }

            // Проверяем безопасность пути ещё до работы с файлом.
            let entry_path = entry
                .enclosed_name()
                .ok_or("В архиве обнаружен небезопасный путь.")?;

            // Папки не распаковываем.
            if entry.is_dir() {
                continue;
            }

            if !entry.is_file() {
                return Err("Архив содержит неподдерживаемый тип записи.".to_string());
            }

            let file_name = entry_path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or("Не удалось прочитать имя файла.")?;

            let normalized_name = file_name.to_ascii_lowercase();

            // Неизвестные файлы просто пропускаем.
            if !ALLOWED_FILES.contains(&normalized_name.as_str()) {
                continue;
            }

            // Разрешаем только корень ZIP или одну общую папку.
            let depth = entry_path.components().count();

            match depth {
                1 => {
                    if archive_layout == Some(true) {
                        return Err("В архиве смешаны разные структуры папок.".to_string());
                    }

                    archive_layout = Some(false);
                }

                2 => {
                    if archive_layout == Some(false) {
                        return Err("В архиве смешаны разные структуры папок.".to_string());
                    }

                    archive_layout = Some(true);

                    let root = entry_path
                        .parent()
                        .and_then(|p| p.file_name())
                        .and_then(|name| name.to_str())
                        .ok_or("Некорректная структура папок в ZIP.")?;

                    if wrapper_folder
                        .as_deref()
                        .is_some_and(|previous| previous != root)
                    {
                        return Err("В архиве найдено несколько корневых папок.".to_string());
                    }

                    wrapper_folder = Some(root.to_string());
                }

                _ => {
                    return Err(
                        "Звуки должны лежать в корне архива или одной общей папке.".to_string()
                    );
                }
            }

            if entry.encrypted() {
                return Err("Зашифрованные файлы не поддерживаются.".to_string());
            }

            // Проверяем размер до распаковки.
            if entry.size() > MAX_FILE_BYTES {
                return Err(format!("Файл {file_name} слишком большой."));
            }

            if seen_files.contains(&normalized_name) {
                return Err(format!(
                    "Файл {file_name} встречается в архиве несколько раз."
                ));
            }

            // Не позволяем распаковать слишком много данных.
            let mut data = Vec::new();

            let mut limited_reader = entry.take(MAX_FILE_BYTES + 1);

            limited_reader
                .read_to_end(&mut data)
                .map_err(|e| format!("Ошибка чтения {file_name}: {e}"))?;

            if data.len() as u64 > MAX_FILE_BYTES {
                return Err(format!("Файл {file_name} превышает лимит размера."));
            }

            total_bytes += data.len() as u64;

            if total_bytes > MAX_TOTAL_BYTES {
                return Err("Общий размер звукового набора превышает 50 МБ.".to_string());
            }

            // Проверяем, что файл действительно можно декодировать как MP3.
            Decoder::new_mp3(std::io::Cursor::new(data.clone()))
                .map_err(|e| format!("{file_name} не является корректным MP3: {e}"))?;

            // Записываем файл под стандартным именем.
            let destination = staging_dir.join(&normalized_name);

            std::fs::write(&destination, &data)
                .map_err(|e| format!("Не удалось сохранить {file_name}: {e}"))?;

            seen_files.insert(normalized_name);
            imported_count += 1;
        }

        if imported_count == 0 {
            return Err("В архиве нет поддерживаемых MP3-файлов.".to_string());
        }

        Ok(imported_count)
    })();

    // Если импорт не удался, удаляем временную папку.
    match import_result {
        Ok(_count) => {
            std::fs::rename(&staging_dir, &final_dir).map_err(|e| {
                let _ = std::fs::remove_dir_all(&staging_dir);
                format!("Не удалось установить набор: {e}")
            })?;

            Ok(pack_name)
        }

        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging_dir);
            Err(error)
        }
    }
}

fn export_soundpack_zip(pack_name: &str, zip_path: &std::path::Path) -> Result<usize, String> {
    const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
    const MAX_TOTAL_BYTES: u64 = 50 * 1024 * 1024;

    // Только поддерживаемые звуковые файлы.
    const ALLOWED_FILES: &[&str] = &[
        "pda.mp3",
        "play.mp3",
        "pause.mp3",
        "next.mp3",
        "previous.mp3",
        "update_available.mp3",
        "update_installed.mp3",
        "startup.mp3",
    ];

    // Проверяем название набора.
    let mut components = std::path::Path::new(pack_name).components();

    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err("Некорректное название набора.".to_string());
    }

    // Находим папку выбранного набора.
    let base_dir = soundpacks_dir().ok_or("Не удалось определить папку звуковых наборов.")?;

    let pack_dir = base_dir.join(pack_name);

    if !pack_dir.is_dir() {
        return Err("Папка звукового набора не найдена.".to_string());
    }

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total_bytes = 0u64;

    // Собираем только известные MP3-файлы.
    for file_name in ALLOWED_FILES {
        let source_path = pack_dir.join(file_name);

        let metadata = match std::fs::symlink_metadata(&source_path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Err(error) => {
                return Err(format!("Ошибка чтения файла: {error}"));
            }
        };

        // Не экспортируем символические ссылки.
        if metadata.file_type().is_symlink() {
            return Err(format!("Файл {file_name} является ссылкой."));
        }

        if !metadata.is_file() {
            continue;
        }

        if metadata.len() > MAX_FILE_BYTES {
            return Err(format!("Файл {file_name} слишком большой."));
        }

        let data = std::fs::read(&source_path)
            .map_err(|e| format!("Не удалось прочитать {file_name}: {e}"))?;

        total_bytes += data.len() as u64;

        if total_bytes > MAX_TOTAL_BYTES {
            return Err("Общий размер набора превышает 50 МБ.".to_string());
        }

        // Проверяем, что содержимое действительно является MP3.
        Decoder::new_mp3(std::io::Cursor::new(data.clone()))
            .map_err(|e| format!("Некорректный MP3-файл {file_name}: {e}"))?;

        files.push((file_name.to_string(), data));
    }

    if files.is_empty() {
        return Err("В наборе нет доступных звуков для экспорта.".to_string());
    }

    // Создаём ZIP.
    let output_file =
        std::fs::File::create(zip_path).map_err(|e| format!("Не удалось создать ZIP: {e}"))?;

    let mut archive = zip::ZipWriter::new(output_file);

    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

    for (name, data) in &files {
        archive
            .start_file(name, options)
            .map_err(|e| format!("Ошибка создания ZIP: {e}"))?;

        archive
            .write_all(data)
            .map_err(|e| format!("Ошибка записи {name}: {e}"))?;
    }

    archive
        .finish()
        .map_err(|e| format!("Не удалось завершить ZIP: {e}"))?;

    Ok(files.len())
}

// Загружаем последний выбранный набор.
fn load_selected_sound_pack(available: &[String]) -> String {
    let selected = user_settings_path()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|contents| {
            contents.lines().find_map(|line| {
                line.strip_prefix("sound_pack=")
                    .map(|value| value.trim().to_string())
            })
        })
        .unwrap_or_else(|| "Default".to_string());

    // Не используем сохранённый набор, если его папки больше нет.
    if available.contains(&selected) {
        selected
    } else {
        "Default".to_string()
    }
}

// Загружаем сохранённое значение.
fn load_additional_sounds() -> bool {
    let Some(path) = user_settings_path() else {
        return true;
    };

    let Ok(contents) = std::fs::read_to_string(path) else {
        return true;
    };

    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("additional_sounds=") {
            return value.trim() != "false";
        }
    }

    // По умолчанию дополнительные звуки включены.
    true
}

fn load_sound_volume() -> f32 {
    let Some(path) = user_settings_path() else {
        return 0.10;
    };

    let Ok(contents) = std::fs::read_to_string(path) else {
        return 0.10;
    };

    for line in contents.lines() {
        if let Some(value) = line.strip_prefix("sound_volume=") {
            if let Ok(volume) = value.trim().parse::<f32>() {
                return volume.clamp(0.0, 1.0);
            }
        }
    }

    // Громкость по умолчанию — 10%.
    0.10
}

// Универсальное сохранение отдельного параметра.
fn save_setting_value(key: &str, value: &str) {
    let Some(path) = user_settings_path() else {
        return;
    };

    if let Some(parent) = path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            eprintln!("Ошибка создания папки настроек: {error}");
            return;
        }
    }

    // Читаем уже существующие настройки.
    let prefix = format!("{key}=");

    let mut lines: Vec<String> = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.starts_with(&prefix))
        .map(str::to_string)
        .collect();

    // Обновляем только нужную строку.
    lines.push(format!("{key}={value}"));

    let mut contents = lines.join("\n");
    contents.push('\n');

    if let Err(error) = std::fs::write(path, contents) {
        eprintln!("Ошибка сохранения настроек: {error}");
    }
}

// Сохранение переключателя дополнительных звуков.
fn save_additional_sounds(enabled: bool) {
    save_setting_value("additional_sounds", if enabled { "true" } else { "false" });
}

// Сохранение выбранного набора.
fn save_selected_sound_pack(name: &str) {
    save_setting_value("sound_pack", name);
}

/// Загружает JPEG-кадр в текстуру egui.
fn load_video_frame_texture(
    ctx: &egui::Context,
    path: &std::path::Path,
    texture_name: String,
) -> Option<egui::TextureHandle> {
    let image = image::open(path).ok()?;
    let rgba = image.to_rgba8();

    let size = [rgba.width() as usize, rgba.height() as usize];

    if size[0] == 0 || size[1] == 0 {
        return None;
    }

    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());

    Some(ctx.load_texture(texture_name, color_image, egui::TextureOptions::LINEAR))
}

/// Рисует кадр с сохранением пропорций и заданной прозрачностью.
fn paint_video_frame(ui: &egui::Ui, rect: egui::Rect, texture: &egui::TextureHandle, opacity: f32) {
    let image_size = texture.size_vec2();

    if image_size.x <= 0.0 || image_size.y <= 0.0 {
        return;
    }

    let scale = (rect.width() / image_size.x).min(rect.height() / image_size.y);

    let fitted_size = image_size * scale;

    let image_rect = egui::Rect::from_center_size(rect.center(), fitted_size);

    ui.painter().image(
        texture.id(),
        image_rect,
        egui::Rect::from_min_max(egui::Pos2::new(0.0, 0.0), egui::Pos2::new(1.0, 1.0)),
        egui::Color32::from_white_alpha((opacity.clamp(0.0, 1.0) * 255.0) as u8),
    );
}

/// Собирает аудиофайлы непосредственно из указанной папки.

/// Рекурсивно собирает поддерживаемые аудиофайлы.
fn collect_playlist_files(folder: &std::path::Path, files: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };

    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();

    entries.sort_by_key(|entry| entry.file_name().to_string_lossy().to_lowercase());

    for entry in entries {
        let path = entry.path();

        let Ok(file_type) = entry.file_type() else {
            continue;
        };

        // Входим во вложенные папки.
        if file_type.is_dir() {
            collect_playlist_files(&path, files);
            continue;
        }

        if !file_type.is_file() {
            continue;
        }

        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("")
            .to_lowercase();

        if matches!(
            extension.as_str(),
            "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4"
        ) {
            files.push(path.to_string_lossy().to_string());
        }
    }
}

/// Собирает аудиофайлы из всей структуры плейлиста.
fn playlist_audio_files(folder: &std::path::Path) -> Vec<String> {
    let mut files = Vec::new();

    collect_playlist_files(folder, &mut files);

    files.sort_by_key(|path| path.to_lowercase());

    files
}

/// Перемешивает список без дополнительных библиотек.
fn shuffle_playlist_paths(paths: &mut [String]) {
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;

    seed ^= std::process::id() as u64;

    if seed == 0 {
        seed = 0x9E3779B97F4A7C15;
    }

    // Алгоритм Fisher-Yates.
    for index in (1..paths.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;

        let swap_index = (seed % (index as u64 + 1)) as usize;
        paths.swap(index, swap_index);
    }
}

/// Выбирает первый трек при нажатии «Играть».
fn take_playlist_start(
    folder: &std::path::Path,
    shuffle_states: &PlaylistShuffleMap,
) -> Option<String> {
    let mut files = playlist_audio_files(folder);

    if files.is_empty() {
        return None;
    }

    let folder_key = folder.to_string_lossy().to_string();
    let mut states = shuffle_states.lock().unwrap();

    let state = states.entry(folder_key).or_default();

    if state.enabled {
        // При явном запуске создаём новый случайный порядок.
        state.queue = files;
        shuffle_playlist_paths(&mut state.queue);

        if !state.queue.is_empty() {
            Some(state.queue.remove(0))
        } else {
            None
        }
    } else {
        state.queue.clear();
        Some(files.remove(0))
    }
}

/// Включает или выключает перемешивание выбранной папки.
fn toggle_playlist_shuffle(
    folder: &std::path::Path,
    current_file: Option<&str>,
    shuffle_states: &PlaylistShuffleMap,
) {
    let folder_key = folder.to_string_lossy().to_string();

    let current_in_folder = current_file.and_then(|current| {
        let current_path = std::path::Path::new(current);

        if current_path.starts_with(folder) {
            Some(current.to_string())
        } else {
            None
        }
    });

    let mut files = playlist_audio_files(folder);
    let mut states = shuffle_states.lock().unwrap();

    let state = states.entry(folder_key).or_default();

    state.enabled = !state.enabled;
    state.queue.clear();

    if state.enabled {
        // Уже воспроизводимый трек повторно в очередь не добавляем.
        if let Some(current) = current_in_folder {
            files.retain(|path| path != &current);
        }

        shuffle_playlist_paths(&mut files);
        state.queue = files;
    }
}

/// Компактная кнопка управления плейлистом.

fn playlist_icon_button(ui: &mut egui::Ui, shuffle_icon: bool, active: bool) -> egui::Response {
    // Сохраняем прежний размер области нажатия.
    let response = ui.add_sized(
        egui::vec2(28.0, 24.0),
        egui::Button::new("")
            .fill(egui::Color32::TRANSPARENT)
            .stroke(egui::Stroke::NONE)
            .rounding(egui::Rounding::ZERO),
    );

    // Обводка видна при наведении и постоянно,
    // пока переключатель активен.
    let show_outline = active || response.hovered() || response.is_pointer_button_down_on();

    // Плавное появление и исчезновение обводки.
    let opacity = ui.ctx().animate_bool(response.id, show_outline);

    if opacity > 0.01 {
        ui.painter().rect_stroke(
            response.rect,
            egui::Rounding::ZERO,
            egui::Stroke::new(
                1.0,
                egui::Color32::from_white_alpha((opacity * 255.0) as u8),
            ),
        );
    }

    let center = response.rect.center();

    let color = if active || response.hovered() {
        egui::Color32::WHITE
    } else {
        egui::Color32::from_gray(190)
    };

    let painter = ui.painter();

    if !shuffle_icon {
        // Play.
        painter.add(egui::Shape::convex_polygon(
            vec![
                egui::pos2(center.x - 4.0, center.y - 6.0),
                egui::pos2(center.x + 5.0, center.y),
                egui::pos2(center.x - 4.0, center.y + 6.0),
            ],
            color,
            egui::Stroke::NONE,
        ));
    } else {
        // Shuffle.
        let stroke = egui::Stroke::new(1.6, color);

        painter.line_segment(
            [
                egui::pos2(center.x - 6.0, center.y - 4.5),
                egui::pos2(center.x + 6.0, center.y + 4.5),
            ],
            stroke,
        );

        painter.line_segment(
            [
                egui::pos2(center.x - 6.0, center.y + 4.5),
                egui::pos2(center.x + 6.0, center.y - 4.5),
            ],
            stroke,
        );

        painter.line_segment(
            [
                egui::pos2(center.x + 2.0, center.y + 4.5),
                egui::pos2(center.x + 6.0, center.y + 4.5),
            ],
            stroke,
        );

        painter.line_segment(
            [
                egui::pos2(center.x + 6.0, center.y + 4.5),
                egui::pos2(center.x + 4.0, center.y + 1.5),
            ],
            stroke,
        );

        painter.line_segment(
            [
                egui::pos2(center.x + 2.0, center.y - 4.5),
                egui::pos2(center.x + 6.0, center.y - 4.5),
            ],
            stroke,
        );

        painter.line_segment(
            [
                egui::pos2(center.x + 6.0, center.y - 4.5),
                egui::pos2(center.x + 4.0, center.y - 1.5),
            ],
            stroke,
        );
    }

    response
}

#[cfg(target_os = "windows")]
fn get_windows_cursor_position() -> Option<(i32, i32)> {
    #[repr(C)]
    struct WinPoint {
        x: i32,
        y: i32,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetPhysicalCursorPos(point: *mut WinPoint) -> i32;
    }

    let mut point = WinPoint { x: 0, y: 0 };

    let success = unsafe { GetPhysicalCursorPos(&mut point) };

    if success != 0 {
        Some((point.x, point.y))
    } else {
        None
    }
}

#[cfg(not(target_os = "windows"))]
fn get_windows_cursor_position() -> Option<(i32, i32)> {
    None
}

/// Преобразует координаты Windows в координаты интерфейса egui.
fn get_egui_drop_position(ctx: &egui::Context) -> Option<egui::Pos2> {
    let (inner_rect, pixels_per_point) =
        ctx.input(|i| (i.viewport().inner_rect, i.pixels_per_point));

    let inner_rect = inner_rect?;
    let (x, y) = get_windows_cursor_position()?;

    let scale = pixels_per_point.max(0.01);

    // Переводим физические пиксели в логические точки.
    let screen_position = egui::pos2(x as f32 / scale, y as f32 / scale);

    // Проверяем, находится ли курсор внутри окна.
    if !inner_rect.contains(screen_position) {
        return None;
    }

    // Переводим экранные координаты в координаты egui.
    Some(screen_position - inner_rect.min.to_vec2())
}

fn draw_file_tree(
    ui: &mut egui::Ui,
    path: &std::path::Path,
    current_file: &Option<String>,
    selected_library_tracks: &mut Vec<std::path::PathBuf>,
    selection_anchor: &mut Option<std::path::PathBuf>,
    shuffle_states: &PlaylistShuffleMap,
    dropped_paths: &[std::path::PathBuf],
    hovering_external_files: bool,
    drop_pointer_pos: Option<egui::Pos2>,
    import_target: &mut Option<std::path::PathBuf>,
    pending_move: &mut Option<(Vec<std::path::PathBuf>, std::path::PathBuf)>,
) -> Option<(String, bool)> {
    let mut clicked_file = None;

    let Ok(entries) = std::fs::read_dir(path) else {
        return None;
    };

    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();

    entries.sort_by_key(|entry| {
        let is_dir = entry.path().is_dir();

        (is_dir, entry.file_name().to_string_lossy().to_lowercase())
    });
    // Список аудиофайлов текущей папки в порядке отображения.
    let folder_audio_paths: Vec<std::path::PathBuf> = entries
        .iter()
        .filter_map(|entry| {
            let candidate = entry.path();

            if candidate.is_file() && library::is_supported_audio_file(&candidate) {
                Some(candidate)
            } else {
                None
            }
        })
        .collect();
    for entry in entries {
        let entry_path = entry.path();

        // ----------------------------
        // ПАПКИ И ВЛОЖЕННЫЕ ПАПКИ
        // ----------------------------
        if entry_path.is_dir() {
            let folder_name = entry_path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();

            let folder_key = entry_path.to_string_lossy().to_string();

            let shuffle_enabled = shuffle_states
                .lock()
                .unwrap()
                .get(&folder_key)
                .map(|state| state.enabled)
                .unwrap_or(false);

            let header_id = ui.make_persistent_id(("playlist_header", folder_key.as_str()));

            let mut collapsing_state =
                egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    header_id,
                    false,
                );

            // Строка управления плейлистом.
            let mut title_clicked = false;

            let header_response = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;

                collapsing_state
                    .show_toggle_button(ui, egui::collapsing_header::paint_default_icon);

                // Кнопка Play.
                let play_response =
                    playlist_icon_button(ui, false, false).on_hover_text("Играть плейлист");

                if play_response.clicked() {
                    if let Some(start_path) = take_playlist_start(&entry_path, shuffle_states) {
                        clicked_file = Some((start_path, true));
                    }
                }

                // Кнопка Shuffle.
                let shuffle_response = playlist_icon_button(ui, true, shuffle_enabled)
                    .on_hover_text(if shuffle_enabled {
                        "Выключить перемешивание"
                    } else {
                        "Включить перемешивание"
                    });

                if shuffle_response.clicked() {
                    toggle_playlist_shuffle(&entry_path, current_file.as_deref(), shuffle_states);
                }

                // Название папки.
                let title_response = ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!("     💿PLAYLIST {}", folder_name)).size(18.0),
                    )
                    .sense(egui::Sense::click()),
                );

                title_clicked = title_response.clicked();
            });
            // Нажатие на название тоже раскрывает или сворачивает папку.
            if title_clicked {
                collapsing_state.set_open(!collapsing_state.is_open());
            }
            // Если пользователь перетаскивает файлы из Проводника
            // на эту строку, показываем белую обводку.
            let header_rect = header_response.response.rect;

            let folder_is_open = collapsing_state.is_open();
            collapsing_state.store(ui.ctx());

            let mut contents_rect: Option<egui::Rect> = None;

            // Отрисовываем содержимое плейлиста.
            if folder_is_open {
                let has_entries = std::fs::read_dir(&entry_path)
                    .map(|entries| entries.into_iter().any(|entry| entry.is_ok()))
                    .unwrap_or(false);

                ui.indent(header_id.with("playlist_contents"), |ui| {
                    if !has_entries {
                        ui.label(
                            egui::RichText::new("Плейлист пуст")
                                .color(egui::Color32::GRAY)
                                .size(12.0),
                        );
                    } else if let Some(file) = draw_file_tree(
                        ui,
                        &entry_path,
                        current_file,
                        selected_library_tracks,
                        selection_anchor,
                        shuffle_states,
                        dropped_paths,
                        hovering_external_files,
                        drop_pointer_pos,
                        import_target,
                        pending_move,
                    ) {
                        clicked_file = Some(file);
                    }

                    // Запоминаем границы всех композиций.
                    contents_rect = Some(ui.min_rect());
                });
            }

            // Объединяем заголовок и содержимое в один прямоугольник.
            let folder_drop_rect = if let Some(contents) = contents_rect {
                egui::Rect::from_min_max(
                    header_rect.min,
                    egui::pos2(
                        header_rect.right().max(contents.right()) + 10.0,
                        header_rect.bottom().max(contents.bottom()) + 4.0,
                    ),
                )
            } else {
                header_rect
            };

            // Проверяем попадание курсора.
            let is_drop_target = drop_pointer_pos.is_some_and(|pos| folder_drop_rect.contains(pos));

            // Создаём Drop-зону для внутренних перемещений.
            let folder_drop_response = ui.interact(
                folder_drop_rect,
                header_id.with("folder_move_drop_zone"),
                egui::Sense::hover(),
            );

            // Проверяем, находится ли внутренний трек над этой папкой.
            let internal_drag_hovering = folder_drop_response
                .dnd_hover_payload::<Vec<std::path::PathBuf>>()
                .is_some();

            // Рисуем одну общую белую обводку.
            if (hovering_external_files && is_drop_target) || internal_drag_hovering {
                ui.painter().rect_stroke(
                    folder_drop_rect,
                    egui::Rounding::ZERO,
                    egui::Stroke::new(1.0_f32, egui::Color32::WHITE),
                );
            }

            // Сохраняем прежний импорт из Проводника.
            if !dropped_paths.is_empty() && is_drop_target && import_target.is_none() {
                println!("DROP TARGET: {}", entry_path.display());

                *import_target = Some(entry_path.clone());
            }

            // Принимаем внутреннее перемещение.
            if pending_move.is_none() {
                if let Some(sources) =
                    folder_drop_response.dnd_release_payload::<Vec<std::path::PathBuf>>()
                {
                    *pending_move = Some((sources.as_ref().clone(), entry_path.clone()));
                }
            }
        }
        // ----------------------------
        // АУДИОФАЙЛЫ
        // ----------------------------
        else if entry_path.is_file() {
            let Some(ext) = entry_path.extension() else {
                continue;
            };

            let ext_str = ext.to_string_lossy().to_lowercase();

            if !matches!(
                ext_str.as_str(),
                "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4"
            ) {
                continue;
            }

            let file_name = entry_path.file_name().unwrap_or_default().to_string_lossy();

            let path_str = entry_path.to_string_lossy().to_string();

            let is_selected = selected_library_tracks.contains(&entry_path)
                || (selected_library_tracks.is_empty()
                    && current_file
                        .as_ref()
                        .is_some_and(|current| current == &path_str));

            let response = ui.selectable_label(is_selected, format!("   🎵 {}", file_name));

            // Если трек входит в выделенную группу,
            // перетаскиваем всю группу, иначе только его самого.
            let drag_sources = if selected_library_tracks.contains(&entry_path) {
                selected_library_tracks.clone()
            } else {
                vec![entry_path.clone()]
            };

            response
                .interact(egui::Sense::drag())
                .dnd_set_drag_payload(drag_sources);

            // Двойной клик — воспроизводим композицию.
            if response.double_clicked() {
                selected_library_tracks.clear();
                selected_library_tracks.push(entry_path.clone());
                *selection_anchor = Some(entry_path.clone());

                clicked_file = Some((path_str, true));
            }
            // Обрабатываем обычный клик и Shift + клик.
            else if response.clicked() {
                let shift_pressed = ui.input(|i| i.modifiers.shift);

                if shift_pressed {
                    // При первом Shift-клике используем текущий трек
                    // как начальную точку, если она ещё не задана.
                    let anchor = selection_anchor
                        .clone()
                        .or_else(|| current_file.as_ref().map(std::path::PathBuf::from));

                    let anchor_index = anchor
                        .as_ref()
                        .filter(|anchor| anchor.parent() == entry_path.parent())
                        .and_then(|anchor| {
                            folder_audio_paths.iter().position(|path| path == anchor)
                        });

                    let target_index = folder_audio_paths
                        .iter()
                        .position(|path| path == &entry_path);

                    if let (Some(start), Some(end)) = (anchor_index, target_index) {
                        let first = start.min(end);
                        let last = start.max(end);

                        selected_library_tracks.clear();

                        selected_library_tracks
                            .extend(folder_audio_paths[first..=last].iter().cloned());
                    } else {
                        // Если начальная точка находится в другой папке,
                        // начинаем новое выделение с текущей композиции.
                        selected_library_tracks.clear();
                        selected_library_tracks.push(entry_path.clone());

                        *selection_anchor = Some(entry_path.clone());
                    }
                } else {
                    // Обычный клик — выделяем только одну композицию.
                    selected_library_tracks.clear();
                    selected_library_tracks.push(entry_path.clone());

                    *selection_anchor = Some(entry_path.clone());

                    // Сохраняем прежнее поведение одинарного клика.
                    clicked_file = Some((path_str, false));
                }
            }
        }
    }

    clicked_file
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Получаем текст бегущей строки из фонового потока.
        while let Ok(new_text) = self.ticker_event_rx.try_recv() {
            self.ticker_text = new_text;
            ctx.request_repaint();
        }
        // Диагностика системного Drag & Drop.
        let dropped_files = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|file| (file.name.clone(), file.path.clone()))
                .collect::<Vec<_>>()
        });

        // Получаем координаты курсора.
        let drop_pointer_pos = get_egui_drop_position(ctx);

        // Выводим результат отпускания.
        for (name, path) in &dropped_files {
            println!("DROP EVENT: name={}, path={:?}", name, path);
        }

        // Выводим координаты только после отпускания.
        if !dropped_files.is_empty() {
            let windows_cursor = get_windows_cursor_position();

            let (inner_rect, pixels_per_point) =
                ctx.input(|i| (i.viewport().inner_rect, i.pixels_per_point));

            println!("DROP POINTER (egui): {:?}", drop_pointer_pos);

            println!("DROP POINTER (Windows): {:?}", windows_cursor);

            println!("WINDOW INNER RECT: {:?}", inner_rect);

            println!("PIXELS PER POINT: {}", pixels_per_point);
        }

        // Следим за состоянием главного окна.
        let window_minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));

        let now = ctx.input(|i| i.time);

        // При сворачивании останавливаем смену кадров.
        if window_minimized {
            if !self.thumbnail_was_minimized {
                // Отменяем результаты незавершённых запросов кадров.
                self.thumbnail_request_id = self.thumbnail_request_id.wrapping_add(1);

                self.thumbnail_loading = false;
                self.next_local_thumbnail = None;
                self.thumbnail_transition_started = None;
            }

            self.thumbnail_was_minimized = true;
        } else if self.thumbnail_was_minimized {
            // После восстановления начинаем отсчёт заново.
            self.thumbnail_was_minimized = false;
            self.thumbnail_last_change_time = now;
        }
        // Получаем результаты проверки/установки обновлений из фонового потока.
        while let Ok(event) = self.update_event_rx.try_recv() {
            match event {
                UpdateEvent::CheckFinished(Ok(Some(version))) => {
                    self.update_state = UpdateState::Available(version);
                }
                UpdateEvent::CheckFinished(Ok(None)) => {
                    self.update_state = UpdateState::UpToDate;
                }
                UpdateEvent::CheckFinished(Err(error)) => {
                    self.update_state =
                        UpdateState::Message(format!("Не удалось проверить обновления: {error}"));
                }
                UpdateEvent::InstallFinished(Ok(())) => {
                    self.update_state = UpdateState::UpToDate;
                }
                UpdateEvent::InstallFinished(Err(error)) => {
                    self.update_state =
                        UpdateState::Message(format!("Не удалось установить обновление: {error}"));
                }
            }
        }

        // Получаем результаты YouTube-поиска.
        while let Ok(event) = self.youtube_search_event_rx.try_recv() {
            match event {
                YouTubeSearchEvent::Finished(result) => {
                    self.youtube_search_loading = false;

                    match result {
                        Ok(tracks) => {
                            let count = tracks.len();

                            self.youtube_search_results = tracks;
                            self.youtube_search_message =
                                Some(format!("Найдено результатов: {}", count));
                        }

                        Err(error) => {
                            self.youtube_search_message = Some(format!("Ошибка поиска: {}", error));
                        }
                    }
                }
            }
        }
        // Получаем результаты импорта файлов.
        while let Ok(event) = self.library_import_event_rx.try_recv() {
            match event {
                LibraryImportEvent::Finished(report) => {
                    self.library_import_loading = false;

                    let mut message = format!(
                        "Импорт завершён: добавлено {}, пропущено {}.",
                        report.copied, report.skipped,
                    );

                    if let Some(error) = report.errors.first() {
                        message.push_str(&format!(" Ошибка: {error}"));
                    }

                    self.library_import_message = Some(message);
                }

                LibraryImportEvent::MoveFinished(results) => {
                    self.library_import_loading = false;

                    let mut moved = 0;
                    let mut unchanged = 0;
                    let mut errors = Vec::new();

                    let mut moved_paths: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();

                    for (source, result) in results {
                        match result {
                            Ok(final_path) if final_path != source => {
                                moved += 1;

                                let old_path_string = source.to_string_lossy().to_string();

                                // Если перемещена играющая локальная композиция,
                                // обновляем её путь, не останавливая Sink.
                                if self.current_online_track.is_none()
                                    && self.current_file_path.as_deref()
                                        == Some(old_path_string.as_str())
                                {
                                    self.current_file_path =
                                        Some(final_path.to_string_lossy().to_string());

                                    self.selection_anchor = Some(final_path.clone());
                                }

                                // Обновляем сохранённое выделение.
                                for selected_path in &mut self.selected_library_tracks {
                                    if selected_path == &source {
                                        *selected_path = final_path.clone();
                                    }
                                }

                                if self.selection_anchor.as_ref() == Some(&source) {
                                    self.selection_anchor = Some(final_path.clone());
                                }

                                moved_paths.push((source, final_path));
                            }

                            Ok(_) => {
                                unchanged += 1;
                            }

                            Err(error) => {
                                errors.push(error);
                            }
                        }
                    }

                    // Обновляем очереди Shuffle для изменённых папок.
                    if !moved_paths.is_empty() {
                        if let Ok(mut states) = self.playlist_shuffle_states.lock() {
                            for (old_path, new_path) in &moved_paths {
                                for path in [old_path, new_path] {
                                    if let Some(parent) = path.parent() {
                                        let folder_key = parent.to_string_lossy().to_string();

                                        if let Some(state) = states.get_mut(&folder_key) {
                                            state.queue.clear();
                                        }
                                    }
                                }
                            }
                        }

                        // Перезапускаем только фоновую задачу автоперехода.
                        // Сам аудиопоток и Sink продолжают работать.
                        if self.current_online_track.is_none() {
                            if let (Some(current_path), Some(sink)) =
                                (self.current_file_path.clone(), self.sink.as_ref().cloned())
                            {
                                let generation =
                                    self.track_generation.fetch_add(1, Ordering::SeqCst) + 1;

                                self.start_auto_next_worker(sink, current_path, generation);
                            }
                        }
                    }

                    let mut message = format!(
                        "Перемещение завершено: перемещено {}, без изменений {}.",
                        moved, unchanged
                    );

                    if let Some(error) = errors.first() {
                        message.push_str(&format!(" Ошибка: {}", error));
                    }

                    self.library_import_message = Some(message);
                }
            }
        }
        // Получаем результаты подготовки аудио и новых кадров.
        while let Ok(event) = self.media_prepare_event_rx.try_recv() {
            match event {
                MediaPrepareEvent::Finished {
                    request_id,
                    original_path,
                    auto_play,
                    result,
                    thumbnail_path,
                } => {
                    if request_id != self.media_prepare_request_id {
                        if let Ok(temp_path) = result {
                            let _ = std::fs::remove_file(temp_path);
                        }

                        continue;
                    }

                    self.media_prepare_loading = false;

                    match result {
                        Ok(temp_path) => {
                            let playback_path = temp_path.clone();
                            let cover_original_path = original_path.clone();

                            self.load_prepared_and_play(
                                original_path,
                                playback_path,
                                Some(temp_path),
                                auto_play,
                            );

                            // Загружаем первый кадр только для текущего MP4.
                            if self.current_file_path.as_deref()
                                == Some(cover_original_path.as_str())
                            {
                                self.current_local_thumbnail =
                                    thumbnail_path.as_deref().and_then(|path| {
                                        load_video_frame_texture(
                                            ctx,
                                            path,
                                            format!("video-cover-{request_id}"),
                                        )
                                    });

                                self.next_local_thumbnail = None;
                                self.thumbnail_next_frame_index = 1;
                                self.thumbnail_last_change_time = now;
                                self.thumbnail_loading = false;
                            }
                        }

                        Err(error) => {
                            self.media_prepare_message =
                                Some(format!("Не удалось подготовить аудио: {error}"));
                        }
                    }
                }

                MediaPrepareEvent::ThumbnailFrameReady {
                    thumbnail_id,
                    original_path,
                    frame_index,
                    result,
                } => {
                    // Отбрасываем результаты старого видео.
                    if thumbnail_id != self.thumbnail_request_id
                        || self.current_file_path.as_deref() != Some(original_path.as_str())
                    {
                        continue;
                    }

                    self.thumbnail_loading = false;

                    // Если окно свёрнуто, новый кадр не используем.
                    if window_minimized {
                        continue;
                    }

                    match result {
                        Ok(frame_path) => {
                            if let Some(texture) = load_video_frame_texture(
                                ctx,
                                &frame_path,
                                format!("video-frame-{thumbnail_id}-{frame_index}"),
                            ) {
                                self.next_local_thumbnail = Some(texture);
                                self.thumbnail_transition_started = Some(now);
                                self.thumbnail_next_frame_index = frame_index.saturating_add(1);
                            } else {
                                self.thumbnail_next_frame_index = frame_index.saturating_add(1);
                                self.thumbnail_last_change_time = now;
                            }
                        }

                        Err(_) => {
                            // Если кадр не извлёкся, пробуем следующий.
                            self.thumbnail_next_frame_index = frame_index.saturating_add(1);
                            self.thumbnail_last_change_time = now;
                        }
                    }
                }
            }
        }

        // Забираем события от фонового аудиопотока, когда интерфейс снова обновится.
        while let Ok(event) = self.track_event_rx.try_recv() {
            match event {
                PlayerEvent::TrackChanged {
                    generation,
                    path,
                    duration,
                } if generation == self.track_generation.load(Ordering::SeqCst) => {
                    self.current_file_path = Some(path.clone());
                    self.selection_anchor = Some(std::path::PathBuf::from(path));
                    self.total_duration = duration;
                    self.current_position = 0.0;
                }
                PlayerEvent::PlaylistEnded { generation }
                    if generation == self.track_generation.load(Ordering::SeqCst) =>
                {
                    self.is_playing = false;
                    self.current_position = 0.0;
                }
                _ => {}
            }
        }
        // Управление плавной сменой кадров MP4.
        if !window_minimized {
            // Завершаем переход, когда растворение достигло 100%.
            if let Some(start_time) = self.thumbnail_transition_started {
                let progress = ((now - start_time) / 0.6).clamp(0.0, 1.0);

                if progress >= 1.0 {
                    self.current_local_thumbnail = self.next_local_thumbnail.take();

                    self.thumbnail_transition_started = None;
                    self.thumbnail_last_change_time = now;
                } else {
                    // Перерисовываем изображение во время перехода.
                    ctx.request_repaint_after(Duration::from_millis(16));
                }
            }

            let current_is_mp4 = self.current_file_path.as_ref().is_some_and(|path| {
                std::path::Path::new(path)
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mp4"))
            });

            // Запрашиваем следующий кадр, если прошло три секунды.
            if current_is_mp4
                && self.current_local_thumbnail.is_some()
                && self.next_local_thumbnail.is_none()
                && self.thumbnail_transition_started.is_none()
                && !self.thumbnail_loading
                && now - self.thumbnail_last_change_time >= 3.0
            {
                let frame_count = if self.total_duration > 0.0 {
                    (((self.total_duration - 0.05).max(0.0) / 3.0).floor() as u64).saturating_add(1)
                } else {
                    1
                };

                // Очень короткие видео оставляем со статичной обложкой.
                if frame_count > 1 {
                    let frame_index = self.thumbnail_next_frame_index % frame_count;

                    let thumbnail_id = self.thumbnail_request_id;
                    let original_path = self.current_file_path.clone().unwrap();
                    let tx = self.media_prepare_event_tx.clone();

                    self.thumbnail_loading = true;

                    // Извлечение кадра выполняется в фоне.
                    std::thread::spawn(move || {
                        let input_path = std::path::Path::new(&original_path);

                        // При повторе видео возвращаем первый кадр.
                        let result = if frame_index == 0 {
                            media_tools::extract_video_thumbnail(input_path)
                        } else {
                            media_tools::extract_video_frame(input_path, frame_index)
                        };

                        let _ = tx.send(MediaPrepareEvent::ThumbnailFrameReady {
                            thumbnail_id,
                            original_path,
                            frame_index,
                            result,
                        });
                    });
                }
            }
        }
        // Подсчет времени сессии (только когда играет музыка)
        let dt = ctx.input(|i| i.unstable_dt); // Время между кадрами
        if self.is_playing {
            self.total_listened += dt as f64;
        }
        // --- ОБЩАЯ НИЖНЯЯ ПАНЕЛЬ (БЕГУЩАЯ СТРОКА И СЕССИЯ) ---
        egui::TopBottomPanel::bottom("global_bottom_panel")
            .exact_height(45.0) // Жестко задаем высоту
            .show_separator_line(true)
            .show(ctx, |ui| {
                // Получаем точные координаты нашей панели
                let rect = ui.max_rect();
                // Вычисляем точную середину экрана (так же, как для SidePanel)
                let half_screen_width = ctx.screen_rect().width() / 2.0;

                // 1. ЛЕВАЯ ПОЛОВИНА (Бегущая строка)
                let left_rect =
                    egui::Rect::from_min_max(rect.min, egui::pos2(half_screen_width, rect.max.y));

                let time = ui.input(|i| i.time);
                let galley = ui.painter().layout_no_wrap(
                    self.ticker_text.clone(),
                    egui::FontId::proportional(14.0),
                    egui::Color32::GRAY,
                );
                let text_width = galley.size().x;
                let speed = 50.0;
                let offset = (time as f32 * speed) % (text_width + left_rect.width());

                // Обрезаем текст строго по левой половине
                let left_painter = ui.painter().with_clip_rect(left_rect);
                left_painter.galley(
                    egui::pos2(
                        left_rect.left() + left_rect.width() - offset,
                        left_rect.center().y - galley.size().y / 2.0,
                    ),
                    galley,
                    egui::Color32::WHITE,
                );
                ctx.request_repaint_after(Duration::from_millis(12));

                // 2. ПРАВАЯ ПОЛОВИНА (Сессия)
                let right_rect =
                    egui::Rect::from_min_max(egui::pos2(half_screen_width, rect.min.y), rect.max);

                let secs = self.total_listened as u64;
                let hours = secs / 3600;
                let mins = (secs % 3600) / 60;
                let s = secs % 60;
                let session_text = format!("СЕССИЯ: {:02}:{:02}:{:02}", hours, mins, s);

                // Измеряем текст сессии, чтобы отцентрировать его в правой половине
                let text_galley = ui.painter().layout_no_wrap(
                    session_text,
                    egui::FontId::proportional(14.0),
                    egui::Color32::GRAY,
                );

                ui.painter().galley(
                    egui::pos2(
                        right_rect.center().x - text_galley.size().x / 2.0,
                        right_rect.center().y - text_galley.size().y / 2.0,
                    ),
                    text_galley,
                    egui::Color32::GRAY,
                );
            });

        // --- ЛЕВАЯ ПАНЕЛЬ ---
        let half_screen_width = ctx.screen_rect().width() / 2.0;

        egui::SidePanel::left("left_panel")
            .resizable(false)
            .show_separator_line(true)
            .exact_width(half_screen_width)
            .show(ctx, |ui| {

                // 2. ВЕРХНЯЯ ЧАСТЬ ПАНЕЛИ
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.heading("U ARE DREAMING");

                    // Шестерёнка у правого края левой панели.
                    ui.with_layout(
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                        // Кнопка меню настроек с тремя горизонтальными полосками.
                        let settings_button = egui::Button::new("")
                            .stroke(if self.settings_open {
                                egui::Stroke::new(1.5, egui::Color32::WHITE)
                            } else {
                                egui::Stroke::NONE
                            })
                            .rounding(egui::Rounding::ZERO);

                        let response = ui.add_sized(
                            egui::vec2(30.0, 28.0),
                            settings_button,
                        );

                        let rect = response.rect;
                        let center = rect.center();

                        let icon_stroke = egui::Stroke::new(
                            1.8,
                            ui.visuals().text_color(),
                        );

                        // Рисуем три горизонтальные линии.
                        for offset in [-5.0, 0.0, 5.0] {
                            ui.painter().line_segment(
                                [
                                    egui::pos2(center.x - 6.5, center.y + offset),
                                    egui::pos2(center.x + 6.5, center.y + offset),
                                ],
                                icon_stroke,
                            );
                        }

                        if response.on_hover_text("Настройки").clicked() {
                            self.settings_open = !self.settings_open;
                        }
                        },
                    );
                });


                    // --- ВКЛАДКИ ---
                    ui.add_space(6.0);

                    let panel_rect = ui.max_rect();
                    let mut active_tab_rect: Option<egui::Rect> = None;

                    let tabs_response = ui.horizontal(|ui| {
                        let tabs = [
                            (LeftTab::MyMusic, "Моя музыка", 125.0),
                            (LeftTab::OnlineSearch, "Онлайн-поиск", 145.0),
                        ];

                        for (tab, label, width) in tabs {
                            let (rect, response) = ui.allocate_exact_size(
                                egui::vec2(width, 32.0),
                                egui::Sense::click(),
                            );

                            if response.clicked() {
                                self.active_tab = tab;
                            }

                            let selected = self.active_tab == tab;

                            let active_fill = ui.visuals().panel_fill;
                            let inactive_fill = egui::Color32::from_rgb(29, 29, 29);

                            let active_stroke = egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgb(90, 90, 90),
                            );

                            let inactive_stroke = egui::Stroke::new(
                                1.0,
                                egui::Color32::from_rgb(42, 42, 42),
                            );

                            let painter = ui.painter();

                            painter.rect_filled(
                                rect,
                                egui::Rounding::ZERO,
                                if selected { active_fill } else { inactive_fill },
                            );

                            if selected {
                                active_tab_rect = Some(rect);

                                // Верхняя граница активной вкладки.
                                painter.line_segment(
                                    [rect.left_top(), rect.right_top()],
                                    active_stroke,
                                );

                                // Левая и правая границы.
                                painter.line_segment(
                                    [rect.left_top(), rect.left_bottom()],
                                    active_stroke,
                                );

                                painter.line_segment(
                                    [rect.right_top(), rect.right_bottom()],
                                    active_stroke,
                                );
                            } else {
                                painter.rect_stroke(
                                    rect,
                                    egui::Rounding::ZERO,
                                    inactive_stroke,
                                );
                            }

                            painter.text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                label,
                                egui::FontId::proportional(14.0),
                                ui.visuals().text_color(),
                            );
                        }
                    });

                    // Горизонтальная линия с разрывом под активной вкладкой.
                    if let Some(active_rect) = active_tab_rect {
                        let line_y = tabs_response.response.rect.bottom();
                        let line_stroke = egui::Stroke::new(
                            1.0,
                            egui::Color32::from_rgb(65, 65, 65),
                        );

                        ui.painter().line_segment(
                            [
                                egui::pos2(panel_rect.left(), line_y),
                                egui::pos2(active_rect.left(), line_y),
                            ],
                            line_stroke,
                        );

                        ui.painter().line_segment(
                            [
                                egui::pos2(active_rect.right(), line_y),
                                egui::pos2(panel_rect.right(), line_y),
                            ],
                            line_stroke,
                        );
                    }

                    ui.add_space(8.0);


                let mut check_update_clicked = false;
                let mut install_update_clicked = false;

                // Общая раскладка: обновления снизу, музыка над ними.

                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {

                    // 1. ЗАГОЛОВОК ОБНОВЛЕНИЙ — всегда внизу.
                    let header_text = if self.updates_open {
                        "▼ O_O Обновления"
                    } else {
                        "▶ U_U Обновления"
                    };

                    let header_width = 130.0;
                    let header_height = ui.spacing().interact_size.y;

                    let header_response = ui.allocate_ui_with_layout(
                        egui::vec2(header_width, header_height),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.add(
                                egui::Button::new(header_text)
                                    .min_size(egui::vec2(header_width, header_height))
                            )
                        },
                    );

                    if header_response.inner.clicked() {
                        self.updates_open = !self.updates_open;

                        // Проигрываем звук только при открытии.
                        if self.updates_open {
                            self.play_sound(SoundEvent::UpdatesOpened);
                        }
                    }

                    // 2. АНИМАЦИЯ РАСКРЫТИЯ.
                    let animation_id = ui.make_persistent_id("updates_height_animation");
                    let openness = ui.ctx().animate_bool(animation_id, self.updates_open);

                    // Максимум 100 единиц, но оставляем минимум 90 единиц музыке.
                    let max_body_height = 100.0_f32
                        .min((ui.available_height() - 128.0).max(0.0));

                    let body_height = max_body_height * openness;

                    // 3. САМО СОДЕРЖИМОЕ ОБНОВЛЕНИЙ.
                    // Реально резервируем место, а не просто ограничиваем отрисовку.
                    if body_height > 1.0 {
                        let body_width = ui.available_width();

                        ui.allocate_ui_with_layout(
                            egui::vec2(body_width, body_height),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {

                            egui::ScrollArea::vertical()
                                .id_source("updates_scroll")
                                .max_height(body_height)
                                .auto_shrink([false, false])
                                    .show(ui, |ui| {

                                        ui.label(format!(
                                            "Установлена версия: {}",
                                            env!("CARGO_PKG_VERSION")
                                        ));

                                        match &self.update_state {
                                            UpdateState::DisabledInDebug => {
                                                ui.label("Проверка обновлений доступна в release-сборке.");
                                            }
                                            UpdateState::Checking => {
                                                ui.label("Проверяю наличие обновлений...");
                                            }
                                            UpdateState::Available(version) => {
                                                ui.colored_label(
                                                    egui::Color32::WHITE,
                                                    format!("Доступна новая версия: {version}"),
                                                );

                                                if ui.button("Скачать и установить").clicked() {
                                                    install_update_clicked = true;
                                                }
                                            }
                                            UpdateState::UpToDate => {
                                                ui.label("Установлена последняя версия.");
                                            }
                                            UpdateState::Installing => {
                                                ui.label("Скачиваю и устанавливаю обновление...");
                                            }
                                            UpdateState::Message(message) => {
                                                ui.label(message);
                                            }
                                        }

                                        if !cfg!(debug_assertions)
                                            && !matches!(
                                                &self.update_state,
                                                UpdateState::Checking | UpdateState::Installing
                                            )
                                        {
                                            if ui.button("Проверить обновления").clicked() {
                                                check_update_clicked = true;
                                            }
                                        }
                                    });
                            },
                        );
                    }

                                            // 3. УВЕДОМЛЕНИЯ — между деревом музыки и обновлениями.
                                            // Место зарезервировано всегда, поэтому список не прыгает.

                                            ui.add_space(4.0);

                                            let status_width = ui.available_width();

                                            ui.allocate_ui_with_layout(
                                                egui::vec2(status_width, 30.0),
                                                egui::Layout::top_down(egui::Align::Min),
                                                |ui| {
                                                    if self.library_import_loading {
                                                        ui.horizontal(|ui| {
                                                            ui.spinner();
                                                            ui.label("Копирование файлов в плейлист...");
                                                        });
                                                    } else if self.media_prepare_loading {
                                                        ui.horizontal(|ui| {
                                                            ui.spinner();
                                                            ui.label("Подготовка аудио через FFmpeg...");
                                                        });
                                                    } else if let Some(message) = &self.library_import_message {
                                                        let short_message: String =
                                                            message.chars().take(100).collect();

                                                        ui.label(
                                                            egui::RichText::new(short_message)
                                                                .size(12.0)
                                                                .color(egui::Color32::WHITE),
                                                        );
                                                    } else if let Some(message) = &self.media_prepare_message {
                                                        let short_message: String =
                                                            message.chars().take(100).collect();

                                                        ui.label(
                                                            egui::RichText::new(short_message)
                                                                .size(12.0)
                                                                .color(egui::Color32::WHITE),
                                                        );
                                                    }
                                                },
                                            );

                                            ui.add_space(4.0);

                    // 4. СПИСОК МУЗЫКИ — всё свободное пространство.
                    // --- СОДЕРЖИМОЕ ВЫБРАННОЙ ВКЛАДКИ ---
                    match self.active_tab {

                        // ВКЛАДКА «МОЯ МУЗЫКА»
                        LeftTab::MyMusic => {
                            let content_size = egui::vec2(
                                ui.available_width(),
                                ui.available_height().max(0.0),
                            );

                            ui.allocate_ui_with_layout(
                                content_size,
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {

                                    if ui.button("   ➕ Открыть файл...").clicked() {
                                        if let Some(path) = rfd::FileDialog::new()
                                            .add_filter(
                                                "Аудио и видео с аудиодорожкой",
                                                &["mp3", "wav", "flac", "ogg", "m4a", "mp4"],
                                            )
                                            .pick_file()
                                        {
                                            let path_str = path.to_string_lossy().to_string();
                                            self.load_and_play(path_str, false);
                                        }
                                    }

                                    ui.add_space(10.0);
                                    // Получаем файлы, которые пользователь перетаскивает.
                                    let dropped_paths = ui.input(|i| {
                                        i.raw.dropped_files
                                            .iter()
                                            .filter_map(|file| file.path.clone())
                                            .collect::<Vec<_>>()
                                    });

                                    let hovering_external_files =
                                        ui.input(|i| !i.raw.hovered_files.is_empty());

                                    let mut import_target: Option<std::path::PathBuf> = None;
                                    let mut pending_move: Option<(
                                        Vec<std::path::PathBuf>,
                                        std::path::PathBuf,
                                    )> = None;

                                    // Заголовок музыкальной папки — зона импорта.
                                    let (root_rect, root_response) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 18.0),
                                        egui::Sense::hover(),
                                    );

                                    // Рисуем текст строго от левого края.
                                    ui.painter().text(
                                        root_rect.left_center(),
                                        egui::Align2::LEFT_CENTER,
                                        format!("Папка: {}", self.music_dir.display()),
                                        egui::FontId::proportional(12.0),
                                        ui.visuals().weak_text_color(),
                                    );

                                    // Определяем попадание курсора по Windows-координатам.
                                    let root_is_drop_target = drop_pointer_pos
                                        .is_some_and(|pos| root_rect.contains(pos));

                                    // Белая обводка при перетаскивании.
                                    if hovering_external_files && root_is_drop_target {
                                        ui.painter().rect_stroke(
                                            root_rect,
                                            egui::Rounding::ZERO,
                                            egui::Stroke::new(
                                                1.0_f32,
                                                egui::Color32::WHITE,
                                            ),
                                        );
                                    }

                                    // Файлы отпустили на корневой музыкальной папке.
                                    if !dropped_paths.is_empty() && root_is_drop_target {
                                        println!(
                                            "DROP TARGET: {}",
                                            self.music_dir.display()
                                        );

                                        import_target = Some(self.music_dir.clone());
                                    }

                                    ui.add_space(5.0);



                                    let list_height = ui.available_height().max(0.0);

                                    egui::ScrollArea::vertical()
                                        .id_source("music_list_scroll")
                                        .max_height(list_height)
                                        .min_scrolled_height(list_height)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            ui.with_layout(
                                                egui::Layout::top_down(egui::Align::Min),
                                                |ui| {
                                                    if let Some((clicked_path, auto_play)) =
                                                        draw_file_tree(
                                                            ui,
                                                            &self.music_dir,
                                                            &self.current_file_path,
                                                            &mut self.selected_library_tracks,
                                                            &mut self.selection_anchor,
                                                            &self.playlist_shuffle_states,
                                                            &dropped_paths,
                                                            hovering_external_files,
                                                            drop_pointer_pos,
                                                            &mut import_target,
                                                            &mut pending_move,
                                                        )
                                                    {
                                                        self.load_and_play(clicked_path, auto_play);
                                                    }
                                                },
                                            );
                                        });
                                        // Запускаем перемещение после отрисовки дерева.
                                        if let Some((sources, destination)) = pending_move.take() {
                                            self.start_library_move(sources, destination);
                                        }
                                            // Запускаем импорт после отрисовки дерева.
                                          if let Some(destination) = import_target {
                                              self.start_library_import(
                                                  dropped_paths,
                                                  destination,
                                              );
                                          }
                                },
                            );
                        }


                        LeftTab::OnlineSearch => {
                            let content_size = egui::vec2(
                                ui.available_width(),
                                ui.available_height().max(0.0),
                            );

                            ui.allocate_ui_with_layout(
                                content_size,
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {

                                ui.add_space(10.0);


                            let online_tabs_panel_rect = ui.max_rect();
                            let mut active_online_tab_rect: Option<egui::Rect> = None;

                            let online_tabs_response = ui.horizontal(|ui| {
                                let tabs = [
                                    (OnlineSearchTab::YouTube, "YouTube", 130.0),
                                    (
                                        OnlineSearchTab::SoundCloudAudius,
                                        "SoundCloud + Audius",
                                        180.0,
                                    ),
                                ];

                                for (tab, label, width) in tabs {
                                    let (rect, response) = ui.allocate_exact_size(
                                        egui::vec2(width, 32.0),
                                        egui::Sense::click(),
                                    );

                                    if response.clicked() {
                                        self.online_search_tab = tab;
                                    }

                                    let selected = self.online_search_tab == tab;

                                    let active_stroke = egui::Stroke::new(
                                        1.0,
                                        egui::Color32::WHITE,
                                    );

                                    let inactive_stroke = egui::Stroke::new(
                                        1.0,
                                        egui::Color32::from_rgb(42, 42, 42),
                                    );

                                    let active_fill = ui.visuals().panel_fill;
                                    let inactive_fill = egui::Color32::from_rgb(29, 29, 29);

                                    let painter = ui.painter();

                                    painter.rect_filled(
                                        rect,
                                        egui::Rounding::ZERO,
                                        if selected { active_fill } else { inactive_fill },
                                    );

                                    if selected {
                                        active_online_tab_rect = Some(rect);

                                        // Верхняя граница активной вкладки.
                                        painter.line_segment(
                                            [rect.left_top(), rect.right_top()],
                                            active_stroke,
                                        );

                                        // Боковые границы.
                                        painter.line_segment(
                                            [rect.left_top(), rect.left_bottom()],
                                            active_stroke,
                                        );

                                        painter.line_segment(
                                            [rect.right_top(), rect.right_bottom()],
                                            active_stroke,
                                        );
                                    } else {
                                        painter.rect_stroke(
                                            rect,
                                            egui::Rounding::ZERO,
                                            inactive_stroke,
                                        );
                                    }

                                    painter.text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        label,
                                        egui::FontId::proportional(14.0),
                                        ui.visuals().text_color(),
                                    );
                                }
                            });

                            // Горизонтальная линия с разрывом под активной вкладкой.
                            if let Some(active_rect) = active_online_tab_rect {
                                let line_y = online_tabs_response.response.rect.bottom();

                                let line_stroke = egui::Stroke::new(
                                    1.0,
                                    egui::Color32::WHITE,
                                );

                                ui.painter().line_segment(
                                    [
                                        egui::pos2(online_tabs_panel_rect.left(), line_y),
                                        egui::pos2(active_rect.left(), line_y),
                                    ],
                                    line_stroke,
                                );

                                ui.painter().line_segment(
                                    [
                                        egui::pos2(active_rect.right(), line_y),
                                        egui::pos2(online_tabs_panel_rect.right(), line_y),
                                    ],
                                    line_stroke,
                                );
                            }


                                ui.add_space(10.0);

                                // Показываем содержимое выбранной внутренней вкладки.
                                if self.online_search_tab == OnlineSearchTab::YouTube {


                                    // Строка поиска.
                                    ui.horizontal(|ui| {
                                        let field_width =
                                            (ui.available_width() - 85.0).max(100.0);

                                        let response = ui.add_sized(
                                            egui::vec2(field_width, 36.0),
                                            egui::TextEdit::singleline(
                                                &mut self.youtube_search_query
                                            )
                                            .hint_text("Название трека или исполнитель"),
                                        );

                                        let enter_pressed =
                                            response.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter));

                                        let search_clicked = ui.add_enabled(
                                            !self.youtube_search_loading,
                                            egui::Button::new("Найти"),
                                        ).clicked();

                                        if search_clicked || enter_pressed {
                                            self.start_youtube_search();
                                        }
                                    });

                                    ui.add_space(12.0);

                                    // Состояние поиска.
                                    if self.youtube_search_loading {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.label("Ищем музыку на YouTube...");
                                        });
                                    }

                                    if let Some(message) = &self.youtube_search_message {
                                        ui.label(message);
                                    }
                                    // Компактная информация о выбранной композиции.
                                    if let Some(track) = self.selected_youtube_track_id.as_ref()
                                        .and_then(|id| {
                                            self.youtube_search_results
                                                .iter()
                                                .find(|track| &track.id == id)
                                        })
                                    {
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(
                                                egui::RichText::new("Выбрано:")
                                                    .strong()
                                            );

                                            ui.label(&track.title);

                                            ui.label(
                                                egui::RichText::new(format!("— {}", track.uploader))
                                                    .color(egui::Color32::GRAY)
                                            );
                                        });

                                        ui.add_space(4.0);
                                    }
                                    ui.separator();

                                    // Список найденных результатов.

                                    let mut clicked_track_id: Option<String> = None;

                                    egui::ScrollArea::vertical()
                                        .id_source("youtube_results_scroll")
                                        .show(ui, |ui| {
                                            for (index, track) in self.youtube_search_results.iter().enumerate() {
                                                let selected =
                                                    self.selected_youtube_track_id.as_deref()
                                                        == Some(track.id.as_str());

                                                let stroke = if selected {
                                                    egui::Stroke::new(
                                                        1.5,
                                                        egui::Color32::WHITE,
                                                    )
                                                } else {
                                                    egui::Stroke::new(
                                                        1.0,
                                                        egui::Color32::from_rgb(55, 55, 55),
                                                    )
                                                };

                                                let mut clicked = false;

                                                // Карточка результата.
                                                egui::Frame::group(ui.style())
                                                    .rounding(egui::Rounding::ZERO)
                                                    .stroke(stroke)
                                                    .show(ui, |ui| {
                                                        ui.set_min_width(ui.available_width());

                                                        ui.horizontal(|ui| {
                                                            // Номер результата.
                                                            ui.label(format!("{}.", index + 1));

                                                            // Обложка.
                                                            if let Some(url) = track.thumbnail_url.as_deref() {
                                                                ui.add(
                                                                    egui::Image::new(url)
                                                                        .fit_to_exact_size(
                                                                            egui::vec2(112.0, 63.0)
                                                                        )
                                                                );
                                                            } else {
                                                                ui.allocate_ui(
                                                                    egui::vec2(112.0, 63.0),
                                                                    |ui| {
                                                                        ui.centered_and_justified(|ui| {
                                                                            ui.label("Нет обложки");
                                                                        });
                                                                    },
                                                                );
                                                            }

                                                            ui.add_space(5.0);

                                                            // Информация о треке.
                                                            ui.vertical(|ui| {
                                                                ui.label(
                                                                    egui::RichText::new(&track.title)
                                                                        .strong()
                                                                        .size(14.0)
                                                                );

                                                                ui.label(
                                                                    egui::RichText::new(&track.uploader)
                                                                        .color(egui::Color32::GRAY)
                                                                );

                                                                if let Some(seconds) = track.duration_seconds {
                                                                    ui.label(
                                                                        format!(
                                                                            "{:02}:{:02}",
                                                                            seconds / 60,
                                                                            seconds % 60
                                                                        )
                                                                    );
                                                                }

                                                                // Выбор композиции.
                                                                let button_text = if selected {
                                                                    "✓ Выбрано"
                                                                } else {
                                                                    "Выбрать"
                                                                };

                                                                if ui.button(button_text).clicked() {
                                                                    clicked = true;
                                                                }

                                                                // Открытие оригинального видео.
                                                                ui.hyperlink_to(
                                                                    "Открыть на YouTube",
                                                                    &track.webpage_url,
                                                                );
                                                            });
                                                        });
                                                    });

                                                if clicked {
                                                    clicked_track_id = Some(track.id.clone());
                                                }

                                                ui.add_space(5.0);
                                            }
                                        });

                                    // Применяем выбор после завершения обхода списка.
                                    if let Some(id) = clicked_track_id {
                                        self.selected_youtube_track_id = Some(id);
                                    }

                                    } else {
                                        // Будущий совместный поиск SoundCloud + Audius.

                                        ui.horizontal(|ui| {
                                            let field_width =
                                                (ui.available_width() - 85.0).max(100.0);

                                            ui.add_sized(
                                                egui::vec2(field_width, 36.0),
                                                egui::TextEdit::singleline(
                                                    &mut self.soundcloud_audius_query
                                                )
                                                .hint_text("Название трека или исполнитель"),
                                            );

                                            ui.add_enabled(
                                                false,
                                                egui::Button::new("Найти"),
                                            )
                                            .on_hover_text(
                                                "Совместный поиск SoundCloud + Audius подключим следующим этапом."
                                            );
                                        });

                                        ui.add_space(12.0);
                                        ui.separator();
                                        ui.add_space(24.0);

                                        ui.heading("SoundCloud + Audius");

                                        ui.label(
                                            "Совместный поиск по двум площадкам появится здесь."
                                        );

                                        ui.label(
                                            egui::RichText::new(
                                                "У каждого результата будет указана площадка, на которой он найден."
                                            )
                                            .color(egui::Color32::GRAY)
                                        );
                                    }

                                });

                            } // Закрываем LeftTab::OnlineSearch

                        } // Закрываем match self.active_tab

                    }); // Закрываем ui.with_layout

                    // Обработчики нажатий кнопок обновлений.
                    if check_update_clicked {
                        self.start_update_check();
                    }

                    if install_update_clicked {
                        self.start_update_install();
                    }

                }); // Закрываем левую панель
        // ОКНО НАСТРОЕК
        let mut settings_open = self.settings_open;
        let window_style = self.window_style;
        let _ = show_app_window(
            ctx,
            "settings_window",
            "Настройки",
            &mut settings_open,
            window_style,
            |ui| {
                ui.label("Звуки интерфейса:");

                ui.horizontal(|ui| {
                    ui.label("Доп. звуки:");

                    if toggle_switch(ui, &mut self.additional_sounds) {
                        save_setting_value(
                            "additional_sounds",
                            &self.additional_sounds.to_string(),
                        );
                    }
                });

                ui.add_space(10.0);

                ui.label("Громкость звуков интерфейса:");

                let mut volume = self.sound_volume;

                if ui
                    .add(
                        egui::Slider::new(&mut volume, 0.0..=1.0)
                            .show_value(true)
                            .step_by(0.01),
                    )
                    .changed()
                {
                    self.sound_volume = volume;

                    // Сохраняем громкость в settings.txt.
                    save_setting_value("sound_volume", &format!("{:.2}", volume));
                }

                ui.add_space(5.0);

                // Кнопка предпрослушивания.
                if ui.button("🎧 ПРОВЕРКА ЗВУКА UI").clicked() {
                    self.preview_sound(SoundEvent::UpdatesOpened);
                }

                ui.separator();

                ui.label("Звуковой набор:");

                // Копируем список, чтобы безопасно изменять выбранное поле.
                let soundpacks = self.soundpacks.clone();
                let mut pack_changed = false;

                egui::ComboBox::from_label("Выбранный набор")
                    .selected_text(self.selected_sound_pack.clone())
                    .show_ui(ui, |ui| {
                        for pack in &soundpacks {
                            if ui
                                .selectable_value(
                                    &mut self.selected_sound_pack,
                                    pack.clone(),
                                    pack.as_str(),
                                )
                                .changed()
                            {
                                pack_changed = true;
                            }
                        }
                    });

                // Сохраняем выбор только при его изменении.
                if pack_changed {
                    save_selected_sound_pack(&self.selected_sound_pack);
                }

                // Позволяем обнаруживать новые папки без перезапуска плеера.
                if ui.button("Обновить список наборов").clicked() {
                    self.soundpacks = available_soundpacks();

                    // Если выбранный набор удалили, возвращаемся к Default.
                    if !self.soundpacks.contains(&self.selected_sound_pack) {
                        self.selected_sound_pack = "Default".to_string();
                        save_selected_sound_pack(&self.selected_sound_pack);
                    }
                }

                ui.separator();

                if ui.button("📦 Импортировать ZIP-набор").clicked() {
                    // Открываем окно выбора ZIP-файла.
                    if let Some(zip_path) = rfd::FileDialog::new()
                        .add_filter("ZIP-архив", &["zip"])
                        .pick_file()
                    {
                        // Передаём выбранный архив нашему импортёру.
                        match import_soundpack_zip(&zip_path) {
                            // Если импорт успешен.
                            Ok(pack_name) => {
                                // Обновляем список доступных наборов.
                                self.soundpacks = available_soundpacks();

                                // Автоматически выбираем новый набор.
                                self.selected_sound_pack = pack_name.clone();

                                // Сохраняем выбор пользователя.
                                save_selected_sound_pack(&pack_name);

                                self.soundpack_import_message =
                                    Some(format!("Набор «{}» успешно установлен!", pack_name));
                            }

                            // Если произошла ошибка.
                            Err(error) => {
                                self.soundpack_import_message =
                                    Some(format!("Ошибка импорта: {}", error));
                            }
                        }
                    }
                }

                ui.add_space(5.0);

                // Экспортируем выбранный звуковой набор.
                if ui.button("📤 Экспортировать выбранный набор").clicked()
                {
                    let default_name = format!("{}.zip", self.selected_sound_pack);

                    // Предлагаем пользователю выбрать место сохранения.
                    if let Some(save_path) = rfd::FileDialog::new()
                        .add_filter("ZIP-архив", &["zip"])
                        .set_file_name(&default_name)
                        .save_file()
                    {
                        let pack_name = self.selected_sound_pack.clone();

                        // Выполняем экспорт.
                        self.soundpack_import_message =
                            Some(match export_soundpack_zip(&pack_name, &save_path) {
                                Ok(count) => {
                                    format!(
                                        "Набор «{}» экспортирован! Файлов: {}",
                                        pack_name, count
                                    )
                                }

                                Err(error) => {
                                    format!("Ошибка экспорта: {}", error)
                                }
                            });
                    }
                }

                // Показываем результат импорта.
                if let Some(message) = &self.soundpack_import_message {
                    ui.label(message);
                }
            },
        );

        self.settings_open = settings_open;

        // --- СОХРАНЯЕМ РАЗМЕРЫ СУЩЕСТВУЮЩЕГО ПЛЕЕРА ---
        let player_panel_width = half_screen_width;
        // Получаем информацию о выбранной онлайн-композиции.
        // Информация только о реально воспроизводимом онлайн-треке.
        let online_track = self.current_online_track.as_ref().map(|track| {
            (
                track.title.clone(),
                track.uploader.clone(),
                track.thumbnail_url.clone(),
            )
        });

        // --- ПРАВАЯ ПАНЕЛЬ: СУЩЕСТВУЮЩИЙ ПЛЕЕР ---
        egui::SidePanel::right("player_panel")
            .resizable(false)
            .exact_width(player_panel_width)
            .show(ctx, |ui| {
                let available_height = ui.available_height();
                let available_width = ui.available_width();

                let max_size = (available_width - 40.0).min(available_height - 350.0);
                let cover_size = max_size.max(150.0);

                let content_height = cover_size + 350.0;
                let top_padding = if available_height > content_height {
                    (available_height - content_height) / 2.0
                } else {
                    20.0
                };

                ui.add_space(top_padding);

                ui.vertical_centered(|ui| {
                    // Большая обложка текущей композиции.
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(cover_size, cover_size),
                        egui::Sense::hover(),
                    );

                    if let Some((_, _, Some(url))) = online_track.as_ref() {
                        // Показываем обложку онлайн-трека.
                        ui.put(
                            rect,
                            egui::Image::new(url.as_str()).fit_to_exact_size(rect.size()),
                        );
                    } else if self.current_local_thumbnail.is_some() {
                        ui.painter().rect_filled(
                            rect,
                            egui::Rounding::ZERO,
                            egui::Color32::from_rgb(25, 25, 25),
                        );

                        let progress = self
                            .thumbnail_transition_started
                            .map(|start| ((now - start) / 0.6).clamp(0.0, 1.0))
                            .unwrap_or(0.0);

                        // Старый кадр постепенно исчезает.
                        if let Some(current) = self.current_local_thumbnail.as_ref() {
                            let opacity = if self.next_local_thumbnail.is_some() {
                                1.0 - progress
                            } else {
                                1.0
                            };

                            paint_video_frame(ui, rect, current, opacity as f32);
                        }

                        // Новый кадр постепенно проявляется поверх старого.
                        if let Some(next) = self.next_local_thumbnail.as_ref() {
                            paint_video_frame(ui, rect, next, progress as f32);
                        }
                    } else {
                        // Стандартная заглушка, если кадр получить не удалось.
                        ui.painter().rect_filled(
                            rect,
                            egui::Rounding::ZERO,
                            egui::Color32::from_rgb(45, 45, 45),
                        );

                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Обложка",
                            egui::FontId::proportional((cover_size * 0.1).max(24.0)),
                            egui::Color32::GRAY,
                        );
                    }

                    ui.add_space(27.5);

                    // Название и исполнитель
                    let mut track_title = "Название трека".to_string();
                    let mut track_artist = "Исполнитель".to_string();

                    if let Some(path) = &self.current_file_path {
                        let path_obj = std::path::Path::new(path);
                        if let Some(stem) = path_obj.file_stem() {
                            let stem_str = stem.to_string_lossy();
                            let parts: Vec<&str> = stem_str.split(" - ").collect();

                            if parts.len() >= 2 {
                                track_artist = parts[0].trim().to_string();
                                track_title = parts[1..].join(" - ").trim().to_string();
                            } else {
                                track_title = stem_str.to_string();
                            }
                        }
                    }
                    // Если выбран онлайн-трек, показываем его данные
                    // вместо информации о последнем локальном файле.
                    if let Some((title, artist, _)) = online_track.as_ref() {
                        track_title = title.clone();
                        track_artist = artist.clone();
                    }

                    ui.heading(track_title);
                    ui.label(egui::RichText::new(track_artist).color(egui::Color32::GRAY));
                    if online_track.is_some() {
                        ui.label(
                            egui::RichText::new("ОНЛАЙН • воспроизведение пока не подключено")
                                .size(12.0)
                                .color(egui::Color32::GRAY),
                        );
                    }
                    // ТВОЙ ОТСТУП 70.0
                    ui.add_space(55.0);

                    // Элементы управления
                    let controls_width = (ui.available_width() * 0.8).min(500.0);

                    ui.allocate_ui_with_layout(
                        egui::vec2(controls_width, 120.0),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            // ВЕРХНИЙ РЯД: Громкость слева и три одинаковые кнопки по центру.
                            ui.horizontal(|ui| {
                                let play_btn_size = 65.0;
                                let row_width = ui.available_width();
                                let item_spacing = ui.spacing().item_spacing.x;
                                // Между пятью элементами ряда будет четыре промежутка.
                                let side_width =
                                    (row_width - play_btn_size * 3.0 - item_spacing * 4.0).max(0.0)
                                        / 2.0;

                                // Левая часть: громкость.
                                ui.allocate_ui(egui::vec2(side_width, play_btn_size), |ui| {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let mut vol = self.volume;
                                            // Подстраиваем ширину ползунка под место слева от кнопок.
                                            ui.spacing_mut().slider_width =
                                                (side_width - 38.0).clamp(35.0, 70.0);
                                            if ui
                                                .add(
                                                    egui::Slider::new(&mut vol, 0.0..=1.0)
                                                        .show_value(false),
                                                )
                                                .changed()
                                            {
                                                self.volume = vol;
                                                if let Some(sink) = &self.sink {
                                                    sink.set_volume(vol);
                                                }
                                            }
                                            ui.label(egui::RichText::new("VOL").size(14.0));
                                        },
                                    );
                                });

                                // Перемотка назад на 10 секунд.
                                let rewind_button =
                                    egui::Button::new(egui::RichText::new("Ι◀").size(36.0))
                                        .min_size(egui::vec2(play_btn_size, play_btn_size))
                                        .rounding(egui::Rounding::ZERO);
                                if ui.add(rewind_button).clicked() {
                                    self.seek_by(-10.0);
                                }

                                // Центральная кнопка Play / Pause.
                                let play_icon = if self.is_playing { "ΙΙ" } else { "▶" };
                                let play_button =
                                    egui::Button::new(egui::RichText::new(play_icon).size(36.0))
                                        .min_size(egui::vec2(play_btn_size, play_btn_size))
                                        .rounding(egui::Rounding::ZERO);

                                if ui.add(play_button).clicked() {
                                    if let Some(sink) = &self.sink {
                                        if sink.is_paused() {
                                            sink.play();
                                            self.is_playing = true;
                                        } else {
                                            sink.pause();
                                            self.is_playing = false;
                                        }
                                    }
                                }

                                // Перемотка вперёд на 10 секунд.
                                let forward_button =
                                    egui::Button::new(egui::RichText::new("▶Ι").size(36.0))
                                        .min_size(egui::vec2(play_btn_size, play_btn_size))
                                        .rounding(egui::Rounding::ZERO);
                                if ui.add(forward_button).clicked() {
                                    self.seek_by(10.0);
                                }

                                // Правая часть сохраняет симметрию расположения кнопок.
                                ui.allocate_space(egui::vec2(side_width, play_btn_size));
                            });

                            ui.add_space(15.0);

                            // НИЖНИЙ РЯД: Ползунок перемотки
                            ui.horizontal(|ui| {
                                let mut position = self.current_position;
                                let current_mins = (position / 60.0) as i32;
                                let current_secs = (position % 60.0) as i32;
                                let total_mins = (self.total_duration / 60.0) as i32;
                                let total_secs = (self.total_duration % 60.0) as i32;

                                ui.spacing_mut().slider_width =
                                    (ui.available_width() - 110.0).max(50.0);

                                let slider = ui.add(
                                    egui::Slider::new(&mut position, 0.0..=self.total_duration)
                                        .show_value(false),
                                );

                                if slider.changed() {
                                    if let Some(sink) = &self.sink {
                                        let _ = sink.try_seek(Duration::from_secs_f64(position));
                                        self.current_position = position;
                                    }
                                }

                                ui.label(format!(
                                    "{:02}:{:02}/{:02}:{:02}",
                                    current_mins, current_secs, total_mins, total_secs
                                ));

                                if !slider.is_pointer_button_down_on() {
                                    if let Some(sink) = &self.sink {
                                        if !sink.is_paused() && !sink.empty() {
                                            self.current_position = sink.get_pos().as_secs_f64();
                                        }
                                    }
                                }
                            });
                        },
                    );
                });
            });
    }
}

fn paint_app_window_shadow(ctx: &egui::Context, window_rect: egui::Rect, style: AppWindowStyle) {
    // Отдельный слой между панелями и плавающими окнами.
    let layer_id = egui::LayerId::new(
        egui::Order::PanelResizeLine,
        egui::Id::new("app_window_shadows"),
    );

    let painter = ctx.layer_painter(layer_id);

    // Создаём прямоугольник тени.
    let shadow_rect = window_rect
        .expand(style.shadow_expand)
        .translate(style.shadow_offset);

    // Рисуем одну сплошную фигуру с квадратными углами.
    painter.rect_filled(shadow_rect, egui::Rounding::ZERO, style.shadow_color);
}

fn toggle_switch(ui: &mut egui::Ui, value: &mut bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(42.0, 22.0), egui::Sense::click());

    let changed = response.clicked();

    if changed {
        *value = !*value;
    }

    // Белый корпус во включённом состоянии.
    let fill = if *value {
        egui::Color32::WHITE
    } else {
        ui.visuals().widgets.inactive.bg_fill
    };

    // Корпус с острыми углами.
    ui.painter().rect_filled(rect, egui::Rounding::ZERO, fill);

    // Положение квадратного переключателя.
    let knob_offset = 11.0;

    let knob_x = if *value {
        rect.right() - knob_offset
    } else {
        rect.left() + knob_offset
    };

    // Контрастный цвет бегунка.
    let knob_color = if *value {
        egui::Color32::from_rgb(25, 25, 25)
    } else {
        egui::Color32::WHITE
    };

    let knob_rect =
        egui::Rect::from_center_size(egui::pos2(knob_x, rect.center().y), egui::vec2(14.0, 14.0));

    ui.painter()
        .rect_filled(knob_rect, egui::Rounding::ZERO, knob_color);

    response.on_hover_text(if *value {
        "Дополнительные звуки включены"
    } else {
        "Дополнительные звуки выключены"
    });

    changed
}

fn show_app_window<R>(
    ctx: &egui::Context,
    id: &'static str,
    title: &'static str,
    open: &mut bool,
    style: AppWindowStyle,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> Option<egui::InnerResponse<Option<R>>> {
    // Создаём окно с единым оформлением.
    let response = egui::Window::new(title)
        .id(egui::Id::new(id))
        .open(open)
        .resizable(false)
        .collapsible(false)
        .frame(
            egui::Frame::window(&ctx.style())
                .rounding(style.corner_radius)
                .shadow(egui::epaint::Shadow::NONE)
                .outer_margin(egui::Margin::ZERO),
        )
        .show(ctx, add_contents);

    // Если окно существует, рисуем под ним нашу тень.
    if let Some(window_response) = &response {
        paint_app_window_shadow(ctx, window_response.response.rect, style);
    }

    response
}

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_maximized(true)
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Music Player",
        options,
        Box::new(|cc| Ok(Box::new(MusicPlayerApp::new(cc)))),
    )
}
