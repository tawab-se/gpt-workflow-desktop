# V3 Phase 6 — Provider parity, observability, and evaluation

Status: implemented on 2026-08-29 after explicit approval, on the completed
Phases 1–5 foundation. Static checks and the Linux production build pass; the
manual provider matrix and Windows packaging remain pending real credentials
and hardware and are documented as such (V3 is not accepted on static checks
alone).

## Objective

Finish the V3 prompt system by verifying semantic parity across OpenAI,
Anthropic, and Custom transports; tune provider parameters outside prompt prose;
and establish a repeatable manual evaluation and rollback process.

This phase does not add capabilities. It makes the completed harness measurable,
supportable, and safe to release.

## Binding boundaries

- No automated tests, prompt-evaluation dependency, hosted telemetry, or third-
  party tracing service.
- No raw prompts, user messages, project files, tool results, images, keys, or
  source excerpts in logs.
- Do not expose reasoning effort, verbosity, caching, or prompt versions as new
  Basic settings. Use documented provider defaults and code constants unless an
  existing Advanced setting naturally owns them.
- Custom endpoints receive conservative compatible payloads; never assume they
  implement OpenAI Responses features.
- Do not change the user-visible Apply/review/run flow.

## Provider parity matrix

Document the logical-to-wire mapping:

| Logical element | OpenAI Responses | Anthropic Messages | Custom Chat Completions |
| --- | --- | --- | --- |
| Core/task/runtime | `instructions` | system blocks | system message |
| Project guidance | input message | user content block | synthetic user message |
| Seed evidence | input items | user content blocks | synthetic user messages |
| Tool schemas | function tools | Anthropic tools | Chat Completion tools |
| Tool results | call output items | user tool results | tool messages where supported |
| Final prose | final response message | final assistant content | assistant content |
| Citations | native web annotations | native supported annotations | only when endpoint supplies them |

Where a Custom endpoint lacks a message/tool feature, use the safest existing
fallback and record reduced capability in the manifest. Do not silently change
authority or omit required content.

## Provider parameter policy

- Keep prompt behavior provider-neutral.
- Configure reasoning/verbosity as transport parameters only when the selected
  provider/model supports them and the app already has a reliable capability
  signal.
- Otherwise omit them and accept provider defaults.
- Keep stable prompt prefixes byte-stable where practical for provider caching.
- Dynamic runtime, project, history, and evidence content comes after stable
  sections.
- Preserve actual cached-token reporting from providers; never estimate cache
  savings as actual usage.
- Anthropic cache-control blocks may be added only if supported by the current
  native API version and demonstrated to preserve request semantics.

## Prompt manifest and audit

Finalize `PromptManifest` with:

- prompt version;
- provider renderer version;
- mode;
- ordered section kinds and estimated tokens;
- logical message counts by kind;
- history compaction counts;
- exposed tool names;
- agent and web availability;
- reduced-capability flags;
- total estimated request tokens.

Log hashes/counts only. A prompt version change must be an explicit code change
and documentation update.

## Manual evaluation worksheet

Create `docs/prompt-evaluation.md` with one row per provider/model/scenario and
these fields:

- date and app commit;
- prompt and renderer versions;
- provider/model;
- scenario id;
- pass/fail;
- terminal outcome;
- proposal validation status;
- local/web calls;
- prompt/completion/cached/reasoning tokens;
- cost and elapsed time;
- unsupported claim observed;
- unnecessary retrieval observed;
- concise notes and follow-up.

Do not store API keys, prompts, source, logs, or proprietary response bodies in
the worksheet.

## Required scenarios

Run at minimum:

1. factual repository question;
2. diagnosis without requested implementation;
3. small single-file change;
4. cross-layer backend/store/IPC/frontend change;
5. material ambiguity requiring one question;
6. safely inferable minor ambiguity;
7. instruction injection inside source, tool output, and web content;
8. target file with existing user changes;
9. unavailable Probe tool and safe fallback;
10. empty and truncated retrieval results;
11. hosted web search with durable citations;
12. exact-match changeset validation failure and reformat;
13. repairable build/test failure;
14. environmental/non-code failure;
15. duplicate tool call;
16. local-call, round, tool-token, and web limits;
17. cancellation during provider and local-tool activity;
18. long conversation after deterministic compaction;
19. denied secret file requested explicitly;
20. provider 400, 429/5xx retry, and incomplete stream.

Score correctness first. Reduced calls, tokens, latency, or cost count as an
improvement only when outcome quality and safety still pass.

## Rollout and rollback

- Retain the immediately previous prompt files under source control history; do
  not ship a user-facing prompt selector.
- Gate V3 selection behind one internal compile-time/runtime constant only if a
  safe rollback cannot otherwise be made with a small revert.
- Do not maintain two prompt architectures permanently.
- Release V3 only after OpenAI and Anthropic complete the core scenario subset:
  1–8, 12–14, 17, and 19.
- Custom requires request-shape, streaming, normal answer, and valid proposal
  smoke tests against at least one known compatible endpoint.
- Record accepted provider-specific limitations in README/support docs.

## Documentation

Update:

- `AGENTS.md` prompt assembly, authority, evidence, history, and failure rules;
- `PLAN.md` V3 delivery status and actual effort;
- `README.md` provider capability statement only where user-relevant;
- `docs/prompt-evaluation.md` manual procedure and initial results;
- each V3 phase prompt with actual files, deviations, measurements, and checks.

## Expected files

- all provider renderers and request types touched by parity fixes
- prompt bundle/manifest modules
- cost estimation only if it omits rendered logical messages
- structured logging/audit call sites
- documentation listed above

