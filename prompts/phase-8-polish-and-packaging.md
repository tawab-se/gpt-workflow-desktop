# Phase 8 — Polish and packaging

**Status:** planned
**Spec:** `AGENTS.md` §1, §20 (empty/loading/error states; visual identity), §21, §22 (capabilities, CSP), §23 (the whole section), §24 (`pnpm tauri build`, `pnpm verify:sidecar`), §26 · `PLAN.md` §7 Phase 8, §5 (OpenCovibe WiX config), decisions 5, 8, 10, 11, risks R9, R12, R13, milestone M6, §11 steps 1, 2, 16
**Budget:** 10 h (PLAN §7; 14 h less the 4 h freed by decision 11)
**Exit (PLAN §7):** clean-machine install and uninstall; every view has an empty, loading, and error state.
**Depends on:** Phases 0–7 (everything ships)

Code signing (PLAN §7, 4 h) and the documentation/handover line (12 h) are separate budget lines and are not in this prompt; this phase makes the build signable and documents where the certificate goes.

---

## 1. Decisions made here

| # | Decision | Why |
| --- | --- | --- |
| H1 | **WiX MSI**, per-user install scope (`installMode: "currentUser"` equivalent — no elevation), one target only: `bundle.targets = ["msi"]` on Windows. The OpenCovibe configuration (PLAN §5, Apache-2.0) is the starting point for the WiX fragment; attribution in `NOTICE`. | §23 "ship one, consistently", "must not require administrator rights"; PLAN §7 names MSI. |
| H2 | WebView2 via the **embedded bootstrapper** (`webviewInstallMode: { type: "embedBootstrapper" }`), ~1.8 MB, so a machine with no WebView2 and no network at install time still completes. | §23 "evergreen bootstrapper"; risk R12. The download bootstrapper is smaller but fails offline; the fixed-runtime option is 150 MB and contradicts "lightweight". |
| H3 | Uninstall **retains** `%APPDATA%/DevLoop`. The optional data removal is a documented manual step in the README, not an uninstaller checkbox. | §23 allows either; a custom WiX dialog is ~3 h of the budget for a checkbox that deletes a database. Retained-by-default is the safe reading; PLAN §11 step 16 says "retained unless removal is chosen" and choosing is documented. Recorded so the client can ask for the checkbox later. |
| H4 | The Probe sidecar ships as `bundle.externalBin` (Phase 6 F1) and `beforeBuildCommand` runs `pnpm verify:sidecar` first — a build with a wrong or missing binary **fails**, it does not ship without discovery. | §23 "pinned to an exact version and verified by SHA-256 at build time". |
| H5 | A real **CSP** replaces `"csp": null`: `default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self'; connect-src 'self' ipc: http://ipc.localhost`. `'unsafe-inline'` for styles only, because Shiki and `streamdown` emit inline style attributes. Capabilities stay at `core:default`, `opener:default`, `dialog:default` — nothing broader (§22). | §22 minimum capabilities; Tauri's CSP is the frontend's only outbound boundary. Verified by exercising every view with the CSP on, since a blocked asset is a silent blank. |
| H6 | **State audit**: one table in this file (section 5) listing every view and its empty / loading / error state, ticked during implementation. Missing states are added; no view is exempt. | §20: "a view that can be empty and has no empty state is incomplete". The table is the checklist and the evidence. |
| H7 | **First run**: with no project, the centre column's existing empty state is the guide; with a project but no key, a one-line banner above the Composer ("Add an API key to start") opens Settings; with a key but no model, the model list loads on the Provider tab automatically. No wizard, no tour. | §1 and §20's single-screen concept; the shell already has the right empty states, so first run is ordering and copy, not new surfaces. |
| H8 | Installer metadata: `productName` DevLoop, `identifier` `com.tawab.devloop` (decision 8), `publisher` from `tauri.conf.json`, `copyright`, semantic `version` bumped to `1.0.0` for the first delivery, the icon set regenerated from one 1024 px source via `pnpm tauri icon`. | §23 "version, publisher, and icon". |
| H9 | **Signing is wired but optional**: `bundle.windows.certificateThumbprint`, `digestAlgorithm: sha256`, `timestampUrl` are read from environment variables so the CI/dev machine without a certificate still builds an unsigned MSI; the README documents SmartScreen behaviour for the unsigned case (§23, decision 5, risk R13). | Decision 5: the client supplies the certificate; the 4 h signing line is separate. |
| H10 | Acceptance is run on the **Windows machine** (decision 10) from the built MSI, following PLAN §11 steps 1, 2, 16 here and the rest across the earlier phases' verification sections. Nothing in this phase is accepted from the Linux build. | Only Windows is built, tested, and delivered (§3). |

---

## 2. Work items

### W1 — Installer, WebView2, sidecar bundling · 3 h

`tauri.conf.json`: `bundle.targets`, `bundle.windows.wix` (fragment from OpenCovibe adapted: per-user scope, upgrade code fixed, `ARPNOMODIFY`, retained data), `webviewInstallMode` (H2), `externalBin` + `resources` checked, `beforeBuildCommand` (H4), metadata (H8), signing env plumbing (H9). `pnpm tauri build` on Windows produces `DevLoop_1.0.0_x64_en-US.msi`; size recorded (expect 20–27 MB — R9, stated in the README).

### W2 — State audit and fixes · 3 h

