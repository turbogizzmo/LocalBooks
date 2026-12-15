# Rebrand: LocalBooks → Tillhouse

Decided 2026-11-11. Another desktop bookkeeping app was already selling under the LocalBooks name
(on sale by April 2026, before this project's first commit), and localbooks.com and localbooks.app
are taken. The name is now **Tillhouse**, the mark is **Keystone** (a capital T under a roof line),
and the palette is **Spruce & Brass**. The brand review with the evidence and the other options:
https://claude.ai/artifact/BHgvY6tz4kUG3QjL3UhBFo (private to the maintainer).

## What changed

- **Name in everything people read**: window title, menus (macOS takes the app menu's name from
  `productName`), About, dialogs, every screen string and error message, in-app Help, the user guide
  (`docs/guide/`), README, SECURITY.md, the tester site, the release name and notes, the MCP
  server's display title, the TXF export header, PDF producer/creator, the test email's subject and
  body, the authenticator-app label for new two-step enrollments, and HTTP user agents.
- **Product name** in `tauri.conf.json` (`productName`, window title, descriptions, the company
  file type's display name). Installer, bundle and release files are now named Tillhouse.
- **Icons**: `src-tauri/icons/icon.svg` is the source; every PNG, `icon.icns` and `icon.ico` were
  made from it with `npx tauri icon src-tauri/icons/icon.svg` (the android/ and ios/ folders it
  also writes are deleted). `site/icon.png` and `site/favicon.png` are scaled from `icon.png`.
  `src/components/BrandMark.jsx` draws the same mark in the sidebar and Open Window List.
- **Palette**: the values of the `qb` tokens in `tailwind.config.js` (the borrowed `#2ca01c` green
  and the greys and blue modelled on it are gone), the site's CSS variables, and the few colors
  written into components (charts, money bars, print styles, the list-order drop marker). The
  default accent of new invoice and estimate designs is spruce `#0b5d57`; saved designs keep theirs.
  Every text pair meets WCAG AA; the inline comment in `tailwind.config.js` has the ratios.

## Kept on purpose, so existing installs keep working

| Kept | Why |
|---|---|
| Bundle identifier `com.localbooks.desktop` | Names the data and log folders, the WebView storage, and the Windows install identity. Changing it strands settings and company-file locations. |
| `.localbooks` extension, `application/x-localbooks`, `com.localbooks.company-file` | Every existing company file and backup. A new extension, if ever, must keep opening these. |
| Updater endpoint and public key | Points at `turbogizzmo/LocalBooks` releases; installed copies find updates there. Since 0.17.2 `turbogizzmo/Tillhouse` is a second endpoint (the updater tries the next address when one fails), so the repo can be renamed once testers have that version. |
| Repo name `turbogizzmo/LocalBooks`, the tester-site URL, `rollback::REPO` and every GitHub link | Renaming the repo is a later step; GitHub redirects the old URLs when it happens. |
| Rust crate and binary `localbooks`, module names, `localbooks.exe` | Internal. The installer hook below relies on the executable name. |
| Migrations | Never edited (AGENTS.md rule 9). |
| Keychain / credential-store service names (`LocalBooks SMTP`, `LocalBooks SimpleFIN`, `LocalBooks offsite backup`, `LocalBooks audit trail`, `LocalBooks payout feeds`, `LocalBooks sign-in`, `LocalBooks report passwords`) | Saved passwords and keys are looked up by these. |
| The encrypted-file signature `b"LocalBooks file\x01"` (`file_cipher/vfs.rs`) | Part of the file format. |
| The QuickBooks SDK app name `LocalBooks` (`installed_qb/win.rs`) and the Help text that quotes QuickBooks' prompt | QuickBooks remembers which app it allowed by this name; changing it would make every user authorize again. |
| `PLACEHOLDER_COMPANY_NAME = "LocalBooks Ledger"` | Stored in existing company files and compared to tell an unnamed company. |
| The `qb` Tailwind token names and `qb-*` classes | About 6,000 uses; only the values changed. Renaming them is optional cleanup. |
| Error codes such as `RESTORE_NOT_LOCALBOOKS` | Codes the screens match on; only the message text after the colon changed. |
| Code comments, `docs/plans/`, `docs/testing/`, `docs/dev/`, e2e test comments, past CHANGELOG entries | Not shown to users; history stays as written. |
| The release-signing Keychain item name in `package.json` (`build:mac`) | A secret on the release Mac. |

## Upgrading an installed LocalBooks

- **Windows.** Tauri's installer keys the install folder, uninstall entry and shortcuts on the
  product name, so the first Tillhouse installer would otherwise install a second copy beside
  LocalBooks. `src-tauri/windows/hooks.nsh` (`NSIS_HOOK_POSTINSTALL`) removes the LocalBooks copy
  it replaces: `localbooks.exe`, its uninstaller and notices file, the folder if then empty, the
  Start menu and desktop shortcuts, and the `Uninstall\LocalBooks` and `Software\localbooks\LocalBooks`
  registry keys. App data is keyed on the identifier and is not touched.
- **macOS.** The updater replaces the bundle where it is, so an updated copy is still named
  `LocalBooks.app` until it next starts. From 0.16.2, on launch and before any window, a bundle
  named `LocalBooks.app` renames itself to `Tillhouse.app` beside it and restarts from there
  (`src-tauri/src/mac_app_name.rs`). It leaves things as they are if `Tillhouse.app` already
  exists there or the folder can't be written. A fresh download is `Tillhouse.app`; data is keyed
  on the identifier either way.
- **Linux.** The package name follows the product name (`local-books` → `tillhouse`). The `.deb`
  conflicts with and replaces `local-books`; the `.rpm` obsoletes it. The AppImage updates in place.

**Proved on every release, not by hand.** The release check (`.github/workflows/release-check.yml`,
step **Installer upgrade**, `docs/testing/release-check.md`) runs when the first Tillhouse version
is published as a pre-release, before it can reach testers, and on each release after. It installs
the previous release, applies the new one the way tauri-plugin-updater 2.14.1 does, and checks:

- [ ] **Windows (NSIS):** previous `-setup.exe /S`, then the new `-setup.exe /P /UPDATE` (the
      updater's arguments for installMode `passive`: `config.rs` `nsis_args`, `updater.rs`
      `updater_parameters`; it also passes `/R /ARGS`, which only relaunches the app). Exactly one
      uninstall entry, Tillhouse; the LocalBooks entry, install folder, `Software\localbooks\LocalBooks`
      key and Start menu shortcut gone; the Tillhouse shortcut present.
- [ ] **Linux:** `dpkg -i` of the new `.deb` over `local-books` leaves `tillhouse` installed and
      `local-books` removed; `rpm -U` of the new `.rpm` does the same through Obsoletes.
- [ ] **macOS:** the new `.app.tar.gz` swapped into the old bundle's path. Tauri's updater keeps the
      running bundle's path (`updater.rs`: `extract_path_from_executable`, then `swap_bundle` or
      `replace_bundle` on `self.extract_path`), so an updated copy stays at `LocalBooks.app` and
      shows Tillhouse; the check asserts it launches from there. A second step puts the new build
      at `LocalBooks.app` and launches it: it must rename itself to `Tillhouse.app` and keep running.
- [ ] **Everywhere:** the `com.localbooks.desktop` data folder keeps every file, and the upgraded app
      opens each seeded company with `--check-file` with unchanged balances.

The `.msi` and the AppImage are not covered: the `.msi` is not what the updater installs on
Windows (it uses the `-setup.exe`), and the AppImage is replaced as one file at its own path.
A pull request that changes the release check runs it against the newest release, whose previous
release has the same name, so the rename itself is first exercised by the Tillhouse pre-release.

## Later

- Rename the GitHub repo (update `rollback::REPO`, the updater endpoint as a second entry first,
  and the GitHub links). The site already moved to https://tillhouse.app (`docs/dev/website.md`).
- Optionally rename the `qb` Tailwind tokens.
