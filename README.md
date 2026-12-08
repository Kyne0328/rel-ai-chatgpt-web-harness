<p align="center">
  <img src="electron/build/icon.png" alt="Rel.AI logo" width="112" />
</p>

<h1 align="center">Rel.AI — ChatGPT Web Harness</h1>

<p align="center">
  <strong>Turn normal ChatGPT Web into a local development agent without replacing ChatGPT.</strong><br />
  Rel.AI is the local agency/runtime harness around ChatGPT: it supplies repository tools, task state, validation, Git, skills and memory, observability, and opt-in computer control while ChatGPT remains the model, conversation, and reasoning host.
</p>

<p align="center">
  <a href="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases"><strong>Download Rel.AI</strong></a>
  · <a href="docs/ONE_CLICK_SETUP.md">Set up</a>
  · <a href="docs/CONNECTING_TO_CHATGPT.md">Connect ChatGPT</a>
  · <a href="#how-relai-works">How it works</a>
  · <a href="#frequently-asked-questions">FAQ</a>
</p>

<p align="center">
  <a href="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/workflows/ci.yml"><img src="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/workflows/ci.yml/badge.svg" alt="CI status" /></a>
  <a href="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/workflows/pages.yml"><img src="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/actions/workflows/pages.yml/badge.svg" alt="Deploy Website to GitHub Pages status" /></a>
  <a href="https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases"><img src="https://img.shields.io/github/v/release/Kyne0328/rel-ai-chatgpt-web-harness?display_name=tag&style=flat-square" alt="Latest Rel.AI MCP release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Kyne0328/rel-ai-chatgpt-web-harness?style=flat-square" alt="Apache License 2.0" /></a>
  <img src="https://img.shields.io/badge/desktop-Windows%20%7C%20macOS%20%7C%20Linux-informational?style=flat-square" alt="Windows, macOS, and Linux" />
  <img src="https://img.shields.io/badge/MCP-2026--07--28-7c3aed?style=flat-square" alt="MCP 2026-07-28" />
</p>

<p align="center">
  Created and maintained by <a href="https://github.com/Kyne0328"><strong>Kyne</strong></a>.
</p>

---

> [!WARNING]
> **Use Rel.AI MCP only on repositories, systems, and services you own or are authorized to access.** Rel.AI can read and modify files, execute project commands, and perform Git actions when requested. You are responsible for complying with applicable third-party terms, policies, and laws. The project authors and maintainers are not responsible for consequences resulting from misuse. Use at your own risk.

> [!IMPORTANT]
> **Official release binaries are built and published by this repository's GitHub Actions release workflow from the source commit used for the release.** The release workflow also produces SHA-256 checksums and GitHub build-provenance and SBOM attestations for supported artifacts, so releases can be checked against the public source and CI/CD pipeline. You can also use DeepWiki to explore and ask questions about the codebase: [Ask DeepWiki](https://deepwiki.com/Kyne0328/rel-ai-chatgpt-web-harness) [![Ask DeepWiki](https://deepwiki.com/badge.svg)](https://deepwiki.com/Kyne0328/rel-ai-chatgpt-web-harness)

Rel.AI is a **local agency/runtime harness for ChatGPT Web**. You keep the normal ChatGPT conversation and model behavior, while Rel.AI supplies the durable local environment that turns that conversation into controlled repository and computer work.

Instead of copying files into chat or moving every repository task into a separate coding product, you can ask ChatGPT to inspect a project, make focused edits, run the relevant checks, review the result, and use Git without giving it open-ended access to your machine.

**Your repositories stay on your computer. You choose which projects ChatGPT can use. Publishing happens only when you ask.**

<p align="center">
  <img src="docs/images/relai-overview.png" alt="Current Rel.AI MCP desktop Overview showing ChatGPT local coding activity" width="900" />
</p>

<details>
<summary><strong>More current app screenshots</strong></summary>

### Projects

![Current Rel.AI MCP Projects view](docs/images/relai-projects.png)

### Activity

![Current Rel.AI MCP Activity view](docs/images/relai-activity.png)

</details>

## What is Rel.AI?

Rel.AI is a **ChatGPT Web harness**. ChatGPT provides the model, conversation, hidden reasoning, and product-side context. Rel.AI provides the local agency layer around it: repository access, task/session state, validation, Git, managed processes, skills and memory, observability, desktop lifecycle, and opt-in computer control.

