# OpenAI, Anthropic, and Custom provider selection

**Status:** implemented
**Objective:** make OpenAI and Anthropic first-class providers, retain one OpenAI-compatible Custom provider, and replace model free text with a dropdown.

## Product behavior

The Provider settings page has one simple sequence:

1. Choose **OpenAI**, **Anthropic**, or **Custom**.
2. Store the API key for that provider.
3. Choose a model from a dropdown.
4. Save.

Rules:

- OpenAI is the default for fresh installations.
- Anthropic is a native Messages API integration, not an OpenAI-compatibility shim.
- Custom means an OpenAI-compatible endpoint and exposes Base URL and API compatibility controls.
- Mistral is no longer a dedicated preset; its endpoint remains usable through Custom.
- The model control is always a dropdown. Do not fall back to an editable text field.
- OpenAI and Anthropic start with short bundled recommended lists and merge in models returned by their `/v1/models` endpoints after a key is stored.
- Custom has no guessed models. It enables the model dropdown after its endpoint's `/models` request succeeds.
- A compact **Refresh models** action reloads the selected provider's list. A failure preserves existing bundled/cached choices and displays the provider error.

Initial recommended choices, verified against current provider documentation:

- OpenAI: `gpt-5.6` as the default, with `gpt-5.4` as a compatibility choice.
- Anthropic: `claude-sonnet-5` as the default, with `claude-opus-5` and `claude-haiku-4-5`.

The fetched list remains authoritative and can add newer model IDs without an app release.

## Provider identity and persisted settings

1. Add an explicit persisted provider identifier:
   - `openai`
   - `anthropic`
   - `custom`
2. Keep `provider_base_url`, `model`, and `provider_transport`:
   - OpenAI base URL is managed as `https://api.openai.com/v1` and transport is Responses.
   - Anthropic base URL is managed as `https://api.anthropic.com/v1` and transport is Anthropic Messages.
   - Custom keeps the editable base URL and `auto | responses | chat_completions` compatibility selector.
3. Extend the Rust `Settings` type, TypeScript mirror, validation, read/write logic, IPC JSON, logging metadata, and documentation together.
4. Backward compatibility:
   - existing OpenAI URL becomes `openai`;
   - every other existing URL, including Mistral, becomes `custom`;
   - keep the existing model and key under the OpenAI account unless the user deliberately configures another provider.
5. The settings store is key/value, so add the provider key without a schema migration unless inspection proves one is required.

## Secret storage

- Use separate fixed keyring accounts: `openai`, `anthropic`, and `custom`.
- Update `set_api_key`, `has_api_key`, and `clear_api_key` IPC commands to accept a validated provider identifier.
- Reject every account value outside the three-item allowlist before touching the credential store.
- Never return a key to the frontend or move it through SQLite/logs.
- Switching providers queries only that provider's key status; it must not overwrite or clear another provider's key.

## Model listing

- Change `list_models` IPC to accept the provider identifier and base URL.
- OpenAI and Custom:
  - `GET {base_url}/models`;
  - bearer authentication;
  - parse OpenAI-compatible `{ data: [{ id }] }` responses.
- Anthropic:
  - `GET https://api.anthropic.com/v1/models`;
  - `x-api-key` authentication;
  - required `anthropic-version: 2023-06-01` header;
  - parse and sort returned model IDs.
- Deduplicate bundled and fetched model choices and keep the selected value if it remains available.
- For a first-time Custom setup, provide one explicit **Save key and load models** action. Model selection stays disabled until loading succeeds; do not reintroduce free text.

## Anthropic provider adapter

Add `src-tauri/src/model/anthropic.rs` implementing the existing provider boundary and Anthropic's wire format directly:

- `POST /v1/messages` with `x-api-key`, `anthropic-version: 2023-06-01`, `model`, `max_tokens`, `system`, `messages`, `tools`, `tool_choice`, and `stream: true`.
- Parse SSE events including `message_start`, `content_block_start`, `content_block_delta`, `content_block_stop`, `message_delta`, and `message_stop`.
- Stream `text_delta` content through the existing `Sink`.
- Assemble `tool_use` IDs, names, and partial JSON inputs only after their blocks complete.
- Map Anthropic input/output/cache usage to DevLoop's `Usage` fields.
- Surface Anthropic's own error message and apply the existing retry policy only to 429/5xx responses.
- Preserve cancellation behavior.

