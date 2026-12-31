use rayon::prelude::*;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(windows)]
use std::os::windows::fs::MetadataExt as WinMetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug)]
pub struct ScanProgress {
    pub root_path: PathBuf,
    pub started_at: Instant,
    pub files_scanned: AtomicU64,
    pub dirs_scanned: AtomicU64,
    pub bytes_scanned: AtomicU64,
    pub current_path: Mutex<String>,
}

impl ScanProgress {
    pub fn new(root_path: PathBuf) -> Self {
        let initial = root_path.to_string_lossy().to_string();
        Self {
            root_path,
            started_at: Instant::now(),
            files_scanned: AtomicU64::new(0),
            dirs_scanned: AtomicU64::new(0),
            bytes_scanned: AtomicU64::new(0),
            current_path: Mutex::new(initial),
        }
    }

    pub fn update_path(&self, path: &Path) {
        if let Ok(mut cur) = self.current_path.try_lock() {
            *cur = path.to_string_lossy().to_string();
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScanOptions {
    pub root: PathBuf,
    pub exclude_paths: Vec<PathBuf>,
    pub include_cloud: bool,
    pub use_apparent_size: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SkippedEntry {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub id: usize,
    pub parent: Option<usize>,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub apparent_size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub extension: Option<String>,
    pub children: Vec<usize>,
    pub deleted: bool,
}

#[derive(Debug)]
pub struct ScanTree {
    pub root_path: PathBuf,
    pub options: ScanOptions,
    pub nodes: Vec<Node>,
    pub scan_duration_ms: u64,
    pub skipped: Vec<SkippedEntry>,
    pub skipped_total: usize,
    pub excluded_paths: Vec<PathBuf>,
}

#[derive(Debug, Serialize)]
pub struct SnapshotNode {
    pub id: Option<usize>,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub apparent_size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub category: &'static str,
    pub is_other: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SnapshotNode>,
}

#[derive(Debug, Serialize)]
pub struct BreadcrumbItem {
    pub id: usize,
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct ChartNode {
    pub id: Option<usize>,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub apparent_size: u64,
    pub file_count: u64,
    pub category: &'static str,
    pub is_other: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<ChartNode>,
}

#[derive(Debug, Serialize)]
pub struct ListRow {
    pub id: usize,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub apparent_size: u64,
    pub percent: f64,
    pub file_count: u64,
    pub dir_count: u64,
    pub category: &'static str,
    pub can_delete: bool,
}

#[derive(Debug, Serialize)]
pub struct NodeResponse {
    pub id: usize,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub apparent_size: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub breadcrumbs: Vec<BreadcrumbItem>,
    pub chart: ChartNode,
    pub rows: Vec<ListRow>,
    pub total_children: usize,
}

#[derive(Debug, Serialize)]
pub struct LargestFileEntry {
    pub id: usize,
    pub name: String,
    pub path: String,
    pub size: u64,
    pub apparent_size: u64,
    pub category: &'static str,
    pub can_delete: bool,
}

#[derive(Debug, Serialize)]
pub struct CategoryBreakdown {
    pub category: &'static str,
    pub size: u64,
    pub file_count: u64,
    pub percent: f64,
}

#[derive(Debug, Serialize)]
pub struct SummaryResponse {
    pub node_id: usize,
    pub total_size: u64,
    pub largest_files: Vec<LargestFileEntry>,
    pub categories: Vec<CategoryBreakdown>,
}

struct TempNode {
    name: String,
    is_dir: bool,
    size: u64,
    apparent_size: u64,
    file_count: u64,
    dir_count: u64,
    extension: Option<String>,
    children: Vec<TempNode>,
}

const MAX_STORED_SKIPPED: usize = 500;

struct ScanContext {
    excluded: HashSet<PathBuf>,
    use_apparent_size: bool,
    seen_inodes: Mutex<HashSet<(u64, u64)>>,
    skipped: Mutex<Vec<SkippedEntry>>,
    skipped_total: AtomicU64,
    files_scanned: AtomicU64,
    bytes_scanned: AtomicU64,
    progress: Option<Arc<ScanProgress>>,
}

impl ScanContext {
    fn record_skipped(&self, path: &Path, reason: String) {
        let count = self.skipped_total.fetch_add(1, Ordering::Relaxed);
        if (count as usize) < MAX_STORED_SKIPPED
            && let Ok(mut list) = self.skipped.lock()
            && list.len() < MAX_STORED_SKIPPED
        {
            list.push(SkippedEntry {
                path: path.to_string_lossy().to_string(),
                reason,
            });
        }
    }

    fn is_excluded(&self, path: &Path) -> bool {
        self.excluded.contains(path)
    }

    fn claim_inode(&self, dev: u64, ino: u64) -> bool {
        if let Ok(mut set) = self.seen_inodes.lock() {
            set.insert((dev, ino))
        } else {
            true
        }
    }
}

#[cfg(unix)]
fn file_allocated_size(meta: &fs::Metadata) -> u64 {
    meta.blocks().saturating_mul(512)
}

#[cfg(windows)]
fn file_allocated_size(meta: &fs::Metadata) -> u64 {
    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    let attrs = meta.file_attributes();
    if attrs
        & (FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
    {
        return 0;
    }
    meta.len()
}

#[cfg(not(any(unix, windows)))]
fn file_allocated_size(meta: &fs::Metadata) -> u64 {
    meta.len()
}

#[cfg(unix)]
fn file_hardlink_key(meta: &fs::Metadata, _path: &Path) -> Option<(u64, u64)> {
    if meta.nlink() > 1 {
        Some((meta.dev(), meta.ino()))
    } else {
        None
    }
}

#[cfg(windows)]
fn file_hardlink_key(_meta: &fs::Metadata, path: &Path) -> Option<(u64, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct FileTime {
        dw_low_date_time: u32,
        dw_high_date_time: u32,
    }

    #[repr(C)]
    struct ByHandleFileInformation {
        dw_file_attributes: u32,
        ft_creation_time: FileTime,
        ft_last_access_time: FileTime,
        ft_last_write_time: FileTime,
        dw_volume_serial_number: u32,
        n_file_size_high: u32,
        n_file_size_low: u32,
        n_number_of_links: u32,
        n_file_index_high: u32,
        n_file_index_low: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            h_file: *mut core::ffi::c_void,
            lp_file_information: *mut ByHandleFileInformation,
        ) -> i32;
    }

    const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
    let file = fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_ALL)
        .open(path)
        .ok()?;

    let mut info = std::mem::MaybeUninit::<ByHandleFileInformation>::zeroed();
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) };
    if ok == 0 {
        return None;
    }
    let info = unsafe { info.assume_init() };
    if info.n_number_of_links > 1 {
        let vol = u64::from(info.dw_volume_serial_number);
        let idx = (u64::from(info.n_file_index_high) << 32) | u64::from(info.n_file_index_low);
        Some((vol, idx))
    } else {
        None
    }
}

#[cfg(not(any(unix, windows)))]
fn file_hardlink_key(_meta: &fs::Metadata, _path: &Path) -> Option<(u64, u64)> {
    None
}

fn normalize_path(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = path.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

pub fn default_exclusions(root: &Path, include_cloud: bool) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/dev"));
        candidates.push(PathBuf::from("/System/Volumes"));
        candidates.push(PathBuf::from("/Volumes"));
        if !include_cloud
            && let Some(home) = dirs::home_dir()
        {
            candidates.push(home.join("Library/CloudStorage"));
            candidates.push(home.join("Library/Mobile Documents"));
        }
    }

    #[cfg(target_os = "linux")]
    {
        candidates.push(PathBuf::from("/proc"));
        candidates.push(PathBuf::from("/sys"));
        candidates.push(PathBuf::from("/dev"));
        candidates.push(PathBuf::from("/run"));
        candidates.push(PathBuf::from("/mnt"));
        candidates.push(PathBuf::from("/media"));
        let _ = include_cloud;
    }

    #[cfg(target_os = "windows")]
    {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        let drive_root = PathBuf::from(format!("{drive}\\"));
        candidates.push(drive_root.join("$Recycle.Bin"));
        candidates.push(drive_root.join("System Volume Information"));

        if !include_cloud {
            for var in ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"] {
                if let Ok(val) = std::env::var(var)
                    && !val.is_empty()
                {
                    candidates.push(PathBuf::from(val));
                }
            }
            if let Some(home) = dirs::home_dir() {
                for folder in ["OneDrive", "Google Drive", "Dropbox", "iCloudDrive"] {
                    candidates.push(home.join(folder));
                }
            }
        }
    }