Model Context Protocol (MCP) is the primary tool transport between ChatGPT and Rel.AI. It is an important protocol boundary, but it is not the full product architecture.

With a configured workspace, ChatGPT can use Rel.AI to:

- find and read relevant files without dumping an entire repository into the conversation;
- search text, symbols, references, imports, related files, and project structure;
- edit existing files or create focused multi-file changes;
- run commands, tests, linters, builds, development servers, and other project tools;
- inspect changes and verify that the current code actually satisfies the task;
- manage long-running local processes such as dev servers and watchers;
- review task-scoped diffs and Git state;
- commit or push changes only when explicitly requested;
- preserve task continuity, validation evidence, and saved project context across tool calls; and
- use explicit opt-in host computer control when a task genuinely requires desktop interaction.

Rel.AI is **not** a hosted development machine, a new AI model, or a replacement ChatGPT runtime. It is the local harness around ChatGPT for the projects and capabilities you explicitly enable.

## Why use Rel.AI?

Rel.AI is for developers who want to use the normal ChatGPT Web experience as a practical coding workflow for local projects.

### Keep coding inside ChatGPT Web

You can stay in the same ChatGPT conversation you already use for planning, debugging, explaining code, and making decisions. Rel.AI adds the repository actions needed to turn that conversation into real local work.

### Keep project access narrow

ChatGPT can work only inside folders you add as Rel.AI workspaces. Repository access is resolved locally from a workspace alias instead of exposing arbitrary filesystem paths.

### Keep changes tied to one task

Each objective gets a work session. Reads, edits, commands, checks, review, recovery, and completion stay associated with that task instead of becoming an unstructured stream of unrelated tool calls.

### Verify the result, not just the command

A successful command is not automatically treated as proof that the task is done. Rel.AI tracks what changed and uses task-appropriate checks so completion can be based on the current code rather than a stale success message.

### Keep Git publishing separate

Editing code does not automatically commit, push, reset, clean, or rewrite repository history. Git publishing stays a separate action and happens only when requested.

## Quick start

Rel.AI uses one supported ChatGPT transport: **OpenAI Secure MCP Tunnel**. One Rel.AI desktop can run multiple independent tunnel connections so several ChatGPT accounts can reach the same local MCP service and configured workspaces.

1. **Download Rel.AI MCP** from the [GitHub Releases page](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases). Desktop packages are built for Windows, macOS, and Linux.
2. **Create an OpenAI Secure MCP Tunnel** for the computer running Rel.AI and create the runtime API key required by the tunnel.
3. **Open Rel.AI and finish first-run setup.** Enter the first tunnel ID and runtime API key. Rel.AI stores runtime keys with Electron `safeStorage` and manages the bundled tunnel clients.
4. **Add a workspace.** Choose a repository folder and assign a short alias such as `myapp`.
5. **Connect ChatGPT.** Add or reconnect Rel.AI MCP using ChatGPT's **Tunnel** connection option, choose the matching Secure MCP Tunnel, and use **No authentication** for the ChatGPT-side connection.
6. **Optional: connect another ChatGPT account.** In **Settings → Connection → Additional ChatGPT tunnels**, add that account's own Tunnel ID and runtime API key. Each account keeps its own OpenAI tunnel while all tunnel clients forward to the same local Rel.AI service.
7. **Ask ChatGPT to use the workspace alias.** Rel.AI resolves the real path locally.

For the complete walkthrough, see [One-click setup](docs/ONE_CLICK_SETUP.md) and [Connecting to ChatGPT](docs/CONNECTING_TO_CHATGPT.md).

A safe first request is read-only:

```text
Use Rel.AI MCP with workspace "myapp". Start one work session, inspect the project, and explain the relevant parts before changing anything.
```

Then move into an implementation request:

```text
Use Rel.AI MCP with workspace "myapp". Implement this change, run the relevant checks, review what changed, and do not commit or push unless I ask.
```

### Goal and Loop from chat

Goal Mode (including Loop) is **unstable**. Its account controls are hidden in **Settings → Application → Developer options**. Unlock Developer options by clicking the **Build** value in **Settings → About** five times within 2.5 seconds. If ChatGPT asks you to accept file materialization, accept it promptly; delayed acceptance may prevent conversation linking or task continuation.

