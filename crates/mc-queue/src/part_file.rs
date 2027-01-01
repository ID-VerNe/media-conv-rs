//! One name allocator for the queue, previews and standalone GUI exporters.
use mc_core::CollisionPolicy;
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tempfile::TempPath;

type CursorKey = (PathBuf, OsString, OsString);

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn normalize_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    let path = PathBuf::from(path.to_string_lossy().replace('/', "\\").to_lowercase());
    path
}

fn normalize_component(s: &OsStr) -> OsString {
    #[cfg(windows)]
    {
        OsString::from(s.to_string_lossy().to_lowercase())
    }
    #[cfg(not(windows))]
    {
        s.to_os_string()
    }
}

fn key_in_dir(canonical_dir: &Path, file_name: &OsStr) -> PathBuf {
    normalize_path(canonical_dir.join(file_name))
}

fn key(path: &Path) -> PathBuf {
    let dir = parent(path);
    let canonical_dir = dir.canonicalize().unwrap_or_else(|_| dir.into());
    key_in_dir(&canonical_dir, path.file_name().unwrap_or_default())
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    key(a) == key(b) || same_file::is_same_file(a, b).unwrap_or(false)
}

/// Pre-indexed set of protected input/result paths for O(1) `Overwrite` checks
/// with hard-link alias protection.
#[derive(Default)]
pub struct ProtectedPaths {
    keys: HashSet<PathBuf>,
    handles: HashSet<same_file::Handle>,
}

impl ProtectedPaths {
    pub fn from_paths(paths: &[PathBuf]) -> Self {
        let mut dir_cache: HashMap<PathBuf, PathBuf> = HashMap::new();
        let mut keys = HashSet::with_capacity(paths.len());
        let mut handles = HashSet::with_capacity(paths.len());
        for p in paths {
            let dir = parent(p);
            let canonical_dir = if let Some(cached) = dir_cache.get(dir) {
                cached.clone()
            } else {
                let c = dir.canonicalize().unwrap_or_else(|_| dir.into());
                dir_cache.insert(dir.to_path_buf(), c.clone());
                c
            };
            keys.insert(key_in_dir(
                &canonical_dir,
                p.file_name().unwrap_or_default(),
            ));
            if let Ok(handle) = same_file::Handle::from_path(p) {
                handles.insert(handle);
            }
        }
        Self { keys, handles }
    }

    pub fn contains(&self, path: &Path) -> bool {
        if self.keys.is_empty() && self.handles.is_empty() {
            return false;
        }
        if self.keys.contains(&key(path)) {
            return true;
        }
        if !self.handles.is_empty() {
            if let Ok(handle) = same_file::Handle::from_path(path) {
                if self.handles.contains(&handle) {
                    return true;
                }
            }
        }
        false
    }
}

#[derive(Default, Clone)]
pub struct OutputPlan {
    reserved: HashSet<PathBuf>,
    canonical_dirs: HashMap<PathBuf, PathBuf>,
    next_suffix: HashMap<CursorKey, usize>,
}

struct Allocated {
    path: PathBuf,
    reserved_key: PathBuf,
    cursor_key: CursorKey,
    suffix_index: usize,
}

impl OutputPlan {
    fn resolve_canonical_dir(&mut self, dir: &Path) -> PathBuf {
        if let Some(cached) = self.canonical_dirs.get(dir) {
            return cached.clone();
        }
        match dir.canonicalize() {
            Ok(canonical) => {
                self.canonical_dirs
                    .insert(dir.to_path_buf(), canonical.clone());
                canonical
            }
            Err(_) => dir.to_path_buf(),
        }
    }

