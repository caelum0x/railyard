//! Safe, read-only tracked-worktree status over a verified Git index.

use std::path::{Component, Path, PathBuf};

use crate::index::{validate_index_path, Index, IndexEntry};
use crate::object::{hash_content, ObjectType, MAX_OBJECT_SIZE};
use crate::{ForgeError, ObjectId, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorktreeState {
    Unmodified,
    Modified,
    Deleted,
    TypeChanged,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusEntry {
    pub path: Vec<u8>,
    pub index_oid: ObjectId,
    pub state: WorktreeState,
}

/// Decide the worktree state of one tracked index entry. Pure stat/read of
/// the single file at `worktree`; no shared mutable state, so this is safe
/// to call concurrently for independent entries (see [`tracked_status`]).
fn status_for_entry(worktree: &Path, entry: &IndexEntry) -> Result<StatusEntry> {
    validate_index_path(&entry.path)?;
    let relative = bytes_to_relative_path(&entry.path)?;
    let path = worktree.join(relative);
    reject_symlink_ancestors(worktree, &path)?;
    let state = match std::fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => WorktreeState::Deleted,
        Err(error) => return Err(error.into()),
        Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_file() => {
            WorktreeState::TypeChanged
        }
        Ok(metadata) if metadata.len() > MAX_OBJECT_SIZE => {
            return Err(ForgeError::ResourceLimit(format!(
                "tracked file {} exceeds {MAX_OBJECT_SIZE} byte cap",
                path.display()
            )))
        }
        Ok(_) => {
            let data = std::fs::read(&path)?;
            if hash_content(ObjectType::Blob, &data).0 == entry.oid {
                WorktreeState::Unmodified
            } else {
                WorktreeState::Modified
            }
        }
    };
    Ok(StatusEntry {
        path: entry.path.clone(),
        index_oid: entry.oid,
        state,
    })
}

/// Number of worker threads to fan `tracked_status` out across. Bounded so a
/// pathological `available_parallelism` result (or a huge index) can't spawn
/// an unbounded number of threads; one thread per entry below the threshold
/// would be pure overhead, not a speedup.
const MAX_STATUS_WORKERS: usize = 32;
const MIN_ENTRIES_PER_WORKER: usize = 64;

/// Compute the worktree status of every stage-0 entry in `index`.
///
/// Each entry's status is an independent read-only filesystem check (stat,
/// and on a size match a content read + hash) with no shared mutable state,
/// so entries are fanned out across a bounded thread pool and the results
/// are re-assembled in the original index order — this is purely a
/// performance change: output and error-reporting order are byte-for-byte
/// identical to the prior sequential loop (same first-error-in-index-order
/// semantics), only wall-clock time on multi-core machines differs.
pub fn tracked_status(worktree: &Path, index: &Index) -> Result<Vec<StatusEntry>> {
    let entries: Vec<&IndexEntry> = index
        .entries
        .iter()
        .filter(|entry| entry.stage() == 0)
        .collect();

    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(MAX_STATUS_WORKERS)
        .min((entries.len() / MIN_ENTRIES_PER_WORKER).max(1));

    if workers <= 1 || entries.len() <= MIN_ENTRIES_PER_WORKER {
        return entries
            .into_iter()
            .map(|entry| status_for_entry(worktree, entry))
            .collect();
    }

    let chunk_size = entries.len().div_ceil(workers);
    let chunks: Vec<&[&IndexEntry]> = entries.chunks(chunk_size).collect();

    let chunk_results: Vec<Result<Vec<StatusEntry>>> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .into_iter()
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|entry| status_for_entry(worktree, entry))
                        .collect::<Result<Vec<StatusEntry>>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("status worker thread panicked"))
            .collect()
    });

    // Preserve the sequential loop's exact semantics: the first error in
    // original index order wins, because chunks are contiguous slices in
    // that order and we scan them in order below.
    let mut status = Vec::with_capacity(entries.len());
    for chunk_result in chunk_results {
        status.extend(chunk_result?);
    }
    Ok(status)
}

fn bytes_to_relative_path(path: &[u8]) -> Result<PathBuf> {
    let text = std::str::from_utf8(path)
        .map_err(|_| ForgeError::UnsafePath("non-UTF-8 index path unsupported".into()))?;
    let candidate = Path::new(text);
    if candidate
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(ForgeError::UnsafePath(text.into()));
    }
    Ok(candidate.to_path_buf())
}

fn reject_symlink_ancestors(root: &Path, target: &Path) -> Result<()> {
    let relative = target
        .strip_prefix(root)
        .map_err(|_| ForgeError::UnsafePath(target.display().to_string()))?;
    let mut current = root.to_path_buf();
    let component_count = relative.components().count();
    for (index, component) in relative.components().enumerate() {
        if index + 1 == component_count {
            break;
        }
        current.push(component);
        if std::fs::symlink_metadata(&current)
            .map(|metadata| metadata.file_type().is_symlink())
            .unwrap_or(false)
        {
            return Err(ForgeError::UnsafePath(current.display().to_string()));
        }
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::IndexEntry;
    use std::os::unix::fs::symlink;

    #[test]
    fn tracked_status_never_follows_a_symlinked_parent() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"outside").unwrap();
        symlink(outside.path(), root.path().join("linked")).unwrap();
        let index = Index {
            version: 2,
            entries: vec![IndexEntry {
                mode: 0o100644,
                file_size: 7,
                oid: hash_content(ObjectType::Blob, b"outside").0,
                flags: 0,
                path: b"linked/secret".to_vec(),
            }],
        };
        assert!(matches!(
            tracked_status(root.path(), &index),
            Err(ForgeError::UnsafePath(_))
        ));
    }
}
