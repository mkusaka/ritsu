//! Pastes as files, with an index in memory.
//!
//! An upload is written to a temporary file, synced and renamed over the
//! final name. A reader that already opened the old file keeps it. Index and
//! directory change together under the write lock.
use ritsu::{
    fs::{File, FileSystem},
    io::AsyncWrite,
    runtime::Spawner,
    sync::{OwnedPermit, OwnedRwLockWriteGuard, RwLock, Semaphore},
};
use std::{
    collections::{BTreeMap, HashSet},
    fs::OpenOptions,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime},
};

/// Uploads in progress at once. Together with the largest paste this bounds
/// the temporary space, which the size limit of the store does not include.
pub const MAX_UPLOADS: usize = 64;

/// A stored paste.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub size: u64,
    /// Different for every stored version. Used as the ETag.
    pub version: u64,
    pub modified: SystemTime,
}

#[derive(Default)]
struct Index {
    entries: BTreeMap<String, Entry>,
    bytes: u64,
}
impl Index {
    fn insert(&mut self, name: String, entry: Entry) -> Option<Entry> {
        let old = self.entries.insert(name, entry);
        self.bytes = self.bytes + entry.size - old.map_or(0, |old| old.size);
        old
    }
    fn remove(&mut self, name: &str) {
        if let Some(old) = self.entries.remove(name) {
            self.bytes -= old.size;
        }
    }
}

/// Why a paste was not stored.
#[derive(Debug)]
pub enum Refused {
    TooLarge,
    Full,
    Io(io::Error),
}
impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Limits of a [Store].
#[derive(Debug, Clone, Copy)]
pub struct Quota {
    pub paste: u64,
    pub bytes: u64,
    pub count: usize,
}

pub struct Store {
    fs: &'static FileSystem,
    pastes: PathBuf,
    temporary: PathBuf,
    quota: Quota,
    index: Arc<RwLock<Index>>,
    uploads: Semaphore,
    /// Temporary files that belong to a live upload.
    active: Mutex<HashSet<PathBuf>>,
    next: AtomicU64,
    /// Locked while this process uses the directory.
    _lock: std::fs::File,
}