    candidates
        .into_iter()
        .filter(|excl| !root.starts_with(excl))
        .collect()
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn scan_directory(
    options: ScanOptions,
    progress_callback: Option<&(dyn Fn(u64, u64) + Sync)>,
) -> std::io::Result<ScanTree> {
    scan_directory_with_progress(options, None, progress_callback)
}

pub fn scan_directory_with_progress(
    options: ScanOptions,
    progress: Option<Arc<ScanProgress>>,
    progress_callback: Option<&(dyn Fn(u64, u64) + Sync)>,
) -> std::io::Result<ScanTree> {
    let start = Instant::now();
    let root_path = normalize_path(fs::canonicalize(&options.root)?);

    let mut all_excluded = default_exclusions(&root_path, options.include_cloud);
    for extra in &options.exclude_paths {
        let resolved = fs::canonicalize(extra)
            .map(normalize_path)
            .unwrap_or_else(|_| extra.clone());
        if !root_path.starts_with(&resolved) && !all_excluded.contains(&resolved) {
            all_excluded.push(resolved);
        }
    }

    let ctx = ScanContext {
        excluded: all_excluded.iter().cloned().collect(),
        use_apparent_size: options.use_apparent_size,
        seen_inodes: Mutex::new(HashSet::new()),
        skipped: Mutex::new(Vec::new()),
        skipped_total: AtomicU64::new(0),
        files_scanned: AtomicU64::new(0),
        bytes_scanned: AtomicU64::new(0),
        progress,
    };

    let root_name = root_display_name(&root_path);
    let temp_root = scan_dir_recursive(&root_path, root_name, &ctx, progress_callback);

    let mut nodes = Vec::new();
    flatten_temp_node(temp_root, None, &mut nodes);

    let skipped = ctx.skipped.into_inner().unwrap_or_default();
    let skipped_total = ctx.skipped_total.load(Ordering::Relaxed) as usize;

    Ok(ScanTree {
        root_path,
        options,
        nodes,
        scan_duration_ms: start.elapsed().as_millis() as u64,
        skipped,
        skipped_total,
        excluded_paths: all_excluded,
    })
}

fn root_display_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().to_string(),
        None => path.to_string_lossy().to_string(),
    }
}