Start either mode in the same ChatGPT conversation:

- `/goal Finish the repair and verify the affected tests` works toward a finite, evidence-backed outcome.
- `/loop Review the queue and handle the next eligible item` keeps working within that brief until you stop it. Finishing an iteration records a milestone instead of ending the loop.
- `/goal status` or `/loop status` reports the current state.
- `/goal pause`, `/goal resume`, and `/goal stop` control the linked run. The same controls work with `/loop`.

New chat commands use adaptive evaluation. Existing fixed-continuation records remain compatible. There is no lifetime continuation-count or elapsed-time cap; the continuation count is a status counter. Both modes still wait or pause for missing permissions, authentication, rate limits, unresolved sends, repeated helper failures, or no meaningful progress. Stop takes precedence over an in-flight evaluation, and resuming preserves accepted-send and iteration counts and uncertain-send receipts. Rel.AI must be running with the correct authenticated conversation linked.

Commands must be user-authored at the start of a message. Quoted examples, assistant text, tool output, and another conversation do not authorize a run. An assistant saying “done” or “tests passed” is not verification evidence.

The automated Goal/Loop tests use isolated state and browser/helper fixtures. A passing local suite does not establish live ChatGPT account acceptance; live prompts, authentication changes, and service restarts are separate checks.

## How Rel.AI works

```text
You describe the goal in ChatGPT
              │
              ▼
           Understand
   find the relevant project context
              │
              ▼
             Edit
      make focused local changes
              │
              ▼
              Run
 commands, tests, builds, or local apps
              │
              ▼
             Check
 verify the latest code and task result
              │
              ▼
            Review
 inspect task-owned changes and evidence
              │
              ▼
           Publish
      commit or push only when asked
```

Rel.AI keeps track of what existed before the task and what the current task changed. A repository does not have to begin perfectly clean for Rel.AI to reason about task-owned work.

### Connection path

```text
ChatGPT Web
    │
    ▼
OpenAI Secure MCP Tunnel
    │
    ▼
bundled tunnel-client
    │  Authorization: Bearer <local secret>
    ▼
127.0.0.1:<port>/mcp
    │
    ▼
Rel.AI MCP
    │
    ▼
configured workspace → files / Git / commands / checks
```

The tunnel runtime API key is used by the bundled tunnel client to operate the configured OpenAI tunnel. The separate Rel.AI bearer token protects the loopback tunnel-client-to-MCP hop and is not the credential you enter in ChatGPT.

Rel.AI pins the full tunnel-client 0.0.18 distribution. It retains API-key authentication and benefits from upstream startup-discovery retries and response-upload diagnostics; optional AWS workload identity and Harpoon HTTP templates are not enabled by Rel.AI. It automatically reports optional MCP response timing to the tunnel service; this measures downstream transport, MCP work, SDK processing, and backpressure, rather than server execution alone. Managed tunnels explicitly enable W3C trace-context forwarding through MCP request metadata. Rel.AI uses it when HTTP trace context is absent, forwards no metadata baggage, and exports spans only while diagnostic telemetry is enabled. Before rolling back to an older client, remove the trace-forwarding flag from its launch configuration.

A reconnect restores transport. It does not rewrite repository history or pretend an interrupted mutation completed successfully.

## Local repository tools

### Repository search and code intelligence

Rel.AI helps ChatGPT narrow down a project before reading large amounts of source code.

- **Repository snapshots** surface structure, manifests, detected checks, and project hints.
- **Bounded reads** target specific files and line ranges.
- **Text search** covers tracked and untracked workspace files.
- **Code intelligence** follows symbols, references, calls, imports, related files, affected tests, and available diagnostics.
- **Hybrid semantic search** combines lexical, path, symbol, and local vector signals without sending source text to a hosted embedding service.

The goal is to spend ChatGPT context on the files that matter instead of returning large, low-signal repository dumps.

### Focused code editing

Rel.AI provides one primary editing surface for exact replacements, multi-replacement edits, full-file writes, patch-shaped updates, and large staged changes.

Editing is constrained by workspace containment, symlink protection, and optional stale-write checks. Large legitimate changes can stay one logical task instead of being artificially fragmented because one write is too large.

