use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(not(target_os = "windows"))]
const PROTECTED_ROOTS: &[&str] = &[
    "/",
    "/System",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/var",
    "/private",
    "/private/etc",
    "/private/var",
    "/Library",
    "/Applications",
    "/Users",
    "/Volumes",
    "/dev",
    "/proc",
    "/sys",
    "/boot",
    "/home",
];

#[cfg(target_os = "windows")]
pub fn is_protected_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy().replace('/', "\\");
    let trimmed = normalized.trim_end_matches('\\').to_ascii_lowercase();

    // Drive roots like "c:" or "d:"
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        return true;
    }

    let drive = std::env::var("SystemDrive")
        .unwrap_or_else(|_| "C:".to_string())
        .to_ascii_lowercase();

    let protected = [
        format!("{drive}\\windows"),
        format!("{drive}\\program files"),
        format!("{drive}\\program files (x86)"),
        format!("{drive}\\programdata"),
        format!("{drive}\\users"),
        format!("{drive}\\system volume information"),
        format!("{drive}\\$recycle.bin"),
    ];

    for p in &protected {
        if trimmed == *p {
            return true;
        }
    }

    if trimmed.starts_with(&format!("{drive}\\windows\\"))
        || trimmed.starts_with(&format!("{drive}\\program files\\"))
        || trimmed.starts_with(&format!("{drive}\\program files (x86)\\"))
    {
        return true;
    }

    if let Some(home) = dirs::home_dir()
        && path == home
    {
        return true;
    }

    false
}

#[cfg(not(target_os = "windows"))]
pub fn is_protected_path(path: &Path) -> bool {
    let normalized = path.to_string_lossy();
    let trimmed = if normalized.len() > 1 {
        normalized.trim_end_matches('/')
    } else {
        normalized.as_ref()
    };

    for &protected in PROTECTED_ROOTS {
        if trimmed == protected {
            return true;
        }
    }

    // Block deleting anything inside critical immutable system prefixes
    if trimmed.starts_with("/System/")
        || trimmed.starts_with("/usr/")
        || trimmed.starts_with("/bin/")
        || trimmed.starts_with("/sbin/")
        || trimmed.starts_with("/dev/")
        || trimmed.starts_with("/proc/")
        || trimmed.starts_with("/sys/")
    {
        return true;
    }

    // Block deleting the user's home directory itself (items inside home are allowed)
    if let Some(home) = dirs::home_dir()
        && path == home
    {
        return true;
    }

    false
}

pub fn can_delete_path(root: &Path, target: &Path) -> bool {
    if target == root {
        return false;
    }
    if !target.starts_with(root) {
        return false;
    }
    !is_protected_path(target)
}

pub fn move_to_trash(root: &Path, target: &Path) -> Result<(), String> {
    if !can_delete_path(root, target) {
        return Err(format!(
            "Deletion is blocked for protected path: {}",
            target.display()
        ));
    }

    if !target.exists() {
        return Err(format!("Path does not exist: {}", target.display()));
    }

    trash::delete(target).map_err(|err| format!("Failed to move item to Trash: {err}"))
}

pub fn reveal_in_finder(root: &Path, target: &Path) -> Result<(), String> {
    if !target.starts_with(root) {
        return Err("Path is outside the scanned root.".to_string());
    }
    if !target.exists() {
        return Err(format!("Path does not exist: {}", target.display()));
    }

    #[cfg(target_os = "macos")]
    let status = Command::new("open")
        .arg("-R")
        .arg(target)
        .status()
        .map_err(|err| format!("Failed to launch Finder: {err}"))?;

    #[cfg(target_os = "windows")]
    let status = Command::new("explorer")
        .arg(format!("/select,{}", target.display()))
        .status()
        .map_err(|err| format!("Failed to launch Explorer: {err}"))?;

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let status = {
        let dir = if target.is_dir() {
            target
        } else {
            target.parent().unwrap_or(target)
        };
        Command::new("xdg-open")
            .arg(dir)
            .status()
            .map_err(|err| format!("Failed to launch file manager: {err}"))?
    };

    if status.success() {
        Ok(())
    } else {
        #[cfg(target_os = "windows")]
        {
            // explorer.exe often returns exit code 1 even when it succeeds
            return Ok(());
        }
        #[cfg(not(target_os = "windows"))]
        Err(format!("File manager exited with status {status}"))
    }
}

pub fn generate_session_token() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    // Mix process ID, timestamp, and stack address for a unique per-run localhost CSRF token
    let addr = (&nanos as *const u128) as usize as u128;
    let mixed = nanos ^ (pid << 64) ^ (addr << 17);
    let mixed2 = mixed.wrapping_mul(6364136223846793005u128).wrapping_add(1442695040888963407u128);
    format!("{:032x}{:016x}", mixed, (mixed2 >> 64) as u64)
}

pub fn canonical_or_raw(path: &Path) -> PathBuf {
    let p = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protects_system_and_root_paths() {
        #[cfg(not(target_os = "windows"))]
        {
            assert!(is_protected_path(Path::new("/")));
            assert!(is_protected_path(Path::new("/System")));
            assert!(is_protected_path(Path::new("/System/Library/CoreServices")));
            assert!(is_protected_path(Path::new("/usr/bin/ls")));
            assert!(is_protected_path(Path::new("/Library")));
            assert!(!is_protected_path(Path::new("/tmp/test-file.txt")));

            let root = Path::new("/tmp");
            assert!(!can_delete_path(root, Path::new("/tmp")));
            assert!(can_delete_path(root, Path::new("/tmp/test-file.txt")));
            assert!(!can_delete_path(root, Path::new("/etc/hosts")));
        }

        #[cfg(target_os = "windows")]
        {
            assert!(is_protected_path(Path::new(r"C:\")));
            assert!(is_protected_path(Path::new(r"C:\Windows")));
            assert!(is_protected_path(Path::new(r"C:\Windows\System32")));
            assert!(is_protected_path(Path::new(r"C:\Program Files")));
            assert!(!is_protected_path(Path::new(r"C:\temp\test-file.txt")));
        }
    }
}
