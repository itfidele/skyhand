//! One opt-in named rule. Paths cannot be supplied by a model.
use anyhow::{Context, Result, ensure};
use skyhand_core::safety::{Arbiter, Held};
use std::{fs, path::Path};
pub fn sort(
    arbiter: &Arbiter,
    authorize: impl Fn() -> Result<()>,
    log: impl FnMut(String) -> Result<()>,
) -> Result<usize> {
    let root = dirs::home_dir().context("No home directory")?;
    let epoch = arbiter.generation();
    let _lease = arbiter.lock()?;
    sort_dir(
        &root,
        || {
            loop {
                authorize()?;
                match arbiter.check(epoch) {
                    // The user spoke. The check waited, and this rule does not
                    // depend on the screen.
                    Err(error) if error.is::<Held>() => {}
                    result => return result,
                }
            }
        },
        log,
    )
}
fn sort_dir(
    root: &Path,
    check: impl Fn() -> Result<()>,
    mut log: impl FnMut(String) -> Result<()>,
) -> Result<usize> {
    let src = root.join("Downloads");
    let docs = root.join("Documents");
    let out = docs.join("PDFs");
    for dir in [&src, &docs] {
        ensure!(
            fs::symlink_metadata(dir)?.is_dir(),
            "Missing or linked directory"
        );
    }
    if !out.exists() {
        check()?;
        fs::create_dir(&out)?;
    }
    ensure!(
        fs::symlink_metadata(&out)?.is_dir(),
        "Destination must be a real folder"
    );
    let mut moved = 0;
    for file in fs::read_dir(&src)? {
        let file = file?;
        if !file.file_type()?.is_file()
            || !file
                .path()
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
        {
            continue;
        }
        ensure!(moved < 60, "File budget reached");
        let dest = out.join(file.file_name());
        check()?;
        match exclusive(&file.path(), &dest) {
            Ok(()) => {
                moved += 1;
                log(format!(
                    "Moved {} to Documents/PDFs",
                    file.file_name().to_string_lossy()
                ))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(moved)
}
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn exclusive(src: &Path, dest: &Path) -> std::io::Result<()> {
    use std::ffi::CString;
    let from = CString::new(src.as_os_str().as_encoded_bytes())?;
    let to = CString::new(dest.as_os_str().as_encoded_bytes())?;
    // Both OS calls atomically refuse an existing destination, including a symlink.
    // SAFETY: both paths are live NUL-terminated strings for this synchronous call.
    #[cfg(target_os = "macos")]
    let status = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    #[cfg(target_os = "linux")]
    let status = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
#[cfg(windows)]
fn exclusive(src: &Path, dest: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<_> = src.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = dest.as_os_str().encode_wide().chain([0]).collect();
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(from: *const u16, to: *const u16) -> i32;
    }
    // SAFETY: both UTF-16 buffers are valid and NUL terminated.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_clobber() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        fs::create_dir_all(p.join("Documents/PDFs")).unwrap();
        fs::create_dir(p.join("Downloads")).unwrap();
        fs::write(p.join("Documents/PDFs/old.pdf"), b"original").unwrap();
        for name in ["old.pdf", "file.txt", "new.PDF"] {
            fs::write(p.join("Downloads").join(name), b"data").unwrap();
        }
        assert_eq!(sort_dir(p, || Ok(()), |_| Ok(())).unwrap(), 1);
        assert_eq!(
            fs::read(p.join("Documents/PDFs/old.pdf")).unwrap(),
            b"original"
        );
        assert!(p.join("Downloads/old.pdf").exists());
        assert!(p.join("Downloads/file.txt").exists());
        assert!(p.join("Documents/PDFs/new.PDF").exists());
    }
}
