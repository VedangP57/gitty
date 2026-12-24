//! The Files tab's file operations: paths stay inside the work tree, nothing is overwritten,
//! links are never followed.

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use gitty_core::fs_ops::{copy_name, create_dir, create_file, duplicate, plan_delete, remove, rename, resolve};

fn tree() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    fs::create_dir_all(d.path().join("src/deep")).unwrap();
    fs::write(d.path().join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(d.path().join("src/deep/mod.rs"), "// deep\n").unwrap();
    fs::write(d.path().join("README.md"), "# r\n").unwrap();
    d
}

fn err(r: anyhow::Result<impl std::fmt::Debug>) -> String {
    format!("{:#}", r.expect_err("should be refused"))
}

#[test]
fn paths_that_leave_the_tree_or_touch_git_are_refused() {
    let d = tree();
    let root = d.path();
    for bad in ["", "  ", "/etc/passwd", "../outside", "src/../../x", ".git/config", "src/.GIT/x", "a\0b"] {
        assert!(resolve(root, bad).is_err(), "{bad:?} should be refused");
    }
    assert_eq!(resolve(root, "src/new.rs").unwrap(), root.join("src/new.rs"));
    assert_eq!(resolve(root, "./src/x/y.rs").unwrap(), root.join("src/x/y.rs"), "missing folders are fine");
    // a symlinked folder is not a way out
    let outside = tempfile::tempdir().unwrap();
    symlink(outside.path(), root.join("out")).unwrap();
    assert!(err(resolve(root, "out/evil.txt")).contains("symlink"));
    assert!(err(resolve(root, "README.md/x")).contains("is a file"));
}

#[test]
fn create_makes_folders_on_the_way_and_never_overwrites() {
    let d = tree();
    let root = d.path();
    create_file(root, "src/new/a.rs").unwrap();
    assert_eq!(fs::read(root.join("src/new/a.rs")).unwrap(), b"");
    assert!(err(create_file(root, "README.md")).contains("already exists"));
    assert_eq!(fs::read_to_string(root.join("README.md")).unwrap(), "# r\n", "untouched");
    create_dir(root, "docs/guide").unwrap();
    assert!(root.join("docs/guide").is_dir());
    assert!(err(create_dir(root, "src")).contains("already exists"));
    // a dangling symlink occupies its name too
    symlink("nowhere", root.join("dangling")).unwrap();
    assert!(err(create_file(root, "dangling")).contains("already exists"));
}

#[test]
fn rename_moves_files_folders_and_links_without_replacing() {
    let d = tree();
    let root = d.path();
    rename(root, "README.md", "docs/README.md").unwrap();
    assert!(!root.join("README.md").exists());
    assert_eq!(fs::read_to_string(root.join("docs/README.md")).unwrap(), "# r\n");
    rename(root, "src/deep", "lib").unwrap();
    assert_eq!(fs::read_to_string(root.join("lib/mod.rs")).unwrap(), "// deep\n");
    assert!(err(rename(root, "src/main.rs", "docs/README.md")).contains("already exists"));
    assert_eq!(fs::read_to_string(root.join("src/main.rs")).unwrap(), "fn main() {}\n");
    assert!(err(rename(root, "src", "src/inner")).contains("inside itself"));
    assert!(err(rename(root, "gone.txt", "x.txt")).contains("no longer exists"));
    // a link moves as the link: its target stays where it is
    symlink("src/main.rs", root.join("link")).unwrap();
    rename(root, "link", "link2").unwrap();
    assert_eq!(fs::read_link(root.join("link2")).unwrap(), Path::new("src/main.rs"));
    assert!(root.join("src/main.rs").exists());
}

#[test]
fn duplicate_copies_content_mode_and_links() {
    let d = tree();
    let root = d.path();
    let script = root.join("run.sh");
    fs::write(&script, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(copy_name(root, "run.sh"), "run copy.sh");
    duplicate(root, "run.sh", "run copy.sh").unwrap();
    assert_eq!(fs::read(root.join("run copy.sh")).unwrap(), b"#!/bin/sh\n");
    assert_eq!(fs::metadata(root.join("run copy.sh")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(copy_name(root, "run.sh"), "run copy 2.sh", "the next free name");
    assert_eq!(copy_name(root, "src/deep"), "src/deep copy");
    assert_eq!(copy_name(root, ".env"), ".env copy");
    symlink("../README.md", root.join("src/deep/link")).unwrap();
    duplicate(root, "src/deep", "src/deep copy").unwrap();
    assert_eq!(fs::read_to_string(root.join("src/deep copy/mod.rs")).unwrap(), "// deep\n");
    assert_eq!(fs::read_link(root.join("src/deep copy/link")).unwrap(), Path::new("../README.md"), "copied as a link");
    assert!(err(duplicate(root, "README.md", "src/main.rs")).contains("already exists"));
    assert!(err(duplicate(root, "src", "src/again")).contains("inside itself"));
}

#[test]
fn nested_repositories_are_not_copied_or_deleted() {
    let d = tree();
    let root = d.path();
    fs::create_dir_all(root.join("vendor/lib/.git")).unwrap();
    assert!(err(duplicate(root, "vendor", "vendor2")).contains("git repository"));
    assert!(err(plan_delete(root, "vendor")).contains("git repository"));
    assert!(root.join("vendor/lib/.git").exists());
}

#[test]
fn delete_plans_every_file_below_a_folder_and_removes_links_not_targets() {
    let d = tree();
    let root = d.path();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("keep.txt"), "keep").unwrap();
    symlink(outside.path(), root.join("src/out")).unwrap();
    let plan = plan_delete(root, "src").unwrap();
    assert!(plan.is_dir);
    let files: Vec<_> = plan.files.iter().map(|p| p.strip_prefix(root).unwrap().display().to_string()).collect();
    assert_eq!(files, ["src/deep/mod.rs", "src/main.rs"], "the link is not followed");
    assert_eq!(plan.entries, 4, "deep, deep/mod.rs, main.rs and the link");
    remove(&plan).unwrap();
    assert!(!root.join("src").exists());
    assert_eq!(fs::read_to_string(outside.path().join("keep.txt")).unwrap(), "keep", "the link's target survives");
    let file = plan_delete(root, "README.md").unwrap();
    assert!(!file.is_dir);
    assert_eq!(file.files.len(), 1);
    remove(&file).unwrap();
    assert!(!root.join("README.md").exists());
}
