# Simplify application and project settings

**Status:** implemented after approval
**Touches:** `AGENTS.md` §§7, 14–16, 20–22, 24–26; app settings, project settings, command-stage cards, settings navigation, and transient disclosure state
**Estimate:** 8–12 h, including manual verification
**Backend impact:** none; retain every persisted field, validation rule, secure-key command, safety guard, context rule, and project command

---

## 1. Objective

Make DevLoop settings understandable to a client who wants to configure the product once and start working, without removing the advanced controls required by the product specification.

The default experience should answer only:

1. Which AI provider and model should DevLoop use?
2. What is the maximum repair/spend allowed?
3. What commands should this project run?
4. Which files may the model see?

Everything else remains available through clearly labelled Advanced disclosures. This is a presentation simplification only: backend settings, security guards, command semantics, credential storage, context protections, and the Apply gate do not change.

---

## 2. Binding decisions

| # | Decision | Outcome |
| --- | --- | --- |
| S1 | Do not remove or rename persisted fields. | Existing SQLite settings and project rows continue to round-trip unchanged. |
| S2 | Do not add a provider field to persistence. | The UI derives `OpenAI`, `Mistral`, or `Custom` from `providerBaseUrl`; it writes the existing base URL and transport fields. |
| S3 | Known providers configure transport automatically. | OpenAI maps to `https://api.openai.com/v1` with `auto`; Mistral maps to `https://api.mistral.ai/v1` with `chat_completions`; Custom reveals base URL and transport. |
| S4 | Do not hardcode a model as the only choice. | Keep provider model-list loading and free-text fallback. Changing provider does not silently overwrite a chosen model. |
| S5 | App Provider uses one primary Save action. | Save existing provider fields and, when a new key was entered, store it through the existing credential command. Clear key stays explicit and separate. Partial failure is reported accurately. |
| S6 | Agentic retrieval stays enabled by default but remains configurable. | Move the toggle under Provider Advanced; do not remove it because compatible endpoints may need proactive fallback. |
| S7 | Web search stays visible. | It affects external retrieval and cost, so the user should make the choice directly. |
| S8 | Preserve the specification's tiered limits. | The required Basic controls remain in Safety & budgets; the large numeric guard set stays collapsed under Advanced safeguards. Simplify labels and explanatory text rather than deleting safeguards. |
| S9 | Project settings use three visible sections. | `General`, `Automation`, and `Files & privacy`; keep existing internal keys where that minimizes churn. The separate Danger navigation item is removed. |
| S10 | Archive moves to the bottom of General. | It remains confirmed, still archives only, and never touches the project folder. |
| S11 | Each automation stage shows only Enabled and Command by default. | Working directory, shell, timeout, readiness, and environment variables move under a per-stage Advanced options disclosure. |
| S12 | Built-in deny patterns stay enforced but are not listed by default. | Show a protection count and a disclosure to inspect built-ins. Custom deny patterns remain directly manageable. |
| S13 | Do not add dependencies, migrations, IPC commands, tests, or capabilities. | Reuse the current React, Zustand, and shadcn/Radix components. |

---

## 3. Target information architecture

```text
App Settings
├── AI Provider
│   ├── Provider: OpenAI | Mistral | Custom
│   ├── API key
│   ├── Model
│   ├── Web search
│   └── Advanced: base URL, transport, agentic retrieval
├── Safety & budgets
│   ├── Repair attempts
│   ├── Run budget
│   ├── Daily budget
│   ├── Repair behavior required by §20
│   └── Advanced safeguards
└── About
    ├── Version
    └── Diagnostics: Tauri, data path, launches, price table

Project Settings
├── General
│   ├── Name, folder, app URL, Git status
│   ├── Additional instructions (collapsed)
│   └── Archive project
├── Automation
│   ├── Build: enabled + command + Advanced options
│   ├── Start: enabled + command + Advanced options
│   └── Test: enabled + command + Advanced options
└── Files & privacy
    ├── Automatic discovery
    ├── Exclusions
    └── Secret protection: count + custom patterns + built-in disclosure
```

---

## 4. Work breakdown

### W1 — Simplify app settings navigation and provider · 3–4 h

- Keep the existing internal app section keys but relabel:
  - `Provider` → `AI Provider`
  - `Limits` → `Safety & budgets`
  - `About` unchanged.
- Add a frontend-only provider preset selector:
  - derive preset from normalized base URL;
  - OpenAI and Mistral apply the mappings in S3;
  - Custom preserves/reveals editable base URL and transport;
  - when switching from a known preset to Custom, seed the current endpoint instead of blanking it.
- Default provider view shows provider, API key, model, and web search.
- Put Base URL, Transport, and Agentic project retrieval in a collapsed Advanced section.
- Replace the three provider footer actions with:
  - secondary `Clear API key` when a key exists;
  - one primary `Save` action.
- Save semantics:
  1. validate required endpoint/model presentation state;
  2. save the existing Settings object;
  3. if the key field is non-empty, call the existing secure key command;
  4. clear the key input only after key storage succeeds;
  5. show specific settings/key errors without claiming full success.
