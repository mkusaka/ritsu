//! A file whose cursor is unaffected by positional operations on duplicates.
//!
//! Unix has separate positional system calls. On Windows, reading or writing
//! at an offset also moves the cursor, which every duplicate shares. There the
//! cursor of a [Cursor] is a number kept here, and each sequential operation
//! passes it as an explicit offset.
use std::{
    fs::File,
    io::{self, IoSlice, IoSliceMut, Read, Seek, SeekFrom, Write},
};

#[cfg(windows)]
type Inner = tracked::Tracked;
#[cfg(not(windows))]
type Inner = File;

/// Sequential operations need outside serialization, as with a plain file.
pub(super) struct Cursor(Inner);

impl Cursor {
    pub(super) fn new(file: File) -> Self {
        #[cfg(windows)]
        let file = tracked::Tracked::new(file);
        Self(file)
    }

    /// Duplicate the descriptor for positional operations.
    pub(super) fn duplicate(&self) -> io::Result<File> {
        #[cfg(windows)]
        self.0.share();
        self.file().try_clone()
    }

    pub(super) fn file(&self) -> &File {
        #[cfg(windows)]
        return self.0.file();
        #[cfg(not(windows))]
        &self.0
    }
}

impl Read for &Cursor {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        (&self.0).read(buffer)
    }
    fn read_vectored(&mut self, buffers: &mut [IoSliceMut<'_>]) -> io::Result<usize> {
        (&self.0).read_vectored(buffers)
    }
}
impl Write for &Cursor {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        (&self.0).write(buffer)
    }
    fn write_vectored(&mut self, buffers: &[IoSlice<'_>]) -> io::Result<usize> {
        (&self.0).write_vectored(buffers)
    }
    fn flush(&mut self) -> io::Result<()> {
        (&self.0).flush()
    }
}
impl Seek for &Cursor {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        (&self.0).seek(position)
    }
}

