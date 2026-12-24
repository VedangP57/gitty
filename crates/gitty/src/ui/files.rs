//! Files tab: the working tree as a tree (only the visible slice of the flat row list is drawn)
//! and the read-only viewer of the selected file.

use gitty_highlight::{CAPTURES, Span};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

use super::changes::status_color;
use super::commit_list::title;
use super::paint::{centered, edge_marks, fill, glyphs, spans, text, width};
use crate::app::copy::SelPane;
use crate::app::files::{RowKind, Viewing};
use crate::app::{App, Focus, digits};
use crate::msg::FileView;
use crate::text::{Glyph, layout_until};

/// Lines longer than this (bytes) get no syntax colour: they are clipped and cost nothing.
const NO_SYNTAX_OVER: usize = 1000;

pub fn draw_tree(app: &mut App, buf: &mut Buffer, r: Rect) {
    let ui = app.theme.ui.clone();
    let base = Style::new().bg(ui.bg).fg(ui.fg);
    fill(buf, r, base);
    if r.height == 0 || r.width == 0 {
        return;
    }
    let focused = app.focus == Focus::Files;
    let rows = Rect::new(r.x, r.y + 1, r.width, r.height.saturating_sub(1));
    app.files_tab.scroll = app.files_tab.scroll.min(app.files_tab.rows.len().saturating_sub(1));
    app.hits.files_rows = Some(rows);
    app.hits.files_first = app.files_tab.scroll;
    title(app, buf, r, "Files", focused, if app.files_tab.loading_root() { "  loading…" } else { "" });
    let f = &app.files_tab;
    let right = rows.right().saturating_sub(1);
    for (k, (i, row)) in f.rows.iter().enumerate().skip(f.scroll).take(rows.height as usize).enumerate() {
        let y = rows.y + k as u16;
        let bg = if i == f.sel { if focused { ui.selection } else { ui.selection_inactive } } else { ui.bg };
        let st = Style::new().bg(bg).fg(ui.fg);
        fill(buf, Rect::new(rows.x, y, rows.width, 1), st);
        let x = rows.x + 1 + 2 * row.depth;
        // the git mark sits in the last column, so names stop short of it
        let mark = if matches!(row.kind, RowKind::Note { .. }) { None } else { row.path.to_str().and_then(|p| f.marks.get(p)) };
        let right = if mark.is_some() { right.saturating_sub(2) } else { right };
        let muted = st.fg(ui.muted);
        // ignored entries are dimmed; directories take the accent colour
        let name_st = if row.ignored { muted } else { st };
        match &row.kind {
            RowKind::Dir { open, loading } => {
                let dir_st = if row.ignored { muted } else { st.fg(ui.accent).add_modifier(Modifier::BOLD) };
                let mark = if *open { "▾ " } else { "▸ " };
                let end = spans(buf, x, y, right, &[(mark, muted), (&row.name, dir_st), ("/", muted)]);
                if *loading {
                    text(buf, end + 1, y, right, "loading…", muted);
                }
            }
            RowKind::File => {
                // the marker column keeps names aligned with the directories above them
                let end = text(buf, x + 2, y, right, &row.name, name_st);
                if row.secret {
                    text(buf, end, y, right, " (secret)", st.fg(ui.warning));
                }
            }
            RowKind::Symlink { target } => {
                let end = spans(buf, x + 2, y, right, &[(&row.name, name_st), (" -> ", muted), (target, muted)]);
                if row.secret {
                    text(buf, end, y, right, " (secret)", st.fg(ui.warning));
                }
            }
            RowKind::Submodule => {
                spans(buf, x, y, right, &[("▸ ", muted), (&row.name, name_st), ("/", muted), (" (submodule)", muted)]);
            }
            RowKind::Note { error } => {
                text(buf, x + 2, y, right, &row.name, if *error { st.fg(ui.error) } else { muted });
            }
        }
        if let Some(m) = mark.filter(|_| rows.width > 3) {
            let color = status_color(&ui, m.letter);
            let at = rows.right() - 2;
            if matches!(row.kind, RowKind::Dir { .. }) {
                text(buf, at, y, rows.right() - 1, "●", st.fg(color));
            } else {
                text(buf, at, y, rows.right() - 1, &m.letter.to_string(), st.fg(color).add_modifier(Modifier::BOLD));
            }
        }
    }
}

fn mib(n: u64) -> String {
    format!("{:.1} MiB", n as f64 / 1_048_576.0)
}