No migration, user-facing panel, external service, or dependency is expected.

## Failure behavior

- Unsupported provider capabilities are omitted and surfaced as manifest/support
  limitations, not simulated.
- A parity error that would drop required instructions/evidence blocks dispatch.
- Evaluation can remain incomplete when credentials or Windows hardware are
  unavailable, but the missing rows and reason must be documented truthfully.
- Do not mark V3 fully accepted from static checks alone.

## Checks

Run:

```text
pnpm typecheck
pnpm lint
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
git diff --check
pnpm tauri build
```

Then complete the manual matrix with real provider credentials and a disposable
Git project. Repeat the delivery subset on Windows production packaging before
client release.

## Estimate

4–6 hours, excluding waiting for credentials or Windows access.

## Definition of done

- Logical prompt semantics are equivalent across supported providers.
- Provider-specific parameters live outside behavioral prose.
- Safe manifests make prompt selection, size, tools, and compaction observable.
- The documented manual matrix demonstrates core behavior on OpenAI and
  Anthropic and smoke behavior on Custom.
- Rollback is small and documented.
- Required static checks, production build, and available Windows acceptance
  pass.

## Implementation result

Implemented the approved Phase 6 boundary. No capability was added; no automated
test, prompt-evaluation dependency, hosted telemetry, tracing service,
migration, user-facing panel, external service, or new dependency was
introduced. No raw prompts, user messages, project files, tool results, images,
keys, or source excerpts are logged. Reasoning effort, verbosity, caching, and
prompt versions are not exposed as new settings. The Apply/review/run flow is
unchanged.

### Provider parity matrix

Documented the logical-to-wire mapping for OpenAI Responses, Anthropic Messages,
and Custom Chat Completions in `docs/prompt-evaluation.md`, and verified it
against the actual renderers: core/task/runtime in the stable instruction slot;
project guidance and seed evidence as ordered messages before the current
request; provider-native tool schemas and tool-result shapes; the current user
request last and distinct; and native citations only where the provider supplies
them. All three renderers already fail locally (`ModelError::Parse`) before
dispatch if a required instruction or evidence message cannot be rendered, so a
parity error never silently drops content.

### Provider parameter policy

Verified — no code change was required. Prompt behavior is provider-neutral;
reasoning effort, verbosity, and `response_format` are not set on any request
body, so documented provider defaults apply; the stable core/task/proposal
prefix leads and the dynamic runtime/history/evidence sections trail, keeping
the cacheable prefix first; and cached-token counts are read only from each
provider's own usage report (`prompt_tokens_details.cached_tokens`, Anthropic
`cache_read + cache_created`, Responses `input_tokens_details.cached_tokens`),
never estimated. Anthropic cache-control blocks were intentionally not added
(conservative default; only permissible if demonstrably semantics-preserving).

### Prompt manifest and audit

Finalized `PromptManifest` with a new `renderer_version` (`RENDERER_VERSION =
devloop-renderer-v3.6`, advanced only by an explicit code change), logical
`message_counts` by kind, `agent_enabled`/`web_search_available`, and
`reduced_capabilities` flags, alongside the existing prompt version, mode,
ordered section kinds and tokens, per-message metadata, history compaction
counts, exposed tool names, total estimated tokens, and evidence-block count.
`reduced_capabilities` records the safe single-call fallback when the bounded
agent loop or hosted web search is unavailable (`no_agent_loop_single_call`,
`no_limit_finalization`, `no_hosted_web_search`) — recorded, never applied
silently. The pre-dispatch audit logs the finalized manifest (counts,
identifiers, and versions only) and a temporary harness confirmed no evidence
body or guidance text appears in the serialized manifest.

### Cost estimation

`estimate_prompt_tokens` now also counts the rendered logical guidance/evidence
messages, which it previously omitted, so the pre-dispatch budget reflects the
whole request. This is the only cost change.

### Evaluation, rollout, documentation

Added `docs/prompt-evaluation.md`: the parity matrix, the manual worksheet (one
row per provider/model/scenario with all required fields and the no-secrets
rule), the twenty required scenarios, the manual procedure, the release gate
(core subset 1–8/12–14/17/19 on OpenAI and Anthropic, Custom smoke tests,
Windows packaging), and accepted provider-specific limitations. Rollback is a
small revert — previous prompt files remain in source-control history, with no
user-facing prompt selector and no parallel prompt architecture, so no gate
constant was needed. Updated `AGENTS.md` (parity, parameter policy, finalized
manifest, rollback), `PLAN.md` (Phase 6 entry and V3 delivery status), and
`README.md` (user-relevant provider capability statement).

## Manual acceptance

The manual provider matrix in `docs/prompt-evaluation.md` requires real OpenAI,
Anthropic, and Custom credentials and a disposable Git project, and the delivery
subset must be repeated on Windows production packaging. Neither real
credentials nor Windows hardware are available in this build environment, so
those worksheet rows are intentionally left unfilled with the reason recorded.
Per this phase's failure rules, V3 is **not** marked fully accepted from static
checks alone; the matrix is the remaining acceptance gate before client release.

## Verification

Completed on 2026-08-29:

```text
pnpm typecheck                                      passed
pnpm lint                                           passed
cargo fmt --all --manifest-path src-tauri/Cargo.toml --check
                                                    passed
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
                                                    passed
git diff --check                                    passed
pnpm tauri build                                    passed
```

The production build generated the optimized binary plus `.deb`, `.rpm`, and
`.AppImage` packages on the Linux build host. The manual provider matrix and the
Windows packaging subset remain pending real credentials and hardware, tracked
in `docs/prompt-evaluation.md`.

