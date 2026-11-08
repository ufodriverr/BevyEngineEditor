//! [`SourceIndexer`]: the background thread that builds the index and re-parses
//! changed files. It sleeps until something wakes it ([`Wake`]): the OS
//! reporting a change under a root (its own `notify` watch), a refresh asked
//! for (start, new roots, the Code tab's Refresh), or the last
//! `SourceIndexer` going away. No timer re-walks the folders.

use std::path::Component;
use std::sync::mpsc;

use notify_debouncer_full::notify::{self, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, Debouncer, NoCache, new_debouncer_opt};

use super::*;

/// What wakes the indexer thread.
enum Wake {
    /// Re-walk and re-parse everything.
    Refresh,
    /// The OS reported changes under a root: re-walk, re-parse the files
    /// whose modification time changed.
    FilesChanged,
    /// The last [`SourceIndexer`] is gone.
    Stop,
}

pub(super) struct Shared {
    roots: Mutex<Vec<PathBuf>>,
    index: Mutex<Option<Arc<SourceIndex>>>,
    building: AtomicBool,
    generation: AtomicU64,
    wake: Mutex<mpsc::Sender<Wake>>,
}

impl Shared {
    fn wake(&self, w: Wake) {
        if let Ok(tx) = self.wake.lock() {
            let _ = tx.send(w);
        }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        self.wake(Wake::Stop);
    }
}

/// Owns the background indexing thread. Cheap to clone; the thread stops when
/// the last clone is dropped.
#[derive(Resource, Clone)]
pub struct SourceIndexer {
    shared: Arc<Shared>,
}

