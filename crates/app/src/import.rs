//! Откуда берутся файлы: выбор, перетаскивание, очередь на разбор.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use kvak_library::ImportError;

use crate::app::App;
use crate::with;

const EXTENSIONS: &[&str] = &[
    "mp3", "wav", "ogg", "oga", "opus", "flac", "m4a", "aac", "aiff", "aif", "mp4", "m4v", "mov", "mkv",
    "webm", "mka", "caf",
];

/// Очередь добавления: «2 из 7».
#[derive(Default)]
pub struct Queue {
    files: VecDeque<PathBuf>,
    pub index: usize,
    pub total: usize,
}

impl Queue {
    pub fn push(&mut self, files: Vec<PathBuf>) {
        self.total += files.len();
        self.files.extend(files);
    }

    pub fn next(&mut self) -> Option<PathBuf> {
        let file = self.files.pop_front();
        match file {
            Some(_) => self.index += 1,
            None => *self = Self::default(),
        }
        file
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// Системный выбор файлов. Асинхронно: окно выбора крутит свой цикл событий,
/// и держать в это время состояние приложения нельзя.
pub fn pick_files() {
    let _ = slint::spawn_local(async {
        let dialog = rfd::AsyncFileDialog::new().add_filter("Audio, video", EXTENSIONS);
        if let Some(files) = dialog.pick_files().await {
            let files = files.iter().map(|f| f.path().to_path_buf()).collect();
            with(move |a| a.import(files));
        }
    });
}

impl App {
    /// Добавляет файлы в очередь; папка раскрывается на один уровень.
    pub fn import(&mut self, paths: Vec<PathBuf>) {
        let files: Vec<PathBuf> = paths.iter().flat_map(|p| expand(p)).collect();
        if files.is_empty() {
            return;
        }
        self.editing.queue.push(files);
        if self.editing.is_idle() {
            self.next_file();
        } else {
            self.show_queue();
        }
    }

    pub fn import_failed(&mut self, path: &Path, error: &ImportError) {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.toast_error(|tr| crate::editor::explain(tr, error, &name));
    }
}

/// A folder stands for the sounds that lie in it, one level deep.
pub fn expand(path: &Path) -> Vec<PathBuf> {
    if !path.is_dir() {
        return vec![path.to_path_buf()];
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && has_sound_extension(p))
        .collect();
    files.sort();
    files
}

fn has_sound_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_counts_and_resets() {
        let mut q = Queue::default();
        q.push(vec!["a".into(), "b".into()]);
        assert_eq!(q.next(), Some("a".into()));
        assert_eq!((q.index, q.total), (1, 2));
        // Файлы, брошенные по ходу дела, встают в ту же очередь.
        q.push(vec!["c".into()]);
        assert_eq!((q.next(), q.next()), (Some("b".into()), Some("c".into())));
        assert_eq!((q.index, q.total), (3, 3));
        assert_eq!(q.next(), None);
        assert_eq!(q.total, 0);
    }

    #[test]
    fn knows_extensions() {
        assert!(has_sound_extension(Path::new("/x/Voice.OGG")));
        assert!(!has_sound_extension(Path::new("/x/readme.txt")));
    }
}
