//! Local NTFS objects only. Check the actual owner and effective directory
//! ACL before using an existing ticket. Do not follow junctions.
use anyhow::{ensure, Result};
use std::{
    fs, io,
    os::windows::{ffi::OsStrExt, fs::MetadataExt, io::AsRawHandle},
    path::Path,
    ptr,
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{Authorization::*, *},
    Storage::FileSystem::*,
    System::Threading::{GetCurrentProcess, OpenProcessToken},
};

pub fn descriptor<T>(use_sd: impl FnOnce(PSECURITY_DESCRIPTOR) -> io::Result<T>) -> io::Result<T> {
    // SAFETY: TOKEN_USER contains a pointer into the aligned, live token buffer.
    // The converted SID and descriptor are LocalAlloc allocations and stay live
    // until their respective Win32 consumers have copied the data.
    unsafe {
        let mut token = ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = [0usize; 128];
        let mut size = 0;
        if GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            std::mem::size_of_val(&buf) as u32,
            &mut size,
        ) == 0
        {
            let e = io::Error::last_os_error();
            CloseHandle(token);
            return Err(e);
        }
        CloseHandle(token);
        let mut sid = ptr::null_mut();
        if ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut sid) == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut len = 0;
        while *sid.add(len) != 0 {
            len += 1
        }
        let name = String::from_utf16_lossy(std::slice::from_raw_parts(sid, len));
        LocalFree(sid.cast());
        let sddl: Vec<_> = format!("O:{name}D:P(A;OICI;FA;;;{name})\0")
            .encode_utf16()
            .collect();
        let mut sd = ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut sd,
            ptr::null_mut(),
        ) == 0
        {
            return Err(io::Error::last_os_error());
        }
        let result = use_sd(sd);
        LocalFree(sd);
        result
    }
}

pub fn check_path(path: &Path) -> Result<()> {
    for entry in path
        .ancestors()
        .filter(|p| p.parent().is_some() && !p.as_os_str().is_empty())
    {
        let m = entry.symlink_metadata()?;
        ensure!(
            m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "Reparse point in private path: {}",
            entry.display()
        );
    }
    Ok(())
}

pub(super) fn check_file(file: &fs::File) -> Result<()> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is live and info is writable.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(
        info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0 && info.nNumberOfLinks == 1,
        "Redirected file"
    );
    Ok(())
}

fn wide(path: &Path) -> io::Result<Vec<u16>> {
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    name.push(0);
    Ok(name)
}

struct SecurityInfo(PSECURITY_DESCRIPTOR);
impl Drop for SecurityInfo {
    fn drop(&mut self) {
        // SAFETY: GetSecurityInfo returns a LocalAlloc descriptor.
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn check_owner(file: &fs::File, private: bool, dir: bool) -> io::Result<()> {
    descriptor(|sd| {
        let mut expected = ptr::null_mut();
        let mut defaulted = 0;
        let mut owner = ptr::null_mut();
        let mut acl = ptr::null_mut();
        let mut actual = ptr::null_mut();
        // SAFETY: expected is valid for the enclosing descriptor callback.
        // owner, acl and the ACE pointer borrow the returned SecurityInfo.
        unsafe {
            if GetSecurityDescriptorOwner(sd, &mut expected, &mut defaulted) == 0
                || expected.is_null()
            {
                return Err(io::Error::last_os_error());
            }
            let status = GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut acl,
                ptr::null_mut(),
                &mut actual,
            );
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            let _guard = SecurityInfo(actual);
            if owner.is_null() || EqualSid(owner, expected) == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Unexpected owner of private storage",
                ));
            }
            if !private {
                return Ok(());
            }
            let mut entry = ptr::null_mut();
            if acl.is_null()
                || (*acl).AceCount != 1
                || GetAce(acl, 0, &mut entry) == 0
                || entry.is_null()
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Expected a single user-only ACL",
                ));
            }
            let header = &*entry.cast::<ACE_HEADER>();
            // ACCESS_ALLOWED_ACE_TYPE == 0. Never interpret another ACE layout as a SID.
            if header.AceType != 0
                || usize::from(header.AceSize) < std::mem::size_of::<ACCESS_ALLOWED_ACE>()
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let ace = &*entry.cast::<ACCESS_ALLOWED_ACE>();
            let flags = u32::from(header.AceFlags);
            let inherit = OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE;
            if flags & INHERIT_ONLY_ACE != 0
                || (dir && flags & inherit != inherit)
                || ace.Mask & FILE_ALL_ACCESS != FILE_ALL_ACCESS
                || EqualSid(ptr::addr_of!(ace.SidStart).cast_mut().cast(), expected) == 0
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Core storage must be private to this user",
                ));
            }
        }
        Ok(())
    })
}

pub fn private_file(path: &Path) -> Result<fs::File> {
    let file = super::read_file(path)?;
    check_owner(&file, true, false)?;
    Ok(file)
}

fn directory(dir: &Path) -> Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    check_path(dir)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(dir)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Invalid private directory"
    );
    Ok(file)
}

pub fn check_dir(dir: &Path) -> Result<()> {
    check_owner(&directory(dir)?, true, true)?;
    Ok(())
}

/// Set both owner and protected DACL. Only for files the caller just created
/// or directories whose pre-existing owner has already been authenticated.
pub fn protect_new(path: &Path) -> Result<()> {
    check_path(path)?;
    let name = wide(path)?;
    descriptor(|sd| {
        // SAFETY: name and descriptor remain valid throughout the call.
        if unsafe {
            SetFileSecurityW(
                name.as_ptr(),
                OWNER_SECURITY_INFORMATION
                    | DACL_SECURITY_INFORMATION
                    | PROTECTED_DACL_SECURITY_INFORMATION,
                sd,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })?;
    Ok(())
}

pub fn private_dir(dir: &Path) -> Result<()> {
    let parent = dir
        .parent()
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    fs::create_dir_all(parent)?;
    check_path(parent)?;
    let name = wide(dir)?;
    let created = descriptor(|sd| {
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd,
            bInheritHandle: 0,
        };
        // SAFETY: CreateDirectoryW copies the descriptor during this call.
        if unsafe { CreateDirectoryW(name.as_ptr(), &attributes) } != 0 {
            return Ok(true);
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::AlreadyExists {
            return Ok(false);
        }
        Err(err)
    })?;
    let file = directory(dir)?;
    if !created && check_owner(&file, true, true).is_err() {
        check_owner(&file, false, true)?;
        protect_new(dir)?;
    }
    check_owner(&file, true, true)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ticket_requires_a_private_acl_and_an_unlinked_file() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("core");
        private_dir(&dir).unwrap();
        let path = dir.join("ticket");
        fs::write(&path, "sample").unwrap();
        protect_new(&path).unwrap();
        private_file(&path).unwrap();
        let acl: Vec<_> = "D:P(A;;FA;;;WD)\0".encode_utf16().collect();
        let name = wide(&path).unwrap();
        // SAFETY: the test changes the ACL of its own throw-away file only.
        unsafe {
            let mut sd = ptr::null_mut();
            assert_ne!(
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    acl.as_ptr(),
                    1,
                    &mut sd,
                    ptr::null_mut()
                ),
                0
            );
            let result = SetFileSecurityW(
                name.as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                sd,
            );
            LocalFree(sd);
            assert_ne!(result, 0);
        }
        assert!(private_file(&path).is_err());
        protect_new(&path).unwrap();
        fs::hard_link(&path, dir.join("other")).unwrap();
        assert!(private_file(&path).is_err());
    }
}
