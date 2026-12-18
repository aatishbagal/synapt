# Changelog
All notable changes to this project are documented here.
Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.7.0] - 2026-12-18
### Added
- Browse folders from the search box: type `/` or `~` (or a drive letter on Windows), press Tab to complete a path, and use the folder path at the top to go back
- Type `clip:` to search your SynaptClip history and press Enter to copy a clip
- Keyboard shortcut guide: press ? in an empty search box, or use the keyboard button in the header
- Blended ranking, which also favours files and apps you open often. Relevance stays the default, and Settings can clear your usage history
- Open on setting: show Synapt on the screen with the cursor or on the primary screen. On Wayland the desktop decides
- Clipboard sharing: let one paired device, or all of them, browse your SynaptClip history. Off until you turn it on in Settings
### Changed
- Typing `/` now browses folders on your disk instead of searching folder names. A folder name after `/` still finds an indexed folder when nothing at the top of the disk has that name
- Bundled SynaptCore 0.3.0
### Security
- The local API used by SynaptClip now refuses requests from web pages

## [0.6.4] - 2026-12-01 (hotfix)
### Added
- A notice on the home screen when an update is ready, with Install and Dismiss
- Synapt checks for updates about once a day while it runs, and Settings shows the last result instead of checking every time it opens
### Fixed
- Adding your first folder no longer causes a second full rescan on the next launch
- Removing a folder from the index now removes its files from search results
- Synapt no longer indexes its own data and cache folders
- Update errors in Settings no longer say another device is offline
- Updated the search index and serde_with dependencies for the lru and serde_with security advisories

## [0.6.3] - 2026-11-30
### Added
- Select first result setting (Any result, Apps only, Off), on Apps only by default, so Enter runs the top result without pressing Down
- Applications section in Settings to hide apps from search results, rescan apps, and see which folders are searched
- Flatpak and Snap apps on Linux are now found
### Changed
- Built-in macOS apps and apps inside subfolders such as Utilities are now found
- The app scan only writes to disk when installed apps change
- Pressing Enter before results finish loading now waits for the current results instead of opening an older one

## [0.6.2] - 2026-11-16
### Security
- Updated the Windows updater ZIP dependency to 9.0.5 for CVE-2026-115905, CVE-2026-115906, and CVE-2026-115909
- Updated rustls to address TLS session disclosure, handshake validation, certificate decompression, and key-exchange advisories
- Updated certificate verification and trust roots for CVE-2026-111943
- Bundled patched SQLite for CVE-2026-119375 using a documented SQLx driver compatibility patch
- Updated XML parsing and other affected Rust dependencies
- Updated frontend and development dependencies to resolve npm security advisories
- Bundled SynaptCore 0.2.3 and required it for default and Linux builds

## [0.6.1] - 2026-10-22 (hotfix)
### Changed
- Indexed folders are no longer rescanned automatically once a day; use Rescan in Settings to pick up changes made outside Synapt
### Fixed
- Synapt no longer rescans your folders and rebuilds its search index on every launch on macOS
- Indexing writes far less to disk: file entries are saved in batches and unchanged files are skipped
- Disk writes drop to near zero when the app is idle after indexing completes

## [0.6.0] - 2026-10-19
### Added
- Design system (DESIGN.md) with 8px grid, Radix/shadcn aesthetic, and token standardisation
- Motion (Framer Motion) spring animations for overlay entrance, panels, and dropdowns
- CSS cubic-bezier micro-interaction curves on all interactive elements
- First-launch onboarding flow for both apps
- Crash detection popup with opt-in mailto email report
- What is new modal shown once per version after an update
### Fixed
- All Nielsen usability heuristic and WCAG 2.1 AA contrast findings
- Inconsistent spacing, colour usage, and interactive states across components

## [0.5.4] - 2026-10-17
### Added
- Updates section shows the bundled SynaptCore version, compatibility warnings, and check errors
### Changed
- Bundles SynaptCore 0.2.1; release builds wait for the matching SynaptCore release
### Fixed
- Global hotkey now fires correctly on GNOME Wayland via the xdg-desktop-portal GlobalShortcuts interface
- Clipboard transfer from macOS to Linux no longer fails with access denied

## [0.5.3] - 2026-10-16
### Added
- Manual device pairing via IP address entry
- Invite code generation and redemption for device pairing
### Fixed
- /v1/peers endpoint now returns only trusted and online peers

## [0.5.2] - 2026-08-28
### Added
- Auto-updater with signed update endpoint for all platforms
- Automatic update check preference and reworked Updates section in Settings
- Crash log written to platform data directory on panic
### Fixed
- Reduced memory usage by packing the Bloom filter into a bit vector instead of Vec<bool>
- Reduced memory usage by storing Trie children in a sorted Vec instead of a HashMap
- Reduced tantivy writer heap from 50MB to 15MB
- Decoded app icons are no longer leaked; cached icons are reused until the app bundle changes
- Incoming pair request system notification fires even when the overlay is hidden

