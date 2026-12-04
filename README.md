# Eeraser

Eeraser frees disk space on Windows by listing known cache folders on one drive and deleting only the files that stay selected.

This crate is the scan and delete engine. Safe caches start selected. Caution items, including the Recycle Bin, Prefetch, Windows Update downloads, `Windows.old`, the Cargo registry cache, and the pnpm store, stay unselected.

Deletion stays inside the scanned folder, does not follow symlinks or junctions, and leaves the folder itself in place.
