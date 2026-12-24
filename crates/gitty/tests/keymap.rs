use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gitty::app::{Focus, Tab};
use gitty::keymap::{Action, Key, Keymap, State};

fn key(code: KeyCode, ctrl: bool) -> Key {
    Key { code, ctrl, alt: false }
}

#[test]
fn key_strings_parse() {
    let cases: &[(&str, Option<Key>)] = &[
        ("g", Some(key(KeyCode::Char('g'), false))),
        ("G", Some(key(KeyCode::Char('G'), false))),
        ("shift-g", Some(key(KeyCode::Char('G'), false))),
        ("ctrl-d", Some(key(KeyCode::Char('d'), true))),
        ("Ctrl-D", Some(key(KeyCode::Char('d'), true))),
        ("alt-x", Some(Key { code: KeyCode::Char('x'), ctrl: false, alt: true })),
        ("shift-tab", Some(key(KeyCode::BackTab, false))),
        ("F5", Some(key(KeyCode::F(5), false))),
        ("enter", Some(key(KeyCode::Enter, false))),
        ("space", Some(key(KeyCode::Char(' '), false))),
        ("pagedown", Some(key(KeyCode::PageDown, false))),
        ("<", Some(key(KeyCode::Char('<'), false))),
        ("F99", None),
        ("ctrl-", None),
        ("banana", None),
    ];
    for (s, want) in cases {
        assert_eq!(Key::parse(s), *want, "{s}");
    }
    assert_eq!(Key::parse("ctrl-d").unwrap().label(), "Ctrl-d");
    assert_eq!(Key::parse("shift-tab").unwrap().label(), "Shift-Tab");
}

fn table(s: &str) -> toml::Table {
    toml::from_str(s).unwrap()
}

fn history() -> State {
    State { tab: Tab::History, focus: Focus::History, compare: false, conflict: false }
}

fn ev(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

#[test]
fn a_remapped_action_leaves_its_default_key_unbound() {
    let (m, w) = Keymap::from_config(&table("fetch = \"F5\"\n"));
    assert!(w.is_empty(), "{w:?}");
    assert_eq!(m.resolve(&ev(KeyCode::F(5)), history()), Some(Action::Fetch));
    assert_eq!(m.resolve(&ev(KeyCode::Char('f')), history()), None);
    let (m, _) = Keymap::from_config(&table("down = [\"n\", \"ctrl-n\"]\n"));
    assert_eq!(m.resolve(&ev(KeyCode::Char('j')), history()), None);
    assert_eq!(m.resolve(&ev(KeyCode::Char('n')), history()), Some(Action::Down), "the user's key beats the default next_match");
    assert_eq!(m.resolve(&KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL), history()), Some(Action::Down));
}

#[test]
fn conflicts_warn_and_the_first_binding_wins() {
    let (m, w) = Keymap::from_config(&table("pull = \"g\"\nquit = \"g\"\n"));
    assert!(w.iter().any(|w| w.contains("bound to both") && w.contains("pull")), "{w:?}");
    assert_eq!(m.resolve(&ev(KeyCode::Char('g')), history()), Some(Action::Pull), "first in the file wins");
    assert!(w.iter().any(|w| w.contains("`quit` has no key") || w.contains("quit")), "{w:?}");
    // the same key in contexts that never overlap is fine
    let (_, w) = Keymap::from_config(&table("filter = \"x\"\nscope = \"x\"\ncancel = \"ctrl-x\"\n"));
    assert!(w.is_empty(), "Changes list and History never share a screen: {w:?}");
}

#[test]
fn unknown_names_and_keys_warn() {
    let (m, w) = Keymap::from_config(&table("fetchh = \"F5\"\npush = \"hyper-p\"\nquit = 3\n"));
    assert_eq!(w.len(), 3, "{w:?}");
    assert!(w[0].contains("unknown action `fetchh`"));
    assert!(w[1].contains("unknown key `hyper-p`"));
    assert_eq!(m.resolve(&ev(KeyCode::Char('P')), history()), Some(Action::Push), "a bad binding keeps the default");
    assert_eq!(m.resolve(&ev(KeyCode::Char('q')), history()), Some(Action::Quit));
}

