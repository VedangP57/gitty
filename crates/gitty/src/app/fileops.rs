//! Changing files from the Files tab: new file or folder, rename or move, duplicate and delete
//! in the tree (`n`, `N`, `r`, `c`, `d`), and editing the viewed file in place (`E`).
//!
//! Every change is a [`WriteOp`] on the writer thread, like the rest of gitty's writes: the UI
//! thread only builds the request (it never touches the disk), and the tree reloads when the
//! write is done. Deleted files go to the Trash; nothing is ever overwritten by a create, rename
//! or duplicate; a save over a file that changed on disk asks first.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gitty_core::commit_files::BlobId;

use super::files::{RowKind, Viewing};
use super::{App, Focus, Overlay, Tab, Toast};
use crate::editor::Editor;
use crate::msg::{FileView, WriteOp};
use crate::textedit::TextBuf;

/// What a [`Overlay::FileName`] is typing a path for. Paths are relative to the work tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileNameKind {
    NewFile,
    NewDir,
    Rename { from: String },
    Duplicate { from: String },
}

impl FileNameKind {
    pub fn title(&self) -> String {
        match self {
            FileNameKind::NewFile => "New file".into(),
            FileNameKind::NewDir => "New folder".into(),
            FileNameKind::Rename { from } => format!("Rename or move {from}"),
            FileNameKind::Duplicate { from } => format!("Duplicate {from}"),
        }
    }
}

/// What to do once the unsaved edit is saved or thrown away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterEdit {
    /// Back to the read-only viewer.
    Stop,
    Tab(Tab),
    Quit,
}

/// The viewed file being edited.
pub struct EditState {
    /// Relative to the work tree.
    pub path: PathBuf,
    pub buf: TextBuf,
    /// The blob id of the text on disk the edit is based on: a save is refused if the file no
    /// longer hashes to it.
    pub expect: BlobId,
    /// Set while a save asked from the unsaved-changes question is on its way.
    pub after: Option<AfterEdit>,
    /// The next frame scrolls the cursor into view.
    pub follow: bool,
}

fn say(what: impl Into<String>) -> Option<Toast> {
    Some(Toast { what: what.into(), detail: String::new(), error: false })
}