## [0.5.1] - 2026-08-25
### Added
- NSAlert confirmation dialog when quitting from the tray on macOS
- PRIVACY.md
- CONTRIBUTING.md, SECURITY.md, and GitHub issue templates
### Fixed
- Cmd+Q and the close button are suppressed on macOS; quit is only available from the tray menu
- Apache 2.0 copyright format corrected to 'Copyright 2026 Aatish Bagal'

## [0.5.0] - 2026-08-21
### Added
- SynaptClip integration API on port 57321 (GET /v1/health, GET /v1/peers, POST /v1/clips/send)
- Outbound webhook delivers received clips to SynaptClip on port 57322
- SynaptClip bridge status in Settings and the overlay header
- macOS universal build with signing and notarization support
- macOS application icons extracted via NSWorkspace
- New app icon built with Icon Composer; tray icon stays transparent
### Changed
- SynaptClip status dot replaced with connected-state text
### Fixed
- Transparent webview corners on macOS

## [0.4.2] - 2026-06-05
### Added
- @ device picker in the overlay replaces the bottom devices tab
- Remote search against the device selected via @
- Remote folder search
- Transfer progress card and loading bar below the search bar
- Right arrow on a file result opens an actions panel (open, reveal, send to devices)
- Multi-device file send with device multi-select
- Remote application launch with keyboard confirmation
- Remote application results show their icons
- Transfer history page with open-in-files
- Idle tips in the overlay
### Changed
- Startup skips redundant index rescans
### Fixed
- Arrow key navigation now moves through all results instead of stopping at the second
- Keyboard navigation auto-scrolls the selected result into view
- Application icon extraction on Windows

## [0.4.1] - 2026-06-04
### Added
- Indexing progress banner with progress bar during file and app scan
- App icons displayed alongside application results in the overlay
### Changed
- Indexing indicator is now a looping underline loader
- Theme selector removed from the overlay
### Fixed
- begin_pairing_cmd argument casing mismatch between frontend and backend
- Duplicate tray icon on Windows
- Theme dropdown uses a themed Select component instead of the native control

## [0.4.0] - 2026-06-04
### Added
- Complete Settings page with all sections, hotkey rebinding, and file pickers
- Dark, light, and system theme with CSS variables and runtime switching
- System notifications for transfer complete, peer paired, and peer online
- Auto-start on login for Linux, Windows, and macOS
- Install scripts (install.sh and install.ps1)
- IPC server stub on port 57321 for SynaptClip integration
- Application indexing on Linux, Windows, and macOS
- Substring search via tantivy regex queries
- Star syntax (*query*) for explicit contains search
### Changed
- Overlay dismisses on focus loss, matching SynaptClip

## [0.3.1] - 2026-06-03
### Added
- Single system tray icon shared with SynaptClip, hosted by whichever app launches first
- Automated release workflow
### Changed
- Synapt UI standardised to match SynaptClip visual style
### Fixed
- File indexer correctly populates SQLite and the tantivy index
- Search pipeline wired end-to-end so results appear in the overlay
- Tray icon uses the correct Synapt logo

## [0.3.0]
### Added
- Chunked file transfer with 64KB chunk size
- Transfer resume on reconnect
- Multi-file batch transfer with sequential streaming and per-file progress
- Transfer queue with in-memory state tracking and a queue panel in Settings
- macOS build with system tray and global hotkey

## [0.2.0]
### Added
- Local file search with tantivy full-text index
- Custom Trie with frequency weighting and autocompletion
- Custom Bloom filter as pre-filter gate in the search pipeline
- Jaro-Winkler and Levenshtein fuzzy matcher
- LRU cache for recent query results
- Overlay input modes: bare query, /folder, @device, and arithmetic calculator
- Remote search sends an encrypted query to a trusted peer
- Windows build
- README, Apache 2.0 license, and logo assets

## [0.1.0]
### Added
- Tauri project scaffold with React and TypeScript frontend
- UDP multicast peer discovery on 239.255.42.99:42099
- X25519 ECDH pairing ceremony with 8-digit code verification
- ChaCha20-Poly1305 encrypted sessions for all peer communication
- Basic TCP file transfer with length-prefixed framing
- SQLite schema with local device identity, trusted peers, and shared directories
- synapt-core shared types crate
- Platform detection for X11, Wayland GNOME, Wayland wlroots, Windows, and macOS
- System tray icon with show/hide
- Settings page with device name, trusted devices, and shared and indexed directories
