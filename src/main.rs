#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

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
    sink: Option<Arc<Sink>>,
    current_position: f64,
    total_duration: f64,
    _stream: OutputStream,
    is_playing: bool,
    music_dir: std::path::PathBuf,
    volume: f32,
    ticker_text: String,
    total_listened: f64,
    track_event_tx: mpsc::Sender<PlayerEvent>,
    track_event_rx: mpsc::Receiver<PlayerEvent>,
    track_generation: Arc<AtomicU64>,
    track_gate: Arc<Mutex<()>>,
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
        // Настраиваем тень окон.
        cc.egui_ctx.style_mut(|style| {
            // Все окна с квадратными углами.
            style.visuals.window_rounding = egui::Rounding::ZERO;

            style.visuals.window_shadow = egui::epaint::Shadow::NONE;
        });

        let _stream = rodio::OutputStreamBuilder::open_default_stream()
            .expect("Не удалось открыть аудио-устройство");

        // Твой документ Google
        let doc_url = "https://docs.google.com/document/d/1OzwXUWevX2lR5hBnWlhTgPY5b12vYJXhVI7bpbp3nLk/export?format=txt";

        let mut ticker_text = "Загрузка текста...".to_string();
        if let Ok(resp) = reqwest::blocking::get(doc_url) {
            if let Ok(text) = resp.text() {
                if text.contains("<html") || text.contains("<!DOCTYPE") {
                    ticker_text =
                        "Ошибка: Документ не доступен публично. Включите доступ по ссылке!"
                            .to_string();
                } else {
                    ticker_text = text.lines().collect::<Vec<_>>().join(" • ");
                }
            }
        }

        let (track_event_tx, track_event_rx) = mpsc::channel();
        let track_generation = Arc::new(AtomicU64::new(0));
        let track_gate = Arc::new(Mutex::new(()));
        let (update_event_tx, update_event_rx) = mpsc::channel();
        let additional_sounds = load_additional_sounds();
        let sound_volume = load_sound_volume();
        let soundpacks = available_soundpacks();

        let selected_sound_pack = load_selected_sound_pack(&soundpacks);

        let mut app = Self {
            current_file_path: None,
            sink: None,
            current_position: 0.0,
            total_duration: 0.0,
            _stream,
            is_playing: false,
            music_dir: dirs::audio_dir().unwrap_or_else(|| std::path::PathBuf::from("C:\\")),
            volume: 1.0,
            ticker_text,
            total_listened: 0.0,
            track_event_tx,
            track_event_rx,
            track_generation,
            track_gate,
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
        // Сначала отменяем старый фоновый поток и останавливаем старый трек.
        let generation;
        {
            let _guard = self.track_gate.lock().unwrap();
            generation = self.track_generation.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(sink) = &self.sink {
                sink.stop();
            }
        }

        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("Ошибка открытия файла: {}", e);
                return;
            }
        };

        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let source = match Decoder::builder()
            .with_data(file)
            .with_byte_len(len)
            .with_seekable(true)
            .build()
        {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Ошибка декодирования: {}", e);
                return;
            }
        };

        self.total_duration = source
            .total_duration()
            .map(|d| d.as_secs_f64())
            .unwrap_or(0.0);

        let sink = rodio::Sink::connect_new(self._stream.mixer());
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
        self.current_file_path = Some(path.clone());
        self.current_position = 0.0;

        // Автопереход теперь работает в отдельном потоке и не зависит от окна.
        self.start_auto_next_worker(sink, path, generation);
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
        let path_obj = std::path::Path::new(&current_path);
        let Some(parent_dir) = path_obj.parent() else {
            return;
        };

        let mut files: Vec<String> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(parent_dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.is_file() {
                    if let Some(ext) = p.extension() {
                        let ext_str = ext.to_string_lossy().to_lowercase();
                        if matches!(ext_str.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a") {
                            files.push(p.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }
        files.sort();

        let Some(mut current_idx) = files.iter().position(|f| f == &current_path) else {
            return;
        };

        let generation_counter = Arc::clone(&self.track_generation);
        let track_gate = Arc::clone(&self.track_gate);
        let event_tx = self.track_event_tx.clone();

        std::thread::spawn(move || {
            loop {
                if generation_counter.load(Ordering::SeqCst) != generation {
                    return;
                }

                // Ожидаем окончания текущего файла. Это ожидание не зависит от интерфейса.
                sink.sleep_until_end();

                if generation_counter.load(Ordering::SeqCst) != generation {
                    return;
                }

                let mut next_loaded = false;

                // Если один файл повреждён, пробуем следующий поддерживаемый файл в папке.
                for _ in 0..files.len() {
                    current_idx = (current_idx + 1) % files.len();
                    let next_path = files[current_idx].clone();

                    let file = match std::fs::File::open(&next_path) {
                        Ok(file) => file,
                        Err(_) => continue,
                    };

                    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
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
                        .map(|d| d.as_secs_f64())
                        .unwrap_or(0.0);

                    // Не даём старому потоку добавить трек после ручного выбора другого файла.
                    {
                        let _guard = track_gate.lock().unwrap();
                        if generation_counter.load(Ordering::SeqCst) != generation {
                            return;
                        }
                        sink.append(source);
                        let _ = event_tx.send(PlayerEvent::TrackChanged {
                            generation,
                            path: next_path,
                            duration,
                        });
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
        .repo_name("music_player")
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

fn draw_file_tree(
    ui: &mut egui::Ui,
    path: &std::path::Path,
    current_file: &Option<String>,
) -> Option<(String, bool)> {
    let mut clicked_file = None;

    if let Ok(entries) = std::fs::read_dir(path) {
        let mut entries: Vec<_> = entries.filter_map(|e| e.ok()).collect();
        entries.sort_by_key(|e| {
            let is_dir = e.path().is_dir();
            (is_dir, e.file_name().to_string_lossy().to_lowercase())
        });

        for entry in entries {
            let entry_path = entry.path();
            if entry_path.is_dir() {
                let folder_name = entry_path.file_name().unwrap_or_default().to_string_lossy();
                egui::CollapsingHeader::new(
                    egui::RichText::new(format!("💿PLAYLIST {}", folder_name)).size(18.0),
                )
                .default_open(false)
                .show(ui, |ui| {
                    if let Some(file) = draw_file_tree(ui, &entry_path, current_file) {
                        clicked_file = Some(file);
                    }
                });
            } else if let Some(ext) = entry_path.extension() {
                let ext_str = ext.to_string_lossy().to_lowercase();
                if matches!(ext_str.as_str(), "mp3" | "wav" | "flac" | "ogg" | "m4a") {
                    let file_name = entry_path.file_name().unwrap_or_default().to_string_lossy();
                    let path_str = entry_path.to_string_lossy().to_string();
                    let is_selected = current_file.as_ref().map_or(false, |f| f == &path_str);

                    let response = ui.selectable_label(is_selected, format!("🎵 {}", file_name));

                    // Одинарный клик выбирает трек и загружает его на паузе.
                    // Двойной клик сразу запускает воспроизведение.
                    if response.double_clicked() {
                        clicked_file = Some((path_str, true));
                    } else if response.clicked() {
                        clicked_file = Some((path_str, false));
                    }
                }
            }
        }
    }
    clicked_file
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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

        // Забираем события от фонового аудиопотока, когда интерфейс снова обновится.
        while let Ok(event) = self.track_event_rx.try_recv() {
            match event {
                PlayerEvent::TrackChanged {
                    generation,
                    path,
                    duration,
                } if generation == self.track_generation.load(Ordering::SeqCst) => {
                    self.current_file_path = Some(path);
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
                            let settings_button = if self.settings_open {
                                egui::Button::new("⚙").stroke(
                                    egui::Stroke::new(
                                        1.5,
                                        egui::Color32::from_rgb(46, 160, 90),
                                    ),
                                )
                            } else {
                                egui::Button::new("⚙")
                            };

                            if ui.add_sized(
                                egui::vec2(30.0, 28.0),
                                settings_button,
                            )
                            .on_hover_text("Настройки")
                            .clicked()
                            {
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
                        .min((ui.available_height() - 90.0).max(0.0));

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
                                                    egui::Color32::GREEN,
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
                                            .add_filter("Аудио", &["mp3", "wav", "flac", "ogg", "m4a"])
                                            .pick_file()
                                        {
                                            let path_str = path.to_string_lossy().to_string();
                                            self.load_and_play(path_str, false);
                                        }
                                    }

                                    ui.add_space(10.0);
                                    ui.label(format!("Папка: {}", self.music_dir.display()));
                                    ui.add_space(5.0);

                                    let list_height = ui.available_height().max(0.0);

                                    egui::ScrollArea::vertical()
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
                                                        )
                                                    {
                                                        self.load_and_play(clicked_path, auto_play);
                                                    }
                                                },
                                            );
                                        });
                                },
                            );
                        }

                        // ВКЛАДКА «ОНЛАЙН-ПОИСК»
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
                                    ui.heading("Онлайн-поиск");
                                    ui.label("Здесь появится поиск музыки.");
                                },
                            );
                        }
                    }
                });


                // 3. ОБРАБОТЧИКИ НАЖАТИЙ.
                if check_update_clicked {
                    self.start_update_check();
                }

                if install_update_clicked {
                    self.start_update_install();
                }




        });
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
                    // Обложка
                    let (rect, _) = ui.allocate_exact_size(
                        egui::vec2(cover_size, cover_size),
                        egui::Sense::hover(),
                    );

                    ui.painter()
                        .rect_filled(rect, 0.0, egui::Color32::from_rgb(45, 45, 45));
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Обложка",
                        egui::FontId::proportional((cover_size * 0.1).max(24.0)),
                        egui::Color32::GRAY,
                    );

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

                    ui.heading(track_title);
                    ui.label(egui::RichText::new(track_artist).color(egui::Color32::GRAY));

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

    let radius = 11.0;

    // Цвет фона переключателя.
    let fill = if *value {
        egui::Color32::from_rgb(46, 160, 90)
    } else {
        ui.visuals().widgets.inactive.bg_fill
    };

    // Рисуем корпус переключателя.
    ui.painter()
        .rect_filled(rect, egui::Rounding::same(radius), fill);

    // Положение бегунка зависит от состояния.
    let knob_x = if *value {
        rect.right() - radius
    } else {
        rect.left() + radius
    };

    // Рисуем бегунок.
    ui.painter().circle_filled(
        egui::pos2(knob_x, rect.center().y),
        8.0,
        egui::Color32::WHITE,
    );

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
        viewport: egui::ViewportBuilder::default().with_maximized(true),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Music Player",
        options,
        Box::new(|cc| Ok(Box::new(MusicPlayerApp::new(cc)))),
    )
}
