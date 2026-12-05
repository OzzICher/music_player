use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

/// Находит FFmpeg в собственной папке U ARE DREAMING.
pub fn ffmpeg_path() -> Result<PathBuf, String> {
    let app_data = std::env::var_os("APPDATA").ok_or("Не удалось определить папку AppData.")?;

    let path = PathBuf::from(app_data)
        .join("music_player")
        .join("tools")
        .join("ffmpeg.exe");

    if !path.is_file() {
        return Err(format!("Не найден FFmpeg: {}", path.display()));
    }

    Ok(path)
}

/// Преобразует аудиодорожку в отдельный временный WAV.
pub fn convert_to_wav(input_path: &Path) -> Result<PathBuf, String> {
    if !input_path.is_file() {
        return Err("Исходный файл не найден.".to_string());
    }

    let ffmpeg = ffmpeg_path()?;

    let app_data = std::env::var_os("APPDATA").ok_or("Не удалось определить папку AppData.")?;

    let cache_dir = PathBuf::from(app_data)
        .join("music_player")
        .join("cache")
        .join("converted");

    std::fs::create_dir_all(&cache_dir).map_err(|e| format!("Ошибка создания папки кэша: {e}"))?;

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();

    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);

    let output_path = cache_dir.join(format!(
        "udreaming_{}_{}_{}.wav",
        timestamp,
        std::process::id(),
        id
    ));

    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(input_path)
        .args([
            "-map",
            "0:a:0",
            "-vn",
            "-c:a",
            "pcm_s16le",
            "-ar",
            "44100",
            "-ac",
            "2",
        ])
        .arg(&output_path)
        .output()
        .map_err(|e| format!("Не удалось запустить FFmpeg: {e}"))?;

    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();

        let _ = std::fs::remove_file(&output_path);

        return Err(if error.is_empty() {
            "FFmpeg не смог преобразовать аудиофайл.".to_string()
        } else {
            error
        });
    }

    let metadata = std::fs::metadata(&output_path)
        .map_err(|e| format!("Не найден результат конвертации: {e}"))?;

    if metadata.len() <= 44 {
        let _ = std::fs::remove_file(&output_path);
        return Err("FFmpeg создал пустой WAV-файл.".to_string());
    }

    Ok(output_path)
}

/// Извлекает первый кадр видео и сохраняет его в кэш.
pub fn extract_video_thumbnail(input_path: &Path) -> Result<PathBuf, String> {
    if !input_path.is_file() {
        return Err("Исходный видеофайл не найден.".to_string());
    }

    let ffmpeg = ffmpeg_path()?;
    let metadata =
        std::fs::metadata(input_path).map_err(|e| format!("Не удалось прочитать файл: {e}"))?;

    let app_data = std::env::var_os("APPDATA").ok_or("Не удалось определить папку AppData.")?;

    let cache_dir = PathBuf::from(app_data)
        .join("music_player")
        .join("cache")
        .join("thumbnails");

    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("Не удалось создать кэш обложек: {e}"))?;

    // Формируем ключ кэша из пути и характеристик файла.
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|time| time.as_nanos())
        .unwrap_or(0);

    let mut hasher = DefaultHasher::new();

    input_path.to_string_lossy().hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    modified.hash(&mut hasher);

    let cache_path = cache_dir.join(format!("{:016x}.jpg", hasher.finish()));

    // Если кадр уже извлекался, используем готовый файл.
    if cache_path.is_file() {
        return Ok(cache_path);
    }

    // Временное имя защищает от конфликтов параллельных операций.
    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);

    let temporary_path = cache_dir.join(format!("frame_{}_{}.jpg", std::process::id(), id));

    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(input_path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=960:540:force_original_aspect_ratio=decrease",
            "-q:v",
            "3",
        ])
        .arg(&temporary_path)
        .output()
        .map_err(|e| format!("Не удалось запустить FFmpeg: {e}"))?;

    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();

        let _ = std::fs::remove_file(&temporary_path);

        return Err(if error.is_empty() {
            "Не удалось извлечь кадр видео.".to_string()
        } else {
            error
        });
    }

    if !temporary_path.is_file() {
        return Err("FFmpeg не создал изображение.".to_string());
    }

    // Помещаем готовый кадр в кэш.
    if let Err(error) = std::fs::rename(&temporary_path, &cache_path) {
        let _ = std::fs::remove_file(&temporary_path);

        // Возможно, такой кадр уже успел создать другой поток.
        if cache_path.is_file() {
            return Ok(cache_path);
        }

        return Err(format!("Не удалось сохранить обложку: {error}"));
    }

    Ok(cache_path)
}

/// Извлекает кадр видео по номеру.
/// Один шаг соответствует трём секундам видео.
pub fn extract_video_frame(input_path: &Path, frame_index: u64) -> Result<PathBuf, String> {
    const FRAME_INTERVAL: u64 = 3;

    if !input_path.is_file() {
        return Err("Исходный видеофайл не найден.".to_string());
    }

    let ffmpeg = ffmpeg_path()?;

    let metadata =
        std::fs::metadata(input_path).map_err(|e| format!("Не удалось прочитать файл: {e}"))?;

    let app_data = std::env::var_os("APPDATA").ok_or("Не удалось определить папку AppData.")?;

    let cache_dir = PathBuf::from(app_data)
        .join("music_player")
        .join("cache")
        .join("thumbnails");

    std::fs::create_dir_all(&cache_dir).map_err(|e| format!("Ошибка создания кэша: {e}"))?;

    // Учитываем характеристики видео и номер кадра.
    // Благодаря этому повторно используем уже извлечённые изображения.
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|time| time.as_nanos())
        .unwrap_or(0);

    let mut hasher = DefaultHasher::new();

    input_path.to_string_lossy().hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    modified.hash(&mut hasher);
    frame_index.hash(&mut hasher);

    let cache_path = cache_dir.join(format!("{:016x}.jpg", hasher.finish()));

    if cache_path.is_file() {
        return Ok(cache_path);
    }

    let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);

    let temporary_path = cache_dir.join(format!("frame_{}_{}.jpg", std::process::id(), id));

    let timestamp = frame_index.saturating_mul(FRAME_INTERVAL).to_string();

    let output = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-ss",
        ])
        .arg(&timestamp)
        .arg("-i")
        .arg(input_path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=960:540:force_original_aspect_ratio=decrease",
            "-q:v",
            "3",
        ])
        .arg(&temporary_path)
        .output()
        .map_err(|e| format!("Не удалось запустить FFmpeg: {e}"))?;

    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr).trim().to_string();

        let _ = std::fs::remove_file(&temporary_path);

        return Err(if error.is_empty() {
            "Не удалось извлечь кадр видео.".to_string()
        } else {
            error
        });
    }

    if !temporary_path.is_file() {
        return Err("FFmpeg не создал изображение.".to_string());
    }

    if let Err(error) = std::fs::rename(&temporary_path, &cache_path) {
        let _ = std::fs::remove_file(&temporary_path);

        if cache_path.is_file() {
            return Ok(cache_path);
        }

        return Err(format!("Не удалось сохранить кадр: {error}"));
    }

    Ok(cache_path)
}
