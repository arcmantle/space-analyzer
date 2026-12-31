mod safety;
mod scanner;
mod server;

use clap::Parser;
use scanner::{ScanOptions, scan_directory};
use server::{AppState, create_router};
use std::io::Write;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::net::TcpListener;

#[derive(Parser, Debug)]
#[command(
    name = "space-analyzer",
    about = "Fast cross-platform disk space analyzer with an interactive local web interface"
)]
struct Cli {
    /// Target directory to scan (defaults to / on Unix or C:\ on Windows)
    path: Option<PathBuf>,

    /// Local port to bind on 127.0.0.1 (0 picks an available port)
    #[arg(short, long, default_value_t = 0)]
    port: u16,

    /// Extra paths to exclude from the scan (repeatable)
    #[arg(short, long)]
    exclude: Vec<PathBuf>,

    /// Include cloud storage folders (iCloud Drive and CloudStorage)
    #[arg(long, default_value_t = false)]
    include_cloud: bool,

    /// Use logical file size instead of allocated disk blocks
    #[arg(long, default_value_t = false)]
    apparent_size: bool,

    /// Do not open the web browser automatically
    #[arg(long, default_value_t = false)]
    no_open: bool,
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut size = bytes as f64;
    let mut idx = 0;
    while size >= 1000.0 && idx < UNITS.len() - 1 {
        size /= 1000.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{} B", bytes)
    } else {
        format!("{:.2} {}", size, UNITS[idx])
    }
}

fn default_scan_root() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
        PathBuf::from(format!("{drive}\\"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from("/")
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let raw_path = cli.path.unwrap_or_else(default_scan_root);
    let target = safety::canonical_or_raw(&raw_path);

    eprintln!("Scanning {} ...", target.display());
    let options = ScanOptions {
        root: target,
        exclude_paths: cli.exclude,
        include_cloud: cli.include_cloud,
        use_apparent_size: cli.apparent_size,
    };

    let tree = tokio::task::spawn_blocking(move || {
        let progress = |files: u64, bytes: u64| {
            eprint!("\rScanned {} files ({})...   ", files, format_bytes(bytes));
            let _ = std::io::stderr().flush();
        };
        scan_directory(options, Some(&progress))
    })
    .await??;

    eprintln!(
        "\rDone in {:.2}s: {} across {} files and {} folders ({} skipped).",
        tree.scan_duration_ms as f64 / 1000.0,
        format_bytes(tree.nodes[0].size),
        tree.nodes[0].file_count,
        tree.nodes[0].dir_count,
        tree.skipped_total,
    );

    let token = safety::generate_session_token();
    let state = Arc::new(AppState {
        tree: RwLock::new(tree),
        token,
    });

    let app = create_router(state);
    let addr = SocketAddr::from(([127, 0, 0, 1], cli.port));
    let listener = TcpListener::bind(addr).await?;
    let local_addr = listener.local_addr()?;
    let url = format!("http://127.0.0.1:{}", local_addr.port());

    eprintln!("Open {} in your browser. Press Ctrl+C to stop.", url);

    if !cli.no_open {
        let _ = open::that(&url);
    }

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            eprintln!("\nStopping server.");
        })
        .await?;

    Ok(())
}