    fn allocate_with_meta(
        &mut self,
        desired: &Path,
        policy: CollisionPolicy,
    ) -> io::Result<Option<Allocated>> {
        let stem = desired
            .file_stem()
            .ok_or_else(|| io::Error::other("missing output name"))?;
        let ext = desired.extension();
        let dir = parent(desired);
        let canonical_dir = self.resolve_canonical_dir(dir);
        let cursor_key: CursorKey = (
            normalize_path(canonical_dir.clone()),
            normalize_component(stem),
            normalize_component(ext.unwrap_or_default()),
        );

        let start = if policy == CollisionPolicy::AutoRename {
            self.next_suffix.get(&cursor_key).copied().unwrap_or(0)
        } else {
            0
        };

        let mut path = desired.to_owned();
        for i in start..10_000 {
            if i != 0 {
                let mut name = stem.to_os_string();
                name.push(format!(" ({i})"));
                if let Some(ext) = ext {
                    name.push(".");
                    name.push(ext);
                }
                path.set_file_name(name);
            }
            let k = key_in_dir(&canonical_dir, path.file_name().unwrap_or_default());
            let busy = self.reserved.contains(&k);
            if busy || path.try_exists()? || path.is_symlink() {
                match policy {
                    CollisionPolicy::AutoRename => continue,
                    CollisionPolicy::Skip => return Ok(None),
                    CollisionPolicy::Overwrite if busy => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "output in use",
                        ))
                    }
                    CollisionPolicy::Overwrite => {}
                }
            }
            self.reserved.insert(k.clone());
            if policy == CollisionPolicy::AutoRename {
                self.next_suffix.insert(cursor_key.clone(), i + 1);
            }
            return Ok(Some(Allocated {
                path,
                reserved_key: k,
                cursor_key,
                suffix_index: i,
            }));
        }
        Err(io::Error::other("no available output name"))
    }

    fn release(&mut self, reserved_key: &Path, cursor_key: &CursorKey, suffix_index: usize) {
        self.reserved.remove(reserved_key);
        if let Some(cur) = self.next_suffix.get_mut(cursor_key) {
            *cur = (*cur).min(suffix_index);
        }
    }

    /// `None` always means an intentional skip, never a naming error.
    pub fn allocate(
        &mut self,
        desired: &Path,
        policy: CollisionPolicy,
    ) -> io::Result<Option<PathBuf>> {
        Ok(self.allocate_with_meta(desired, policy)?.map(|a| a.path))
    }
}

fn reservations() -> std::sync::MutexGuard<'static, OutputPlan> {
    static ACTIVE: OnceLock<Mutex<OutputPlan>> = OnceLock::new();
    ACTIVE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Allocate a destination path and reserve its canonical key in `ACTIVE`.
/// Parent canonicalization is hoisted outside the loop, filesystem existence
/// checks run without holding `ACTIVE`, and `ACTIVE` is locked only for
/// in-memory `HashSet` checks/inserts/removals.
fn allocate_global(
    desired: &Path,
    policy: CollisionPolicy,
    replace_reserved: Option<(&Path, &CursorKey, usize)>,
) -> io::Result<Option<Allocated>> {
    let stem = desired
        .file_stem()
        .ok_or_else(|| io::Error::other("missing output name"))?;
    let ext = desired.extension();
    let dir = parent(desired);
    let canonical_dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let cursor_key: CursorKey = (
        normalize_path(canonical_dir.clone()),
        normalize_component(stem),
        normalize_component(ext.unwrap_or_default()),
    );
    let start = if policy == CollisionPolicy::AutoRename {
        reservations()
            .next_suffix
            .get(&cursor_key)
            .copied()
            .unwrap_or(0)
    } else {
        0
    };
    let mut path = desired.to_owned();
    for i in start..10_000 {
        if i != 0 {
            let mut name = stem.to_os_string();
            name.push(format!(" ({i})"));
            if let Some(ext) = ext {
                name.push(".");
                name.push(ext);
            }
            path.set_file_name(name);
        }
        let exists_on_disk = path.try_exists()? || path.is_symlink();
        if exists_on_disk {
            match policy {
                CollisionPolicy::AutoRename => continue,
                CollisionPolicy::Skip => return Ok(None),
                CollisionPolicy::Overwrite => {}
            }
        }
        let k = key_in_dir(&canonical_dir, path.file_name().unwrap_or_default());
        let claimed = {
            let mut plan = reservations();
            if plan.reserved.contains(&k) {
                false
            } else {
                if let Some((old_key, old_cursor, old_suffix)) = replace_reserved {
                    plan.release(old_key, old_cursor, old_suffix);
                }
                plan.reserved.insert(k.clone());
                if policy == CollisionPolicy::AutoRename {
                    let entry = plan.next_suffix.entry(cursor_key.clone()).or_insert(0);
                    *entry = (*entry).max(i + 1);
                }
                true
            }
        };
        if claimed {
            return Ok(Some(Allocated {
                path,
                reserved_key: k,
                cursor_key,
                suffix_index: i,
            }));
        }
        match policy {
            CollisionPolicy::AutoRename => continue,
            CollisionPolicy::Skip => return Ok(None),
            CollisionPolicy::Overwrite => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "output in use",
                ));
            }
        }
    }
    Err(io::Error::other("no available output name"))
}

/// Both the reservation and the exclusively created temporary file are scoped
/// to this handle. Never give an encoder the destination path.
pub struct OutputFile {
    requested: PathBuf,
    target: PathBuf,
    reserved: PathBuf,
    cursor_key: CursorKey,
    suffix_index: usize,
    policy: CollisionPolicy,
    temp: Option<TempPath>,
}