#[cfg(any(windows, all(test, unix)))]
mod tracked {
    use super::*;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    };

    pub(super) struct Tracked {
        file: File,
        // Only the operation holding the serial permit locks this.
        position: Mutex<u64>,
        // A positional operation may have moved the cursor of the system.
        #[cfg_attr(not(windows), allow(dead_code))]
        shared: AtomicBool,
    }

    impl Tracked {
        pub(super) fn new(file: File) -> Self {
            Self {
                file,
                position: Mutex::new(0),
                shared: AtomicBool::new(false),
            }
        }
        #[cfg(windows)]
        pub(super) fn file(&self) -> &File {
            &self.file
        }
        /// Call before a duplicate can be used.
        pub(super) fn share(&self) {
            self.shared.store(true, Ordering::SeqCst);
        }
    }

    impl Read for &Tracked {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let mut position = self.position.lock().unwrap();
            let count = read_at(&self.file, buffer, *position)?;
            *position += count as u64;
            Ok(count)
        }
    }

    impl Write for &Tracked {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let mut position = self.position.lock().unwrap();
            let count = write_at(&self.file, buffer, *position)?;
            *position += count as u64;
            // In append mode Windows writes at the end of the file instead and
            // leaves its cursor there. Trust that cursor while nothing else
            // moves it. Positional operations do not support append mode.
            #[cfg(windows)]
            if count != 0 {
                // The write is done, so a failure here must not hide it.
                let actual = (&self.file).stream_position();
                if let (Ok(actual), false) = (actual, self.shared.load(Ordering::SeqCst)) {
                    *position = actual;
                }
            }
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            (&self.file).flush()
        }
    }

    impl Seek for &Tracked {
        fn seek(&mut self, target: SeekFrom) -> io::Result<u64> {
            let mut position = self.position.lock().unwrap();
            let next = match target {
                SeekFrom::Start(offset) => Some(offset),
                SeekFrom::Current(delta) => position.checked_add_signed(delta),
                SeekFrom::End(delta) => self.file.metadata()?.len().checked_add_signed(delta),
            };
            // The system rejects offsets beyond a signed range as well.
            let next = next
                .filter(|next| i64::try_from(*next).is_ok())
                .ok_or(io::ErrorKind::InvalidInput)?;
            *position = next;
            Ok(next)
        }
    }

    #[cfg(windows)]
    fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
    }
    #[cfg(windows)]
    fn write_at(file: &File, buffer: &[u8], offset: u64) -> io::Result<usize> {
        std::os::windows::fs::FileExt::seek_write(file, buffer, offset)
    }
    #[cfg(unix)]
    fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::read_at(file, buffer, offset)
    }
    #[cfg(unix)]
    fn write_at(file: &File, buffer: &[u8], offset: u64) -> io::Result<usize> {
        std::os::unix::fs::FileExt::write_at(file, buffer, offset)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs::OpenOptions;

        struct Scratch(std::path::PathBuf);
        impl Scratch {
            fn new(tag: &str) -> Self {
                let name = format!("ritsu-cursor-{tag}-{}", std::process::id());
                Self(std::env::temp_dir().join(name))
            }
        }
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }

        // Run the same steps on a plain file and on the tracked one.
        #[test]
        fn sequential_operations_match_a_plain_file() {
            fn steps(mut file: impl Read + Write + Seek) -> Vec<Result<u64, io::ErrorKind>> {
                let mut log = Vec::new();
                let mut buffer = [0; 4];
                let mut record = |result: io::Result<u64>| log.push(result.map_err(|e| e.kind()));
                record(file.write(b"0123456789").map(|n| n as u64));
                record(file.stream_position());
                record(file.read(&mut buffer).map(|n| n as u64));
                record(file.seek(SeekFrom::Current(-7)));
                record(file.read(&mut buffer).map(|n| n as u64));
                record(Ok(u64::from(buffer[0])));
                record(file.stream_position());
                record(file.seek(SeekFrom::End(-2)));
                record(file.write(b"abc").map(|n| n as u64));
                record(file.seek(SeekFrom::End(0)));
                record(file.seek(SeekFrom::Current(-100)));
                record(file.stream_position());
                record(file.seek(SeekFrom::Start(20)));
                record(file.read(&mut buffer).map(|n| n as u64));
                record(file.write(b"z").map(|n| n as u64));
                record(file.seek(SeekFrom::End(0)));
                log
            }
            let (plain, tracked) = (Scratch::new("plain"), Scratch::new("tracked"));
            let open = |path: &Scratch| {
                let mut options = OpenOptions::new();
                options.read(true).write(true).create(true).truncate(true);
                options.open(&path.0).unwrap()
            };
            let expected = steps(&open(&plain));
            assert_eq!(steps(&Tracked::new(open(&tracked))), expected);
            assert_eq!(
                std::fs::read(&tracked.0).unwrap(),
                std::fs::read(&plain.0).unwrap()
            );
        }

        #[test]
        fn moving_the_system_cursor_does_not_affect_sequential_operations() {
            let path = Scratch::new("moved");
            std::fs::write(&path.0, b"0123456789").unwrap();
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .open(&path.0)
                .unwrap();
            let mut duplicate = file.try_clone().unwrap();
            let tracked = Tracked::new(file);
            tracked.share();
            let mut buffer = [0; 2];
            for expected in [b"01", b"23"] {
                assert_eq!((&tracked).read(&mut buffer).unwrap(), 2);
                assert_eq!(&buffer, expected);
                duplicate.seek(SeekFrom::Start(8)).unwrap();
            }
            // Returning unread bytes ignores the system cursor as well.
            assert_eq!((&tracked).seek(SeekFrom::Current(-2)).unwrap(), 2);
            assert_eq!((&tracked).read(&mut buffer).unwrap(), 2);
            assert_eq!(&buffer, b"23");
            assert_eq!((&tracked).write(b"ab").unwrap(), 2);
            duplicate.seek(SeekFrom::Start(0)).unwrap();
            assert_eq!((&tracked).stream_position().unwrap(), 6);
            assert_eq!(std::fs::read(&path.0).unwrap(), b"0123ab6789");
        }

        #[cfg(windows)]
        #[test]
        fn an_append_moves_the_cursor_to_the_end() {
            let path = Scratch::new("append");
            std::fs::write(&path.0, b"0123").unwrap();
            let file = OpenOptions::new()
                .read(true)
                .append(true)
                .open(&path.0)
                .unwrap();
            let tracked = Tracked::new(file);
            assert_eq!((&tracked).write(b"45").unwrap(), 2);
            assert_eq!((&tracked).stream_position().unwrap(), 6);
            assert_eq!(std::fs::read(&path.0).unwrap(), b"012345");
        }
    }
}
