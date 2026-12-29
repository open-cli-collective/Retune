# Retune code-review agents

These reviewers are repo-local enforcement for Retune's architecture and
implementation boundaries. Keep this catalog on main: review agents are
trusted from the base branch, so a pull request cannot weaken the reviewers
used to inspect itself. The bootstrap pull request cannot use trusted
base-branch agents; validate this catalog locally before merging it.

| Agent | Scope |
|---|---|
| architecture/seams | Retune ownership, dependency direction, provider isolation, persistence, playback authority, and YAGNI |
| rust/implementation-tests | Rust correctness, concurrency, resources, persistence, playback generations, and behavioral/hermetic tests |
| tauri/config-ipc | Tauri configuration, capabilities, commands/events, WebView inputs, DTOs, and release configuration |
| security/credential-boundary | Spotify and Last.fm authentication, token stores, redaction, separation, and cleanup |
| frontend/view-state | React state/effects, stale async results, navigation/playback independence, accessibility, and UI regression tests |
| frontend/performance | WebView work before feedback, subscriptions, client requests, rendering and idle activity |
| rust/performance | Backend work per action, contention, allocation lifetime, playback, platform differences and incremental persistence |
| docs/accuracy | Documentation, agent instructions, reviewer prompts and screenshots: false claims, failing instructions, duplicated facts, private data |
| i18n/new-language | A new language in either player: untranslated texts, regional tags, plurals, menus, fonts and line breaks that no test checks |
| build/ci-release | Workflows, actions, scripts, packaging and build configuration: release safety, credentials, and checks that stop checking |

`cr` withholds its approval when a changed file matches no reviewer, so every
tracked file needs one. `node scripts/check-docs.mjs` fails when a file has
none. Rules that a script can check belong in a script, not in a prompt.

The selector can choose either performance reviewer for ordinary features
and fixes. Keep explicit patterns for files directly under src alongside nested
patterns. The CLI's internal `/**/` requires an intervening directory. Use the
[scorecard](../../docs/performance/scorecard.md) to understand prior experiments.
For example, a client requesting the entire queue on each edit belongs to
frontend/performance. A server building the entire queue to return one page
belongs to rust/performance. Report the cause once.

Validate discovery locally with
`cr agents list --profile <profile> --agents-dir .codereview/agents`.

The catalog is adapted from the YakShed source at commit
edcbf1392152bd2c1e66dfa8dbe05ff5942217f6. Prompts are Retune-specific and
should return no findings when their own invariants are satisfied.