impl Drop for OutputFile {
    fn drop(&mut self) {
        reservations().release(&self.reserved, &self.cursor_key, self.suffix_index);
    }
}

impl OutputFile {
    pub fn reserve(
        desired: &Path,
        inputs: &[PathBuf],
        policy: CollisionPolicy,
    ) -> io::Result<Option<Self>> {
        if desired.file_name().is_none() || desired.is_dir() {
            return Err(io::Error::other("choose an output file"));
        }
        // Skip and auto-rename cannot replace any file (even an external writer's).
        if policy == CollisionPolicy::Overwrite && inputs.iter().any(|p| same_path(p, desired)) {
            return Err(io::Error::other(
                "output matches input or protected result; choose another file",
            ));
        }
        Self::reserve_unchecked(desired, policy)
    }

    pub fn reserve_with_protected(
        desired: &Path,
        protected: &ProtectedPaths,
        policy: CollisionPolicy,
    ) -> io::Result<Option<Self>> {
        if desired.file_name().is_none() || desired.is_dir() {
            return Err(io::Error::other("choose an output file"));
        }
        if policy == CollisionPolicy::Overwrite && protected.contains(desired) {
            return Err(io::Error::other(
                "output matches input or protected result; choose another file",
            ));
        }
        Self::reserve_unchecked(desired, policy)
    }

    fn reserve_unchecked(desired: &Path, policy: CollisionPolicy) -> io::Result<Option<Self>> {
        let dir = parent(desired);
        fs::create_dir_all(dir)?;
        let Some(allocated) = allocate_global(desired, policy, None)? else {
            return Ok(None);
        };
        let mut output = Self {
            requested: desired.into(),
            reserved: allocated.reserved_key,
            cursor_key: allocated.cursor_key,
            suffix_index: allocated.suffix_index,
            target: allocated.path,
            policy,
            temp: None,
        };
        let ext = desired.extension().unwrap_or_default().to_string_lossy();
        output.temp = Some(
            tempfile::Builder::new()
                .prefix(".mc-")
                .suffix(&format!(".part.{ext}"))
                .tempfile_in(dir)?
                .into_temp_path(),
        );
        Ok(Some(output))
    }

    pub fn target(&self) -> &Path {
        &self.target
    }
    pub fn path(&self) -> &Path {
        self.temp.as_deref().expect("uncommitted output")
    }