fn scan_dir_recursive(
    path: &Path,
    name: String,
    ctx: &ScanContext,
    progress_callback: Option<&(dyn Fn(u64, u64) + Sync)>,
) -> TempNode {
    if let Some(ref p) = ctx.progress {
        let dirs = p.dirs_scanned.fetch_add(1, Ordering::Relaxed) + 1;
        if dirs.is_multiple_of(64) {
            p.update_path(path);
        }
    }

    let read_dir = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(err) => {
            ctx.record_skipped(path, err.to_string());
            return TempNode {
                name,
                is_dir: true,
                size: 0,
                apparent_size: 0,
                file_count: 0,
                dir_count: 0,
                extension: None,
                children: Vec::new(),
            };
        }
    };

    let mut entries = Vec::new();
    for entry_res in read_dir {
        match entry_res {
            Ok(entry) => entries.push(entry),
            Err(err) => ctx.record_skipped(path, err.to_string()),
        }
    }

    let mut children: Vec<TempNode> = entries
        .into_par_iter()
        .filter_map(|entry| {
            let child_path = entry.path();
            if ctx.is_excluded(&child_path) {
                return None;
            }

            let meta = match fs::symlink_metadata(&child_path) {
                Ok(m) => m,
                Err(err) => {
                    ctx.record_skipped(&child_path, err.to_string());
                    return None;
                }
            };

            let file_type = meta.file_type();
            let child_name = entry.file_name().to_string_lossy().to_string();

            if file_type.is_symlink() {
                return None;
            }

            if file_type.is_dir() {
                Some(scan_dir_recursive(
                    &child_path,
                    child_name,
                    ctx,
                    progress_callback,
                ))
            } else if file_type.is_file() {
                if let Some((dev, ino)) = file_hardlink_key(&meta, &child_path)
                    && !ctx.claim_inode(dev, ino)
                {
                    return None;
                }

                let allocated = file_allocated_size(&meta);
                let apparent = meta.len();
                let size = if ctx.use_apparent_size {
                    apparent
                } else {
                    allocated
                };

                let scanned = ctx.files_scanned.fetch_add(1, Ordering::Relaxed) + 1;
                let total_bytes = ctx.bytes_scanned.fetch_add(size, Ordering::Relaxed) + size;
                if let Some(ref p) = ctx.progress {
                    p.files_scanned.fetch_add(1, Ordering::Relaxed);
                    p.bytes_scanned.fetch_add(size, Ordering::Relaxed);
                }
                if let Some(cb) = progress_callback
                    && scanned.is_multiple_of(10_000)
                {
                    cb(scanned, total_bytes);
                }

                let extension = child_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase());

                Some(TempNode {
                    name: child_name,
                    is_dir: false,
                    size,
                    apparent_size: apparent,
                    file_count: 1,
                    dir_count: 0,
                    extension,
                    children: Vec::new(),
                })
            } else {
                None
            }
        })
        .collect();

    children.sort_unstable_by(|a, b| b.size.cmp(&a.size).then_with(|| a.name.cmp(&b.name)));

    let mut total_size = 0u64;
    let mut total_apparent = 0u64;
    let mut total_files = 0u64;
    let mut total_dirs = 0u64;

    for child in &children {
        total_size = total_size.saturating_add(child.size);
        total_apparent = total_apparent.saturating_add(child.apparent_size);
        total_files = total_files.saturating_add(child.file_count);
        total_dirs = total_dirs.saturating_add(child.dir_count);
        if child.is_dir {
            total_dirs = total_dirs.saturating_add(1);
        }
    }

    TempNode {
        name,
        is_dir: true,
        size: total_size,
        apparent_size: total_apparent,
        file_count: total_files,
        dir_count: total_dirs,
        extension: None,
        children,
    }
}