fn rel_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl App {
    pub fn editing(&self) -> bool {
        self.tab == Tab::Files && self.files_tab.edit.is_some()
    }

    fn edit_modified(&self) -> bool {
        self.files_tab.edit.as_ref().is_some_and(|e| e.buf.modified())
    }

    /// The folder new entries go in: the selected folder, or the folder of the selected entry.
    fn target_dir(&self) -> String {
        let Some(row) = self.files_tab.selected() else { return String::new() };
        let dir = match row.kind {
            RowKind::Dir { .. } => row.path.clone(),
            _ => row.path.parent().map(Path::to_path_buf).unwrap_or_default(),
        };
        rel_str(&dir)
    }

    fn name_prompt(&mut self, kind: FileNameKind, start: &str) {
        let mut input = Editor::single();
        input.set(start);
        self.overlay = Some(Overlay::FileName { kind, input });
    }

    /// `n` / `N`: a new file or folder in the target folder.
    pub fn file_new(&mut self, dir: bool) {
        let base = self.target_dir();
        let start = if base.is_empty() { String::new() } else { format!("{base}/") };
        self.name_prompt(if dir { FileNameKind::NewDir } else { FileNameKind::NewFile }, &start);
    }

    /// The selected entry, if it is one the tree can rename, duplicate or delete.
    fn selected_entry(&mut self, verb: &str) -> Option<(String, RowKind)> {
        match self.files_tab.selected() {
            Some(r) if !matches!(r.kind, RowKind::Note { .. }) => Some((rel_str(&r.path), r.kind.clone())),
            _ => {
                self.toast = say(format!("Select a file or folder to {verb} it"));
                None
            }
        }
    }

    /// `r`: rename or move the selected entry (the prompt starts with its path).
    pub fn file_rename(&mut self) {
        let Some((from, _)) = self.selected_entry("rename") else { return };
        self.name_prompt(FileNameKind::Rename { from: from.clone() }, &from);
    }

    /// `c`: duplicate the selected entry beside it.
    pub fn file_duplicate(&mut self) {
        let Some((from, kind)) = self.selected_entry("duplicate") else { return };
        if kind == RowKind::Submodule {
            self.toast = say("gitty does not copy submodules");
            return;
        }
        // the next free name, by the listing (the UI thread does not read the disk)
        let start = gitty_core::fs_ops::copy_name_with(&from, |c| self.files_tab.listed(Path::new(c)));
        self.name_prompt(FileNameKind::Duplicate { from }, &start);
    }

    /// `d`: delete the selected entry, after asking. Its files go to the Trash.
    pub fn file_delete(&mut self) {
        let Some((path, kind)) = self.selected_entry("delete") else { return };
        let (title, body) = match kind {
            RowKind::Submodule => {
                self.toast = say("gitty does not delete submodules");
                return;
            }
            RowKind::Dir { .. } => ("Delete folder", format!("Delete {path}/ and everything in it? Its files are copied to the Trash first.")),
            RowKind::Symlink { .. } => ("Delete link", format!("Delete the symlink {path}? Only the link goes; what it points to stays.")),
            _ => ("Delete file", format!("Delete {path}? It is copied to the Trash first.")),
        };
        self.overlay = Some(Overlay::Confirm { title: title.into(), body, op: WriteOp::DeletePath { path } });
    }

    /// Keys while a path is typed for a tree operation.
    pub(super) fn file_name_key(&mut self, kind: FileNameKind, mut input: Editor, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Esc => return,
            KeyCode::Enter => {
                let to = input.text().trim().trim_end_matches('/').to_string();
                if !to.is_empty() {
                    let op = match kind {
                        FileNameKind::NewFile => WriteOp::CreateFile { path: to },
                        FileNameKind::NewDir => WriteOp::CreateDir { path: to },
                        FileNameKind::Rename { from } if from == to => return,
                        FileNameKind::Rename { from } => WriteOp::RenamePath { from, to },
                        FileNameKind::Duplicate { from } => WriteOp::DuplicatePath { from, to },
                    };
                    self.write(op);
                    return;
                }
            }
            KeyCode::Backspace => input.backspace(),
            KeyCode::Delete => input.delete(),
            KeyCode::Left if ctrl => input.word_left(),
            KeyCode::Right if ctrl => input.word_right(),
            KeyCode::Left => input.left(),
            KeyCode::Right => input.right(),
            KeyCode::Home => input.home(),
            KeyCode::End => input.end(),
            KeyCode::Char('u') if ctrl => input.set(""),
            KeyCode::Char('a') if ctrl => input.home(),
            KeyCode::Char('e') if ctrl => input.end(),
            KeyCode::Char(c) if !ctrl => input.insert(c.encode_utf8(&mut [0; 4])),
            _ => {}
        }
        self.overlay = Some(Overlay::FileName { kind, input });
    }

    /// A tree operation finished: reload the tree and select what it made.
    pub(super) fn file_op_done(&mut self, op: &WriteOp, ok: bool) {
        let made = match op {
            WriteOp::CreateFile { path } | WriteOp::CreateDir { path } => Some(path),
            WriteOp::RenamePath { to, .. } | WriteOp::DuplicatePath { to, .. } => Some(to),
            WriteOp::DeletePath { .. } => None,
            _ => return,
        };
        if ok {
            if let Some(p) = made {
                let p = PathBuf::from(p.trim().trim_start_matches("./"));
                self.files_tab.reveal_path(&p);
            }
            let what = match op {
                WriteOp::CreateFile { path } => format!("Created {path}"),
                WriteOp::CreateDir { path } => format!("Created {path}/"),
                WriteOp::RenamePath { from, to } => format!("Renamed {from} to {to}"),
                WriteOp::DuplicatePath { to, .. } => format!("Copied to {to}"),
                WriteOp::DeletePath { path } => format!("Deleted {path}"),
                _ => String::new(),
            };
            if self.toast.is_none() {
                self.toast = say(what);
            }
        }
        if self.tab == Tab::Files {
            self.refresh_files();
        }
    }

    /// `E`: edit the viewed file in place.
    pub fn start_edit(&mut self) {
        if self.tab != Tab::Files || self.files_tab.edit.is_some() {
            return;
        }
        let Some(path) = self.files_tab.shown.clone() else {
            self.toast = say("Select a file to edit it");
            return;
        };
        if self.files_tab.masked() {
            self.toast = say("Press v to reveal this secret file before editing it");
            return;
        }
        let why = match &self.files_tab.viewing {
            Viewing::Ready(FileView::Text { text, .. }) => match TextBuf::from_bytes(text.bytes()) {
                Ok(mut buf) => {
                    let expect = BlobId::hash_of(text.bytes());
                    buf.set_position(self.files_tab.vscroll, 0, self.config.tab_size);
                    self.files_tab.edit = Some(EditState { path, buf, expect, after: None, follow: true });
                    self.focus = Focus::Diff;
                    self.text_sel = None;
                    return;
                }
                Err(_) => "it is not UTF-8 text",
            },
            Viewing::Ready(FileView::Binary { .. }) => "it is a binary file",
            Viewing::Ready(FileView::TooLarge { .. }) => "it is over 2 MiB (e opens it in your editor)",
            Viewing::Ready(FileView::Lfs { .. }) => "it is a Git LFS pointer",
            Viewing::Ready(FileView::Symlink { .. }) => "it is a symlink",
            Viewing::Ready(FileView::Special) => "it is not a regular file",
            Viewing::Ready(FileView::Masked) => "it is a hidden secret file",
            Viewing::Loading | Viewing::Nothing => "it is still loading",
            Viewing::Failed(_) => "it could not be read",
        };
        self.toast = say(format!("Cannot edit this file: {why}"));
    }

    /// Leaves editing: back to the read-only viewer, which reads the file again.
    pub fn stop_edit(&mut self) {
        if self.files_tab.edit.take().is_some() && self.files_tab.shown.is_some() {
            self.reload_viewer();
        }
    }

    /// Leaves editing now if nothing is unsaved (true), or asks what to do with the changes and
    /// does `then` after (false).
    pub fn leave_edit(&mut self, then: AfterEdit) -> bool {
        if !self.editing() {
            return true;
        }
        if self.edit_modified() {
            self.overlay = Some(Overlay::Unsaved { then });
            return false;
        }
        self.stop_edit();
        true
    }

    fn after_edit(&mut self, then: AfterEdit) {
        self.stop_edit();
        match then {
            AfterEdit::Stop => {}
            AfterEdit::Tab(t) => self.set_tab(t),
            AfterEdit::Quit => self.request_quit(),
        }
    }

    /// `ctrl-s`: write the edit. `expect: None` overwrites a file that changed on disk.
    fn save_edit(&mut self, overwrite: bool) {
        let Some(e) = &self.files_tab.edit else { return };
        let op = WriteOp::SaveFile { path: rel_str(&e.path), bytes: e.buf.text().as_bytes().to_vec(), expect: (!overwrite).then_some(e.expect) };
        self.write(op);
    }

    /// A save finished. Only `Ok(Some(_))` is a save: a refused one (changed on disk) comes back
    /// as `Ok(None)` after its [`crate::msg::Msg::SaveConflict`].
    pub(super) fn save_done(&mut self, op: &WriteOp, result: &Result<Option<String>, String>) {
        let WriteOp::SaveFile { path, bytes, .. } = op else { return };
        let Some(e) = self.files_tab.edit.as_mut().filter(|e| rel_str(&e.path) == *path) else { return };
        match result {
            Ok(Some(_)) => {
                e.buf.mark_saved_as(bytes);
                e.expect = BlobId::hash_of(bytes);
                if let Some(then) = e.after.take() {
                    self.after_edit(then);
                }
            }
            // refused because the file changed on disk: the overwrite-or-reload question is open,
            // and an overwrite still goes on to what the save was for
            Ok(None) => {}
            // a failed save keeps editing; the question that sent it is answered
            Err(_) => e.after = None,
        }
    }

    /// The file changed on disk since the edit started.
    pub(super) fn save_conflict(&mut self, path: String) {
        if self.files_tab.edit.as_ref().is_some_and(|e| rel_str(&e.path) == path) {
            self.overlay = Some(Overlay::SaveConflict { path });
        }
    }

    /// Keys at "save your changes?".
    pub(super) fn unsaved_key(&mut self, then: AfterEdit, k: KeyEvent) {
        match k.code {
            KeyCode::Char('s') | KeyCode::Enter => {
                if let Some(e) = self.files_tab.edit.as_mut() {
                    e.after = Some(then);
                }
                self.save_edit(false);
            }
            KeyCode::Char('d') => {
                // thrown away: the viewer reads the file again
                self.after_edit(then);
            }
            KeyCode::Esc | KeyCode::Char('n' | 'q') => {}
            _ => self.overlay = Some(Overlay::Unsaved { then }),
        }
    }

    /// Keys at "the file changed on disk".
    pub(super) fn save_conflict_key(&mut self, path: String, k: KeyEvent) {
        match k.code {
            KeyCode::Char('o') => self.save_edit(true),
            KeyCode::Char('r') => {
                // reloading drops the edit, and with it what the save was for
                self.stop_edit();
            }
            KeyCode::Esc | KeyCode::Char('n' | 'q') => {}
            _ => self.overlay = Some(Overlay::SaveConflict { path }),
        }
    }

    /// Keys while editing: text, moves, undo, save. Nothing else is bound meanwhile.
    pub(super) fn edit_key(&mut self, k: KeyEvent) {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        let tab = self.config.tab_size;
        let page = self.hits.viewer_rows.map_or(20, |r| r.height.max(2) as isize - 1);
        let Some(e) = self.files_tab.edit.as_mut() else { return };
        let b = &mut e.buf;
        match k.code {
            KeyCode::Char('s') if ctrl => return self.save_edit(false),
            KeyCode::Char('z') if ctrl => {
                b.undo();
            }
            KeyCode::Char('y') if ctrl => {
                b.redo();
            }
            KeyCode::Esc => {
                self.leave_edit(AfterEdit::Stop);
                return;
            }
            KeyCode::Char(c) if !ctrl && !alt => b.insert(c.encode_utf8(&mut [0; 4])),
            KeyCode::Enter => b.newline(),
            KeyCode::Tab => b.insert("\t"),
            KeyCode::Backspace => b.backspace(),
            KeyCode::Delete => b.delete(),
            KeyCode::Left if ctrl || alt => b.word_left(),
            KeyCode::Right if ctrl || alt => b.word_right(),
            KeyCode::Left => b.left(),
            KeyCode::Right => b.right(),
            KeyCode::Up => b.vertical(-1, tab),
            KeyCode::Down => b.vertical(1, tab),
            KeyCode::PageUp => b.vertical(-page, tab),
            KeyCode::PageDown => b.vertical(page, tab),
            KeyCode::Home if ctrl => b.top(),
            KeyCode::End if ctrl => b.bottom(),
            KeyCode::Home => b.home(),
            KeyCode::End => b.end(),
            _ => return,
        }
        self.edit_follow_cursor();
    }

    /// Text pasted while editing, or into a file name prompt.
    pub(super) fn paste_into_edit(&mut self, s: &str) -> bool {
        if let Some(Overlay::FileName { input, .. }) = self.overlay.as_mut() {
            input.insert(s);
            return true;
        }
        if !self.editing() || self.overlay.is_some() {
            return false;
        }
        if let Some(e) = self.files_tab.edit.as_mut() {
            e.buf.insert(s);
        }
        self.edit_follow_cursor();
        true
    }

    /// A click while editing: in the text it moves the cursor; elsewhere it leaves editing (or
    /// asks about unsaved changes, and the click does nothing else). True when it was used up.
    pub(super) fn edit_click(&mut self, x: u16, y: u16) -> bool {
        if !self.editing() {
            return false;
        }
        if let Some(r) = self.hits.viewer_rows.filter(|r| r.contains(ratatui::layout::Position { x, y })) {
            let line = self.hits.viewer_first + (y - r.y) as usize;
            let col = u32::from(x.saturating_sub(self.hits.viewer_text_x)) + u32::from(self.files_tab.hscroll);
            let tab = self.config.tab_size;
            if let Some(e) = self.files_tab.edit.as_mut() {
                e.buf.set_position(line, col, tab);
            }
            self.focus = Focus::Diff;
            return true;
        }
        !self.leave_edit(AfterEdit::Stop)
    }

    /// Asks the next frame to scroll the viewer to the cursor (only drawing knows the pane's
    /// size; the wheel scrolls away from the cursor without this).
    pub(super) fn edit_follow_cursor(&mut self) {
        if let Some(e) = self.files_tab.edit.as_mut() {
            e.follow = true;
        }
    }

    /// The edited file's path and whether it has unsaved changes, for the viewer's title.
    pub fn edit_title(&self) -> Option<(String, bool)> {
        let e = self.files_tab.edit.as_ref()?;
        Some((rel_str(&e.path), e.buf.modified()))
    }
}
