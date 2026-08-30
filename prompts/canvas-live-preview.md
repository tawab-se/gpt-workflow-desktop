# Canvas — live preview of the running project

Status: proposed — requires explicit approval before implementation.

## Objective

Show the user's running web project inside DevLoop, beside the chat, so a change
can be discussed, applied, and seen without leaving the app. Opening the site in
an external browser becomes a deliberate final check rather than a step in every
iteration.

The canvas is a view of a server the user already runs. It renders the project's
configured app URL in an `<iframe>`, gives that frame a small toolbar, and gets
out of the way when closed.

## Binding boundaries

- The canvas **displays** a page. It does not automate a browser, take
  screenshots, or read the framed document's DOM. AGENTS.md section 3 places
  those out of scope, and nothing in this feature approaches them.
- No new Tauri capability or permission. An `<iframe>` is web content, not IPC.
  The main window keeps `core:default` and `opener:default` only.
- No change to the Apply gate, the run loop, checkpoints, or revert.
- The model gains no new tool, no new authority, and no awareness of the canvas.
- No new npm or Cargo dependency.
- No migration. New persisted settings are `ui_*` rows in the existing key/value
  `settings` table, which is what that table is for.
- Dark theme only, existing tokens, status never by colour alone (section 20).

## Preconditions

Two defects were fixed in commit `e29244a` and this work assumes them:
`PANEL_WIDTH_MAX`/`PANEL_WIDTH_DEFAULT` and `PANEL_TABS` now agree between
`src/lib/constants.ts` and `src-tauri/src/constants.rs`. Any constant added by
this feature must be added to **both** files with identical values, or
`update_settings` will reject the layout and silently stop persisting it.

---

## Step 1 — Backend: persist the canvas layout

`UiSettings` is mirrored by hand in five places. All five must change together
or the new fields are dropped on the round trip without an error.

### 1.1 `src-tauri/src/constants.rs`

Add beside the existing width constants:

```rust
pub const CANVAS_WIDTH_DEFAULT: i64 = 720;
pub const CANVAS_WIDTH_MIN: i64 = 360;
pub const CANVAS_WIDTH_MAX: i64 = 1600;
```

### 1.2 `src-tauri/src/store/settings.rs`

Add the row keys beside the other `ui_*` keys:

```rust
const KEY_UI_CANVAS_OPEN: &str = "ui_canvas_open";
const KEY_UI_CANVAS_WIDTH: &str = "ui_canvas_width";
```

Add both fields to `UiSettings` and to its `Default`:

```rust
pub canvas_open: bool,
pub canvas_width: i64,
```

```rust
canvas_open: false,
canvas_width: CANVAS_WIDTH_DEFAULT,
```

Read them in `settings::get` and write them in `settings::update`, following the
existing pattern exactly (`bool_to_str` for the flag, `to_string()` for the
width). Import the new constants.

### 1.3 `src-tauri/src/ipc/settings.rs`

Add the range check beside the rail and panel checks:

```rust
if !(CANVAS_WIDTH_MIN..=CANVAS_WIDTH_MAX).contains(&ui.canvas_width) {
    return Err(IpcError::InvalidInput(format!(
        "The canvas width must be between {CANVAS_WIDTH_MIN} and {CANVAS_WIDTH_MAX} pixels."
    )));
}
```

### 1.4 Verify

`cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`. Both must
pass before continuing.

---

## Step 2 — Backend: a reachability check for the app URL

The frontend cannot tell whether a dev server is up: a cross-origin iframe fires
`load` even for a 404, and its `contentWindow.location` cannot be read. The check
therefore belongs in Rust, which already depends on `reqwest`.

### 2.1 `src-tauri/src/ipc/open.rs`

Add one command beside `open_app_url`, reusing that module's existing
`is_http_url` validator:

```rust
/// Whether the project's app URL currently answers. The canvas cannot learn
/// this from an iframe: a cross-origin frame reports `load` even for a 404 and
/// its location cannot be read. Any HTTP response means something is serving;
/// a transport error means nothing is.
#[tauri::command]
pub async fn check_app_url(url: String) -> Result<bool, IpcError> {
    let url = url.trim().to_owned();
    if !is_http_url(&url) {
        return Err(IpcError::InvalidInput(
            "Only http:// and https:// addresses can be checked.".into(),
        ));
    }
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
        .map_err(|error| IpcError::InvalidInput(error.to_string()))?;
    Ok(client.get(&url).send().await.is_ok())
}
```