fn flatten_temp_node(temp: TempNode, parent: Option<usize>, nodes: &mut Vec<Node>) -> usize {
    let id = nodes.len();
    nodes.push(Node {
        id,
        parent,
        name: temp.name,
        is_dir: temp.is_dir,
        size: temp.size,
        apparent_size: temp.apparent_size,
        file_count: temp.file_count,
        dir_count: temp.dir_count,
        extension: temp.extension,
        children: Vec::with_capacity(temp.children.len()),
        deleted: false,
    });

    let mut child_ids = Vec::with_capacity(temp.children.len());
    for child in temp.children {
        let child_id = flatten_temp_node(child, Some(id), nodes);
        child_ids.push(child_id);
    }

    nodes[id].children = child_ids;
    id
}

pub fn file_category(ext: Option<&str>) -> &'static str {
    match ext {
        Some(
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg",
        ) => "Video",
        Some(
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "heif" | "tiff" | "tif" | "bmp"
            | "svg" | "psd" | "raw" | "cr2" | "nef" | "dng" | "ico" | "avif",
        ) => "Images",
        Some("mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "wma" | "aiff" | "alac") => {
            "Audio"
        }
        Some("zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" | "zst" | "lz4") => {
            "Archives"
        }
        Some(
            "dmg" | "iso" | "img" | "sparseimage" | "sparsebundle" | "pkg" | "vmdk" | "qcow2",
        ) => "Disk Images",
        Some(
            "app" | "ipa" | "apk" | "exe" | "msi" | "deb" | "rpm" | "dylib" | "framework",
        ) => "Applications",
        Some(
            "rs" | "ts" | "tsx" | "js" | "jsx" | "py" | "go" | "cs" | "java" | "kt" | "swift"
            | "c" | "cpp" | "h" | "hpp" | "html" | "css" | "scss" | "json" | "yaml" | "yml"
            | "toml" | "xml" | "sql" | "sh" | "zsh" | "wasm" | "map" | "lock" | "rlib" | "o"
            | "a" | "class" | "jar" | "dll" | "pdb",
        ) => "Code & Dev",
        Some(
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pages" | "numbers"
            | "key" | "txt" | "md" | "rtf" | "csv" | "epub" | "odt",
        ) => "Documents",
        _ => "Other",
    }
}

impl ScanTree {
    pub fn node_path(&self, id: usize) -> Option<PathBuf> {
        if id >= self.nodes.len() {
            return None;
        }
        let mut parts = Vec::new();
        let mut cur = id;
        while let Some(parent) = self.nodes[cur].parent {
            parts.push(self.nodes[cur].name.as_str());
            cur = parent;
        }
        let mut path = self.root_path.clone();
        for part in parts.into_iter().rev() {
            path.push(part);
        }
        Some(path)
    }

