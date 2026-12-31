# Space Analyzer

Fast cross-platform disk space analyzer written in Rust with an embedded interactive web interface.

## Features

- **Parallel disk scanning** for macOS, Windows, and Linux with live progress in the browser.
- **Four interactive views** that stay in sync as you zoom into folders:
  - **Treemap**: Nested rectangles sized by disk usage.
  - **Sunburst**: Concentric rings showing folder depth and hierarchy.
  - **Folder List**: Filterable, sortable table with size bars and quick actions.
  - **Summary**: Space by file type and the top 50 largest files in the active folder.
- **Static HTML export**: Download a single self-contained offline `.html` snapshot with all four views to inspect or compare later.
- **Safe local actions**: Reveal items in Finder / Explorer / file manager and move items to Trash / Recycle Bin with confirmation.
- **Accurate sizes and exclusions**:
  - Uses allocated disk blocks on Unix and ignores cloud-only offline placeholders on Windows.
  - Skips symlinks and deduplicates hard links on macOS, Linux, and Windows (NTFS).
  - Excludes cloud storage folders (iCloud Drive, `CloudStorage`, OneDrive, Google Drive, Dropbox) and virtual/system mount duplicates by default.
  - Protects critical system paths from accidental deletion.

## Usage

Scan the default root drive (`/` on macOS/Linux, `C:\` on Windows):

```sh
space-analyzer
```

Scan a specific folder:

```sh
space-analyzer ~/Projects
```

### Options

- `--exclude <PATH>` (`-e`): Exclude extra paths (repeatable).
- `--include-cloud`: Include cloud storage folders.
- `--apparent-size`: Use logical file size instead of allocated disk size.
- `--port <PORT>` (`-p`): Bind to a fixed port on `127.0.0.1` (default picks an open port).
- `--no-open`: Do not open the browser automatically.

## Build from source

```sh
cargo build --release
./target/release/space-analyzer
```

## Releases

Push a semantic version tag (for example `v0.1.0`) to trigger the GitHub Actions release workflow, which builds binaries for:

- macOS (Apple Silicon and Intel)
- Windows (x64)
- Linux (x64)