Do not log the result — an address being down is a normal condition, and
section 18 keeps the log meaningful.

### 2.2 `src-tauri/src/lib.rs`

Register `check_app_url` in `tauri::generate_handler![…]` beside `open_app_url`.

### 2.3 Verify

`cargo clippy --all-targets -- -D warnings` passes.

---

## Step 3 — Frontend: mirror the settings and constants

### 3.1 `src/lib/constants.ts`

```ts
export const CANVAS_WIDTH_DEFAULT = 720;
export const CANVAS_WIDTH_MIN = 360;
export const CANVAS_WIDTH_MAX = 1600;
```

These must equal the Rust values exactly.

### 3.2 `src/lib/ipc.ts`

Add both fields to `UiSettings`:

```ts
canvasOpen: boolean;
canvasWidth: number;
```

Add the command binding beside `openAppUrl`:

```ts
export async function checkAppUrl(url: string): Promise<boolean> {
  return await invoke<boolean>("check_app_url", { url });
}
```

### 3.3 Verify

`pnpm typecheck` passes.

---

## Step 4 — Frontend: canvas state in the layout store

`src/store/useLayoutStore.ts`. Follow the persisted-field pattern precisely: a
field is only durable if it appears in the interface, the defaults, `hydrate`,
and `snapshot`. Missing `snapshot` means it silently never saves.

Add to `LayoutState`:

```ts
canvasOpen: boolean;
canvasWidth: number;
toggleCanvas: () => void;
closeCanvas: () => void;
setCanvasWidth: (width: number) => void;
```

Add the defaults (`canvasOpen: false`, `canvasWidth: CANVAS_WIDTH_DEFAULT`), read
both in `hydrate` with plain `set`, and return both from `snapshot`.

Actions:

```ts
toggleCanvas: () => {
  const canvasOpen = !get().canvasOpen;
  // The window's 900 px minimum cannot hold the rail, chat, inspector and
  // canvas at once. Opening the canvas closes the inspector so the chat keeps
  // its width; closing the canvas leaves the inspector as the user left it.
  if (canvasOpen) set({ inspectorExpanded: false });
  update(canvasOpen ? { canvasOpen, panelOpen: false } : { canvasOpen });
},
closeCanvas: () => update({ canvasOpen: false }),
setCanvasWidth: (canvasWidth) => {
  if (canvasWidth === get().canvasWidth) return;
  update({ canvasWidth });
},
```

`togglePanel` and `openInspector` must close the canvas when they open the
inspector, for the same reason:

```ts
// in togglePanel, when panelOpen becomes true, and in openInspector:
canvasOpen: false,
```

---

## Step 5 — Frontend: the canvas component

New file `src/components/canvas/CanvasPanel.tsx`.

### 5.1 What it renders

A header bar and a frame area, matching `SidePanel`'s header exactly
(`bg-inspector-toolbar border-border flex h-11 shrink-0 items-center border-b px-3`,
title on the left, `ml-auto flex items-center gap-0.5` action cluster).

Header contents, left to right: the title `Preview`, the app URL as muted
truncated text, then a single action — close. The close button copies
`SidePanel`'s pattern verbatim: `X` icon,
`variant="ghost" size="icon" className="text-muted-foreground size-7"`, with both
`aria-label` and `title` set to `Close preview`.

The preview is desktop only, confirmed with the client: the frame fills the pane
and there are no device-width presets.

There is deliberately no reload button and no open-in-browser button in this
header. The client's brief is "just meant to be a preview screen" with the
explicit goal to "avoid over engineering"; navigation controls were not approved
and are still open for discussion. Opening the real browser already has one home,
the top bar's `Open in browser` button, and duplicating it here would give the
same action two places to live.

### 5.2 URL safety

`appUrl` is free-form user input and is never validated on the frontend. An
iframe `src` never reaches the Rust validator, so a `javascript:` value would
execute inside DevLoop's own webview. Validate before use, mirroring
`is_http_url`'s split-on-`://` semantics rather than a `startsWith`:

```ts
function isHttpUrl(url: string): boolean {
  const [scheme, rest] = url.split("://");
  return rest !== undefined && rest.length > 0
    && (scheme.toLowerCase() === "http" || scheme.toLowerCase() === "https");
}
```

Anything failing this renders the invalid-URL empty state and never reaches the
iframe.

### 5.3 The iframe

