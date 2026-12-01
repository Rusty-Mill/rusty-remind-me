//! The folder of clipped pages, read so that every byte comes from a regular
//! file directly in it (#467 review; ADR-0040, D200).
//!
//! The folder is opened once, and both the listing and every open go through
//! that handle: names are listed from `/proc/self/fd/<fd>`, and each entry is
//! opened with `openat(fd, name, O_NOFOLLOW | O_NONBLOCK)`. A link is refused
//! by the open itself (`ELOOP`), a FIFO or device cannot block it, and the
//! opened handle must be a regular file with no other name. std has none of
//! this, so it goes through `rusty_libc`, which only x86_64 and aarch64 Linux
//! have (ADR-0038, ADR-0040); everywhere else ingest refuses before it reads
//! anything.

use std::ffi::OsString;
use std::path::Path;

/// Why ingest refuses on a platform without the confined open.
pub(super) const UNSUPPORTED: &str = "artifact ingest runs only on x86_64 or aarch64 Linux, \
     where each file can be opened without following a link (ADR-0040)";

/// Whether this target has the confined open.
pub(super) const SUPPORTED: bool = cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
));

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
pub(super) use linux::Folder;

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
pub(super) use elsewhere::Folder;

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod linux {
    use super::*;
    use rusty_libc::arch::Errno;
    use rusty_libc::fd::{
        close, open, openat, read, O_CLOEXEC, O_DIRECTORY, O_NOFOLLOW, O_NONBLOCK, O_RDONLY,
    };
    use rusty_libc::fs::fstat;
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;

    /// A descriptor closed when dropped.
    struct Fd(i32);

    impl Drop for Fd {
        fn drop(&mut self) {
            // Nothing was written through it, so a failed close loses nothing.
            let _ = close(self.0);
        }
    }

    /// An open folder: the handle every listing and open goes through.
    pub(in crate::clip_import) struct Folder(Fd);

    impl Folder {
        /// Open `dir` as a directory.
        pub(in crate::clip_import) fn open(dir: &Path) -> std::io::Result<Self> {
            let path = c_string(dir.as_os_str())?;
            let fd = open(&path, O_RDONLY | O_DIRECTORY | O_CLOEXEC, 0)?;
            Ok(Self(Fd(fd)))
        }

        /// The `*.md` names in the folder, sorted, whatever kind of entry
        /// each is: the open decides.
        pub(in crate::clip_import) fn markdown_names(&self) -> std::io::Result<Vec<OsString>> {
            let mut names = Vec::new();
            for entry in std::fs::read_dir(format!("/proc/self/fd/{}", (self.0).0))? {
                let name = entry?.file_name();
                if Path::new(&name).extension().is_some_and(|e| e == "md") {
                    names.push(name);
                }
            }
            names.sort();
            Ok(names)
        }

        /// The text of entry `name`, only if it is a regular file with no
        /// other name. The reason, never the content, on refusal.
        pub(in crate::clip_import) fn read(&self, name: &OsStr) -> Result<String, &'static str> {
            let c_name = c_string(name).map_err(|_| "not readable")?;
            let flags = O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC;
            let file = match openat((self.0).0, &c_name, flags, 0) {
                Ok(fd) => Fd(fd),
                Err(Errno::ELOOP) => return Err("a link, not a regular file in the folder"),
                Err(_) => return Err("not readable"),
            };
            let stat = fstat(file.0).map_err(|_| "not readable")?;
            if !stat.is_file() {
                return Err("not a regular file in the folder");
            }
            if stat.stx_nlink != 1 {
                return Err("a hard link, a file that also lives elsewhere");
            }
            let bytes = read_to_end(&file).map_err(|_| "not readable")?;
            String::from_utf8(bytes).map_err(|_| "not readable as UTF-8 text")
        }
    }

    fn read_to_end(file: &Fd) -> Result<Vec<u8>, Errno> {
        let mut bytes = Vec::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            match read(file.0, &mut buf) {
                Ok(0) => return Ok(bytes),
                Ok(n) => bytes.extend_from_slice(&buf[..n]),
                Err(Errno::EINTR) => continue,
                Err(e) => return Err(e),
            }
        }
    }

    fn c_string(name: &OsStr) -> std::io::Result<CString> {
        CString::new(name.as_bytes()).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "a path with a NUL byte")
        })
    }
}

#[cfg(not(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)))]
mod elsewhere {
    use super::*;

    /// Never opened: ingest refuses here before it reads anything.
    pub(in crate::clip_import) enum Folder {}

    impl Folder {
        pub(in crate::clip_import) fn open(_: &Path) -> std::io::Result<Self> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                UNSUPPORTED,
            ))
        }

        pub(in crate::clip_import) fn markdown_names(&self) -> std::io::Result<Vec<OsString>> {
            match *self {}
        }

        pub(in crate::clip_import) fn read(
            &self,
            _: &std::ffi::OsStr,
        ) -> Result<String, &'static str> {
            match *self {}
        }
    }
}
