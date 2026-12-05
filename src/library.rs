use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_IMPORT_ID: AtomicU64 = AtomicU64::new(1);

pub struct ImportReport {
    pub copied: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

/// Проверяет, поддерживается ли аудиоформат.
pub fn is_supported_audio_file(path: &Path) -> bool {
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_lowercase();

    matches!(
        extension.as_str(),
        "mp3" | "wav" | "flac" | "ogg" | "m4a" | "mp4"
    )
}

/// Подбирает свободное имя, не перезаписывая существующий файл.
fn unique_destination(destination: &Path, source: &Path) -> Option<PathBuf> {
    let file_name = source.file_name()?;

    let first_candidate = destination.join(file_name);

    if !first_candidate.exists() {
        return Some(first_candidate);
    }

    let stem = source.file_stem().unwrap_or_default().to_string_lossy();

    let extension = source
        .extension()
        .map(|ext| ext.to_string_lossy().to_string());

    for number in 2..10000 {
        let new_name = match &extension {
            Some(ext) => format!("{stem} ({number}).{ext}"),
            None => format!("{stem} ({number})"),
        };

        let candidate = destination.join(new_name);

        if !candidate.exists() {
            return Some(candidate);
        }
    }

    None
}

/// Копирует поддерживаемые аудиофайлы в выбранный плейлист.
pub fn copy_files_into_folder(sources: Vec<PathBuf>, destination: PathBuf) -> ImportReport {
    let mut report = ImportReport {
        copied: 0,
        skipped: 0,
        errors: Vec::new(),
    };

    if let Err(error) = std::fs::create_dir_all(&destination) {
        report
            .errors
            .push(format!("Не удалось открыть папку назначения: {error}"));
        return report;
    }

    let destination_real =
        std::fs::canonicalize(&destination).unwrap_or_else(|_| destination.clone());

    for source in sources {
        // Пока принимаем файлы, а не целые папки.
        if !source.is_file() || !is_supported_audio_file(&source) {
            report.skipped += 1;
            continue;
        }

        // Не создаём копию, если файл уже лежит непосредственно
        // в выбранной папке.
        let source_parent = source
            .parent()
            .and_then(|parent| std::fs::canonicalize(parent).ok());

        if source_parent.as_deref() == Some(destination_real.as_path()) {
            report.skipped += 1;
            continue;
        }

        let Some(final_path) = unique_destination(&destination_real, &source) else {
            report
                .errors
                .push(format!("Не удалось подобрать имя для {}", source.display()));
            continue;
        };

        // Сначала копируем во временный файл.
        // В дерево попадёт только полностью скопированная композиция.
        let temp_id = NEXT_IMPORT_ID.fetch_add(1, Ordering::Relaxed);

        let temp_path = destination_real.join(format!(
            ".udreaming_import_{}_{}.tmp",
            std::process::id(),
            temp_id
        ));

        if let Err(error) = std::fs::copy(&source, &temp_path) {
            report
                .errors
                .push(format!("Ошибка копирования {}: {error}", source.display()));
            let _ = std::fs::remove_file(&temp_path);
            continue;
        }

        // Перемещаем готовый файл под окончательным именем.
        match std::fs::rename(&temp_path, &final_path) {
            Ok(()) => report.copied += 1,
            Err(error) => {
                let _ = std::fs::remove_file(&temp_path);

                report.errors.push(format!(
                    "Не удалось сохранить {}: {error}",
                    source.display()
                ));
            }
        }
    }

    report
}

/// Перемещает один аудиофайл в другую папку библиотеки.
/// Если имя занято, автоматически подбирает новое.
pub fn move_file_into_folder(source: &Path, destination: &Path) -> Result<PathBuf, String> {
    // Проверяем, что источник — обычный файл.
    let metadata = std::fs::symlink_metadata(source)
        .map_err(|error| format!("Не удалось прочитать файл: {error}"))?;

    if !metadata.file_type().is_file() || !is_supported_audio_file(source) {
        return Err("Этот тип файла нельзя переместить.".to_string());
    }

    // Создаём папку назначения, если её ещё нет.
    std::fs::create_dir_all(destination)
        .map_err(|error| format!("Не удалось открыть папку назначения: {error}"))?;

    let destination_real = std::fs::canonicalize(destination)
        .map_err(|error| format!("Не удалось определить папку: {error}"))?;

    let source_parent = source
        .parent()
        .and_then(|parent| std::fs::canonicalize(parent).ok())
        .ok_or_else(|| "Не удалось определить исходную папку.".to_string())?;

    // Если файл уже находится в этой папке, ничего не делаем.
    if source_parent == destination_real {
        return Ok(source.to_path_buf());
    }

    // Не перезаписываем существующие композиции.
    let final_path = unique_destination(&destination_real, source)
        .ok_or_else(|| "Не удалось подобрать свободное имя файла.".to_string())?;

    // Сначала пробуем обычное быстрое перемещение.
    match std::fs::rename(source, &final_path) {
        Ok(()) => return Ok(final_path),

        // Если перемещение между дисками невозможно,
        // используем безопасное копирование с последующим удалением.
        Err(rename_error) => {
            let temp_id = NEXT_IMPORT_ID.fetch_add(1, Ordering::Relaxed);

            let temp_path = destination_real.join(format!(
                ".udreaming_move_{}_{}.tmp",
                std::process::id(),
                temp_id,
            ));

            if let Err(copy_error) = std::fs::copy(source, &temp_path) {
                let _ = std::fs::remove_file(&temp_path);

                return Err(format!(
                    "Не удалось переместить файл ({rename_error}). \
                     Не удалось скопировать его: {copy_error}"
                ));
            }

            // Сначала завершаем создание файла в новой папке.
            if let Err(error) = std::fs::rename(&temp_path, &final_path) {
                let _ = std::fs::remove_file(&temp_path);

                return Err(format!("Не удалось завершить перемещение: {error}"));
            }

            // Удаляем оригинал только после успешного копирования.
            if let Err(error) = std::fs::remove_file(source) {
                // Не оставляем две копии, если оригинал удалить нельзя.
                let _ = std::fs::remove_file(&final_path);

                return Err(format!("Не удалось удалить исходный файл: {error}"));
            }

            Ok(final_path)
        }
    }
}