    pub fn breadcrumbs(&self, id: usize) -> Vec<BreadcrumbItem> {
        let mut items = Vec::new();
        let mut cur = Some(id);
        while let Some(cid) = cur {
            if let Some(node) = self.nodes.get(cid) {
                items.push(BreadcrumbItem {
                    id: node.id,
                    name: node.name.clone(),
                });
                cur = node.parent;
            } else {
                break;
            }
        }
        items.reverse();
        items
    }

    pub fn build_chart_node(&self, id: usize, depth: usize, max_children: usize) -> ChartNode {
        let node = &self.nodes[id];
        let mut chart_children = Vec::new();

        if depth > 0 && node.is_dir {
            let active_children: Vec<usize> = node
                .children
                .iter()
                .copied()
                .filter(|&cid| !self.nodes[cid].deleted && self.nodes[cid].size > 0)
                .collect();

            let take_count = active_children.len().min(max_children);
            for &cid in &active_children[..take_count] {
                let child_max = (max_children / 2).max(12);
                chart_children.push(self.build_chart_node(cid, depth - 1, child_max));
            }

            if active_children.len() > take_count {
                let rest = &active_children[take_count..];
                let mut other_size = 0u64;
                let mut other_apparent = 0u64;
                let mut other_files = 0u64;
                for &cid in rest {
                    let c = &self.nodes[cid];
                    other_size = other_size.saturating_add(c.size);
                    other_apparent = other_apparent.saturating_add(c.apparent_size);
                    other_files = other_files.saturating_add(c.file_count);
                }
                if other_size > 0 {
                    chart_children.push(ChartNode {
                        id: None,
                        name: format!("Other ({} items)", rest.len()),
                        is_dir: false,
                        size: other_size,
                        apparent_size: other_apparent,
                        file_count: other_files,
                        category: "Other",
                        is_other: true,
                        children: Vec::new(),
                    });
                }
            }
        }

        ChartNode {
            id: Some(node.id),
            name: node.name.clone(),
            is_dir: node.is_dir,
            size: node.size,
            apparent_size: node.apparent_size,
            file_count: node.file_count,
            category: if node.is_dir {
                "Folder"
            } else {
                file_category(node.extension.as_deref())
            },
            is_other: false,
            children: chart_children,
        }
    }

    pub fn query_node<F>(
        &self,
        id: usize,
        depth: usize,
        max_chart_children: usize,
        max_list_rows: usize,
        can_delete_fn: F,
    ) -> Option<NodeResponse>
    where
        F: Fn(&Path) -> bool,
    {
        let node = self.nodes.get(id)?;
        if node.deleted {
            return None;
        }
        let path = self.node_path(id)?;
        let parent_size = node.size.max(1) as f64;

        let active_children: Vec<usize> = node
            .children
            .iter()
            .copied()
            .filter(|&cid| !self.nodes[cid].deleted)
            .collect();

        let total_children = active_children.len();
        let rows: Vec<ListRow> = active_children
            .into_iter()
            .take(max_list_rows)
            .map(|cid| {
                let c = &self.nodes[cid];
                let cpath = path.join(&c.name);
                let can_delete = can_delete_fn(&cpath);
                ListRow {
                    id: c.id,
                    name: c.name.clone(),
                    path: cpath.to_string_lossy().to_string(),
                    is_dir: c.is_dir,
                    size: c.size,
                    apparent_size: c.apparent_size,
                    percent: if node.size > 0 {
                        (c.size as f64 / parent_size) * 100.0
                    } else {
                        0.0
                    },
                    file_count: c.file_count,
                    dir_count: c.dir_count,
                    category: if c.is_dir {
                        "Folder"
                    } else {
                        file_category(c.extension.as_deref())
                    },
                    can_delete,
                }
            })
            .collect();

        Some(NodeResponse {
            id: node.id,
            name: node.name.clone(),
            path: path.to_string_lossy().to_string(),
            is_dir: node.is_dir,
            size: node.size,
            apparent_size: node.apparent_size,
            file_count: node.file_count,
            dir_count: node.dir_count,
            breadcrumbs: self.breadcrumbs(id),
            chart: self.build_chart_node(id, depth, max_chart_children),
            rows,
            total_children,
        })
    }

