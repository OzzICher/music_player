#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use rodio::{Decoder, OutputStream, Sink, Source};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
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
}

impl MusicPlayerApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut fonts = egui::FontDefinitions::default();

        // Шрифты
        if let Ok(font_data) = std::fs::read("C:\\Windows\\Fonts\\segoeui.ttf") {
            fonts.font_data.insert("segoe".to_owned(), egui::FontData::from_owned(font_data));
            fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().insert(0, "segoe".to_owned());
            fonts.families.get_mut(&egui::FontFamily::Monospace).unwrap().insert(0, "segoe".to_owned());
        }
        if let Ok(font_data) = std::fs::read("C:\\Windows\\Fonts\\msgothic.ttc") {
            fonts.font_data.insert("msgothic".to_owned(), egui::FontData::from_owned(font_data));
            fonts.families.get_mut(&egui::FontFamily::Proportional).unwrap().push("msgothic".to_owned());
            fonts.families.get_mut(&egui::FontFamily::Monospace).unwrap().push("msgothic".to_owned());
        }
        cc.egui_ctx.set_fonts(fonts);

        let _stream = rodio::OutputStreamBuilder::open_default_stream().expect("Не удалось открыть аудио-устройство");

        // Твой документ Google
        let doc_url = "https://docs.google.com/document/d/1OzwXUWevX2lR5hBnWlhTgPY5b12vYJXhVI7bpbp3nLk/export?format=txt";
        
        let mut ticker_text = "Загрузка текста...".to_string();
        if let Ok(resp) = reqwest::blocking::get(doc_url) {
            if let Ok(text) = resp.text() {
                if text.contains("<html") || text.contains("<!DOCTYPE") {
                    ticker_text = "Ошибка: Документ не доступен публично. Включите доступ по ссылке!".to_string();
                } else {
                    ticker_text = text.lines().collect::<Vec<_>>().join(" • ");
                }
            }
        }

        let (track_event_tx, track_event_rx) = mpsc::channel();
        let track_generation = Arc::new(AtomicU64::new(0));
        let track_gate = Arc::new(Mutex::new(()));
        let (update_event_tx, update_event_rx) = mpsc::channel();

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

        self.total_duration = source.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);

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

        if sink.try_seek(Duration::from_secs_f64(target_position)).is_ok() {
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

                    let duration = source.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);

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

