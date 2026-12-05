use std::path::Path;
use std::process::Command;

/// Информация об одном результате YouTube-поиска.
#[derive(Debug, Clone)]
pub struct YouTubeTrack {
    pub id: String,
    pub title: String,
    pub uploader: String,
    pub duration_seconds: Option<u64>,
    pub thumbnail_url: Option<String>,
    pub webpage_url: String,
}

/// Ищет видео на YouTube через yt-dlp.
///
/// yt_dlp_path — путь к yt-dlp.exe.
/// max_results — сколько результатов запросить.
pub fn search_youtube(
    query: &str,
    max_results: usize,
    yt_dlp_path: &Path,
) -> Result<Vec<YouTubeTrack>, String> {
    let query = query.trim();

    if query.is_empty() {
        return Err("Поисковый запрос пустой.".to_string());
    }

    if !yt_dlp_path.is_file() {
        return Err(format!("Не найден yt-dlp.exe: {}", yt_dlp_path.display()));
    }

    // Не позволяем случайно запросить слишком много результатов.
    let count = max_results.clamp(1, 20);

    let search_query = format!("ytsearch{}:{}", count, query);

    // Запускаем yt-dlp. Скачивание самого видео запрещено.
    let output = Command::new(yt_dlp_path)
        .args([
            "--no-warnings",
            "--no-progress",
            "--flat-playlist",
            "--skip-download",
            "--dump-single-json",
        ])
        .arg(&search_query)
        .output()
        .map_err(|error| format!("Не удалось запустить yt-dlp: {error}"))?;

    if !output.status.success() {
        let error_text = String::from_utf8_lossy(&output.stderr).trim().to_string();

        return Err(if error_text.is_empty() {
            "yt-dlp завершился с ошибкой.".to_string()
        } else {
            error_text
        });
    }

    // Разбираем полученный JSON.
    let data: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("Не удалось прочитать JSON: {error}"))?;

    let entries = data
        .get("entries")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "yt-dlp не вернул список результатов.".to_string())?;

    let mut tracks = Vec::new();

    for entry in entries {
        let Some(id) = get_string(entry, &["id"]) else {
            continue;
        };

        let Some(title) = get_string(entry, &["title"]) else {
            continue;
        };

        let uploader = get_string(entry, &["uploader", "channel"])
            .unwrap_or_else(|| "Неизвестный исполнитель".to_string());

        let duration_seconds = entry
            .get("duration")
            .and_then(serde_json::Value::as_f64)
            .map(|seconds| seconds.round() as u64);

        // Иногда миниатюра находится непосредственно в thumbnail,
        // иногда — внутри массива thumbnails.
        let thumbnail_url = get_string(entry, &["thumbnail"])
            .or_else(|| {
                entry
                    .get("thumbnails")?
                    .as_array()?
                    .iter()
                    .rev()
                    .find_map(|item| item.get("url")?.as_str().map(str::to_string))
            })
            .or_else(|| Some(format!("https://i.ytimg.com/vi/{}/mqdefault.jpg", id)));

        let webpage_url = get_string(entry, &["webpage_url", "original_url", "url"])
            .unwrap_or_else(|| format!("https://www.youtube.com/watch?v={id}"));

        tracks.push(YouTubeTrack {
            id,
            title,
            uploader,
            duration_seconds,
            thumbnail_url,
            webpage_url,
        });
    }

    if tracks.is_empty() {
        return Err("YouTube не вернул подходящих результатов.".to_string());
    }

    Ok(tracks)
}

/// Получает первое доступное текстовое поле из JSON.
fn get_string(value: &serde_json::Value, names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        value
            .get(*name)?
            .as_str()
            .filter(|text| !text.trim().is_empty())
            .map(str::to_string)
    })
}
