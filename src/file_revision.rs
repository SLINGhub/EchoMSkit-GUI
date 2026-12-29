use std::fs::File;

// a replacement or in-place write can preserve both length and modification time
// skip caching when the filesystem has no precise change time or file identity
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileRevision(pub [u64; 7]);

impl FileRevision {
    #[cfg(unix)]
    pub fn read(file: &File) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().ok()?;
        if !m.is_file() || m.ino() == 0 || m.ctime_nsec() == 0 {
            return None;
        }
        Some(Self([
            m.dev(),
            m.ino(),
            m.len(),
            m.mtime() as u64,
            m.mtime_nsec() as u64,
            m.ctime() as u64,
            m.ctime_nsec() as u64,
        ]))
    }

    #[cfg(windows)]
    pub fn read(file: &File) -> Option<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandle,
            GetFileInformationByHandleEx,
        };
        let handle = file.as_raw_handle();
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let mut times = FILE_BASIC_INFO::default();
        // both structures remain writable and the borrowed file owns the handle
        let ok = unsafe {
            GetFileInformationByHandle(handle, &mut info) != 0
                && GetFileInformationByHandleEx(
                    handle,
                    FileBasicInfo,
                    (&raw mut times).cast(),
                    size_of::<FILE_BASIC_INFO>() as u32,
                ) != 0
        };
        let id = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        if !ok || id == 0 || times.ChangeTime % 10_000_000 == 0 {
            return None;
        }
        Some(Self([
            info.dwVolumeSerialNumber.into(),
            id,
            info.nFileSizeHigh.into(),
            info.nFileSizeLow.into(),
            times.CreationTime as u64,
            times.LastWriteTime as u64,
            times.ChangeTime as u64,
        ]))
    }

    #[cfg(not(any(unix, windows)))]
    pub fn read(_: &File) -> Option<Self> {
        None
    }
}
