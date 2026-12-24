//! File operations of the Files tab: create, rename or move, duplicate, and what a delete would
//! remove. Every path is relative to the work tree and checked by [`resolve`] first: it cannot
//! leave the work tree, name `.git`, or pass through a symlinked folder. Nothing here overwrites:
//! a destination that exists is refused, and the rename itself refuses one that appears in the
//! meantime.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, bail};

/// Checks a user-typed path relative to the work tree `root` and returns it joined to `root`.
/// Refused: empty, absolute, `..`, a `.git` component (any case: macOS folds it), a NUL byte,
/// and an existing ancestor that is not a real directory (a symlink to a folder elsewhere, or
/// a file).
pub fn resolve(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let rel = rel.trim();
    if rel.is_empty() {
        bail!("the name is empty");
    }
    if rel.contains('\0') {
        bail!("the name contains a NUL byte");
    }
    let p = Path::new(rel);
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(s) => {
                if s.to_string_lossy().eq_ignore_ascii_case(".git") {
                    bail!("{rel}: gitty does not write inside .git");
                }
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir => bail!("{rel}: `..` is not allowed; give the path from the repository root"),
            Component::RootDir | Component::Prefix(_) => bail!("{rel}: give a path relative to the repository root"),
        }
    }
    if parts.is_empty() {
        bail!("the name is empty");
    }
    let mut at = root.to_path_buf();
    for (i, s) in parts.iter().enumerate() {
        at.push(s);
        // every existing folder on the way must be a real folder, never a link out of the tree
        if i + 1 < parts.len() {
            match fs::symlink_metadata(&at) {
                Ok(m) if m.is_dir() => {}
                Ok(m) if m.file_type().is_symlink() => bail!("{}: is a symlink; gitty does not write through it", shown(root, &at)),
                Ok(_) => bail!("{}: is a file, not a folder", shown(root, &at)),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("checking {}", shown(root, &at))),
            }
        }
    }
    Ok(at)
}

fn shown(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).display().to_string()
}

/// Whether anything (a dangling symlink too) is at `p`.
fn occupied(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn refuse_existing(root: &Path, p: &Path) -> anyhow::Result<()> {
    if occupied(p) {
        bail!("{} already exists", shown(root, p));
    }
    Ok(())
}

fn make_parents(root: &Path, p: &Path) -> anyhow::Result<()> {
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", shown(root, parent)))?;
    }
    Ok(())
}

/// Creates an empty file at `rel` (missing folders too). Refuses an existing path.
pub fn create_file(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let p = resolve(root, rel)?;
    refuse_existing(root, &p)?;
    make_parents(root, &p)?;
    fs::OpenOptions::new().write(true).create_new(true).open(&p).with_context(|| format!("creating {}", shown(root, &p)))?;
    Ok(p)
}

/// Creates the folder `rel` (missing parents too). Refuses an existing path.
pub fn create_dir(root: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let p = resolve(root, rel)?;
    refuse_existing(root, &p)?;
    make_parents(root, &p)?;
    fs::create_dir(&p).with_context(|| format!("creating {}", shown(root, &p)))?;
    Ok(p)
}

/// Renames or moves `from` to `to` (missing folders of `to` are created). A symlink moves as
/// the link. Refuses an existing destination, also one that appears during the call.
pub fn rename(root: &Path, from: &str, to: &str) -> anyhow::Result<PathBuf> {
    let src = resolve(root, from)?;
    let dst = resolve(root, to)?;
    if !occupied(&src) {
        bail!("{from} no longer exists");
    }
    if src == dst {
        bail!("the new name is the same as the old one");
    }
    if dst.starts_with(&src) {
        bail!("{from} cannot move inside itself");
    }
    refuse_existing(root, &dst)?;
    make_parents(root, &dst)?;
    rename_noreplace(&src, &dst).with_context(|| format!("renaming {from} to {}", shown(root, &dst)))?;
    Ok(dst)
}

/// `rename` that fails with `AlreadyExists` instead of replacing the destination.
fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let a = CString::new(src.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let b = CString::new(dst.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    #[cfg(target_vendor = "apple")]
    // SAFETY: both are valid NUL-terminated paths for the duration of the call
    let rc = unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(any(target_os = "linux", target_os = "android"))]
    // SAFETY: both are valid NUL-terminated paths for the duration of the call
    let rc = unsafe { libc::renameat2(libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), libc::RENAME_NOREPLACE as _) };
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
    let rc: libc::c_int = {
        let _ = (&a, &b);
        -2
    };
    if rc == 0 {
        return Ok(());
    }
    let err = if rc == -2 { io::Error::from_raw_os_error(libc::ENOSYS) } else { io::Error::last_os_error() };
    match err.raw_os_error() {
        // the file system (or the platform) has no exclusive rename: check, then rename
        Some(libc::ENOSYS | libc::EINVAL | libc::ENOTSUP) => {
            if occupied(dst) {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            fs::rename(src, dst)
        }
        _ => Err(err),
    }
}

/// The name a duplicate of `rel` is offered under: `name copy.ext` beside it, then
/// `name copy 2.ext`, … (the first that is free on disk).
pub fn copy_name(root: &Path, rel: &str) -> String {
    copy_name_with(rel, |c| occupied(&root.join(c)))
}

