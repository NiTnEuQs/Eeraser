# Eeraser

Eeraser frees disk space on Windows 10 and Windows 11. Pick a drive, review the caches it finds, and delete only what stays checked.

Safe caches start checked. Caution items stay unchecked until you opt in. The window ends with the space that was freed, the files that were deleted, and the files that were skipped.

## Install

Download `Eeraser-Setup-0.0.1.exe` from the [release](https://github.com/NiTnEuQs/Eeraser/releases) and run it. Windows asks for administrator approval. That lets the scan read folders such as `Windows\Temp` and Windows Update downloads. A portable `eeraser.exe` is attached to the same release.

## What it cleans

Checked by default:

- User temp, `AppData\Local\Temp`, and `Windows\Temp`
- Thumbnail and icon caches, and the WinINet file cache
- DirectX, NVIDIA, and AMD shader caches, and font cache files
- Delivery Optimization and Windows Error Reporting
- Crash dumps, minidumps, and `MEMORY.DMP`
- HTTP, code, and GPU caches for Edge, Chrome, Firefox, Brave, Opera, and Vivaldi
- Discord, Teams, Slack, Spotify's browser cache, Steam's HTML cache, and VS Code cache folders
- npm, pip, NuGet HTTP cache, Yarn, and Gradle caches

Unchecked until you opt in:

- Recycle Bin on the selected drive
- Prefetch
- Windows Update downloads
- `Windows.old`
- Cargo registry cache
- pnpm content store

Each drive is analyzed on its own. A cache is listed only when its folder is on the drive you picked.

## What it refuses to delete

Eeraser does not remove the cache folder itself, does not follow symlinks or junctions, and does not delete a path that sits outside the folder it scanned. Locked files are skipped and counted. It does not clean the registry, WinSxS, browser passwords, cookies, or history, and it does not stop services or kill processes.

A text report is written to `%LOCALAPPDATA%\Eeraser\last-report.txt`.

## Build

```bash
cargo test
cargo build --release
```

The setup executable needs [Inno Setup 6](https://jrsoftware.org/isinfo.php):

```bash
ISCC.exe installer/eeraser.iss
```

GitHub Actions builds `eeraser.exe` and `Eeraser-Setup-0.0.1.exe` on `windows-latest`. A version tag such as `v0.0.1` publishes them on the GitHub release.