```tsx
<iframe
  src={url}
  title="Project preview"
  className="block h-full w-full border-0 bg-white"
  onLoad={() => setLoading(false)}
/>
```

Notes that must hold:

- **No `sandbox` attribute.** The frame is cross-origin (`localhost:PORT` versus
  `tauri.localhost`), so the browser already isolates it, and Tauri ≥2.0.0-beta.20
  prevents iframes reaching IPC. A sandbox would break fonts, storage and popups
  in the user's own app for no gain here.
- `onLoad` clears the loading state only. It is not proof of health — it fires for
  404s too. Health comes from Step 2.
- The frame fills the pane. Resizing the pane resizes the framed viewport, so
  the site's own media queries respond to the pane width.

### 5.4 The address check

Call `ipc.checkAppUrl(url)` once when the pane opens and whenever the app URL
changes. Store the result as `reachable: boolean | null` (`null` while the first
check is in flight). Its only job is to tell an honest story when the dev server
is not running, instead of showing a blank white frame.

There is no polling interval and no `run:complete` subscription. Both were built
and then removed as over-engineering under the client's brief. The `Try again`
button on the unreachable state re-runs the same single check, which is the
user-driven recovery path and costs nothing while idle.

### 5.5 Refresh behaviour

Nothing in the app reloads the frame. Vite HMR and Next Fast Refresh already
update the page in place on a change and preserve state a reload would destroy,
so an automatic reload would be a regression rather than a feature. If a user
ever needs a hard reload, closing and reopening the pane remounts the iframe.

### 5.6 The four required states (section 20)

Each uses the existing `EmptyState` component:

| Condition | Title | Description | Action |
|---|---|---|---|
| No app URL configured | `No app URL set` | `Add the address your project serves on, and the preview will show it here.` | Button → `openProjectSettings(project.id, "general")` |
| URL present but invalid | `That app URL cannot be shown` | `The preview only opens http:// and https:// addresses.` | Button → project settings |
| Not reachable | `Nothing is running at that address` | `Start the project, or apply a change and let the run start it for you.` | `Try again` button → re-check |
| Reachable, frame loading | — | Inline `Loading preview…` over the frame area, not a full replacement | — |

---

## Step 6 — Frontend: mount the canvas in the shell

`src/components/layout/AppShell.tsx`.

Read the new state and add a width ref beside the existing two:

```ts
const canvasOpen = useLayoutStore((s) => s.canvasOpen);
const canvasWidth = useLayoutStore((s) => s.canvasWidth);
const setCanvasWidth = useLayoutStore((s) => s.setCanvasWidth);
const canvasPx = useRef(canvasWidth);
```

Commit it in the existing single commit point:

```ts
onLayoutChanged={(_layout, meta) => {
  if (meta.isUserInteraction) {
    setWidths(Math.round(railPx.current), Math.round(panelPx.current));
    setCanvasWidth(Math.round(canvasPx.current));
  }
}}
```

Insert the pane **after** the centre panel and **before** the inspector pane,
using the handle-then-panel sibling pattern:

```tsx
{canvasOpen && <ResizableHandle />}
{canvasOpen && (
  <ResizablePanel
    id="canvas"
    defaultSize={canvasWidth}
    minSize={CANVAS_WIDTH_MIN}
    maxSize={CANVAS_WIDTH_MAX}
    onResize={(size) => {
      canvasPx.current = size.inPixels;
    }}
  >
    <CanvasPanel />
  </ResizablePanel>
)}
```

Because Step 4 makes the canvas and inspector mutually exclusive, the three
visible minimums stay `180 + 320 + 360 = 860`, still under the window's 900 px
minimum. That invariant is stated in AppShell's own doc comment and must remain
true.

---

## Step 7 — Frontend: the toggle and the demoted external button

`src/components/layout/TopBar.tsx`.

In the `ml-auto` action cluster, immediately before the existing Open App button,
add a canvas toggle using the file's own local `IconButton` helper so the tooltip
and hint match:

```tsx
<IconButton
  icon={AppWindow}
  label={canvasOpen ? "Close canvas" : "Open canvas"}
  hint="Ctrl+E"
  onClick={toggleCanvas}
/>
```

Import `AppWindow` from `lucide-react`. Read `canvasOpen` and `toggleCanvas` from
the layout store.

Demote the external button as the client asked: keep it, change its label from
`Open App` to `Preview`, and make it `variant="outline"` so the canvas is the
primary path and the browser is the deliberate final check. Its behaviour,
`canOpenApp` condition and `ipc.openAppUrl` call are unchanged.