fn draw_file_tree(ui: &mut egui::Ui, path: &std::path::Path, current_file: &Option<String>) -> Option<(String, bool)> {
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
                egui::CollapsingHeader::new(format!("📁 {}", folder_name))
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
                    self.update_state = UpdateState::Message(
                        format!("Не удалось проверить обновления: {error}"),
                    );
                }
                UpdateEvent::InstallFinished(Ok(())) => {
                    self.update_state = UpdateState::UpToDate;
                }
                UpdateEvent::InstallFinished(Err(error)) => {
                    self.update_state = UpdateState::Message(
                        format!("Не удалось установить обновление: {error}"),
                    );
                }
            }
        }

        // Забираем события от фонового аудиопотока, когда интерфейс снова обновится.
        while let Ok(event) = self.track_event_rx.try_recv() {
            match event {
                PlayerEvent::TrackChanged { generation, path, duration }
                    if generation == self.track_generation.load(Ordering::SeqCst) =>
                {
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
            .show(ctx, |ui| {
                // Получаем точные координаты нашей панели
                let rect = ui.max_rect();
                // Вычисляем точную середину экрана (так же, как для SidePanel)
                let half_screen_width = ctx.screen_rect().width() / 2.0;

                // Рисуем вертикальную линию ровно по центру
                let stroke = ui.visuals().widgets.noninteractive.bg_stroke;
                ui.painter().vline(half_screen_width, rect.y_range(), stroke);

                // 1. ЛЕВАЯ ПОЛОВИНА (Бегущая строка)
                let left_rect = egui::Rect::from_min_max(rect.min, egui::pos2(half_screen_width, rect.max.y));
                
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
                    egui::pos2(left_rect.left() + left_rect.width() - offset, left_rect.center().y - galley.size().y / 2.0),
                    galley,
                    egui::Color32::WHITE,
                );
                ctx.request_repaint();

                // 2. ПРАВАЯ ПОЛОВИНА (Сессия)
                let right_rect = egui::Rect::from_min_max(egui::pos2(half_screen_width, rect.min.y), rect.max);
                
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
                    egui::pos2(right_rect.center().x - text_galley.size().x / 2.0, right_rect.center().y - text_galley.size().y / 2.0),
                    text_galley,
                    egui::Color32::GRAY,
                );
            });

        // --- ЛЕВАЯ ПАНЕЛЬ ---
        let half_screen_width = ctx.screen_rect().width() / 2.0;

        egui::SidePanel::left("left_panel")
            .resizable(false)
            .exact_width(half_screen_width)
            .show(ctx, |ui| {
                
                // 2. ВЕРХНЯЯ ЧАСТЬ ПАНЕЛИ
                ui.add_space(10.0);
                ui.heading("Моя музыка");
                ui.separator();

                if ui.button("➕ Открыть файл...").clicked() {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("Аудио", &["mp3", "wav", "flac", "ogg", "m4a"])
                        .pick_file()
                    {
                        let path_str = path.to_string_lossy().to_string();
                        self.load_and_play(path_str, false);
                    }
                }

                let mut check_update_clicked = false;
                let mut install_update_clicked = false;
                egui::CollapsingHeader::new("Обновления")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.label(format!("Установлена версия: {}", env!("CARGO_PKG_VERSION")));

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
                            && !matches!(&self.update_state, UpdateState::Checking | UpdateState::Installing)
                        {
                            if ui.button("Проверить обновления").clicked() {
                                check_update_clicked = true;
                            }
                        }
                    });

                if check_update_clicked {
                    self.start_update_check();
                }
                if install_update_clicked {
                    self.start_update_install();
                }

                ui.add_space(10.0);
                ui.separator();
                ui.label(format!("Папка: {}", self.music_dir.display()));
                ui.add_space(5.0);

                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some((clicked_path, auto_play)) =
                        draw_file_tree(ui, &self.music_dir, &self.current_file_path)
                    {
                        self.load_and_play(clicked_path, auto_play);
                    }
                });
            });

        // --- ПРАВАЯ ПАНЕЛЬ ---
        egui::CentralPanel::default().show(ctx, |ui| {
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
                    egui::Sense::hover()
                );
                
                ui.painter().rect_filled(rect, 0.0, egui::Color32::from_rgb(45, 45, 45));
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Обложка",
                    egui::FontId::proportional((cover_size * 0.1).max(24.0)), 
                    egui::Color32::GRAY,
                );

                ui.add_space(30.0);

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
                ui.add_space(70.0); 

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
                            let side_width = (row_width - play_btn_size * 3.0 - item_spacing * 4.0)
                                .max(0.0) / 2.0;

                            // Левая часть: громкость.
                            ui.allocate_ui(egui::vec2(side_width, play_btn_size), |ui| {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    let mut vol = self.volume;
                                    // Подстраиваем ширину ползунка под место слева от кнопок.
                                    ui.spacing_mut().slider_width = (side_width - 38.0).clamp(35.0, 70.0);
                                    if ui.add(egui::Slider::new(&mut vol, 0.0..=1.0).show_value(false)).changed() {
                                        self.volume = vol;
                                        if let Some(sink) = &self.sink {
                                            sink.set_volume(vol);
                                        }
                                    }
                                    ui.label(egui::RichText::new("VOL").size(14.0));
                                });
                            });

                            // Перемотка назад на 10 секунд.
                            let rewind_button = egui::Button::new(
                                egui::RichText::new("Ι◀").size(36.0)
                            )
                            .min_size(egui::vec2(play_btn_size, play_btn_size));
                            if ui.add(rewind_button).clicked() {
                                self.seek_by(-10.0);
                            }

                            // Центральная кнопка Play / Pause.
                            let play_icon = if self.is_playing { "ΙΙ" } else { "▶" };
                            let play_button = egui::Button::new(egui::RichText::new(play_icon).size(36.0))
                                .min_size(egui::vec2(play_btn_size, play_btn_size));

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
                            let forward_button = egui::Button::new(
                                egui::RichText::new("▶Ι").size(36.0)
                            )
                            .min_size(egui::vec2(play_btn_size, play_btn_size));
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
                            
                            ui.spacing_mut().slider_width = (ui.available_width() - 110.0).max(50.0);

                            let slider = ui.add(
                                egui::Slider::new(&mut position, 0.0..=self.total_duration)
                                    .show_value(false)
                            );

                            if slider.changed() {
                                if let Some(sink) = &self.sink {
                                    let _ = sink.try_seek(Duration::from_secs_f64(position));
                                    self.current_position = position;
                                }
                            }
                            
                            ui.label(format!("{:02}:{:02}/{:02}:{:02}", current_mins, current_secs, total_mins, total_secs));

                            if !slider.is_pointer_button_down_on() {
                                if let Some(sink) = &self.sink {
                                    if !sink.is_paused() && !sink.empty() {
                                        self.current_position = sink.get_pos().as_secs_f64();
                                    }
                                }
                            }
                        });
                    }
                );
            });
        });
    }
}

fn main() -> Result<(), eframe::Error> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1000.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Rust Music Player",
        options,
        Box::new(|cc| Ok(Box::new(MusicPlayerApp::new(cc)))),
    )
}