## Agentic retrieval and web search

Anthropic must support the same bounded user experience as OpenAI:

- Convert DevLoop local tool schemas to Anthropic custom-tool definitions.
- Execute local `project_search`, `read_files`, and terminal `propose_changeset` calls through the existing guarded Context/Agent code; do not duplicate path or budget guards.
- Return tool results as Anthropic `tool_result` content blocks and continue the bounded round loop.
- When web search is enabled, add Anthropic's hosted tool definition using the documented `web_search_20260318` type, `name: web_search`, and the remaining `max_uses` allowance.
- Parse web-search activity and citation deltas into the existing agent activity/citation surfaces.
- Count all provider rounds and web calls against the existing hard ceilings.
- Custom endpoints use Responses agent tools only when the selected compatibility mode supports them; otherwise retain the existing proactive local-discovery fallback notice.

Refactor the agent orchestrator only enough to select an OpenAI Responses or Anthropic Messages round transport. Context selection, tool execution, auditing, budgets, and the changeset Apply gate remain provider-independent.

## Dispatch and accounting

- Select the provider adapter from the persisted provider identifier in normal turns, reformat turns, and repair turns.
- Remove hardcoded `openai` usage-event labels; record `openai`, `anthropic`, or `custom` correctly for every call.
- Keep actual provider-reported token accounting and show `unpriced` when the bundled price table has no matching provider/model entry.
- Include provider and model in model-call audit metadata without logging credentials.

## Settings UI

- Replace the existing `OpenAI | Mistral | Custom endpoint` dropdown with `OpenAI | Anthropic | Custom`.
- Replace the conditional model input/select with one select control.
- Provider selection immediately updates managed endpoint, default model choices, provider-specific key status, and web-search availability copy.
- Use provider-appropriate key placeholders without validating secret prefixes.
- Keep Custom endpoint/compatibility under the existing Advanced disclosure.
- Keep the UI compact: no provider cards, connection wizard, capability matrix, or per-model configuration.

## Documentation updates

Update `AGENTS.md`, `PLAN.md`, `README.md`, and `ARCHITECTURE.md` to replace the one-provider launch decision with:

- OpenAI and Anthropic are first-class providers.
- Custom is OpenAI-compatible.
- each provider has an isolated keyring account;
- model selection is dropdown-only with bundled defaults plus provider discovery.

## Constraints

- No SDK dependency: continue using `reqwest` and the existing SSE stack.
- No agent CLI, cloud backend, account system, telemetry, or plugin architecture.
- No API key in SQLite, frontend-readable state, logs, exports, or child-process environments.
- No file writes without the explicit Apply click.
- No automatic execution beyond the existing configured build/start/test commands.
- No tests or new test dependencies.

## Verification

- `pnpm typecheck`
- `pnpm lint`
- `pnpm build`
- `cargo fmt --all --check`
- `cargo clippy --all-targets -- -D warnings`
- Manual provider walkthrough:
  - OpenAI key/model selection, streaming, local tools, hosted web search, usage, proposal;
  - Anthropic key/model selection, streaming, local tools, hosted web search/citations, usage, proposal;
  - Custom endpoint key/model discovery and compatibility fallback;
  - switching providers preserves independent keys;
  - Reject leaves files untouched and Apply remains the only write path.

## Acceptance criteria

- Provider dropdown contains only OpenAI, Anthropic, and Custom.
- Model is always selected from a dropdown.
- OpenAI and Anthropic both stream chat and can complete the bounded retrieval-to-changeset flow.
- Hosted web search uses each provider's native tool format.
- Custom continues to support OpenAI-compatible endpoints.
- Credentials are isolated per provider.
- Usage events and errors identify the correct provider.
- Existing projects, conversations, settings, budgets, and Apply behavior remain intact.
