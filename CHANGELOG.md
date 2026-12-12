# Changelog

Versions follow SemVer. The detailed history is in the table at the end of [MODE_D_EMPLOI.md](MODE_D_EMPLOI.md) (French) and [MODE_D_EMPLOI.en.md](MODE_D_EMPLOI.en.md).

## 1.0.12
- Optional automatic vault backup (Settings → "Automatic backup"): copies the encrypted vault file to a folder of your choice, with an adjustable number of copies and interval, and a final copy on lock and on exit. Disabled by default.
- Keyboard accessibility: focus stays inside modal dialogs and the command palette; the main menu is fully keyboard-driven (arrows, Home, End, Tab, Escape). The settings dialog is now simply titled "Settings".
- Errors that used to be silent (event emission, audit writes) are now logged as warnings, without secrets.
- Security and dependencies: `p521` 0.14.1 (RUSTSEC-2026-0662), `serde` 1.0.230 and `pin-project-lite` 0.2.19 replace yanked versions. Release builds now publish a provenance attestation and an SBOM.
- Internal: no `unwrap()` left in production code; large modules split without behavior change.

## 1.0.11
- Language picker on the vault creation and unlock screens: choose the interface language (fr, en, it, de, es, pt) from the very first start. The choice is saved in the vault settings, so it also applies to the native terminal windows.
- Removed the import from a proprietary third-party (Windows) tool; supported imports are `~/.ssh/config` and Remmina.
- Documentation cleaned up (README introduction, architecture and user guide).

## 1.0.10
- Terminal: dark blue (ANSI 4/12, e.g. `ls` directories) is now violet, readable on the dark background.

## 1.0.9
- Settings → Known hosts: new "Clear all" button. It empties only HarakaTS's own file and keeps a `known_hosts.BAK` backup. `~/.ssh/known_hosts` is never touched.

## 1.0.8
- Removed the latency indicator (its ping could freeze sessions on non-OpenSSH servers).

## 1.0.7
- Fixed a ~30 s freeze of every session caused by a global lock held during a network call.

## 1.0.6
- Toast feedback after save/validate buttons.

## 1.0.5
- Fixed a reconnect deadlock (empty terminal after closing and reopening a session).

## 1.0.4
- Clearer authentication errors, with the methods tried and the methods the server offers.
- Automatic password prompt when the configured methods fail.
- The terminal-following hook is injected only on OpenSSH servers, so MikroTik, Cisco and similar CLIs are left alone.

## 1.0.0 – 1.0.3
- First stable release: encrypted portable vault, SSH/SFTP, native VTE terminal in tabs, tunnels, macros, multi-exec, remote editing, six UI languages, `.deb` and `.rpm` packages.
- 1.0.2: security hardening (known_hosts fail-closed, lighter dependency set).
