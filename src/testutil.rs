//! Test-only helpers for exercising external-tool and helper-process paths.
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

static PATH_LOCK: Mutex<()> = Mutex::new(());
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Installs a private directory of executable shims at the front of `PATH`
/// for the lifetime of the value. `PATH` is process-wide, so construction is
/// serialized with a lock while `std::env::set_var` is in effect.
pub struct Shim {
    dir: PathBuf,
    previous: Option<OsString>,
    _guard: MutexGuard<'static, ()>,
}

impl Shim {
    pub fn new(scripts: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "dme-shim-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create shim dir");
        for (name, body) in scripts {
            let path = dir.join(name);
            fs::write(&path, body).expect("write shim script");
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))
                .expect("mark shim executable");
        }
        let guard = PATH_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var_os("PATH");
        let mut paths = vec![dir.clone()];
        if let Some(old) = &previous {
            paths.extend(std::env::split_paths(old));
        }
        let joined = std::env::join_paths(paths).expect("join PATH");
        std::env::set_var("PATH", &joined);
        Self {
            dir,
            previous,
            _guard: guard,
        }
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }
}

impl Drop for Shim {
    fn drop(&mut self) {
        match &self.previous {
            Some(old) => std::env::set_var("PATH", old),
            None => std::env::remove_var("PATH"),
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Runs itself in a child process without `PATH` so the unset-`PATH`
    /// construction and restore arms execute without racing sibling tests.
    #[test]
    fn path_unset_branches() {
        if std::env::var_os("DME_TESTUTIL_CHILD").is_none() {
            let exe = std::env::current_exe().unwrap();
            let out = std::process::Command::new(exe)
                .args([
                    "--exact",
                    "testutil::tests::path_unset_branches",
                    "--test-threads=1",
                ])
                .env_remove("PATH")
                .env("DME_TESTUTIL_CHILD", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        assert!(std::env::var_os("PATH").is_none());
        let shim = Shim::new(&[("probe-ok", "#!/bin/sh\nexit 0\n")]);
        assert!(std::process::Command::new("probe-ok")
            .status()
            .unwrap()
            .success());
        assert_eq!(
            std::env::var_os("PATH"),
            Some(shim.path().as_os_str().to_os_string())
        );
        drop(shim);
        assert!(std::env::var_os("PATH").is_none());
    }
}