Add the shortcut to `src/hooks/useShortcuts.ts` in the one table that owns them.
`e` is unused; `b`, `.`, `1`–`5`, `n` and `,` are taken.

---

## Step 8 — Configuration that must not change

Two settings in `src-tauri/tauri.conf.json` keep the preview working. Neither is
edited by this feature; both are stated so a later change does not break it
silently.

- **`app.security.csp` stays `null`.** No CSP is emitted, so nothing blocks
  framing. If a CSP is ever introduced it must include
  `frame-src http://localhost:* http://127.0.0.1:*`, since `default-src 'self'`
  alone would block the frame.
- **`useHttpsScheme` must remain unset/false.** Tauri v2 serves Windows from
  `http://tauri.localhost`, so framing `http://localhost:PORT` is http → http.
  Enabling the https scheme re-introduces a mixed-content block and breaks the
  canvas on Windows specifically.

Neither Vite nor Next sets `X-Frame-Options` or a framing CSP in dev, so a normal
project frames cleanly. A project that adds its own security headers is the one
case that will not, which the unreachable state already communicates honestly.

---

## Expected files

- `src-tauri/src/constants.rs`
- `src-tauri/src/store/settings.rs`
- `src-tauri/src/ipc/settings.rs`
- `src-tauri/src/ipc/open.rs`
- `src-tauri/src/lib.rs`
- `src/lib/constants.ts`
- `src/lib/ipc.ts`
- `src/store/useLayoutStore.ts`
- `src/components/canvas/CanvasPanel.tsx` (new)
- `src/components/layout/AppShell.tsx`
- `src/components/layout/TopBar.tsx`
- `src/hooks/useShortcuts.ts`
- `AGENTS.md`, `PLAN.md`, `README.md`

No migration. No new dependency. No new capability.

## Failure behaviour

- An app URL that is missing, malformed, or not `http`/`https` renders the
  matching empty state and never reaches the iframe.
- An unreachable address renders the unreachable state with a `Try again`
  button, which re-runs the check once the server has been started.
- A health-check transport error is a plain `false`, never an error banner —
  the address being down is a normal condition, not a fault.
- A framed page that refuses to be framed still fires `load`; the frame appears
  blank and the user has the top bar's `Open in browser` button as the honest
  fallback.
- Closing the preview unmounts the iframe, which stops the framed app's timers
  and sockets. Nothing about the run or the dev server is affected.

## Manual acceptance

1. With no app URL set, the preview shows the no-URL state and its button opens
   project settings at the General section.
2. With an app URL set but nothing running, it shows the unreachable state;
   starting the dev server and pressing `Try again` clears it.
3. With the project running, the site renders, is scrollable, and is clickable.
4. Typing in a form inside the preview, then applying a change through chat,
   leaves the typed value intact — HMR updated the page rather than reloading it.
5. A change to a file visibly updates the preview on its own, with no reload.
6. Dragging the preview narrower changes the site's own layout, proving the
   frame's width is the framed viewport.
7. Opening the preview closes the inspector; opening the inspector closes the
   preview; the chat is never below its 320 px minimum and never hidden.
9. Canvas width survives a restart. So does its open/closed state.
10. Ctrl+E toggles the canvas.
11. The `Preview` button still opens the system browser and is unchanged
    otherwise.
12. Widening the inspector to its maximum and selecting the Usage tab still
    persists across a restart, confirming the layout regression stays fixed.
13. With DevTools open on the canvas, the framed page shows no console error
    originating from DevLoop, and `invoke` is not reachable from the frame.

Run `pnpm typecheck`, `pnpm lint`, `cargo fmt --all --check`,
`cargo clippy --all-targets -- -D warnings`, `git diff --check`, and
`pnpm tauri build`. Then repeat items 1 to 12 on Windows against the packaged
build, because the parent origin differs there from development.

## Estimate

6–9 hours, excluding the Windows verification pass.

## Definition of done

- The running project renders beside the chat and updates as changes are applied.
- Opening the browser is a deliberate check, not part of the loop.
- The preview has an empty, loading, and error state for every condition it can
  be in, and never claims a page is healthy on the strength of `onLoad`.
- Layout state persists, and the preview never squeezes the chat below its floor.
- No new dependency, capability, migration, or model authority.
- The static checks and the production build pass, and the Windows pass is
  recorded here with its result.