    pub fn summary<F>(&self, root_id: usize, limit: usize, can_delete_fn: F) -> Option<SummaryResponse>
    where
        F: Fn(&Path) -> bool,
    {
        let root_node = self.nodes.get(root_id)?;
        if root_node.deleted {
            return None;
        }

        let mut stack = vec![root_id];
        let mut cat_totals: HashMap<&'static str, (u64, u64)> = HashMap::new();
        let mut top_files: Vec<(u64, usize)> = Vec::new();
        let mut min_top_size = 0u64;

        while let Some(cid) = stack.pop() {
            let n = &self.nodes[cid];
            if n.deleted {
                continue;
            }
            if n.is_dir {
                for &child in &n.children {
                    stack.push(child);
                }
            } else {
                let cat = file_category(n.extension.as_deref());
                let entry = cat_totals.entry(cat).or_insert((0, 0));
                entry.0 = entry.0.saturating_add(n.size);
                entry.1 = entry.1.saturating_add(1);

                if n.size > 0 && (top_files.len() < limit || n.size > min_top_size) {
                    top_files.push((n.size, n.id));
                    if top_files.len() > limit * 2 {
                        top_files.sort_unstable_by_key(|b| std::cmp::Reverse(b.0));
                        top_files.truncate(limit);
                        min_top_size = top_files.last().map(|x| x.0).unwrap_or(0);
                    }
                }
            }
        }

        top_files.sort_unstable_by_key(|b| std::cmp::Reverse(b.0));
        top_files.truncate(limit);

        let largest_files: Vec<LargestFileEntry> = top_files
            .into_iter()
            .filter_map(|(_, fid)| {
                let f = &self.nodes[fid];
                let path = self.node_path(fid)?;
                let can_delete = can_delete_fn(&path);
                Some(LargestFileEntry {
                    id: f.id,
                    name: f.name.clone(),
                    path: path.to_string_lossy().to_string(),
                    size: f.size,
                    apparent_size: f.apparent_size,
                    category: file_category(f.extension.as_deref()),
                    can_delete,
                })
            })
            .collect();

        let total_size = root_node.size;
        let denom = total_size.max(1) as f64;
        let mut categories: Vec<CategoryBreakdown> = cat_totals
            .into_iter()
            .map(|(category, (size, file_count))| CategoryBreakdown {
                category,
                size,
                file_count,
                percent: if total_size > 0 {
                    (size as f64 / denom) * 100.0
                } else {
                    0.0
                },
            })
            .collect();
        categories.sort_unstable_by_key(|b| std::cmp::Reverse(b.size));

        Some(SummaryResponse {
            node_id: root_id,
            total_size,
            largest_files,
            categories,
        })
    }

    pub fn mark_deleted(&mut self, id: usize) -> bool {
        if id == 0 || id >= self.nodes.len() || self.nodes[id].deleted {
            return false;
        }

        let size_delta = self.nodes[id].size;
        let apparent_delta = self.nodes[id].apparent_size;
        let file_delta = self.nodes[id].file_count;
        let dir_delta = if self.nodes[id].is_dir {
            self.nodes[id].dir_count.saturating_add(1)
        } else {
            0
        };
        let parent_id = self.nodes[id].parent;

        let mut stack = vec![id];
        while let Some(cid) = stack.pop() {
            if !self.nodes[cid].deleted {
                self.nodes[cid].deleted = true;
                for &child in &self.nodes[cid].children {
                    stack.push(child);
                }
            }
        }

        let mut cur = parent_id;
        while let Some(pid) = cur {
            let p = &mut self.nodes[pid];
            p.size = p.size.saturating_sub(size_delta);
            p.apparent_size = p.apparent_size.saturating_sub(apparent_delta);
            p.file_count = p.file_count.saturating_sub(file_delta);
            p.dir_count = p.dir_count.saturating_sub(dir_delta);
            cur = p.parent;
        }

        // Re-sort ancestors' children by descending size
        let mut cur = parent_id;
        while let Some(pid) = cur {
            let mut children = std::mem::take(&mut self.nodes[pid].children);
            children.sort_unstable_by(|&a, &b| {
                self.nodes[b]
                    .size
                    .cmp(&self.nodes[a].size)
                    .then_with(|| self.nodes[a].name.cmp(&self.nodes[b].name))
            });
            self.nodes[pid].children = children;
            cur = self.nodes[pid].parent;
        }

        true
    }

