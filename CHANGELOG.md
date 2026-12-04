# Eeraser 0.0.1

First release of Eeraser, a small Windows program that frees disk space by cleaning known caches.

## Added

- Analyze one drive at a time from a dropdown of fixed and removable drives.
- Review every file that was found. Safe caches start checked. Caution items stay unchecked until you opt in.
- Clean only the checked files, then show what was freed, deleted, and skipped.

## What starts checked

User and Windows temporary files, thumbnail and icon caches, WinINet cache, DirectX, NVIDIA, and AMD shader caches, font cache files, Delivery Optimization, Windows Error Reporting, crash dumps, and the HTTP, code, and GPU caches for Edge, Chrome, Firefox, Brave, Opera, and Vivaldi. Discord, Teams, Slack, Spotify's browser cache, Steam's HTML cache, and VS Code's cache folders are included. npm, pip, NuGet's HTTP cache, Yarn, and Gradle caches are included.

## What stays unchecked

The Recycle Bin on the selected drive, Prefetch, Windows Update downloads, `Windows.old`, the Cargo registry cache, and the pnpm content store.

## Safety

- Deletes files inside a known cache folder. The folder itself stays.
- Does not follow or delete symlinks and junctions.
- Skips locked files and continues.
- Does not touch WinSxS, the registry, browser passwords, cookies, history, installed NuGet packages, or Spotify's downloaded music.

## Install

Run `Eeraser-Setup-0.0.1.exe`. Windows asks for administrator approval so system temp folders and update downloads can be read. `eeraser.exe` is the same program without the installer.