#[test]
fn contexts_pick_the_meaning() {
    let m = Keymap::default();
    let changes_list = State { tab: Tab::Changes, focus: Focus::Files, compare: false, conflict: false };
    let changes_diff = State { tab: Tab::Changes, focus: Focus::Diff, compare: false, conflict: false };
    assert_eq!(m.resolve(&ev(KeyCode::Char('F')), changes_list), Some(Action::Filter));
    assert_eq!(m.resolve(&ev(KeyCode::Char('F')), changes_diff), Some(Action::Fullscreen));
    assert_eq!(m.resolve(&ev(KeyCode::Char('F')), history()), Some(Action::Fullscreen));
    assert_eq!(m.resolve(&ev(KeyCode::Char('r')), changes_diff), None, "history-only keys do nothing in Changes");
    let compare = State { tab: Tab::History, focus: Focus::History, compare: true, conflict: false };
    assert_eq!(m.resolve(&ev(KeyCode::Char('l')), compare), Some(Action::CompareAhead));
    assert_eq!(m.resolve(&ev(KeyCode::Char('l')), history()), Some(Action::ScrollRight));
}

#[test]
fn readme_key_table_matches_the_keymap() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../README.md");
    let readme = std::fs::read_to_string(path).expect("README.md at the repo root");
    let start = readme.find("<!-- keys:start -->").expect("keys:start marker") + "<!-- keys:start -->".len();
    let end = readme.find("<!-- keys:end -->").expect("keys:end marker");
    let table = Keymap::default().markdown();
    // GITTY_BLESS=1 cargo test -p gitty-cli --test keymap rewrites the table
    if std::env::var_os("GITTY_BLESS").is_some() {
        std::fs::write(path, format!("{}\n{}\n{}", &readme[..start], table.trim(), &readme[end..])).unwrap();
        return;
    }
    assert_eq!(readme[start..end].trim(), table.trim(), "the README key table is stale: GITTY_BLESS=1 cargo test -p gitty-cli --test keymap");
}

#[test]
fn binding_a_fixed_key_warns_and_is_dropped() {
    let (map, w) = Keymap::from_config(&table("fetch = [\"ctrl-c\", \"F5\"]\npush = \"ctrl-z\"\n"));
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("Ctrl-c") && w[0].contains("fixed"), "{w:?}");
    assert!(w[1].contains("Ctrl-z"), "{w:?}");
    let labels = |a: &str| map.bindings().into_iter().find(|b| b.1 == a).map(|b| b.2.iter().map(|k| k.label()).collect::<Vec<_>>()).unwrap();
    assert_eq!(labels("fetch"), ["F5"]);
    assert_eq!(labels("push"), ["P"], "a binding with only fixed keys keeps the default");
}

#[test]
fn b_opens_the_branches_from_every_screen() {
    let m = Keymap::default();
    let changes = State { tab: Tab::Changes, focus: Focus::Files, compare: false, conflict: false };
    for s in [changes, history()] {
        assert_eq!(m.resolve(&ev(KeyCode::Char('B')), s), Some(Action::Branches));
    }
}

#[test]
fn stash_keys_resolve_where_they_should() {
    let m = Keymap::default();
    let changes = State { tab: Tab::Changes, focus: Focus::Files, compare: false, conflict: false };
    let history = State { tab: Tab::History, focus: Focus::History, compare: false, conflict: false };
    assert_eq!(m.resolve(&ev(KeyCode::Char('S')), changes), Some(Action::Stashes));
    assert_eq!(m.resolve(&ev(KeyCode::Char('S')), history), Some(Action::Stashes));
    assert_eq!(m.resolve(&ev(KeyCode::Char('Z')), changes), Some(Action::StashPush));
    assert_eq!(m.resolve(&ev(KeyCode::Char('Z')), history), None, "stashing is a Changes action");
}

