use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::OnceLock;

use schemars::JsonSchema;
use serde::Serialize;

use crate::error::Error;
use crate::model::Index;

#[derive(Clone, Debug, Default)]
pub struct ScanOptions {
    /// Worker threads; `None` = logical cores (at most 4 on macOS).
    pub threads: Option<usize>,
}

/// Live counters a scanner updates and a frontend reads. Also carries the cancel flag.
#[derive(Default)]
pub struct ScanProgress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub allocated_bytes: AtomicU64,
    pub errors: AtomicU64,
    cancel: AtomicBool,
    /// The root's children, filled in while the scan runs. Set once the root is listed.
    tops: OnceLock<Vec<LiveTop>>,
}

/// One child of the scan root, as a scanner first lists it.
#[derive(Clone, Debug)]
pub struct TopInit {
    pub name: String,
    pub is_dir: bool,
    /// The entry's own allocated bytes.
    pub bytes: u64,
    /// The scanner will enter it, so its size grows until its folders are all listed.
    pub open: bool,
}

struct LiveTop {
    name: String,
    is_dir: bool,
    bytes: AtomicU64,
    /// Folders under it that are not listed yet. Zero means its size is final.
    pending: AtomicU64,
}

/// A child of the scan root at one moment of a running scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopSnapshot {
    pub name: String,
    pub is_dir: bool,
    /// Allocated bytes read so far. Hard links are counted each time until the scan finishes.
    pub bytes: u64,
    /// Every folder under it has been listed, so `bytes` will not grow.
    pub done: bool,
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct ProgressSnapshot {
    pub files: u64,
    pub dirs: u64,
    pub allocated_bytes: u64,
    pub errors: u64,
}

impl ScanProgress {
    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            files: self.files.load(Ordering::Relaxed),
            dirs: self.dirs.load(Ordering::Relaxed),
            allocated_bytes: self.allocated_bytes.load(Ordering::Relaxed),
            errors: self.errors.load(Ordering::Relaxed),
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Records the root's children so a frontend can show them filling in. Optional for a
    /// scanner; only the first call counts.
    pub fn set_tops(&self, tops: Vec<TopInit>) {
        let live = tops
            .into_iter()
            .map(|t| LiveTop {
                name: t.name,
                is_dir: t.is_dir,
                bytes: AtomicU64::new(t.bytes),
                pending: AtomicU64::new(u64::from(t.open)),
            })
            .collect();
        let _ = self.tops.set(live);
    }

    /// A folder under top `i` was listed: its entries hold `bytes`, and `subdirs` of them
    /// will be entered next.
    pub fn top_listed(&self, i: usize, bytes: u64, subdirs: u64) {
        let Some(t) = self.tops.get().and_then(|t| t.get(i)) else {
            return;
        };
        t.bytes.fetch_add(bytes, Ordering::Relaxed);
        // Count the new folders before this one leaves, so `pending` never reads zero early.
        t.pending.fetch_add(subdirs, Ordering::AcqRel);
        t.pending.fetch_sub(1, Ordering::AcqRel);
    }

    /// The root's children as they stand, in listing order. Empty until the root is listed.
    pub fn tops(&self) -> Vec<TopSnapshot> {
        self.tops.get().map_or_else(Vec::new, |tops| {
            tops.iter()
                .map(|t| {
                    let done = t.pending.load(Ordering::Acquire) == 0;
                    TopSnapshot {
                        name: t.name.clone(),
                        is_dir: t.is_dir,
                        bytes: t.bytes.load(Ordering::Relaxed),
                        done,
                    }
                })
                .collect()
        })
    }
}

/// A scan backend. `WalkScanner` is the only one in phase 1; a future MFT scanner implements
/// the same trait and feeds `IndexBuilder`, with no change to core or the frontends.
pub trait Scanner: Send + Sync {
    fn name(&self) -> &'static str;

    /// `root` is an absolute, normalized directory path.
    fn scan(
        &self,
        root: &Path,
        opts: &ScanOptions,
        progress: &ScanProgress,
    ) -> Result<Index, Error>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tops_grow_and_finish() {
        let p = ScanProgress::default();
        assert!(p.tops().is_empty());
        p.set_tops(vec![
            TopInit {
                name: "a".into(),
                is_dir: true,
                bytes: 4,
                open: true,
            },
            TopInit {
                name: "f".into(),
                is_dir: false,
                bytes: 10,
                open: false,
            },
        ]);
        let t = p.tops();
        assert_eq!((t[0].bytes, t[0].done), (4, false));
        assert_eq!((t[1].bytes, t[1].done), (10, true));
        // `a` is listed and has one subfolder, which is then listed with no subfolders.
        p.top_listed(0, 100, 1);
        assert!(!p.tops()[0].done);
        p.top_listed(0, 50, 0);
        let t = p.tops();
        assert_eq!((t[0].bytes, t[0].done), (154, true));
        // A second set is ignored, and an unknown index does nothing.
        p.set_tops(Vec::new());
        p.top_listed(9, 1, 0);
        assert_eq!(p.tops().len(), 2);
    }
}