### Commands, tests, and local development processes

Rel.AI can run one-shot commands and manage long-running processes such as development servers and watchers.

One-shot execution returns bounded output, exit state, timing, and detected file changes. Managed processes use stable IDs, bounded persistent logs, workspace attribution, controlled shutdown, and interactive input where appropriate.

### Validation and review

Rel.AI chooses checks based on what the task changed and can reuse recent evidence when it still proves the current code. If a command changes files and then fails, the mutation is still recorded. If a command exits successfully but does not prove the requested result, that success alone is not treated as completion.

Task review is scoped to the current objective so ChatGPT can distinguish new work from changes that were already present in the repository.

### Git when you ask for it

Rel.AI can inspect Git status, review changes, create scoped commits, push to an existing remote, and prepare pull-request draft text. Push targets must already exist in the repository, and sensitive staged paths receive stricter authorization.

## Rel.AI vs. Codex

Rel.AI and Codex overlap in some everyday coding workflows, but they are not the same product.

| | Rel.AI MCP | Codex |
| --- | --- | --- |
| **Conversation surface** | Normal ChatGPT Web conversation | Codex coding experience |
| **Where the repository runs** | Your local computer | Depends on Codex workflow |
| **Local tools** | Rel.AI exposes repository, command, process, validation, review, and Git tools through MCP | Managed by Codex |
| **Product goal** | Make normal ChatGPT useful for local repository work | Dedicated coding agent workflows |
| **Same internals?** | No | No |

For many routine repository tasks—reading code, making edits, running checks, reviewing changes, and using Git—Rel.AI can provide a similar end-to-end workflow while keeping the normal ChatGPT conversation.

Rel.AI does not emulate Codex internals and does not claim to be a drop-in implementation of Codex.

OpenAI currently documents that ChatGPT Apps use the normal ChatGPT rate limits for your plan, while Codex usage is accounted for through its own agentic usage model. Rel.AI uses the ChatGPT app/tool path; your normal ChatGPT plan limits still apply.