pub fn draw_viewer(app: &mut App, buf: &mut Buffer, r: Rect) {
    let theme = app.theme.clone();
    let ui = &theme.ui;
    let base = Style::new().bg(ui.bg).fg(ui.fg);
    fill(buf, r, base);
    if r.height == 0 || r.width == 0 {
        return;
    }
    if app.files_tab.edit.is_some() {
        return draw_editor(app, buf, r);
    }
    let focused = app.focus == Focus::Diff;
    let body = Rect::new(r.x, r.y + 1, r.width, r.height.saturating_sub(1));
    let muted = base.fg(ui.muted);
    let Some(path) = app.files_tab.shown.clone() else {
        title(app, buf, r, "File", focused, "");
        if body.height > 0 {
            centered(buf, body, body.y + body.height / 2, "Select a file to view it", muted);
        }
        return;
    };
    let shown = path.to_string_lossy().into_owned();
    // a masked secret says nothing about the file: no size, no line count
    if app.files_tab.masked() {
        title(app, buf, r, &shown, focused, "");
        if body.height > 0 {
            spans(buf, body.x + 2, body.y + body.height.min(2) / 2, body.right(), &[("Hidden: this looks like a secret file. Press v to reveal.", base.fg(ui.warning))]);
        }
        return;
    }
    let lines = app.view_lines();
    let extra = match &app.files_tab.viewing {
        Viewing::Loading => "  loading…".to_string(),
        Viewing::Ready(FileView::Text { .. }) => format!("  {lines} line{}", if lines == 1 { "" } else { "s" }),
        _ => String::new(),
    };
    title(app, buf, r, &shown, focused, &extra);
    if body.height == 0 {
        return;
    }
    let msg = |buf: &mut Buffer, line: &str, style: Style| {
        spans(buf, body.x + 2, body.y + body.height.min(2) / 2, body.right(), &[(line, style)]);
    };
    let text_lines = match &app.files_tab.viewing {
        Viewing::Nothing | Viewing::Loading => return,
        Viewing::Failed(e) => {
            msg(buf, "Could not read this file", base.fg(ui.error).add_modifier(Modifier::BOLD));
            if body.height > 3 {
                text(buf, body.x + 2, body.y + 3, body.right(), e.lines().next().unwrap_or(""), muted);
            }
            return;
        }
        Viewing::Ready(FileView::Binary { size }) => return msg(buf, &format!("binary file ({size} bytes)"), base),
        Viewing::Ready(FileView::TooLarge { size }) => return msg(buf, &format!("file too large ({}), press e to open in your editor", mib(*size)), base),
        Viewing::Ready(FileView::Lfs { size }) => return msg(buf, &format!("Git LFS pointer: the real file ({size} bytes) is not checked out"), base),
        Viewing::Ready(FileView::Symlink { target }) => return msg(buf, &format!("symlink -> {}", target.to_string_lossy()), base),
        Viewing::Ready(FileView::Special) => return msg(buf, "not a regular file (not opened)", base),
        Viewing::Ready(FileView::Masked) => return msg(buf, "Hidden: this looks like a secret file. Press v to reveal.", base.fg(ui.warning)),
        Viewing::Ready(FileView::Text { text, .. }) => text.clone(),
    };
    if text_lines.is_empty() {
        return msg(buf, "(empty file)", muted);
    }
    app.files_tab.vscroll = app.files_tab.vscroll.min(lines.saturating_sub(1));
    let hl = app.view_highlights();
    // only a highlighted file needs the capture styles
    let syntax: Vec<Option<Style>> = if hl.is_some() { CAPTURES.iter().map(|c| theme.syntax.get(*c).map(|s| Style { bg: None, ..*s })).collect() } else { Vec::new() };
    let digits = digits(lines as u32) as u16;
    let gutter = base.fg(theme.diff.lineno);
    let tab = app.config.tab_size;
    let tx = body.x + digits + 2;
    // the pane may have been resized since the last scroll: pull the offset back to the new end
    app.files_tab.visible = body.right().saturating_sub(tx);
    app.files_tab.hscroll = app.files_tab.hscroll.min(app.files_tab.max_hscroll());
    let hscroll = u32::from(app.files_tab.hscroll);
    app.hits.viewer_rows = Some(body);
    app.hits.viewer_first = app.files_tab.vscroll;
    app.hits.viewer_text_x = tx;
    let selected = match app.text_selection() {
        Some((SelPane::Viewer, lo, hi)) => Some(lo..=hi),
        _ => None,
    };
    let mut scratch: Vec<Glyph> = Vec::new();
    // clipped, not wrapped: `W` does not apply here, `h` and `l` scroll sideways
    for k in 0..usize::from(body.height) {
        let i = app.files_tab.vscroll + k;
        if i >= lines {
            break;
        }
        let y = body.y + k as u16;
        let n = (i + 1).to_string();
        text(buf, body.x + 1 + digits.saturating_sub(width(&n)), y, tx, &n, gutter);
        let line = text_lines.line(i as u32);
        layout_until(line, tab, hscroll + u32::from(body.right().saturating_sub(tx)) + 1, &mut scratch);
        let syn: &[Span] = match &hl {
            Some(h) if line.len() <= NO_SYNTAX_OVER => h.line(i as u32),
            _ => &[],
        };
        glyphs(buf, tx, y, body.right(), hscroll, &scratch, |g| {
            if g.ctrl {
                return base.fg(ui.muted);
            }
            let j = syn.partition_point(|s| s.end <= g.byte);
            match syn.get(j).filter(|s| s.start <= g.byte).and_then(|s| syntax.get(s.cap as usize).copied().flatten()) {
                Some(cap) => base.patch(cap),
                None => base,
            }
        });
        edge_marks(buf, tx, y, body.right(), hscroll, &scratch, ui.muted);
        if selected.as_ref().is_some_and(|s| s.contains(&i)) {
            buf.set_style(Rect::new(tx, y, body.right().saturating_sub(tx), 1), Style::new().bg(ui.selection));
        }
    }
}

