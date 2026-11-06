//! [`SourceIndexer`]: the background thread that builds the index and re-parses
//! changed files.

use super::*;

pub(super) struct Shared {
    roots: Mutex<Vec<PathBuf>>,
    index: Mutex<Option<Arc<SourceIndex>>>,
    refresh: AtomicBool,
    building: AtomicBool,
    generation: AtomicU64,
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
        let shared = Arc::new(Shared {
            roots: Mutex::new(roots),
            index: Mutex::new(None),
            refresh: AtomicBool::new(true),
            building: AtomicBool::new(true),
            generation: AtomicU64::new(0),
        });
        let weak = Arc::downgrade(&shared);
        let _ = std::thread::Builder::new().name("source-indexer".into()).spawn(move || indexer_thread(weak));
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
        self.shared.refresh.store(true, Ordering::Relaxed);
    }

    pub fn is_building(&self) -> bool {
        self.shared.building.load(Ordering::Relaxed)
    }

    pub fn roots(&self) -> Vec<PathBuf> {
        self.shared.roots.lock().map(|r| r.clone()).unwrap_or_default()
    }

    /// Replace the indexed roots (triggers a full rebuild).
    pub fn set_roots(&self, roots: Vec<PathBuf>) {
        if let Ok(mut r) = self.shared.roots.lock() {
            *r = roots;
        }
        self.request_refresh();
    }
}

pub(super) fn indexer_thread(weak: std::sync::Weak<Shared>) {
    let mut last_walk: Option<Instant> = None;
    loop {
        let Some(shared) = weak.upgrade() else { return };
        let force = shared.refresh.swap(false, Ordering::Relaxed);
        if force || last_walk.is_none_or(|t| t.elapsed() >= POLL_INTERVAL) {
            last_walk = Some(Instant::now());
            let roots = shared.roots.lock().map(|r| r.clone()).unwrap_or_default();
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
        drop(shared);
        std::thread::sleep(Duration::from_millis(200));
    }
}