- Keep model list loading and manual model entry fallback.
- Replace implementation language such as `Responses API` in the default view with user language; technical terms remain Advanced.

### W2 — Simplify safety and About · 1–2 h

- Change page copy from internal-spec language to concise user outcomes.
- Keep the required Basic limit fields and repair behavior, but visually group them:
  - Spending: run and daily budget;
  - Repairs: maximum attempts, confirm each repair, stop repeated errors.
- Rename the Advanced toggle to `Advanced safeguards` and summarize it as timeouts, context, retrieval, and retention.
- Keep every numeric guard and existing validation/reset behavior.
- About shows app version first.
- Move Tauri version, launch count, data directory, price table source/count into a collapsed Diagnostics block.
- Do not add destructive data-reset or folder-deletion actions.

### W3 — Simplify project navigation and General · 1–2 h

- Show only three navigation items:
  - General
  - Automation (existing `commands` key)
  - Files & privacy (existing `context` key)
- Remove Danger from the visible section list; do not remove archive behavior.
- In General:
  - retain Name, read-only Folder with Open action, App URL, and Git status;
  - move project instructions into a collapsed `Additional instructions` disclosure;
  - move Archive project to a separated bottom section with the existing two-step confirmation;
  - use `Remove from DevLoop` in explanatory text where useful, while the stored operation remains archive.
- Ensure an old/transient `danger` target safely resolves to General instead of rendering an unreachable page.
- Preserve one dirty-tracked Save for project fields and commands.

### W4 — Progressive disclosure for automation and privacy · 2–3 h

- Refactor `CommandSection` so the default card contains:
  - stage label and detected-suggestion source;
  - Enabled switch;
  - command input;
  - collapsed `Advanced options` control.
- Advanced options contain the unchanged working directory, shell, timeout, start readiness fields, and environment-variable editor.
- Do not run, parse, rewrite, or validate commands differently.
- Files & privacy:
  - keep discovery toggle and exclusions visible;
  - split deny rules into built-in and custom;
  - show `N built-in protections active` by default;
  - list built-in patterns only after an explicit disclosure;
  - keep custom patterns and remove actions visible;
  - retain immediate persistence of context rules and clearly label that behavior if needed.

### W5 — Verification · 1 h

- Run:
  - `pnpm typecheck`
  - `pnpm lint`
  - `cargo fmt --all --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `pnpm build`
- Do not add tests; `AGENTS.md` §24 prohibits them.
- Run `pnpm tauri dev` and manually verify the walkthrough below.

---

## 5. Expected files

Primary edits:

```text
src/components/settings/AppSettingsWindow.tsx
src/components/settings/ProjectSettingsWindow.tsx
src/components/settings/CommandsSection.tsx
src/store/useLayoutStore.ts
```

Possible small presentation edit:

```text
src/components/settings/SettingsShell.tsx
```

Do not edit Rust, migrations, Tauri configuration/capabilities, provider transport code, model calls, Runner guards, or context enforcement.

---

## 6. Manual acceptance walkthrough

1. Open App Settings with no key. Confirm the default view asks for provider, key, model, and web-search choice without showing transport jargon.
2. Select OpenAI. Confirm the existing base URL/transport state becomes canonical OpenAI settings.
3. Select Mistral. Confirm the base URL becomes `https://api.mistral.ai/v1` and transport becomes Chat Completions; model remains user-selectable.
4. Select Custom. Confirm Base URL and Transport become available under Advanced and save correctly.
5. Enter a key and provider settings, click one Save action, close/reopen, and confirm non-secret settings persist and key status says stored without revealing the key.
6. Clear the key and confirm it is removed from the credential store.
7. Open Safety & budgets. Confirm primary spending/repair choices are understandable and every existing advanced guard remains available after expansion.
8. Open About. Confirm version is immediate and technical diagnostics are collapsed.
9. Open Project Settings. Confirm only General, Automation, and Files & privacy appear.
10. Confirm General retains name/folder/app URL/Git, Additional instructions expands, and Archive is at the bottom with confirmation.
11. Confirm each Build/Start/Test card initially shows only Enabled and Command; expand Advanced options and verify every original field remains editable.
12. Confirm detected command suggestions still pre-fill and require Save.
13. Confirm Files & privacy keeps discovery and exclusions visible, custom deny patterns manageable, and built-in deny rules hidden only visually—not removed.
14. Close with unsaved edits and confirm the discard warning remains.
15. Restart DevLoop and confirm saved settings, commands, context rules, and provider behavior are unchanged.

---

## 7. Definition of done

- A normal user can configure provider/key/model and project commands without seeing transport, timeout, token, shell, or denylist internals.
- All previously configurable settings remain reachable under Advanced disclosures.
- Known provider selection is a UI convenience over existing base URL/transport fields, not a new backend abstraction.
- Secure key storage remains independent of SQLite and never returns the key to the frontend.
- Build/start/test commands retain identical persisted values and execution semantics.
- Built-in secret protections remain unconditional and immutable.
- Project archive remains confirmed and never deletes files.
- No backend behavior, migration, dependency, test, or security invariant changes.
- Required checks pass and the manual walkthrough is completed.