/// The viewer while `E` edits the file: the same gutter and colours, a cursor, and the title
/// saying it is being edited (`●` once there are unsaved changes). Syntax colours show while
/// the text is as it was read; they come back with the reload after a save.
fn draw_editor(app: &mut App, buf: &mut Buffer, r: Rect) {
    let theme = app.theme.clone();
    let ui = &theme.ui;
    let base = Style::new().bg(ui.bg).fg(ui.fg);
    let Some((path, modified)) = app.edit_title() else { return };
    let shown = if modified { format!("● {path}") } else { path };
    title(app, buf, r, &shown, true, "  editing · ^S save · ^Z undo · Esc done");
    let body = Rect::new(r.x, r.y + 1, r.width, r.height.saturating_sub(1));
    if body.height == 0 {
        return;
    }
    let tab = app.config.tab_size;
    let hl = if modified { None } else { app.view_highlights() };
    let syntax: Vec<Option<Style>> = if hl.is_some() { CAPTURES.iter().map(|c| theme.syntax.get(*c).map(|s| Style { bg: None, ..*s })).collect() } else { Vec::new() };
    let Some(e) = app.files_tab.edit.as_ref() else { return };
    let lines = e.buf.line_count();
    let (cur_line, _) = e.buf.position();
    let cur_col = e.buf.column(tab);
    let digits = digits(lines as u32) as u16;
    let tx = body.x + digits + 2;
    let f = &mut app.files_tab;
    f.vscroll = f.vscroll.min(lines.saturating_sub(1));
    f.visible = body.right().saturating_sub(tx);
    if let Some(e) = f.edit.as_mut().filter(|e| e.follow) {
        e.follow = false;
        let height = usize::from(body.height);
        if cur_line < f.vscroll {
            f.vscroll = cur_line;
        } else if cur_line >= f.vscroll + height {
            f.vscroll = cur_line + 1 - height;
        }
        let visible = u32::from(f.visible.max(1));
        let h = u32::from(f.hscroll);
        if cur_col < h {
            f.hscroll = cur_col.saturating_sub(8) as u16;
        } else if cur_col >= h + visible {
            f.hscroll = (cur_col + 1 - visible).min(u32::from(u16::MAX)) as u16;
        }
    }
    let (vscroll, hscroll) = (f.vscroll, u32::from(f.hscroll));
    app.hits.viewer_rows = Some(body);
    app.hits.viewer_first = vscroll;
    app.hits.viewer_text_x = tx;
    let Some(e) = app.files_tab.edit.as_ref() else { return };
    let gutter = base.fg(theme.diff.lineno);
    let mut scratch: Vec<Glyph> = Vec::new();
    for k in 0..usize::from(body.height) {
        let i = vscroll + k;
        if i >= lines {
            break;
        }
        let y = body.y + k as u16;
        let n = (i + 1).to_string();
        let num_st = if i == cur_line { base.fg(ui.accent) } else { gutter };
        text(buf, body.x + 1 + digits.saturating_sub(width(&n)), y, tx, &n, num_st);
        let line = e.buf.line(i).as_bytes();
        layout_until(line, tab, hscroll + u32::from(body.right().saturating_sub(tx)) + 1, &mut scratch);
        let syn: &[Span] = match &hl {
            Some(h) if line.len() <= NO_SYNTAX_OVER => h.line(i as u32),
            _ => &[],
        };
        glyphs(buf, tx, y, body.right(), hscroll, &scratch, |g| {
            if g.ctrl {
                return base.fg(ui.muted);
            }
            let j = syn.partition_point(|s| s.end <= g.byte);
            match syn.get(j).filter(|s| s.start <= g.byte).and_then(|s| syntax.get(s.cap as usize).copied().flatten()) {
                Some(cap) => base.patch(cap),
                None => base,
            }
        });
        edge_marks(buf, tx, y, body.right(), hscroll, &scratch, ui.muted);
        if i == cur_line && cur_col >= hscroll {
            let x = u32::from(tx) + cur_col - hscroll;
            if x < u32::from(body.right()) {
                let cell = &mut buf[(x as u16, y)];
                cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
            }
        }
    }
}
