use crate::{Error, Result};
use rustix::fs::{Mode, OFlags, openat};
use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

pub(crate) const MAX_BYTES: u64 = 16 * 1024 * 1024;
const SQLITE_HEADER_BYTES: usize = 100;

pub(crate) fn check_rollback_header(bytes: &[u8]) -> Result<()> {
    if bytes.len() < SQLITE_HEADER_BYTES
        || &bytes[..16] != b"SQLite format 3\0"
        || bytes[18..20] != [1, 1]
    {
        return Err(Error("standalone rollback-mode SQLite database required"));
    }
    Ok(())
}

fn private(metadata: &Metadata, directory: bool) -> Result<()> {
    let safe_type = if directory {
        metadata.is_dir()
    } else {
        metadata.is_file() && metadata.nlink() == 1
    };
    if !safe_type
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o077 != 0
    {
        return Err(Error("unsafe authority permissions or type"));
    }
    Ok(())
}

pub(crate) struct Directory {
    file: File,
    path: PathBuf,
}

impl Directory {
    pub(crate) fn open(path: &Path, require_private: bool) -> Result<Self> {
        let path = std::path::absolute(path)?;
        let mut file = File::open("/")?;
        for part in path.components() {
            let name = match part {
                Component::RootDir | Component::CurDir => continue,
                Component::Normal(name) => name,
                Component::ParentDir => OsStr::new(".."),
                Component::Prefix(_) => return Err(Error("unsupported authority path")),
            };
            file = Self::open_child_directory(&file, name)?;
        }
        if require_private {
            private(&file.metadata()?, true)?;
        }
        Ok(Self { file, path })
    }