/// [`copy_name`] with `taken` saying whether a candidate path is in use (the UI thread asks its
/// directory listing instead of the disk).
pub fn copy_name_with(rel: &str, taken: impl Fn(&str) -> bool) -> String {
    let p = Path::new(rel);
    let stem = p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    // a dot file (`.env`) has no extension: its whole name is the stem
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = p.parent().filter(|d| !d.as_os_str().is_empty());
    let name = |n: u32| {
        let file = if n == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") };
        dir.map_or(file.clone(), |d| format!("{}/{file}", d.display()))
    };
    (1..1000).map(name).find(|c| !taken(c)).unwrap_or_else(|| name(1))
}

/// Copies `from` to the new path `to`: a file with its permissions, a symlink as a link, a
/// folder with everything in it (links copied as links, never followed). Refuses an existing
/// destination, a folder that holds a repository, and special files.
pub fn duplicate(root: &Path, from: &str, to: &str) -> anyhow::Result<PathBuf> {
    let src = resolve(root, from)?;
    let dst = resolve(root, to)?;
    let meta = fs::symlink_metadata(&src).with_context(|| format!("{from} no longer exists"))?;
    if dst.starts_with(&src) {
        bail!("{from} cannot be copied inside itself");
    }
    refuse_existing(root, &dst)?;
    if meta.is_dir() {
        refuse_nested_repo(root, &src)?;
    }
    make_parents(root, &dst)?;
    copy_tree(root, &src, &dst)?;
    Ok(dst)
}

fn copy_tree(root: &Path, src: &Path, dst: &Path) -> anyhow::Result<()> {
    let meta = fs::symlink_metadata(src).with_context(|| format!("reading {}", shown(root, src)))?;
    let ft = meta.file_type();
    if ft.is_symlink() {
        let target = fs::read_link(src).with_context(|| format!("reading {}", shown(root, src)))?;
        std::os::unix::fs::symlink(&target, dst).with_context(|| format!("creating {}", shown(root, dst)))?;
    } else if ft.is_dir() {
        fs::create_dir(dst).with_context(|| format!("creating {}", shown(root, dst)))?;
        fs::set_permissions(dst, meta.permissions()).ok();
        let mut names: Vec<_> = fs::read_dir(src).with_context(|| format!("reading {}", shown(root, src)))?.collect::<Result<_, _>>()?;
        names.sort_by_key(|e| e.file_name());
        for e in names {
            copy_tree(root, &e.path(), &dst.join(e.file_name()))?;
        }
    } else if ft.is_file() {
        let mut input = fs::File::open(src).with_context(|| format!("reading {}", shown(root, src)))?;
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(dst).with_context(|| format!("creating {}", shown(root, dst)))?;
        io::copy(&mut input, &mut out).with_context(|| format!("copying {}", shown(root, src)))?;
        out.set_permissions(meta.permissions()).with_context(|| format!("setting the mode of {}", shown(root, dst)))?;
    } else {
        bail!("{}: not a regular file, folder or symlink", shown(root, src));
    }
    Ok(())
}

/// A folder holding a `.git` (a submodule or a nested repository) is never copied or deleted
/// by gitty.
fn refuse_nested_repo(root: &Path, dir: &Path) -> anyhow::Result<()> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).with_context(|| format!("reading {}", shown(root, &d)))? {
            let e = e?;
            if e.file_name().to_string_lossy().eq_ignore_ascii_case(".git") {
                bail!("{} holds a git repository (a submodule?); gitty leaves it alone", shown(root, &d));
            }
            if e.file_type()?.is_dir() {
                stack.push(e.path());
            }
        }
    }
    Ok(())
}

/// What deleting `rel` removes: the regular files to keep a Trash copy of (a folder's, found
/// without following links), and how many entries go in all. Refuses a repository root, a
/// folder holding a repository, and a missing path.
#[derive(Debug)]
pub struct DeletePlan {
    pub path: PathBuf,
    pub is_dir: bool,
    pub files: Vec<PathBuf>,
    pub entries: usize,
}

pub fn plan_delete(root: &Path, rel: &str) -> anyhow::Result<DeletePlan> {
    let path = resolve(root, rel)?;
    let meta = fs::symlink_metadata(&path).with_context(|| format!("{rel} no longer exists"))?;
    if !meta.is_dir() {
        let files = if meta.is_file() { vec![path.clone()] } else { Vec::new() };
        return Ok(DeletePlan { path, is_dir: false, files, entries: 1 });
    }
    refuse_nested_repo(root, &path)?;
    let mut files = Vec::new();
    let mut entries = 0;
    let mut stack = vec![path.clone()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).with_context(|| format!("reading {}", shown(root, &d)))? {
            let e = e?;
            entries += 1;
            let ft = e.file_type()?;
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                files.push(e.path());
            }
        }
    }
    files.sort();
    Ok(DeletePlan { path, is_dir: true, files, entries })
}

/// Removes what [`plan_delete`] planned (call it once the Trash copies are made). A symlink
/// goes as the link.
pub fn remove(plan: &DeletePlan) -> io::Result<()> {
    if plan.is_dir { fs::remove_dir_all(&plan.path) } else { fs::remove_file(&plan.path) }
}
