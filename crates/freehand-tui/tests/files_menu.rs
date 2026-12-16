//! `@` completion (`inputs.FileIndex`, `tui.InputBuffer.text`): the menu, the insert text, and the folder staying open.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::Mutex;

use freehand_tui::app::{App, Image, NotConnected, Turn};
use freehand_tui::commands::Session;
use freehand_tui::input::{Action, Mode};
use serde_json::Value;

/// A session whose workdir the test can move, standing in for `/new` and `/resume`.
struct Project(Arc<Mutex<PathBuf>>);

impl Session for Project {
    fn files_root(&self) -> Option<PathBuf> {
        Some(self.0.lock().unwrap().clone())
    }
}

fn temp_root(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("freehand-files-menu-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
    std::fs::write(dir.join("README.md"), "").unwrap();
    dir
}

fn app(root: Arc<Mutex<PathBuf>>) -> App {
    let mut app = App::with_parts(
        80,
        24,
        Mode::FullScreen,
        Box::new(Project(root)),
        Box::new(NotConnected::default()),
    );
    app.frame();
    app
}

#[test]
fn typing_at_lists_matching_files_and_tab_inserts_the_path() {
    let dir = temp_root("insert");
    let root = Arc::new(Mutex::new(dir.clone()));
    let mut app = app(root);

    app.input = "@mai".to_string();
    app.cursor = 4;
    let frame = app.frame().join("\n");
    assert!(frame.contains("src/main.rs"), "the file row is in the menu:\n{frame}");
    assert!(!frame.contains("README.md"), "a non-matching file is not listed");

    app.key(Action::MenuComplete);
    assert_eq!(app.input, "@src/main.rs ");
    assert_eq!(app.cursor, "@src/main.rs ".chars().count());
    // The menu closed: a file is a finished word (`tui.InputArea.give_back.put`).
    assert!(!app.frame().join("\n").contains("README.md"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn choosing_a_folder_keeps_the_menu_open_on_its_contents() {
    let dir = temp_root("folder");
    let root = Arc::new(Mutex::new(dir.clone()));
    let mut app = app(root);

    app.input = "@sr".to_string();
    app.cursor = 3;
    let frame = app.frame().join("\n");
    assert!(frame.contains("src/"), "the folder row is offered:\n{frame}");

    app.key(Action::MenuComplete);
    assert_eq!(app.input, "@src/", "a folder inserts no trailing space");
    let frame = app.frame().join("\n");
    assert!(
        frame.contains("main.rs"),
        "the menu stays open inside the folder:\n{frame}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_index_follows_the_session_to_another_folder() {
    let first = temp_root("first");
    let second = std::env::temp_dir().join(format!("freehand-files-menu-second-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&second);
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(second.join("other.txt"), "").unwrap();

    let root = Arc::new(Mutex::new(first.clone()));
    let mut app = app(Arc::clone(&root));
    app.input = "@".to_string();
    app.cursor = 1;
    assert!(app.frame().join("\n").contains("README.md"));

    *root.lock().unwrap() = second.clone();
    let frame = app.frame().join("\n");
    assert!(
        frame.contains("other.txt"),
        "the new folder's files are indexed:\n{frame}"
    );
    assert!(!frame.contains("README.md"), "the old folder's files are gone");
    let _ = std::fs::remove_dir_all(&first);
    let _ = std::fs::remove_dir_all(&second);
}

// ---- a path typed into the message becomes an attachment (`inputs.find_images`, `ui.Interactive.loop`) ----

#[derive(Clone, Default)]
struct Recorded(Rc<RefCell<Vec<(String, usize)>>>);

struct Recorder(Recorded);

impl Turn for Recorder {
    fn start(&mut self, text: &str) -> Result<(), String> {
        self.0 .0.borrow_mut().push((text.to_string(), 0));
        Ok(())
    }

    fn start_images(&mut self, text: &str, images: &[Image]) -> Result<(), String> {
        self.0 .0.borrow_mut().push((text.to_string(), images.len()));
        Ok(())
    }

    fn next_event(&mut self) -> Option<Value> {
        None
    }
}

fn png() -> Vec<u8> {
    let mut data = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    data.extend_from_slice(&[0, 0, 0, 13]);
    data.extend_from_slice(b"IHDR");
    data.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    data
}

#[test]
fn a_named_image_file_is_attached_and_the_text_is_kept() {
    let dir = temp_root("image");
    std::fs::write(dir.join("shot.png"), png()).unwrap();
    let root = Arc::new(Mutex::new(dir.clone()));
    let recorded = Recorded::default();
    let mut app = App::with_parts(
        80,
        24,
        Mode::FullScreen,
        Box::new(Project(root)),
        Box::new(Recorder(recorded.clone())),
    );
    app.input = "what is in shot.png?".to_string();
    app.cursor = app.input.chars().count();

    app.key(Action::Submit);

    let started = recorded.0.borrow().clone();
    assert_eq!(started.len(), 1, "one turn started");
    assert_eq!(started[0].0, "what is in shot.png?", "the text is not rewritten");
    assert_eq!(started[0].1, 1, "the named image is an attachment");
    let _ = std::fs::remove_dir_all(&dir);
}