    pub fn commit(mut self) -> io::Result<Option<PathBuf>> {
        if fs::metadata(self.path())?.len() == 0 {
            return Err(io::Error::other("empty output"));
        }
        let mut temp = self.temp.take().unwrap();
        if self.policy == CollisionPolicy::Overwrite {
            temp.persist(&self.target).map_err(|e| e.error)?;
            return Ok(Some(self.target.clone()));
        }
        loop {
            match temp.persist_noclobber(&self.target) {
                Ok(()) => return Ok(Some(self.target.clone())),
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                    if self.policy == CollisionPolicy::Skip {
                        return Ok(None);
                    }
                    temp = e.path;
                    let next = allocate_global(
                        &self.requested,
                        self.policy,
                        Some((&self.reserved, &self.cursor_key, self.suffix_index)),
                    )?
                    .ok_or_else(|| io::Error::other("name conflict"))?;
                    self.reserved = next.reserved_key;
                    self.cursor_key = next.cursor_key;
                    self.suffix_index = next.suffix_index;
                    self.target = next.path;
                }
                Err(e) => return Err(e.error),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CollisionPolicy::*;

    #[test]
    fn external_creation_failure_and_alias_keep_original_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("测试 copy.mp4");
        for policy in [Skip, AutoRename] {
            let out = OutputFile::reserve(&path, &[], policy).unwrap().unwrap();
            fs::write(out.path(), b"new").unwrap();
            fs::write(&path, b"external").unwrap();
            let result = out.commit().unwrap();
            assert_eq!(result.is_none(), policy == Skip);
            assert_eq!(fs::read(&path).unwrap(), b"external");
            fs::remove_file(&path).unwrap();
        }
        fs::write(&path, b"original").unwrap();
        let alias = dir.path().join("alias.mp4");
        fs::hard_link(&path, &alias).unwrap();
        assert!(OutputFile::reserve(&path, &[alias], Overwrite).is_err());
        assert!(OutputFile::reserve(&path, &[], Overwrite)
            .unwrap()
            .unwrap()
            .commit()
            .is_err());
        assert_eq!(fs::read(path).unwrap(), b"original");
    }

    #[test]
    fn simultaneous_reservations() {
        for policy in [Skip, AutoRename] {
            let dir = tempfile::tempdir().unwrap();
            let barrier = std::sync::Barrier::new(2);
            let path = dir.path().join("same.mp4");
            std::thread::scope(|s| {
                for b in [1, 2] {
                    let path = &path;
                    let barrier = &barrier;
                    s.spawn(move || {
                        barrier.wait();
                        let out = OutputFile::reserve(path, &[], policy).unwrap();
                        barrier.wait();
                        if let Some(out) = out {
                            fs::write(out.path(), [b]).unwrap();
                            out.commit().unwrap().unwrap();
                        }
                    });
                }
            });
            assert_eq!(
                fs::read_dir(dir.path()).unwrap().count(),
                if policy == Skip { 1 } else { 2 }
            );
        }
    }

    #[test]
    fn concurrent_reservations_across_distinct_directories_do_not_collide() {
        let dirs: Vec<_> = (0..4).map(|_| tempfile::tempdir().unwrap()).collect();
        let barrier = std::sync::Barrier::new(dirs.len());
        std::thread::scope(|s| {
            for (idx, dir) in dirs.iter().enumerate() {
                let path = dir.path().join("output.mp4");
                let barrier = &barrier;
                s.spawn(move || {
                    barrier.wait();
                    let out = OutputFile::reserve(&path, &[], AutoRename)
                        .unwrap()
                        .unwrap();
                    assert_eq!(out.target(), path);
                    fs::write(out.path(), [idx as u8]).unwrap();
                    let committed = out.commit().unwrap().unwrap();
                    assert_eq!(committed, path);
                });
            }
        });
        for (idx, dir) in dirs.iter().enumerate() {
            assert_eq!(
                fs::read(dir.path().join("output.mp4")).unwrap(),
                [idx as u8]
            );
        }
    }

    #[test]
    fn suffix_cursor_reuses_freed_name_after_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reuse.mp4");
        let first = OutputFile::reserve(&path, &[], AutoRename)
            .unwrap()
            .unwrap();
        let second = OutputFile::reserve(&path, &[], AutoRename)
            .unwrap()
            .unwrap();
        let third = OutputFile::reserve(&path, &[], AutoRename)
            .unwrap()
            .unwrap();
        assert_eq!(first.target(), path);
        assert_eq!(second.target(), dir.path().join("reuse (1).mp4"));
        assert_eq!(third.target(), dir.path().join("reuse (2).mp4"));

        // Drop the middle reservation and verify the next allocation reuses "reuse (1).mp4".
        drop(second);
        let reused = OutputFile::reserve(&path, &[], AutoRename)
            .unwrap()
            .unwrap();
        assert_eq!(reused.target(), dir.path().join("reuse (1).mp4"));

        // Next allocation should advance past the still-held "reuse (2).mp4".
        let fourth = OutputFile::reserve(&path, &[], AutoRename)
            .unwrap()
            .unwrap();
        assert_eq!(fourth.target(), dir.path().join("reuse (3).mp4"));
    }

    #[test]
    fn linearized_auto_rename_200_collisions_produces_exact_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let desired = dir.path().join("clip.mp4");
        let mut plan = OutputPlan::default();
        let mut results = Vec::with_capacity(200);
        for _ in 0..200 {
            results.push(plan.allocate(&desired, AutoRename).unwrap().unwrap());
        }
        assert_eq!(results[0], desired);
        for (i, p) in results.iter().enumerate().skip(1) {
            assert_eq!(p, &dir.path().join(format!("clip ({i}).mp4")));
        }
    }

    #[test]
    fn protected_paths_rejects_hard_link_aliases_and_exact_matches() {
        let dir = tempfile::tempdir().unwrap();
        let mut sources = Vec::new();
        for i in 0..200 {
            let p = dir.path().join(format!("src_{i}.mp4"));
            if i == 0 {
                fs::write(&p, b"original").unwrap();
            }
            sources.push(p);
        }
        let alias = dir.path().join("hardlink_alias.mp4");
        fs::hard_link(&sources[0], &alias).unwrap();

        let protected = ProtectedPaths::from_paths(&sources);
        assert!(protected.contains(&sources[0]));
        assert!(protected.contains(&sources[199]));
        assert!(protected.contains(&alias));
        assert!(!protected.contains(&dir.path().join("unrelated.mp4")));

        assert!(OutputFile::reserve_with_protected(&alias, &protected, Overwrite).is_err());
        assert!(OutputFile::reserve_with_protected(&sources[0], &protected, Overwrite).is_err());
        let ok = OutputFile::reserve_with_protected(
            &dir.path().join("unrelated.mp4"),
            &protected,
            Overwrite,
        )
        .unwrap();
        assert!(ok.is_some());
        assert_eq!(fs::read(&sources[0]).unwrap(), b"original");
    }
}