    fn open_child_directory(file: &File, name: &OsStr) -> Result<File> {
        Ok(openat(
            file,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into())
    }

    pub(crate) fn child(&self, name: &str) -> Result<Self> {
        let file = Self::open_child_directory(&self.file, OsStr::new(name))?;
        private(&file.metadata()?, true)?;
        Ok(Self {
            file,
            path: self.path.join(name),
        })
    }

    pub(crate) fn make_child(&self, name: &str) -> Result<Self> {
        rustix::fs::mkdirat(&self.file, name, Mode::from_raw_mode(0o700))?;
        self.child(name)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn sync(&self) -> Result<()> {
        Ok(self.file.sync_all()?)
    }

    pub(crate) fn write(&self, name: &OsStr, bytes: &[u8]) -> Result<()> {
        let mut file: File = openat(
            &self.file,
            name,
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?
        .into();
        file.write_all(bytes)?;
        Ok(file.sync_all()?)
    }

    fn open_file(&self, name: &OsStr) -> Result<File> {
        Ok(openat(
            &self.file,
            name,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into())
    }

    pub(crate) fn private_file(&self, name: &OsStr) -> Result<Metadata> {
        let meta = self.open_file(name)?.metadata()?;
        private(&meta, false)?;
        Ok(meta)
    }

    // Do not open or close the target inode. In the SQLite rollback locking
    // protocol this can release process-scoped locks held by another descriptor.
    pub(crate) fn stat_private_file(&self, name: &OsStr) -> Result<rustix::fs::Stat> {
        use rustix::fs::{AtFlags, FileType, statat};

        let stat = statat(&self.file, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
            || stat.st_nlink != 1
            || stat.st_uid != rustix::process::geteuid().as_raw()
            || stat.st_mode & 0o077 != 0
        {
            return Err(Error("unsafe authority permissions or type"));
        }
        Ok(stat)
    }

    pub(crate) fn private_sqlite(&self, name: &OsStr) -> Result<(Metadata, u32)> {
        let mut file = self.open_file(name)?;
        let metadata = file.metadata()?;
        private(&metadata, false)?;
        let mut header = [0; SQLITE_HEADER_BYTES];
        file.read_exact(&mut header)?;
        check_rollback_header(&header)?;
        let after = file.metadata()?;
        private(&after, false)?;
        let version = u32::from_be_bytes(header[60..64].try_into().expect("SQLite version field"));
        Ok((after, version))
    }

    pub(crate) fn read(&self, name: &OsStr) -> Result<Vec<u8>> {
        read_file(self.open_file(name)?, true, false)
    }

    pub(crate) fn read_sqlite(&self, name: &OsStr) -> Result<Vec<u8>> {
        read_file(self.open_file(name)?, true, true)
    }

    pub(crate) fn contains_exactly(&self, names: &[&str]) -> Result<bool> {
        let mut seen = vec![false; names.len()];
        for entry in rustix::fs::Dir::read_from(&self.file)? {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            if matches!(name, b"." | b"..") {
                continue;
            }
            let Some(index) = names
                .iter()
                .position(|expected| expected.as_bytes() == name)
            else {
                return Ok(false);
            };
            if seen[index] {
                return Ok(false);
            }
            seen[index] = true;
        }
        Ok(seen.into_iter().all(|found| found))
    }

    pub(crate) fn exists(&self, name: &OsStr) -> Result<bool> {
        match rustix::fs::statat(&self.file, name, rustix::fs::AtFlags::SYMLINK_NOFOLLOW) {
            Ok(_) => Ok(true),
            Err(rustix::io::Errno::NOENT) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub(crate) fn check_path(&self) -> Result<()> {
        let actual = Self::open(&self.path, true)?.file.metadata()?;
        let original = self.file.metadata()?;
        if (actual.dev(), actual.ino()) != (original.dev(), original.ino()) {
            return Err(Error("authority directory changed"));
        }
        Ok(())
    }
}

pub(crate) fn create_root(path: &Path) -> Result<(Directory, Directory)> {
    let path = std::path::absolute(path)?;
    let parent_path = path.parent().ok_or(Error("invalid authority path"))?;
    let name = path.file_name().ok_or(Error("invalid authority path"))?;
    let parent = Directory::open(parent_path, false)?;
    rustix::fs::mkdirat(&parent.file, name, Mode::from_raw_mode(0o700))?;
    let file = Directory::open_child_directory(&parent.file, name)?;
    private(&file.metadata()?, true)?;
    let root = Directory { file, path };
    root.check_path()?;
    Ok((parent, root))
}

pub(crate) fn private_path(path: &Path) -> Result<(Directory, OsString)> {
    let path = std::path::absolute(path)?;
    let name = path
        .file_name()
        .ok_or(Error("invalid private file path"))?
        .to_owned();
    let parent = path.parent().ok_or(Error("invalid private file path"))?;
    Ok((Directory::open(parent, true)?, name))
}

pub(crate) fn read_private(path: &Path) -> Result<Vec<u8>> {
    let (parent, name) = private_path(path)?;
    parent.read(&name)
}

pub(crate) fn read_source(path: &Path) -> Result<Vec<u8>> {
    read_file(open_source(path)?, false, false)
}

pub(crate) fn read_sqlite_source(path: &Path) -> Result<Vec<u8>> {
    read_file(open_source(path)?, false, true)
}

fn open_source(path: &Path) -> Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    Ok(File::options()
        .read(true)
        .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
        .open(path)?)
}

fn read_file(mut file: File, require_private: bool, sqlite: bool) -> Result<Vec<u8>> {
    let before = file.metadata()?;
    if require_private {
        private(&before, false)?;
    }
    if !before.is_file() || before.len() > MAX_BYTES {
        return Err(Error("unsafe or oversized file"));
    }
    let mut buffer = Vec::with_capacity(before.len() as usize);
    if sqlite {
        let mut header = [0; SQLITE_HEADER_BYTES];
        file.read_exact(&mut header)?;
        check_rollback_header(&header)?;
        buffer.extend_from_slice(&header);
    }
    let mut bounded = file.take(MAX_BYTES + 1 - buffer.len() as u64);
    bounded.read_to_end(&mut buffer)?;
    let after = bounded.into_inner().metadata()?;
    if require_private {
        private(&after, false)?;
    }
    let signature = |m: &Metadata| {
        (
            m.dev(),
            m.ino(),
            m.size(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    if signature(&before) != signature(&after) || buffer.len() as u64 != before.len() {
        return Err(Error("file changed during read"));
    }
    Ok(buffer)
}
