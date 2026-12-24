//! The Files viewer's edit buffer: bytes nobody touched stay as they were.

use gitty::textedit::{NotUtf8, TextBuf};

fn buf(s: &str) -> TextBuf {
    TextBuf::from_bytes(s.as_bytes()).unwrap()
}

#[test]
fn untouched_text_round_trips_byte_for_byte() {
    for s in ["", "a", "a\n", "a\r\nb\r\n", "mixed\r\nends\nhere", "no final newline", "\u{1F600} wide\tline\n"] {
        let mut b = buf(s);
        b.bottom();
        b.top();
        assert_eq!(b.text(), s);
        assert!(!b.modified());
    }
    assert_eq!(TextBuf::from_bytes(b"\xff\xfe").err(), Some(NotUtf8));
}

#[test]
fn lines_hide_their_endings() {
    let b = buf("one\r\ntwo\nthree");
    assert_eq!(b.line_count(), 3);
    assert_eq!([b.line(0), b.line(1), b.line(2)], ["one", "two", "three"]);
    assert_eq!(buf("x\n").line_count(), 2, "a final newline starts an empty last line");
}

#[test]
fn new_lines_take_the_files_ending_and_crlf_is_never_split() {
    let mut b = buf("a\r\nb\r\n");
    b.end();
    b.newline();
    b.insert("z");
    assert_eq!(b.text(), "a\r\nz\r\nb\r\n");
    // pasted text with LF becomes CRLF too
    b.insert("p\nq");
    assert_eq!(b.text(), "a\r\nzp\r\nq\r\nb\r\n");
    // backspace at a line start takes the whole \r\n
    let mut c = buf("a\r\nb");
    c.bottom();
    c.home();
    c.backspace();
    assert_eq!(c.text(), "ab");
    let mut d = buf("a\nb\n");
    d.end();
    d.newline();
    assert_eq!(d.text(), "a\n\nb\n", "an LF file stays LF");
}

#[test]
fn typing_undoes_as_one_step_and_redo_restores_it() {
    let mut b = buf("x\n");
    b.end();
    for c in "hello".chars() {
        b.insert(&c.to_string());
    }
    b.insert(" ");
    for c in "world".chars() {
        b.insert(&c.to_string());
    }
    assert_eq!(b.text(), "xhello world\n");
    assert!(b.modified());
    b.undo();
    assert_eq!(b.text(), "xhello \n", "the last word goes first");
    b.undo();
    assert_eq!(b.text(), "x\n", "the spaces went with the word before them");
    assert!(!b.modified(), "back to what was read");
    assert!(!b.undo(), "nothing more");
    b.redo();
    assert_eq!(b.text(), "xhello \n");
    assert_eq!(b.cursor(), 7);
    b.backspace();
    assert!(!b.redo(), "a new edit clears redo");
    b.mark_saved();
    assert!(!b.modified());
}

#[test]
fn moves_follow_graphemes_and_keep_the_column() {
    let mut b = buf("e\u{301}x\n\u{1F600}y\nlonger line\n");
    b.right();
    assert_eq!(b.position(), (0, 3), "é as e + combining accent is one step");
    b.vertical(1, 4);
    assert_eq!(b.position(), (1, 0), "column 1 sits inside the wide emoji: its start");
    b.right();
    b.vertical(1, 4);
    assert_eq!(b.column(4), 2);
    b.end();
    b.vertical(-2, 4);
    assert_eq!(b.position(), (0, 4), "a short line takes its end");
    b.vertical(2, 4);
    assert_eq!(b.position(), (2, 11), "and the goal column comes back");
    b.delete();
    assert_eq!(b.line(2), "longer line", "delete at a line end joins the next line");
    assert_eq!(b.line_count(), 3);
}

#[test]
fn tabs_count_to_the_next_stop_for_clicks() {
    let mut b = buf("\tx\n");
    b.set_position(0, 3, 4);
    assert_eq!(b.position(), (0, 0), "inside the tab: before it");
    b.set_position(0, 4, 4);
    assert_eq!(b.position(), (0, 1));
    b.set_position(9, 99, 4);
    assert_eq!(b.position(), (1, 0), "past the end clamps");
}

#[test]
fn word_moves() {
    let mut b = buf("let foo = bar_baz;\n");
    b.word_right();
    assert_eq!(b.cursor(), 3);
    b.word_right();
    assert_eq!(b.cursor(), 7);
    b.end();
    b.word_left();
    assert_eq!(b.cursor(), 17, "the semicolon is a word of its own");
    b.word_left();
    assert_eq!(b.cursor(), 10);
}