- [ChatGPT apps and connectors](https://help.openai.com/en/articles/11487775-connectors-in)
- [Codex and ChatGPT plan usage](https://help.openai.com/en/articles/11369540-codex-and-chatgpt-plan-usage-limits)

## Desktop visibility

The Rel.AI desktop app shows the local side of the harness so you can see what ChatGPT is allowed to access, which tasks and processes exist, and what local actions are occurring.

- **Home** — current connection, recent work, and a quick usage overview.
- **Workspaces** — repositories ChatGPT is allowed to use and their local status.
- **Sessions** — active and historical objectives with task progress and completion state.
- **Activity** — individual Rel.AI tool events and recorded results.
- **Processes** — long-running development processes and bounded output.
- **Connection** — Secure MCP Tunnel state, local MCP health, reconnect guidance, and setup information.
- **Usage** — locally observed requests, tools, outcomes, duration, and workspace aggregates.
- **Settings and diagnostics** — application health, updates, notifications, recovery, and advanced controls.

Rel.AI records observable tool activity and results. It does not claim access to ChatGPT's private reasoning.

## Security and privacy

Rel.AI is a **trusted local ChatGPT harness, not a sandbox**. Add only repositories and capabilities you trust ChatGPT and Rel.AI to inspect, execute, and modify.

Important boundaries include:

- **Workspace containment** — traversal, absolute-path injection, and symlink escape are blocked.
- **Sensitive-path handling** — credential-bearing and secret-like content receives stricter operation-aware handling.
- **Bounded data movement** — reads, snapshots, diffs, process output, and request bodies have limits.
- **Stale-write protection** — supported edits can fail closed when the target changed underneath the task.
- **Task ownership** — repository objectives are bound to work sessions rather than inferred from transport state.
- **Git boundaries** — pushes are limited to configured remotes and sensitive staged paths require narrower authorization.
- **Tunnel credential storage** — Electron protects the OpenAI tunnel runtime API key with `safeStorage`; the local MCP bearer token remains private to the computer.
- **Renderer isolation** — privileged desktop actions cross constrained Electron IPC boundaries.
- **Updater integrity** — release verification, checksums, packaging policy, and Electron fuses are part of the desktop security boundary.

Repository-defined tests, builds, linters, analyzers, package scripts, and development commands are executable code and inherit the trust level of the repository itself.

Read [Security](docs/SECURITY.md) for the full authentication, workspace, Electron, updater, and remaining trust boundaries.

## Recovery is separate from connectivity

Rel.AI distinguishes **connection recovery** from **work recovery**.

A Secure MCP Tunnel reconnect can restore connectivity, but it does not automatically restart unrelated development processes or convert uncertain repository work into a successful result. If the outcome of a mutation is uncertain, Rel.AI can preserve read access while blocking new mutations or completion until the task state is reconciled.

Recovery avoids automatically replaying destructive Git actions such as resets, cleans, restores, or pushes.

**Being connected is not the same thing as being correct.**

See [Workflow reliability](docs/WORKFLOW_RELIABILITY.md) and [Task observability](docs/TASK_OBSERVABILITY.md) for the detailed state model.

## OpenAI client compatibility

Rel.AI keeps one canonical MCP runtime instead of adding product-specific server modes. The primary desktop connection remains **OpenAI Secure MCP Tunnel** for ChatGPT, and the same private tunnel can be associated with other supported OpenAI surfaces such as Codex and the Responses API without changing the local Rel.AI implementation.

The desktop owns the local MCP service, bundled tunnel client, connection state, encrypted runtime key, and loopback bearer credential. OpenAI-side products own their tunnel association. Reconnecting or associating another supported OpenAI surface changes transport only; it does not select, replay, merge, or complete repository work.

Agents API integrations use the same MCP contract but have a distinct deployment choice: use an environment-origin HTTP connection when the agent session environment can reach Rel.AI, or stdio when that environment is intended to launch Rel.AI. Rel.AI does not make its loopback listener public for service-origin Agents API connections.

Compatibility remains capability-driven. Client implementation names do not select tool schemas or behavior. Rel.AI does not currently claim compatibility with Claude, Cursor, Gemini, or other non-OpenAI clients.

See [OpenAI client compatibility](docs/OPENAI_CLIENT_COMPATIBILITY.md) for the tested boundaries and connection models.

## MCP tool surface

MCP is Rel.AI's ChatGPT-facing tool transport, not the full harness. Rel.AI targets MCP protocol `2026-07-28` and keeps its public tool surface intentionally small. The public tools cover broader workflows instead of exposing a separate tool for every internal operation.

That design keeps schemas, authorization, task behavior, output validation, and desktop metadata aligned while still supporting repository inspection, search, edits, command execution, managed processes, validation, review, Git operations, recovery, and work-session lifecycle.

See [MCP protocol policy](docs/MCP_PROTOCOL_POLICY.md) and [Architecture](docs/ARCHITECTURE.md) for the current protocol and ownership model.

## Bundled workflow skills

Rel.AI ships first-party workflow skills for common development patterns such as task orchestration, planning, investigation, debugging, verification, and persistent development processes.

These skills provide reusable guidance to ChatGPT without adding a separate skill-management system to the Rel.AI desktop application or expanding the public MCP surface just to manage instructions.

## Frequently asked questions

### Can ChatGPT Web edit local files with Rel.AI MCP?

Yes. After you add a repository as a Rel.AI workspace and connect ChatGPT through the supported Secure MCP Tunnel, ChatGPT can use Rel.AI tools to inspect and edit files inside that workspace.

Rel.AI does not grant ChatGPT unrestricted filesystem access. The configured workspace is the local boundary.

### Can ChatGPT run local commands and tests?

Yes. Rel.AI can run project commands, tests, linters, builds, and other configured development commands. It can also manage long-running local processes such as development servers and watchers.

Commands execute on the computer running Rel.AI, so only add repositories and run project scripts you trust.

### Can Rel.AI use Git?

Yes. Rel.AI can inspect Git state, review task changes, create commits, and push to existing configured remotes when requested. Editing a file does not automatically publish it.

### Does Rel.AI upload my whole repository?

No hosted repository copy is required by Rel.AI. Repository files, Git operations, commands, tests, builds, managed processes, and workspace configuration stay on the selected computer. ChatGPT receives the bounded tool results needed for the conversation and task.

### Does Rel.AI send my source code to a hosted embedding service?

No. Rel.AI's semantic repository search uses local signals and does not require sending source text to a hosted embedding service.

### Is Rel.AI a sandbox?

No. Rel.AI is a trusted local ChatGPT harness. Commands, repository-defined scripts, and enabled computer-control actions run with the permissions of the local Rel.AI process and should be treated as real local execution.

### Does Rel.AI work without ChatGPT?

Rel.AI provides local MCP and desktop infrastructure, but the supported product workflow is built for ChatGPT Web. ChatGPT supplies the model and reasoning; Rel.AI supplies the local repository capabilities.

### Does Rel.AI support Claude, Cursor, Gemini, or other MCP clients?

Not currently. Rel.AI intentionally focuses on one ChatGPT connection so its desktop behavior, permissions, recovery model, work sessions, and compatibility rules can be tested as one complete workflow.

### Can Rel.AI replace Codex?

For many everyday repository tasks, it can cover the same kind of work: reading code, editing files, running commands and tests, reviewing changes, and using Git. The products are still different and do not share the same internals.

### Does Rel.AI give me unlimited ChatGPT usage?

No. Rel.AI does not bypass ChatGPT plan limits. It uses the ChatGPT app/tool path, so your normal ChatGPT plan and product limits still apply.

### Which operating systems are supported?

The desktop release pipeline targets **Windows, macOS, and Linux**. Check the [latest GitHub release](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases) for currently published installers and packages.

### What happens if the tunnel disconnects during a task?

Rel.AI treats reconnection and repository-work recovery separately. Restoring the connection does not automatically claim that an interrupted edit, command, or Git operation succeeded. The task can require reconciliation before further mutation or completion.

## Usage and privacy

The Usage view measures **locally observed Rel.AI activity**, not ChatGPT model tokens or ChatGPT billing. It can report request counts, tool calls, outcomes, execution duration, active days, tools, and workspace aggregates from local Rel.AI records.

Official release builds also send a minimal always-on installation-presence request to the maintainer so recently seen Rel.AI installations can be counted without treating every normal reinstall as a new installation. The request contains a random locally stored installation ID plus app version, platform, and architecture and normally refreshes about every 12 hours. A separate random installation-scoped credential authenticates presence and diagnostic uploads; only its hash is stored by the telemetry service. Diagnostic telemetry is separate, on by default, and can be turned off in Settings. Official diagnostics use OpenTelemetry through the maintainer's Cloudflare edge; the installation registry is stored separately in Cloudflare D1. See [PRIVACY.md](PRIVACY.md) for the exact data boundary and retention policy.

Keep tunnel runtime API keys, local bearer credentials, repository credentials, private keys, and other secrets out of public issues and unreviewed diagnostic exports.

## Build Rel.AI from source

Rel.AI uses **Node.js 26** and **npm 12**. Building from source also requires Rust 1.95.0 with the `wasm32-unknown-unknown` target for Work History, Git review formatting, diagnostic result selection, exact text matching, Read selection, Snapshot manifest hints and file-list limits, dashboard placement, and tunnel recovery decisions. Desktop builds also compile the native workspace backend. Packaged apps include these assets and do not require Rust on the user’s machine. The root runtime and Electron desktop maintain separate lockfiles.

```bash
rustup toolchain install 1.95.0 --profile minimal --target wasm32-unknown-unknown
npm ci --ignore-scripts
npm ci --prefix electron
cargo +1.95.0 fetch --locked --manifest-path crates/relai-read-selection-wasm/Cargo.toml
cargo +1.95.0 fetch --locked --manifest-path crates/relai-mcp/Cargo.toml
npm run build:desktop-runtime
npm run electron:dev
```

For normal desktop iteration, avoid packaging and keep a source-mode watcher running instead:

```bash
npm run electron:dev:watch
```

It rebuilds dashboard React and CSS assets continuously and restarts source Electron when relevant `electron/`, `src/`, `public/`, or `bin/` files change. The default command reuses the normal Rel.AI profile, so fully close the installed app first. Use `npm run electron:dev:watch:isolated` when you want a separate persistent Electron/ChatGPT development profile. Neither command writes a packaged app to `dist`.

For validation, use the smallest checks that prove the current change and broaden only when the risk warrants it:

```bash
npm run check
npm run lint
npm run typecheck
npm test
```

The Electron desktop is the normal application composition root. Direct HTTP entry points exist for development, protocol testing, and packaged-runtime verification rather than as the normal installed-user setup path.

See [Development](docs/DEVELOPMENT.md) for source architecture, generated assets, validation, packaging, and release workflows.

## Documentation

Use [Programmable tool composition](docs/TOOL_COMPOSITION.md) to coordinate public
Rel.AI tools with bounded JavaScript, parallel reads, dependent actions and explicit
output while retaining normal authorization and task evidence.

| Goal | Documentation |
| --- | --- |
| Install and configure Rel.AI | [One-click setup](docs/ONE_CLICK_SETUP.md) |
| Connect ChatGPT with Secure MCP Tunnel | [Connecting to ChatGPT](docs/CONNECTING_TO_CHATGPT.md) |
| Understand the runtime architecture | [Architecture](docs/ARCHITECTURE.md) |
| Understand the desktop interaction model | [Desktop UX architecture](docs/DESKTOP_UX_ARCHITECTURE.md) |
| Review security and local trust boundaries | [Security architecture](docs/SECURITY.md) |
| Report a vulnerability | [Security Policy](SECURITY.md) |
| Review data handling and retention | [Privacy Policy](PRIVACY.md) |
| Review terms for official project services | [Terms of Use](TERMS.md) |
| Review bundled third-party software notices | [Third-party notices](THIRD_PARTY_NOTICES.md) |
| Understand MCP lifecycle and compatibility | [MCP protocol policy](docs/MCP_PROTOCOL_POLICY.md) |
| Use Rel.AI from supported OpenAI client surfaces | [OpenAI client compatibility](docs/OPENAI_CLIENT_COMPATIBILITY.md) |
| Understand recovery and completion authority | [Workflow reliability](docs/WORKFLOW_RELIABILITY.md) |
| Understand sessions, activity, and observable evidence | [Task observability](docs/TASK_OBSERVABILITY.md) |
| Build, test, package, or release Rel.AI | [Development](docs/DEVELOPMENT.md) |
| Create and publish Rel.AI extensions | [Extension publisher monorepos](docs/EXTENSIONS.md) |
| See changes between releases | [Changelog](CHANGELOG.md) |

## Contributing

Focused fixes, product improvements, documentation updates, and regression coverage are welcome.

Keep changes scoped. Preserve the repository's security and compatibility boundaries. Prefer direct code and the smallest useful abstraction. The routine dashboard is React-owned: add feature UI under `src/ui/features/`, consume backend-owned projections through the revision-aware dashboard store, reuse shared components only after real reuse exists, and do not hand-edit generated `public/dashboard-app.js`, `public/dashboard-react.js`, or `public/dashboard.css`. Treat tests as risk controls rather than a reason to duplicate coverage. If a change affects runtime ownership, protocol behavior, security boundaries, or packaging, review the relevant architecture documentation before adding another layer.

## Support

For connection or repository-work problems:

1. Check **Diagnostics** in the Rel.AI desktop app.
2. Review [One-click setup](docs/ONE_CLICK_SETUP.md) and [Connecting to ChatGPT](docs/CONNECTING_TO_CHATGPT.md).
3. If the problem is reproducible, [open a GitHub issue](https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/issues) with the smallest safe reproduction and sanitized diagnostics.

Never include tunnel runtime API keys, local bearer credentials, repository secrets, private keys, or other sensitive credentials in a public issue.

## License and attribution

Rel.AI MCP is created and maintained by [Kyne](https://github.com/Kyne0328).

Copyright © 2026 Kyne. The current source tree is released under the [Apache License 2.0](LICENSE). Rel.AI also ships a [NOTICE](NOTICE) identifying Kyne (Kyne0328) as the original creator and linking to the original Rel.AI MCP project. Under Apache-2.0, applicable attribution notices from that NOTICE must be preserved in qualifying derivative distributions.

For product data handling, official project-service terms, vulnerability reporting, and bundled dependency notices, see the [Privacy Policy](PRIVACY.md), [Terms of Use](TERMS.md), [Security Policy](SECURITY.md), and [Third-party notices](THIRD_PARTY_NOTICES.md).

Previously published Rel.AI releases remain governed by the license terms included with those releases.