    pub fn rescan_node(&mut self, id: usize) -> std::io::Result<bool> {
        if id >= self.nodes.len() || self.nodes[id].deleted || !self.nodes[id].is_dir {
            return Ok(false);
        }
        let target_path = match self.node_path(id) {
            Some(p) => p,
            None => return Ok(false),
        };

        let ctx = ScanContext {
            excluded: self.excluded_paths.iter().cloned().collect(),
            use_apparent_size: self.options.use_apparent_size,
            seen_inodes: Mutex::new(HashSet::new()),
            skipped: Mutex::new(Vec::new()),
            skipped_total: AtomicU64::new(0),
            files_scanned: AtomicU64::new(0),
            bytes_scanned: AtomicU64::new(0),
            progress: None,
        };

        let name = self.nodes[id].name.clone();
        let temp = scan_dir_recursive(&target_path, name, &ctx, None);

        let old_size = self.nodes[id].size;
        let old_apparent = self.nodes[id].apparent_size;
        let old_files = self.nodes[id].file_count;
        let old_dirs = self.nodes[id].dir_count;

        // Mark old descendants deleted
        let mut stack = self.nodes[id].children.clone();
        while let Some(cid) = stack.pop() {
            if !self.nodes[cid].deleted {
                self.nodes[cid].deleted = true;
                for &child in &self.nodes[cid].children {
                    stack.push(child);
                }
            }
        }

        let new_size = temp.size;
        let new_apparent = temp.apparent_size;
        let new_files = temp.file_count;
        let new_dirs = temp.dir_count;

        let mut new_child_ids = Vec::with_capacity(temp.children.len());
        for child in temp.children {
            let cid = flatten_temp_node(child, Some(id), &mut self.nodes);
            new_child_ids.push(cid);
        }

        self.nodes[id].size = new_size;
        self.nodes[id].apparent_size = new_apparent;
        self.nodes[id].file_count = new_files;
        self.nodes[id].dir_count = new_dirs;
        self.nodes[id].children = new_child_ids;

        let mut cur = self.nodes[id].parent;
        while let Some(pid) = cur {
            let p = &mut self.nodes[pid];
            p.size = p.size.saturating_sub(old_size).saturating_add(new_size);
            p.apparent_size = p
                .apparent_size
                .saturating_sub(old_apparent)
                .saturating_add(new_apparent);
            p.file_count = p.file_count.saturating_sub(old_files).saturating_add(new_files);
            p.dir_count = p.dir_count.saturating_sub(old_dirs).saturating_add(new_dirs);
            cur = p.parent;
        }

        let mut cur = self.nodes[id].parent;
        while let Some(pid) = cur {
            let mut children = std::mem::take(&mut self.nodes[pid].children);
            children.sort_unstable_by(|&a, &b| {
                self.nodes[b]
                    .size
                    .cmp(&self.nodes[a].size)
                    .then_with(|| self.nodes[a].name.cmp(&self.nodes[b].name))
            });
            self.nodes[pid].children = children;
            cur = self.nodes[pid].parent;
        }

        Ok(true)
    }

    pub fn build_snapshot_tree(&self, max_depth: usize, max_children: usize) -> SnapshotNode {
        self.build_snapshot_node(0, max_depth, max_children)
    }