#[test]
fn conflict_keys_beat_the_changes_and_global_keys_only_on_a_conflicted_file() {
    let m = Keymap::default();
    let plain = State { tab: Tab::Changes, focus: Focus::Files, compare: false, conflict: false };
    let conflicted = State { conflict: true, ..plain };
    let diff = State { focus: Focus::Diff, ..conflicted };
    for s in [conflicted, diff] {
        for (c, a) in [('o', Action::ConflictOurs), ('t', Action::ConflictTheirs), ('b', Action::ConflictBoth), ('n', Action::ConflictNext), ('p', Action::ConflictPrev), ('u', Action::ConflictUndo), ('e', Action::ConflictEdit)] {
            assert_eq!(m.resolve(&ev(KeyCode::Char(c)), s), Some(a), "{c}");
        }
    }
    // the chords they take: pull and undo-commit give way, only here
    assert_eq!(m.resolve(&ev(KeyCode::Char('p')), plain), Some(Action::Pull));
    assert_eq!(m.resolve(&ev(KeyCode::Char('u')), plain), Some(Action::UndoCommit));
    assert_eq!(m.resolve(&ev(KeyCode::Char('o')), plain), None);
    assert_eq!(m.resolve(&ev(KeyCode::Char('e')), plain), Some(Action::Expand));
    // everything else still works on a conflicted file
    for (c, a) in [('f', Action::Fetch), (' ', Action::Stage), ('a', Action::StageAll), ('m', Action::Operation), ('q', Action::Quit), ('j', Action::Down)] {
        assert_eq!(m.resolve(&ev(KeyCode::Char(c)), conflicted), Some(a), "{c}");
    }
    // the conflict view is a Changes-tab thing
    let history = State { tab: Tab::History, focus: Focus::History, compare: false, conflict: true };
    assert_eq!(m.resolve(&ev(KeyCode::Char('p')), history), Some(Action::Pull));
    assert_eq!(m.resolve(&ev(KeyCode::Char('o')), history), Some(Action::Header));
    // rebinding one of them warns when it takes another Changes key
    let (_, w) = Keymap::from_config(&table("conflict_edit = \"c\"\n"));
    assert!(w.iter().any(|w| w.contains("`commit_box` has no key left")), "{w:?}");
}

#[test]
fn files_tab_keys_resolve_where_they_should() {
    let m = Keymap::default();
    let tree = State { tab: Tab::Files, focus: Focus::Files, compare: false, conflict: false };
    let viewer = State { tab: Tab::Files, focus: Focus::Diff, compare: false, conflict: false };
    for s in [tree, viewer, history()] {
        assert_eq!(m.resolve(&ev(KeyCode::Char('3')), s), Some(Action::FilesTab));
    }
    assert_eq!(m.resolve(&ev(KeyCode::Char('h')), tree), Some(Action::FilesCollapse));
    assert_eq!(m.resolve(&ev(KeyCode::Char('l')), tree), Some(Action::FilesExpand));
    assert_eq!(m.resolve(&ev(KeyCode::Char('h')), viewer), Some(Action::ScrollLeft), "the viewer scrolls sideways");
    assert_eq!(m.resolve(&ev(KeyCode::Char('e')), tree), Some(Action::OpenEditor), "e edits here, where it expands context in a diff");
    assert_eq!(m.resolve(&ev(KeyCode::Char('e')), viewer), Some(Action::OpenEditor));
    assert_eq!(m.resolve(&ev(KeyCode::Char('e')), history()), Some(Action::Expand));
    assert_eq!(m.resolve(&ev(KeyCode::Char('v')), tree), Some(Action::RevealSecret));
    assert_eq!(m.resolve(&ev(KeyCode::Char('v')), history()), None);
    let changes_diff = State { tab: Tab::Changes, focus: Focus::Diff, compare: false, conflict: false };
    assert_eq!(m.resolve(&ev(KeyCode::Char('v')), changes_diff), Some(Action::LineRange));
    // the same key in Changes and Files never overlaps, so rebinding warns about nothing
    let (_, w) = Keymap::from_config(&table("line_range = \"ctrl-y\"\nreveal_secret = \"ctrl-y\"\n"));
    assert!(w.is_empty(), "{w:?}");
}

