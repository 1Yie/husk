//! Stage executable siblings by content. Open without following links and
//! never replace another process's running binary. Verify both a cache hit
//! and a competing install before returning a path to the sandbox.
use super::digest;
use std::{
    fs::{self, File},
    io::{self, Seek},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

pub(super) fn install(dir: &Path, built: &Path, name: &str) -> io::Result<PathBuf> {
    husk_private_fs::check_dir(dir).map_err(io::Error::other)?;
    let mut source = husk_private_fs::read_file(built).map_err(io::Error::other)?;
    let info = source.metadata()?;
    // SAFETY: geteuid has no preconditions. An installed executable can be
    // owned by the package manager, but cannot be group or world writable.
    let uid = unsafe { libc::geteuid() };
    if !(info.uid() == 0 || info.uid() == uid) || info.mode() & 0o6022 != 0 || info.len() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Untrusted runtime source",
        ));
    }
    #[cfg(target_os = "linux")]
    {
        use std::io::Read;
        let mut magic = [0; 4];
        source.read_exact(&mut magic)?;
        if magic != *b"\x7fELF" || info.mode() & 0o111 == 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Expected an executable ELF file",
            ));
        }
        source.rewind()?;
    }
    let expected = digest(&mut source)?;
    let dest = dir.join(format!("{name}-{expected}"));
    if !dest.try_exists()? && !dest.is_symlink() {
        let mut temp = tempfile::NamedTempFile::new_in(dir)?;
        source.rewind()?;
        if io::copy(&mut source, &mut temp)? != info.len() {
            return Err(io::Error::other("Runtime source changed"));
        }
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o500))?;
        temp.as_file().sync_all()?;
        if let Err(error) = temp.persist_noclobber(&dest) {
            if error.error.kind() != io::ErrorKind::AlreadyExists {
                return Err(error.error);
            }
        }
        File::open(dir)?.sync_all()?;
    }
    let mut installed = husk_private_fs::read_file(&dest).map_err(io::Error::other)?;
    let meta = installed.metadata()?;
    if meta.uid() != uid
        || meta.mode() & 0o7777 != 0o500
        || meta.len() != info.len()
        || digest(&mut installed)? != expected
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Untrusted staged runtime",
        ));
    }
    Ok(dest)
}
