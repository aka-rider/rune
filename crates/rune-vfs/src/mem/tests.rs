#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::testing::VfsTestExt;

/// `stat` and `read_dir` derive "is this a synthetic directory" from the
/// same predicate (`sits_strictly_below`); this exercises both entry
/// points against the same fixture to prove they agree at every level —
/// the file itself, its immediate parent, and an ancestor two levels up.
#[test]
fn stat_and_read_dir_agree_on_synthetic_directories() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a/b/c.md"), b"content").unwrap();

    let stat_a = vfs.stat(Path::new("/a")).unwrap();
    assert_eq!(stat_a.kind, FileKind::Dir);
    assert!(vfs.read_dir(Path::new("/a")).is_ok());

    let stat_ab = vfs.stat(Path::new("/a/b")).unwrap();
    assert_eq!(stat_ab.kind, FileKind::Dir);
    assert!(vfs.read_dir(Path::new("/a/b")).is_ok());

    let stat_file = vfs.stat(Path::new("/a/b/c.md")).unwrap();
    assert_eq!(stat_file.kind, FileKind::File);
    // A file key with no descendants below it lists no children — same
    // shape `mem_read_dir_excludes_the_queried_path_itself` already
    // relies on — rather than erroring the way `Disk::read_dir` would
    // on a real non-directory path (`Mem` has no directory nodes to
    // distinguish "file" from "empty directory" by).
    assert_eq!(
        vfs.read_dir(Path::new("/a/b/c.md")).unwrap(),
        Vec::<DirEntry>::new()
    );
}

#[test]
fn trash_removes_a_written_file() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a/b.md"), b"content").unwrap();

    vfs.trash(Path::new("/a/b.md")).unwrap();

    assert_eq!(
        vfs.read(Path::new("/a/b.md")).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
}

#[test]
fn trash_of_a_missing_path_errors() {
    let vfs = Mem::new();

    assert!(vfs.trash(Path::new("/missing.md")).is_err());
}

#[test]
fn successive_write_durables_mint_distinct_identity_and_mod_tick() {
    let vfs = Mem::new();

    let t1 = vfs.write_durable(Path::new("/a"), b"1").unwrap();
    let t2 = vfs.write_durable(Path::new("/b"), b"2").unwrap();

    let s1 = vfs.stat(&t1).unwrap();
    let s2 = vfs.stat(&t2).unwrap();
    assert_ne!(
        s1.identity.inode, s2.identity.inode,
        "each write_durable must mint a fresh inode"
    );
    assert_ne!(
        s1.mtime, s2.mtime,
        "each write_durable must advance the shared mod tick"
    );
}

#[test]
fn exchange_advances_the_shared_mod_tick_past_both_files_prior_values() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a"), b"1").unwrap();
    vfs.save_atomic(Path::new("/b"), b"2").unwrap();
    let before_a = vfs.stat(Path::new("/a")).unwrap().mtime;
    let before_b = vfs.stat(Path::new("/b")).unwrap().mtime;

    vfs.exchange(Path::new("/a"), Path::new("/b")).unwrap();

    let after_a = vfs.stat(Path::new("/a")).unwrap().mtime;
    let after_b = vfs.stat(Path::new("/b")).unwrap().mtime;
    assert!(after_a > before_a && after_a > before_b);
    assert_eq!(
        after_a, after_b,
        "the swap must stamp both files with the same, newly advanced tick"
    );
}

#[test]
fn stat_mtime_advances_forward_from_the_epoch() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a"), b"1").unwrap();

    let mtime = vfs.stat(Path::new("/a")).unwrap().mtime;

    assert!(
        mtime > std::time::UNIX_EPOCH,
        "mod_tick must advance mtime forward from the epoch, never backward"
    );
}

#[test]
fn fail_next_mkdir_all_makes_the_next_mkdir_all_call_fail() {
    let vfs = Mem::new();
    vfs.fail_next(OpKind::MkdirAll, io::ErrorKind::PermissionDenied);

    let err = vfs.mkdir_all(Path::new("/anything")).unwrap_err();

    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn fail_next_trash_makes_the_next_trash_fail() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a/b.md"), b"content").unwrap();
    vfs.fail_next(OpKind::Trash, io::ErrorKind::PermissionDenied);

    let err = vfs.trash(Path::new("/a/b.md")).unwrap_err();

    assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    // The failed attempt never touched state: the file is still there.
    assert!(vfs.read(Path::new("/a/b.md")).is_ok());
}

#[test]
fn a_write_through_one_hard_link_reads_back_through_the_other() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a.md"), b"before").unwrap();
    vfs.hard_link(Path::new("/a.md"), Path::new("/b.md"))
        .unwrap();

    vfs.set_content_keep_identity(Path::new("/a.md"), b"after".to_vec())
        .unwrap();

    assert_eq!(vfs.read(Path::new("/b.md")).unwrap(), b"after");
}

#[test]
fn removing_one_hard_link_keeps_the_other_and_decrements_nlink() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a.md"), b"content").unwrap();
    vfs.hard_link(Path::new("/a.md"), Path::new("/b.md"))
        .unwrap();
    assert_eq!(vfs.stat(Path::new("/b.md")).unwrap().nlink, Some(2));

    vfs.remove(Path::new("/a.md")).unwrap();

    assert_eq!(vfs.read(Path::new("/b.md")).unwrap(), b"content");
    assert_eq!(vfs.stat(Path::new("/b.md")).unwrap().nlink, Some(1));
}

#[test]
fn renaming_one_hard_link_leaves_the_other_reading_the_same_file() {
    let vfs = Mem::new();
    vfs.save_atomic(Path::new("/a.md"), b"content").unwrap();
    vfs.hard_link(Path::new("/a.md"), Path::new("/b.md"))
        .unwrap();

    vfs.rename_excl(Path::new("/a.md"), Path::new("/c.md"))
        .unwrap();

    assert_eq!(vfs.read(Path::new("/b.md")).unwrap(), b"content");
    assert_eq!(vfs.stat(Path::new("/b.md")).unwrap().nlink, Some(2));
}
