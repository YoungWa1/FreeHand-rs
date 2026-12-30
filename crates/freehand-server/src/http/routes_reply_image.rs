//! `control.Controller.reply_image` (0.2.1): freeze only inline images the page actually requested.
//!
//! `GET /api/sessions/{sid}/file?path=…&reply=<turn>` is what the page asks for an image shown inline in a
//! reply. Each model call has its own journal turn, and a later chart can reuse the same temporary filename, so
//! the first read of a requested image is kept under `<session>/image-blobs/reply-<turn>-<sha256(raw)>` and a
//! re-read of the same `(path, turn)` is served from there. A preview or a Markdown example without a numeric
//! `reply` takes the ordinary `image_file` path and is never copied.
//!
//! The snapshot sits beside the blobs a fork copies and never among the numbered user attachments. A damaged
//! snapshot is replaced when the original is still there; a read-only session still displays the original image.

use std::fs;
use std::io::Write as _;
use std::path::Path;

use sha2::{Digest as _, Sha256};

use crate::control::{Controller, RouteError};
use crate::http::blocking;
use crate::http::routes_files::image_file;

/// `control.Controller.reply_image(raw, turn)`.
pub(crate) async fn reply_image(
    controller: &Controller,
    raw: &str,
    turn: &str,
) -> Result<(Vec<u8>, &'static str), RouteError> {
    if !turn_is_number(turn) {
        return image_file(controller, raw).await;
    }
    // Each model call has its own journal turn. A later chart can reuse the same temporary filename.
    // Keep these with the blobs copied by a fork, never among the numbered user attachments.
    let folder = controller.dir().join(freehand_core::imagefiles::DIRECTORY);
    let digest = Sha256::digest(raw.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    let saved = folder.join(format!("reply-{turn}-{digest}"));
    if !is_link(&folder) && !is_link(&saved) && saved.is_file() {
        if let Ok(found) = image_file(controller, &saved.to_string_lossy()).await {
            return Ok(found);
        }
    }
    let (data, kind) = image_file(controller, raw).await?;
    let stored = data.clone();
    let folder_for_save = folder.clone();
    let saved_for_save = saved.clone();
    // A read-only session must still display the original image: every write failure is ignored.
    let data = blocking::run(move || {
        let _ = save_reply(&folder_for_save, &saved_for_save, &stored);
        Ok::<_, RouteError>(data)
    })
    .await?;
    Ok((data, kind))
}

/// `not turn.isascii() or not turn.isdecimal() or len(turn) > 16` inverted (ASCII digits, at most 16).
fn turn_is_number(turn: &str) -> bool {
    !turn.is_empty() && turn.len() <= 16 && turn.bytes().all(|byte| byte.is_ascii_digit())
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| freehand_core::safepath::is_link(&meta))
}

/// Write *data* to a temporary file in *folder* and rename it over *saved*; a symlinked folder is left alone.
fn save_reply(folder: &Path, saved: &Path, data: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    let existed = folder.exists();
    fs::create_dir_all(folder)?;
    #[cfg(unix)]
    if !existed {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(folder, fs::Permissions::from_mode(0o700));
    }
    if is_link(folder) {
        return Ok(());
    }
    let temporary = folder.join(format!(".reply-{}-{:016x}", std::process::id(), rand::random::<u64>()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = (|| -> std::io::Result<()> {
        let mut file = options.open(&temporary)?;
        file.write_all(data)?;
        drop(file);
        fs::rename(&temporary, saved)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