impl SourceIndexer {
    /// Start indexing `roots` on a background thread.
    pub fn start(roots: Vec<PathBuf>) -> Self {
        let (tx, rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            roots: Mutex::new(roots),
            index: Mutex::new(None),
            building: AtomicBool::new(true),
            generation: AtomicU64::new(0),
            wake: Mutex::new(tx.clone()),
        });
        shared.wake(Wake::Refresh);
        let weak = Arc::downgrade(&shared);
        let _ = std::thread::Builder::new().name("source-indexer".into()).spawn(move || indexer_thread(weak, tx, rx));
        Self { shared }
    }

    /// The latest index (None until the first build finished).
    pub fn index(&self) -> Option<Arc<SourceIndex>> {
        self.shared.index.lock().ok()?.clone()
    }

    /// Wait up to `timeout` for the first index.
    pub fn wait_for_index(&self, timeout: Duration) -> Option<Arc<SourceIndex>> {
        let start = Instant::now();
        loop {
            if let Some(i) = self.index() {
                return Some(i);
            }
            if start.elapsed() >= timeout {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Re-walk and re-parse everything now.
    pub fn request_refresh(&self) {
        self.shared.wake(Wake::Refresh);
    }

    pub fn is_building(&self) -> bool {
        self.shared.building.load(Ordering::Relaxed)
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.shared.roots.lock().map(|r| r.clone()).unwrap_or_default()
    }

    /// Replace the indexed roots (triggers a full rebuild and a new watch).
    pub fn set_roots(&self, roots: Vec<PathBuf>) {
        if let Ok(mut r) = self.shared.roots.lock() {
            *r = roots;
        }
        self.request_refresh();
    }
}

fn indexer_thread(weak: std::sync::Weak<Shared>, tx: mpsc::Sender<Wake>, rx: mpsc::Receiver<Wake>) {
    // The watch on the current roots (dropped and made again when they change).
    let mut watched: Option<(Vec<PathBuf>, Option<Debouncer<RecommendedWatcher, NoCache>>)> = None;
    while let Ok(first) = rx.recv() {
        // Everything that arrived meanwhile is one rebuild.
        let mut force = false;
        for w in std::iter::once(first).chain(rx.try_iter()) {
            match w {
                Wake::Stop => return,
                Wake::Refresh => force = true,
                Wake::FilesChanged => {}
            }
        }
        let Some(shared) = weak.upgrade() else { return };
        let roots = shared.roots.lock().map(|r| r.clone()).unwrap_or_default();
        if watched.as_ref().is_none_or(|(r, _)| *r != roots) {
            watched = Some((roots.clone(), watch(&roots, tx.clone())));
        }
        let walked = walk(&roots);
        let prev = shared.index.lock().ok().and_then(|i| i.clone());
        let changed = force || prev.as_ref().is_none_or(|p| p.roots != roots || !p.same_files(&walked));
        if changed {
            shared.building.store(true, Ordering::Relaxed);
            let generation = shared.generation.fetch_add(1, Ordering::Relaxed) + 1;
            let reuse = if force { None } else { prev.as_deref().filter(|p| p.roots == roots) };
            let index = SourceIndex::build_from(&roots, walked, reuse, generation);
            bevy::log::debug!(
                "source index: {} files, {} lines, {} symbols in {:.0} ms ({} parsed)",
                index.stats.files,
                index.stats.lines,
                index.stats.symbols,
                index.stats.build_ms,
                index.stats.reparsed_files
            );
            if let Ok(mut slot) = shared.index.lock() {
                *slot = Some(Arc::new(index));
            }
        }
        shared.building.store(false, Ordering::Relaxed);
    }
}

/// Ask the OS to report changes under `roots` (a root inside another is
/// covered by it). No file-id cache: it would walk every tree up front,
/// build output included. None (with a warning) when the OS refuses: then
/// the index changes on Refresh only.
fn watch(roots: &[PathBuf], tx: mpsc::Sender<Wake>) -> Option<Debouncer<RecommendedWatcher, NoCache>> {
    let filter_roots = roots.to_vec();
    let handler = move |result: DebounceEventResult| {
        let Ok(events) = result else { return };
        if events.iter().flat_map(|e| &e.paths).any(|p| relevant(p, &filter_roots)) {
            let _ = tx.send(Wake::FilesChanged);
        }
    };
    let fallback = "the source index changes on the Code tab's Refresh only";
    let mut debouncer = match new_debouncer_opt::<_, RecommendedWatcher, NoCache>(
        Duration::from_millis(300),
        None,
        handler,
        NoCache::new(),
        notify::Config::default(),
    ) {
        Ok(d) => d,
        Err(e) => {
            bevy::log::warn!("Could not watch the source folders ({e}): {fallback}");
            return None;
        }
    };
    let outermost = roots.iter().filter(|r| r.is_dir() && !roots.iter().any(|o| o != *r && r.starts_with(o)));
    for root in outermost {
        if let Err(e) = debouncer.watch(root, RecursiveMode::Recursive) {
            bevy::log::warn!("Could not watch {} ({e}): {fallback}", root.display());
        }
    }
    Some(debouncer)
}

/// A change the index cares about: a file type it lists, or a path without
/// an extension (a folder made, removed or renamed; `.gitignore`), not
/// inside a folder the walk skips (build output, `.git`, `_data`…).
fn relevant(path: &Path, roots: &[PathBuf]) -> bool {
    let rel = roots.iter().find_map(|r| path.strip_prefix(r).ok()).unwrap_or(path);
    let skipped = rel
        .parent()
        .is_some_and(|p| p.components().any(|c| matches!(c, Component::Normal(n) if n.to_str().is_some_and(index::skip_dir))));
    !skipped && (path.extension().is_none() || Lang::from_path(path).is_indexed())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_that_matter() {
        let roots = vec![PathBuf::from("C:/p")];
        assert!(relevant(Path::new("C:/p/src/lib.rs"), &roots));
        assert!(relevant(Path::new("C:/p/assets/scripts/a.rhai"), &roots));
        assert!(relevant(Path::new("C:/p/src/newdir"), &roots), "a folder");
        assert!(relevant(Path::new("C:/p/.gitignore"), &roots));
        assert!(!relevant(Path::new("C:/p/target/debug/build.rs"), &roots), "build output");
        assert!(!relevant(Path::new("C:/p/.git/index.rs"), &roots));
        assert!(!relevant(Path::new("C:/p/assets/tex.png"), &roots), "not indexed");
    }

    /// The OS's report reaches the index: a new file shows up without a
    /// refresh being asked for.
    #[test]
    fn a_new_file_is_indexed_without_asking() {
        let dir = std::env::temp_dir().join(format!("indexer_watch_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn a() {}\n").unwrap();
        let indexer = SourceIndexer::start(vec![dir.clone()]);
        let first = indexer.wait_for_index(Duration::from_secs(10)).expect("first index");
        assert_eq!(first.stats.files, 1);
        std::fs::write(dir.join("src/more.rs"), "fn b() {}\n").unwrap();
        let start = Instant::now();
        let mut files = 1;
        while start.elapsed() < Duration::from_secs(15) && files < 2 {
            std::thread::sleep(Duration::from_millis(50));
            files = indexer.index().map_or(0, |i| i.stats.files);
        }
        drop(indexer);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(files, 2, "the watcher woke the indexer");
    }
}