    fn build_snapshot_node(&self, id: usize, depth: usize, max_children: usize) -> SnapshotNode {
        let node = &self.nodes[id];
        let mut children = Vec::new();

        if depth > 0 && node.is_dir {
            let active: Vec<usize> = node
                .children
                .iter()
                .copied()
                .filter(|&cid| !self.nodes[cid].deleted && self.nodes[cid].size > 0)
                .collect();

            let take_count = active.len().min(max_children);
            let child_max = (max_children * 3 / 4).max(20);
            for &cid in &active[..take_count] {
                children.push(self.build_snapshot_node(cid, depth - 1, child_max));
            }

            if active.len() > take_count {
                let rest = &active[take_count..];
                let mut other_size = 0u64;
                let mut other_apparent = 0u64;
                let mut other_files = 0u64;
                let mut other_dirs = 0u64;
                for &cid in rest {
                    let c = &self.nodes[cid];
                    other_size = other_size.saturating_add(c.size);
                    other_apparent = other_apparent.saturating_add(c.apparent_size);
                    other_files = other_files.saturating_add(c.file_count);
                    other_dirs = other_dirs.saturating_add(c.dir_count);
                    if c.is_dir {
                        other_dirs = other_dirs.saturating_add(1);
                    }
                }
                if other_size > 0 {
                    children.push(SnapshotNode {
                        id: None,
                        name: format!("Other ({} items)", rest.len()),
                        is_dir: false,
                        size: other_size,
                        apparent_size: other_apparent,
                        file_count: other_files,
                        dir_count: other_dirs,
                        category: "Other",
                        is_other: true,
                        children: Vec::new(),
                    });
                }
            }
        }

        SnapshotNode {
            id: Some(node.id),
            name: node.name.clone(),
            is_dir: node.is_dir,
            size: node.size,
            apparent_size: node.apparent_size,
            file_count: node.file_count,
            dir_count: node.dir_count,
            category: if node.is_dir {
                "Folder"
            } else {
                file_category(node.extension.as_deref())
            },
            is_other: false,
            children,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    #[test]
    fn scans_tree_and_tracks_deletion() {
        let dir = TempDir::new().unwrap();
        let sub = dir.path().join("media");
        fs::create_dir_all(&sub).unwrap();

        let mut f1 = fs::File::create(sub.join("clip.mp4")).unwrap();
        f1.write_all(&vec![0u8; 4096]).unwrap();

        let mut f2 = fs::File::create(dir.path().join("notes.txt")).unwrap();
        f2.write_all(&vec![0u8; 1024]).unwrap();

        let opts = ScanOptions {
            root: dir.path().to_path_buf(),
            exclude_paths: vec![],
            include_cloud: true,
            use_apparent_size: true,
        };

        let mut tree = scan_directory(opts, None).unwrap();
        assert_eq!(tree.nodes[0].size, 5120);
        assert_eq!(tree.nodes[0].file_count, 2);
        assert_eq!(tree.nodes[0].dir_count, 1);

        // First child should be the larger "media" folder
        let media_id = tree.nodes[0].children[0];
        assert_eq!(tree.nodes[media_id].name, "media");
        assert_eq!(tree.nodes[media_id].size, 4096);

        // Summary should find clip.mp4 as largest file
        let summary = tree.summary(0, 10, |_| true).unwrap();
        assert_eq!(summary.largest_files[0].name, "clip.mp4");
        assert_eq!(summary.largest_files[0].category, "Video");

        // Deleting media should update root totals
        assert!(tree.mark_deleted(media_id));
        assert_eq!(tree.nodes[0].size, 1024);
        assert_eq!(tree.nodes[0].file_count, 1);
        assert_eq!(tree.nodes[0].dir_count, 0);
    }

    #[test]
    fn skips_excluded_paths() {
        let dir = TempDir::new().unwrap();
        let skipped_dir = dir.path().join("cloud");
        fs::create_dir_all(&skipped_dir).unwrap();

        fs::write(dir.path().join("a.bin"), vec![1u8; 2048]).unwrap();
        fs::write(skipped_dir.join("ignored.bin"), vec![2u8; 8192]).unwrap();

        let opts = ScanOptions {
            root: dir.path().to_path_buf(),
            exclude_paths: vec![skipped_dir],
            include_cloud: true,
            use_apparent_size: true,
        };

        let tree = scan_directory(opts, None).unwrap();
        assert_eq!(tree.nodes[0].size, 2048);
        assert_eq!(tree.nodes[0].file_count, 1);
    }

    #[test]
    fn skips_duplicate_hard_links() {
        let dir = TempDir::new().unwrap();
        let orig = dir.path().join("a.bin");
        fs::write(&orig, vec![1u8; 2048]).unwrap();
        fs::hard_link(&orig, dir.path().join("b.bin")).unwrap();

        let opts = ScanOptions {
            root: dir.path().to_path_buf(),
            exclude_paths: vec![],
            include_cloud: true,
            use_apparent_size: true,
        };

        let tree = scan_directory(opts, None).unwrap();
        assert_eq!(tree.nodes[0].size, 2048);
        assert_eq!(tree.nodes[0].file_count, 1);
    }
}