/// Whether this can name a paste. Without dots and separators a name cannot
/// leave the directory, whatever the platform.
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl Store {
    /// Open the directory, delete unfinished uploads and index the rest.
    pub async fn open(root: &Path, quota: Quota) -> io::Result<Self> {
        let fs = FileSystem::shared();
        let (pastes, temporary) = (root.join("pastes"), root.join("tmp"));
        fs.create_dir_all(&pastes).await?;
        fs.create_dir_all(&temporary).await?;
        // The runtime has no file locks. This does not wait.
        let lock = std::fs::File::create(root.join("lock"))?;
        lock.try_lock()
            .map_err(|error| io::Error::other(format!("{} is in use: {error}", root.display())))?;
        for path in fs.read_dir(&temporary).await? {
            fs.remove_file(path).await?;
        }
        // Versions of different runs must differ.
        let start = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        let mut index = Index::default();
        let mut next = start;
        for path in fs.read_dir(&pastes).await? {
            let meta = fs.metadata(&path).await?;
            let name = path.file_name().and_then(|name| name.to_str());
            let Some(name) = name.filter(|name| valid_name(name) && meta.is_file()) else {
                continue;
            };
            let entry = Entry {
                size: meta.len(),
                version: next,
                modified: meta.modified()?,
            };
            next += 1;
            index.insert(name.to_owned(), entry);
        }
        Ok(Self {
            fs,
            pastes,
            temporary,
            quota,
            index: Arc::new(RwLock::new(index)),
            uploads: Semaphore::new(MAX_UPLOADS),
            active: Mutex::default(),
            next: AtomicU64::new(next),
            _lock: lock,
        })
    }

    /// The path of a paste. The name must be valid.
    pub fn path(&self, name: &str) -> PathBuf {
        debug_assert!(valid_name(name));
        self.pastes.join(name)
    }

    /// Number of pastes and the sum of their sizes.
    pub async fn totals(&self) -> (usize, u64) {
        let index = self.index.read().await;
        (index.entries.len(), index.bytes)
    }

    /// Snapshot only the sizes so the summary can sort outside the index lock.
    pub(crate) async fn sizes(&self) -> Vec<u64> {
        let index = self.index.read().await;
        index.entries.values().map(|entry| entry.size).collect()
    }

    /// Names and entries in order.
    pub async fn list(&self) -> Vec<(String, Entry)> {
        let index = self.index.read().await;
        let copy = |(name, entry): (&String, &Entry)| (name.clone(), *entry);
        index.entries.iter().map(copy).collect()
    }

    /// Open a paste. The lock makes the entry describe the opened file.
    pub async fn get(&self, name: &str) -> io::Result<Option<(File<'static>, Entry)>> {
        let index = self.index.read().await;
        let Some(entry) = index.entries.get(name).copied() else {
            return Ok(None);
        };
        Ok(Some((self.fs.open(self.path(name)).await?, entry)))
    }

    /// A name that is probably free, for pastes posted without one.
    pub fn fresh_name(&self) -> String {
        format!("p{:x}", self.next.fetch_add(1, Ordering::Relaxed))
    }

    /// Wait for a place and start an upload.
    pub async fn upload(self: &Arc<Self>) -> io::Result<Upload> {
        let permit = self.uploads.acquire().await;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let path = self.temporary.join(id.to_string());
        self.active.lock().unwrap().insert(path.clone());
        let mark = Mark {
            store: self.clone(),
            path,
            _permit: permit,
        };
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        let file = self.fs.open_with(&mark.path, options).await?;
        Ok(Upload {
            file,
            mark,
            size: 0,
        })
    }

    /// Delete a paste. False if there is none.
    pub async fn delete(self: &Arc<Self>, name: &str) -> io::Result<bool> {
        self.delete_if(name, |_| true).await
    }

    async fn delete_if(
        self: &Arc<Self>,
        name: &str,
        condition: impl Fn(&Entry) -> bool + Send + 'static,
    ) -> io::Result<bool> {
        let (store, name) = (self.clone(), name.to_owned());
        let index = self.index.clone().write_owned().await;
        uninterrupted(async move {
            {
                let mut index = index;
                if !index.entries.get(&name).is_some_and(condition) {
                    return Ok(false);
                }
                store.fs.remove_file(store.path(&name)).await?;
                index.remove(&name);
            }
            store.sync_directory().await?;
            Ok(true)
        })
        .await?
    }

    /// Make renames and removals durable.
    async fn sync_directory(&self) -> io::Result<()> {
        self.fs.open(&self.pastes).await?.sync_all().await
    }

    /// Delete what cancelled uploads left behind. Return the number of files.
    pub async fn remove_abandoned(&self) -> io::Result<usize> {
        let mut removed = 0;
        for path in self.fs.read_dir(&self.temporary).await? {
            // Uploads register before they create the file, and names are not
            // used twice.
            let abandoned = !self.active.lock().unwrap().contains(&path);
            // The upload may have renamed the file since it was listed.
            if abandoned && self.fs.remove_file(path).await.is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Delete pastes older than this. Return their number.
    pub async fn expire(self: &Arc<Self>, ttl: Duration) -> io::Result<usize> {
        let old = move |entry: &Entry| entry.modified.elapsed().is_ok_and(|age| age > ttl);
        let mut removed = 0;
        for (name, entry) in self.list().await {
            // A replacement since the listing is young again.
            if old(&entry) && self.delete_if(&name, old).await? {
                removed += 1;
            }
        }
        Ok(removed)
    }
}

/// Run a section to its end even if the caller is dropped. A cancelled file
/// operation can still take effect, so releasing the lock before that would
/// let an old rename overtake a new one. Callers take the lock first and move
/// the guard into the section, so those still waiting for it can leave and do
/// not occupy a task.
async fn uninterrupted<T: Send + 'static>(
    section: impl std::future::Future<Output = T> + Send + 'static,
) -> io::Result<T> {
    let spawner = Spawner::current().map_err(io::Error::other)?;
    Ok(spawner.shield(section).await?)
}

/// Marks a temporary file as used until dropped.
struct Mark {
    store: Arc<Store>,
    path: PathBuf,
    _permit: OwnedPermit,
}
impl Drop for Mark {
    fn drop(&mut self) {
        // Destructors cannot await, so the janitor deletes the file if the
        // upload was abandoned.
        self.store.active.lock().unwrap().remove(&self.path);
    }
}

/// A paste being received. Dropping it abandons the file to the janitor.
pub struct Upload {
    file: File<'static>,
    mark: Mark,
    size: u64,
}

impl Upload {
    /// Append a piece.
    pub async fn write(&mut self, mut data: &[u8]) -> Result<(), Refused> {
        self.size += data.len() as u64;
        if self.size > self.mark.store.quota.paste {
            return Err(Refused::TooLarge);
        }
        while !data.is_empty() {
            let n = AsyncWrite::write(&mut self.file, data).await?;
            data = &data[n..];
        }
        Ok(())
    }

    /// Delete the file now instead of leaving it to the janitor.
    pub async fn abandon(self) {
        let _ = self.mark.store.fs.remove_file(&self.mark.path).await;
    }

    /// Publish the paste durably. True if it replaced another one.
    pub async fn commit(self, name: String) -> Result<(Entry, bool), Refused> {
        // The slow part, outside the lock.
        self.file.sync_all().await?;
        let index = self.mark.store.index.clone().write_owned().await;
        uninterrupted(self.publish(name, index)).await?
    }

    async fn publish(
        self,
        name: String,
        mut index: OwnedRwLockWriteGuard<Index>,
    ) -> Result<(Entry, bool), Refused> {
        let store = &self.mark.store;
        let old = index.entries.get(&name).copied();
        let bytes = index.bytes - old.map_or(0, |old| old.size) + self.size;
        let count = index.entries.len() + usize::from(old.is_none());
        if bytes > store.quota.bytes || count > store.quota.count {
            drop(index);
            self.abandon().await;
            return Err(Refused::Full);
        }
        store.fs.rename(&self.mark.path, store.path(&name)).await?;
        let entry = Entry {
            size: self.size,
            version: store.next.fetch_add(1, Ordering::Relaxed),
            modified: SystemTime::now(),
        };
        index.insert(name, entry);
        drop(index);
        store.sync_directory().await?;
        Ok((entry, old.is_some()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ritsu::Runtime;

    fn quota() -> Quota {
        Quota {
            paste: 8,
            bytes: 12,
            count: 2,
        }
    }

    async fn put(store: &Arc<Store>, name: &str, data: &[u8]) -> Result<bool, Refused> {
        let mut upload = store.upload().await?;
        upload.write(data).await?;
        Ok(upload.commit(name.into()).await?.1)
    }

    #[test]
    fn names_stay_in_the_directory() {
        for bad in ["", ".", "..", "a/b", "a\\b", "a.b", "a%2f", "\0", "é"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        assert!(valid_name("A-z_9") && !valid_name(&"a".repeat(65)));
    }

    #[test]
    fn quotas_restarts_and_leftovers() {
        let root = std::env::temp_dir().join(format!("ritsu-demo-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let runtime = Runtime::new(2, 64).unwrap();
        runtime.block_on(async {
            let store = Arc::new(Store::open(&root, quota()).await.unwrap());
            assert!(Store::open(&root, quota()).await.is_err(), "locked");
            assert!(!put(&store, "a", b"12345678").await.unwrap());
            assert!(put(&store, "a", b"1234").await.unwrap());
            assert!(!put(&store, "b", b"12345678").await.unwrap());
            let refused = put(&store, "a", b"12345").await;
            assert!(matches!(refused, Err(Refused::Full)), "bytes");
            let refused = put(&store, "c", b"").await;
            assert!(matches!(refused, Err(Refused::Full)), "count");
            let refused = put(&store, "a", b"123456789").await;
            assert!(matches!(refused, Err(Refused::TooLarge)));
            assert_eq!(store.totals().await, (2, 12));

            // One file of a live upload and one of the refused large paste.
            let live = store.upload().await.unwrap();
            assert_eq!(store.remove_abandoned().await.unwrap(), 1);
            drop(live);
            assert_eq!(store.remove_abandoned().await.unwrap(), 1);

            assert_eq!(store.expire(Duration::from_secs(60)).await.unwrap(), 0);
            assert!(store.delete("b").await.unwrap());
            assert!(!store.delete("b").await.unwrap());
            drop(store);

            let store = Arc::new(Store::open(&root, quota()).await.unwrap());
            assert_eq!(store.totals().await, (1, 4));
            let (mut file, entry) = store.get("a").await.unwrap().unwrap();
            assert_eq!(entry.size, 4);
            assert_eq!(store.expire(Duration::ZERO).await.unwrap(), 1);
            assert!(store.get("a").await.unwrap().is_none());
            // The open file outlives its name.
            let mut data = [0; 8];
            let n = ritsu::io::AsyncRead::read(&mut file, &mut data).await;
            assert_eq!(&data[..n.unwrap()], b"1234");
        });
        runtime.shutdown();
        std::fs::remove_dir_all(root).unwrap();
    }
}