Walk the H6 table (section 5): Rail (no projects / loading / load error), Rail conversations (none / loading / error), Centre (no project / no conversation / loading / send error), Transcript (empty / loading / stream error), ChangesetCard (loading / load error / invalid), StageTracker (no steps yet / output loading / step failed), Files tab (no pins / preview loading / discovery unavailable / withheld), Diff tab (none / loading / error), Runs tab (none / loading / error), Logs tab (none / loading / error), Settings Provider (no key / model list loading / list failed → free text), Settings Limits (validation error), AddProjectDialog (folder pick cancelled / not a directory / inspection error), ProjectSettingsSheet (commands loading / save error), RevertDialog (in flight / error). Each missing state is added with the existing `EmptyState` and the section-20 copy rules (word first, colour second).

### W3 — First run · 1.5 h

H7's banner and ordering; the Provider tab auto-loads the model list when a key is present and the model is empty; `Settings` opens to Provider when reached from the banner. Keyboard shortcut `Ctrl+,` already opens Settings (Phase 0).

### W4 — CSP and capabilities · 1 h

H5. Every view exercised with the CSP on, in `pnpm tauri dev` and in the built app; the Tauri dev console shows no CSP violation. `capabilities/default.json` reviewed against the plugins actually used.

### W5 — NOTICE, README, icons · 1.5 h

`NOTICE`: Probe (Apache-2.0, tag), LiteLLM (MIT), OpenCovibe WiX config (Apache-2.0), `react-diff-viewer-continued` (MIT), `streamdown` (Apache-2.0), `shiki` (MIT), shadcn/Radix (MIT), Geist (OFL-1.1), Aider (Apache-2.0 — approach attribution for the edit format, PLAN §5). `README.md`: prerequisites (Rust, Node, pnpm, WebView2 dev, WiX toolset), `pnpm install`, `pnpm tauri dev`, `pnpm verify:sidecar`, `pnpm tauri build`, the signing step and SmartScreen note (H9), data directory and manual removal (H3), refreshing prices (Phase 7), bumping the sidecar pin (Phase 6). Icons per H8. `ARCHITECTURE.md` final pass; `PLAN.md` §7 Phase 8 delivered; this file's section 6.

---

## 3. Out of scope

Code signing itself (separate 4 h line — H9 wires it). The recorded walkthrough and handover document (documentation line). macOS/Linux bundles (§3). An uninstaller data-removal checkbox (H3). Auto-update (§3: no cloud backend). Telemetry of any kind (§5).

---

## 4. Verification

1. Checks: typecheck, lint, fmt, clippy, `pnpm verify:sidecar`, `pnpm tauri build` (full bundle) on Windows.
2. **Clean machine** (PLAN §11 step 1): a fresh Windows 10 1809+ VM without WebView2; run the MSI as a standard user — no UAC prompt; app launches; `%APPDATA%\DevLoop\devloop.db` created; the sidecar is present under the install dir and `pnpm verify:sidecar`'s SHA matches the shipped file.
3. **Key never on disk** (PLAN §11 step 2): enter a key; it appears in Credential Manager under `DevLoop`; `findstr /s /i "<key prefix>" %APPDATA%\DevLoop\*` and a SQLite dump both find nothing.
4. **Uninstall** (PLAN §11 step 16): Add/Remove Programs → uninstall; install dir gone; `%APPDATA%\DevLoop` retained; reinstall picks up the same projects and conversations; manual removal per the README leaves nothing.
5. **State audit**: the H6 table fully ticked, each state screenshotted on Windows.
6. **CSP**: every view and action (streaming, diff highlighting, dialogs, export save dialog, Open App) works with no console violation.
7. **First run**: no project → the guide; add a project, no key → the banner; add a key → model list populates; send works.
8. **Unsigned build**: SmartScreen's warning appears exactly as the README describes; with `TAURI_SIGNING_*` set, `signtool verify /pa` passes on the MSI.
9. `NOTICE` and `README.md` complete per W5; MSI size recorded in the README.

## 5. State audit table

| View | Empty | Loading | Error |
| --- | --- | --- | --- |
| Rail — projects | ☐ | ☐ | ☐ |
| Rail — conversations | ☐ | ☐ | ☐ |
| Centre — no project / no conversation | ☐ | ☐ | ☐ |
| Transcript | ☐ | ☐ | ☐ |
| ChangesetCard | ☐ | ☐ | ☐ |
| StageTracker | ☐ | ☐ | ☐ |
| Files tab | ☐ | ☐ | ☐ |
| Diff tab | ☐ | ☐ | ☐ |
| Runs tab | ☐ | ☐ | ☐ |
| Logs tab | ☐ | ☐ | ☐ |
| Settings — Provider | ☐ | ☐ | ☐ |
| Settings — Limits | — | ☐ | ☐ |
| AddProjectDialog | — | ☐ | ☐ |
| ProjectSettingsSheet | ☐ | ☐ | ☐ |
| RevertDialog | — | ☐ | ☐ |

---

## 6. Deviations and what was actually run

*(Filled in after implementation, per `AGENTS.md` §2.)*

Expected in advance:

- Uninstall data-removal is documented, not a checkbox (H3) — §23 permits either; recorded as the cheaper reading.
- `'unsafe-inline'` for `style-src` only (H5) — required by Shiki/`streamdown`; scripts stay strict.
- Signing plumbing reads environment variables (H9) — the certificate itself is the client's (decision 5).
- Version bumped to `1.0.0` (H8) — the first delivered build.
