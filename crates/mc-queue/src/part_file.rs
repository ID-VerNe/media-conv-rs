//! One name allocator for the queue, previews and standalone GUI exporters.
use mc_core::CollisionPolicy;
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};
use tempfile::TempPath;

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

fn canonical_dir(dir: &Path) -> PathBuf {
    dir.canonicalize().unwrap_or_else(|_| dir.into())
}

fn key_in_dir(canon_dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let path = canon_dir.join(file_name);
    #[cfg(windows)]
    let path = PathBuf::from(path.to_string_lossy().replace('/', "\\").to_lowercase());
    path
}

fn key(path: &Path) -> PathBuf {
    let canon_dir = canonical_dir(parent(path));
    key_in_dir(&canon_dir, path.file_name().unwrap_or_default())
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    key(a) == key(b) || same_file::is_same_file(a, b).unwrap_or(false)
}

#[derive(Default, Clone)]
pub struct OutputPlan(HashSet<PathBuf>);

impl OutputPlan {
    /// `None` always means an intentional skip, never a naming error.
    pub fn allocate(
        &mut self,
        desired: &Path,
        policy: CollisionPolicy,
    ) -> io::Result<Option<PathBuf>> {
        let stem = desired
            .file_stem()
            .ok_or_else(|| io::Error::other("missing output name"))?;
        let canon_dir = canonical_dir(parent(desired));
        let mut path = desired.to_owned();
        for i in 0..10_000 {
            if i != 0 {
                let mut name = stem.to_os_string();
                name.push(format!(" ({i})"));
                if let Some(ext) = desired.extension() {
                    name.push(".");
                    name.push(ext);
                }
                path.set_file_name(name);
            }
            let k = key_in_dir(&canon_dir, path.file_name().unwrap_or_default());
            let busy = self.0.contains(&k);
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
            self.0.insert(k);
            return Ok(Some(path));
        }
        Err(io::Error::other("no available output name"))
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
    replace_reserved: Option<&Path>,
) -> io::Result<Option<(PathBuf, PathBuf)>> {
    let stem = desired
        .file_stem()
        .ok_or_else(|| io::Error::other("missing output name"))?;
    let canon_dir = canonical_dir(parent(desired));
    let mut path = desired.to_owned();
    for i in 0..10_000 {
        if i != 0 {
            let mut name = stem.to_os_string();
            name.push(format!(" ({i})"));
            if let Some(ext) = desired.extension() {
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
        let k = key_in_dir(&canon_dir, path.file_name().unwrap_or_default());
        let claimed = {
            let mut plan = reservations();
            if plan.0.contains(&k) {
                false
            } else {
                if let Some(old) = replace_reserved {
                    plan.0.remove(old);
                }
                plan.0.insert(k.clone());
                true
            }
        };
        if claimed {
            return Ok(Some((path, k)));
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
    policy: CollisionPolicy,
    temp: Option<TempPath>,
}

impl Drop for OutputFile {
    fn drop(&mut self) {
        reservations().0.remove(&self.reserved);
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
        let dir = parent(desired);
        fs::create_dir_all(dir)?;
        let Some((target, reserved)) = allocate_global(desired, policy, None)? else {
            return Ok(None);
        };
        let mut output = Self {
            requested: desired.into(),
            reserved,
            target,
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
                    let (next, next_key) =
                        allocate_global(&self.requested, self.policy, Some(&self.reserved))?
                            .ok_or_else(|| io::Error::other("name conflict"))?;
                    self.reserved = next_key;
                    self.target = next;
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
}