#[test]
fn file_change_keys_resolve_in_the_files_tab_only() {
    let m = Keymap::default();
    let tree = State { tab: Tab::Files, focus: Focus::Files, compare: false, conflict: false };
    let viewer = State { tab: Tab::Files, focus: Focus::Diff, compare: false, conflict: false };
    let changes = State { tab: Tab::Changes, focus: Focus::Files, compare: false, conflict: false };
    let shift = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
    // E edits from either pane; in a diff it still shows the whole file
    assert_eq!(m.resolve(&shift('E'), tree), Some(Action::EditFile));
    assert_eq!(m.resolve(&shift('E'), viewer), Some(Action::EditFile));
    assert_eq!(m.resolve(&shift('E'), history()), Some(Action::ExpandFile));
    for (k, a) in [('n', Action::FileNew), ('r', Action::FileRename), ('c', Action::FileDuplicate), ('d', Action::FileDelete)] {
        assert_eq!(m.resolve(&ev(KeyCode::Char(k)), tree), Some(a), "{k} in the tree");
        assert_ne!(m.resolve(&ev(KeyCode::Char(k)), viewer), Some(a), "{k} is not a file change from the viewer");
    }
    assert_eq!(m.resolve(&shift('N'), tree), Some(Action::FileNewDir));
    // the same letters keep their meaning elsewhere
    assert_eq!(m.resolve(&ev(KeyCode::Char('d')), changes), Some(Action::Discard));
    assert_eq!(m.resolve(&ev(KeyCode::Char('c')), changes), Some(Action::CommitBox));
    assert_eq!(m.resolve(&ev(KeyCode::Char('n')), history()), Some(Action::NextMatch));
    assert_eq!(m.resolve(&ev(KeyCode::Char('r')), history()), Some(Action::Scope));
}

#[test]
fn y_copies_what_the_focused_pane_shows() {
    let m = Keymap::default();
    let s = |tab, focus| State { tab, focus, compare: false, conflict: false };
    let y = ev(KeyCode::Char('y'));
    let shift_y = ev(KeyCode::Char('Y'));
    // History's lists keep the SHA
    for focus in [Focus::History, Focus::Files] {
        assert_eq!(m.resolve(&y, s(Tab::History, focus)), Some(Action::CopySha));
        assert_eq!(m.resolve(&shift_y, s(Tab::History, focus)), Some(Action::CopyFullSha));
    }
    assert_eq!(m.resolve(&y, State { compare: true, ..history() }), Some(Action::CopySha));
    // every diff and the Files viewer copy text, and Y the file's path
    for tab in [Tab::History, Tab::Changes, Tab::Files] {
        assert_eq!(m.resolve(&y, s(tab, Focus::Diff)), Some(Action::Copy), "{tab:?}");
        assert_eq!(m.resolve(&shift_y, s(tab, Focus::Diff)), Some(Action::CopyPath), "{tab:?}");
    }
    assert_eq!(m.resolve(&y, State { conflict: true, ..s(Tab::Changes, Focus::Diff) }), Some(Action::Copy));
    // the Files tree copies the entry's path; the Changes list has no y
    assert_eq!(m.resolve(&y, s(Tab::Files, Focus::Files)), Some(Action::CopyEntryPath));
    assert_eq!(m.resolve(&shift_y, s(Tab::Files, Focus::Files)), Some(Action::CopyEntryAbsPath));
    assert_eq!(m.resolve(&y, s(Tab::Changes, Focus::Files)), None);
    // lists and the focused diff never share a screen: one key for both warns about nothing
    let (m, w) = Keymap::from_config(&table("copy = \"ctrl-y\"\ncopy_sha = \"ctrl-y\"\ncopy_entry_path = \"ctrl-y\"\n"));
    assert!(w.is_empty(), "{w:?}");
    let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    assert_eq!(m.resolve(&ctrl_y, s(Tab::History, Focus::Diff)), Some(Action::Copy));
    assert_eq!(m.resolve(&ctrl_y, history()), Some(Action::CopySha));
    assert_eq!(m.resolve(&ctrl_y, s(Tab::Files, Focus::Files)), Some(Action::CopyEntryPath));
    assert_eq!(m.resolve(&y, s(Tab::History, Focus::Diff)), None, "a rebound action leaves its default key");
    // but a diff key and the diff's own copy do share it
    let (_, w) = Keymap::from_config(&table("copy = \"s\"\n"));
    assert!(w.iter().any(|w| w.contains("`split` has no key left")), "{w:?}");
}
