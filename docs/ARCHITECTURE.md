# Architecture

> **Status:** Proposed. No component described here has been implemented. This document records the current direction so it can be discussed, challenged, and validated. Decisions and their status are tracked in the [Decision Log](DECISIONS.md).

## Status Legend

Each element in this document is labeled with one of the following:

| Label | Meaning |
| --- | --- |
| **Direction** | Current preferred choice. Expected to hold, but still to be confirmed by a working prototype. |
| **Proposal** | A design idea that requires technical validation before adoption. |
| **Open** | A question without a preferred answer yet. |

## Goals

- Run locally on the user's machine, with projects stored locally.
- Keep the user in control of every consequential action.
- Keep project state structured, versioned, and inspectable.
- Allow AI providers and engineering tools to be added without changing the core.
- Stay simple: a single desktop application, not a distributed system.

## Non-Goals (for now)

- Microservices or a server-side backend
- Multi-agent frameworks
- Plugin marketplaces or third-party extension loading
- Multi-user collaboration and cloud sync
- Platforms other than macOS

## High-Level Overview

```text
┌────────────────────────────────────────────────────────────────┐
│                    Tauri 2 desktop application                 │
│                                                                │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │          Frontend: React + TypeScript (webview)          │  │
│  │   conversation · plan review · approvals · artifacts     │  │
│  └───────────────────────────┬──────────────────────────────┘  │
│                              │ Tauri commands / events         │
│  ┌───────────────────────────▼──────────────────────────────┐  │
│  │                Rust application core                     │  │
│  │                                                          │  │
│  │  Task orchestration ──► Tool execution & approvals       │  │
│  │        │                        │                        │  │
│  │        ▼                        ▼                        │  │
│  │  AI provider adapters     Validation engine              │  │
│  │        │                        │                        │  │
│  │        └──────► Project IR ◄────┘                        │  │
│  │                     │                                    │  │
│  │      Artifact management · SQLite persistence            │  │
│  └──────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────┘
          │                         │                    │
    Cloud AI APIs             Ollama (local)     Engineering tools
                                                 (KiCad, ngspice, …)
```

## Components

### Desktop Shell — Tauri 2 (Direction)

Tauri 2 is the preferred desktop shell. It provides a native window with a system webview, a Rust backend in the same process, and a capability-based permission model for what the frontend may invoke.

Reasons for the preference: small binary size, a Rust core, and an explicit permission model that fits the project's security goals.

To validate: macOS packaging and signing, webview behavior, and the ergonomics of long-running background tasks. See ADR-0003 in the [Decision Log](DECISIONS.md).

### Frontend — React + TypeScript (Direction)

The frontend is responsible for presentation and user interaction only:

- Conversation and requirement clarification
- Plan review and editing
- Approval prompts for consequential operations
- Artifact browsing and preview
- Validation results and project history

The frontend should not hold authoritative project state or call external services directly. It communicates with the Rust core through Tauri commands and events.

**Open:** state management library and component library. The build tooling is Vite with npm ([ADR-0012](DECISIONS.md#adr-0012-vite-and-npm-for-the-frontend-toolchain)).

### Application Core — Rust (Direction)

The Rust core owns project state, orchestration, tool execution, provider access, and persistence. Keeping these responsibilities in Rust centralizes security-relevant logic in one place that the frontend cannot bypass.

**Proposal:** organize the core as a small number of internal Rust modules (or crates in a single workspace) with clear boundaries, rather than as separate services. The exact module split will be decided when implementation starts.

### Local Database — SQLite (Direction)

SQLite is the preferred store for project metadata, Project IR records, task history, provenance, and settings. Large or tool-native artifacts (for example KiCad files or firmware binaries) are expected to remain as regular files in the project directory, referenced from the database.

The `text2create-store` crate (`src-tauri/crates/text2create-store`) implements project persistence: one self-contained directory with its own SQLite database per project, the Project IR stored as validated canonical JSON, transactional saves, and automatic schema migrations. See [ADR-0015](DECISIONS.md#adr-0015-sqlite-library-schema-migrations-and-project-layout). It also stores artifact files in `files/` in the project directory, confined to it without following symbolic links, records their content digests through the Project IR write path, and reports files changed outside Text2Create ([ADR-0017](DECISIONS.md#adr-0017-artifact-file-storage)). Change history and rollback of the Project IR and its artifact files are specified in [ADR-0018](DECISIONS.md#adr-0018-project-history-and-rollback); the restore logic in `text2create-ir`, the recording of history entries for creation and saved change sets, the retention of written artifact content, rebuilding and verifying earlier states from the history, read-only rollback plans, and running approved rollbacks of the Project IR and its artifact files, with recovery of interrupted rollbacks, are implemented, and the application offers them in a history panel after the user approves the plan. Task history and settings are not stored yet.

### Project IR (Direction)

The Project IR is the structured, durable representation of a project: its requirements, artifacts, entities, plans, provenance, and validation results. It is the source of truth that the AI, tools, and UI work against, rather than chat history.

The IR is a single logical document defined by Rust types, independent of how it is stored. Domain-specific content is handled by compiled-in, versioned domain codecs, and loading rejects any data it cannot fully validate, reporting its location as a JSON Pointer. Documents from older format or domain versions are migrated only with the user's approval and after a backup; until the approval flow (#26) exists, the application does not open them ([ADR-0016](DECISIONS.md#adr-0016-project-ir-error-locations-and-versioned-migrations)). The v1 model is specified in [PROJECT_IR.md](PROJECT_IR.md). The `text2create-ir` crate (`src-tauri/crates/text2create-ir`, no Tauri dependency) implements the model, strict loading, invariants, canonical serialization, the write path (validated change sets with provenance created by the core), and the restore of earlier states ([ADR-0018](DECISIONS.md#adr-0018-project-history-and-rollback)). Projects are persisted by `text2create-store` (ADR-0015). The engineering domains live in `text2create-domains` (`src-tauri/crates/text2create-domains`, no Tauri dependency), which the application registers for every project; the first is `electronics`, with boards from reviewed board definitions that cite their sources, components, nets, and rules that reject wiring mistakes ([ADR-0029](DECISIONS.md#adr-0029-electronics-domain-and-reviewed-board-definitions)). The second is `embedded`: firmware for a board, its builds with Arduino CLI or ESP-IDF, and the mapping of its signals to board pins, checked against the board definition and the electronics nets ([ADR-0030](DECISIONS.md#adr-0030-embedded-domain-firmware-builds-and-signal-mapping)). See [ADR-0008](DECISIONS.md#adr-0008-structured-project-state-through-a-project-ir) and [ADR-0014](DECISIONS.md#adr-0014-project-ir-schema-definition-domain-extensions-and-strict-loading).

### AI Provider Adapter Layer

All AI access goes through a provider-neutral interface implemented by adapters:

- Cloud: OpenAI, Anthropic, Google Gemini, and OpenAI-compatible APIs
- Local: Ollama

Expected responsibilities:

- Normalizing requests and responses (messages, tool calls, structured output, streaming)
- Reporting provider capabilities (context size, tool use support, structured output support)
- Handling errors, timeouts, rate limits, and cancellation
- Keeping API keys out of the frontend and out of logs

The interface is specified in [ADR-0020](DECISIONS.md#adr-0020-ai-provider-interface-and-http-transport) and implemented by the `text2create-ai` crate (`src-tauri/crates/text2create-ai`, no Tauri dependency): an object-safe `Provider` trait that answers chat requests with a stream of events, static capability descriptors that are checked before a request is sent, one error model, time limits and cancellation applied by the caller, strict parsing of structured output, and a scripted fake provider for tests. Adapters call provider HTTP APIs directly rather than through SDKs. They live in the `text2create-providers` crate (no Tauri dependency), which uses one HTTP client, `reqwest` over rustls, limited to HTTPS without redirects, except plain HTTP to this computer ([ADR-0022](DECISIONS.md#adr-0022-openai-adapter-and-http-client)). The OpenAI adapter (#18) streams responses from the Responses API, requests schema-constrained JSON, and maps OpenAI's errors to the common error model; the Ollama adapter (#19) does the same with Ollama's chat API on this computer ([ADR-0026](DECISIONS.md#adr-0026-ollama-adapter-and-listed-models)), and the Gemini adapter (#83) with Gemini's `streamGenerateContent`, sending the key only in a header ([ADR-0027](DECISIONS.md#adr-0027-gemini-adapter)). The application uses the model descriptors for its AI settings, where users store provider API keys in the macOS Keychain, choose a model ([ADR-0021](DECISIONS.md#adr-0021-api-keys-in-the-macos-keychain)), and test the connection with the stored key.

The application does not call adapters directly. Its service layer, the `service` module of `text2create-ai` ([ADR-0023](DECISIONS.md#adr-0023-ai-application-service-and-ai-request-commands)), keeps a registry of providers with their models, a function that creates each adapter, and an optional connection check; OpenAI is registered with its adapter. Ollama is registered with a function that lists the models installed on this computer instead of a fixed list; the user lists them in the AI settings, and the chosen model's descriptor is saved with the choice ([ADR-0026](DECISIONS.md#adr-0026-ollama-adapter-and-listed-models)). Gemini is listed in the same way, with the key from the Keychain, because its model names change often ([ADR-0027](DECISIONS.md#adr-0027-gemini-adapter)). A request for the chosen model is validated and checked against the model's capabilities before the key is read from the Keychain; the adapter is then created with the key, and the request runs with the time limits, cancellation, and output limit of ADR-0020. Errors have stable kinds, nothing is retried automatically, and model output is returned as data. The frontend sends provider-neutral requests with `run_ai_request` and receives the text on a Tauri channel; `cancel_ai_request` stops a request. The first feature that uses it is requirement extraction ([ADR-0024](DECISIONS.md#adr-0024-requirement-extraction-and-the-understand-crate)): the `text2create-understand` crate (no Tauri dependency) holds its versioned prompt and output schema, validates the model's answer strictly, and turns it into a change set that adds `proposed` requirements with model provenance through the Project IR's write path; `extract_requirements` applies it to the open project. Clarification ([ADR-0025](DECISIONS.md#adr-0025-clarification-questions)) follows: the crate keeps the questions of a session, builds each round's request from the description, the current requirements, and the user's replies, and validates the answer into a change set whose requirements have the question and answer as their origin; `answer_questions` applies it, and the application keeps the session in memory.

**Open:** how to evaluate output quality across providers.

### Task Orchestration (Proposal)

The orchestrator turns a user goal into a plan and drives it through the core workflow:

```text
Describe → Understand → Plan → Create → Execute → Verify → Improve
```

Proposed properties:

- Plans are explicit data (stored in the Project IR), not hidden prompt state.
- The user can review, edit, and approve plans before execution.
- Each task has inputs, expected outputs, dependencies, and a status.
- Execution can be paused, resumed, cancelled, and retried.
- A single orchestrator coordinates the work. Multi-agent frameworks are explicitly out of scope for now.

Task runs and their states are implemented in the store ([ADR-0035](DECISIONS.md#adr-0035-task-run-state-machine-and-executions)): an execution of an approved plan has one task run per task and attempt in the project database, outside the Project IR, and its states change only through checked transitions. Runs that a restart interrupted are marked as failed and can be retried. The orchestrator (`text2create-orchestrator` crate, no Tauri dependency) drives an execution one step at a time in dependency order, through the broker only: it waits for the user's decision on consequential runs, hands steps of the application to the application, and records every state change before the next one, so an execution continues after a restart. The application commands run executions until the user is needed and report each task that ends; the approval dialog and the execution screen are not built yet (#29).

### Tool Execution and Approval System (Proposal)

Engineering tools (for example KiCad, ngspice, Arduino CLI, ESP-IDF) are invoked through tool adapters with declared permissions.

Proposed rules:

- Each tool declares what it needs: file paths, commands, network access, hardware access.
- Operations are classified by impact. Read-only operations inside the project may run automatically; consequential operations require explicit user approval.
- Consequential operations include writing or deleting files outside the project directory, running arbitrary shell commands, network access, flashing or controlling hardware, installing software, and anything that costs money.
- Commands are executed with argument lists, not by concatenating shell strings.
- Approvals and executions are recorded for auditability.

Tool declarations and the registry are implemented in the `text2create-tools` crate (no Tauri dependency, [ADR-0028](DECISIONS.md#adr-0028-typed-tool-declarations-and-the-tool-registry)): each tool is identified by the action kind it performs and a version, and declares typed parameters, outputs, the project files, programs, hosts, and hardware it may use, and its impact (`ReadOnly`, `ProjectChange`, or `Consequential`, never lower than its permissions imply). Parameters are validated before anything runs, with the location of every problem. A tool does not run anything: it prepares an invocation (one declared program and an argument list), which the registry refuses if it goes beyond the declaration. Steps that Text2Create performs itself, such as generating firmware with the AI model, are application actions: tools with the same declarations whose runs record the files they touch and whether they use the AI model, instead of a program ([ADR-0032](DECISIONS.md#adr-0032-application-actions-in-the-tool-registry)). The registry's plan check validates each active task's parameters and prepares its run, so plans whose tasks name an unregistered tool or have invalid parameters fail it (ADR-0031). The built-in registry holds `embedded.generate_firmware`, an application action; program tools follow with their adapters (#33). Running prepared runs, approvals, and logs are the execution broker's (#26, #27).

The execution broker is implemented in the `text2create-broker` crate (no Tauri dependency, [ADR-0034](DECISIONS.md#adr-0034-execution-broker-and-approval-by-impact)): it runs only tasks of approved plans, prepares each run with the registry, finds programs only in fixed search directories and checks their file digest, gives project files as paths inside the project's `files/` directory that contain no symbolic link, runs programs with an allow-listed environment, and asks for an approval of the exact request for every consequential run. Approving a plan covers its read-only and project-changing runs. The user's decisions and the broker's audit log are stored in the project database, outside the Project IR; each approval is used by one run only, and a program starts only after its start was recorded. It is not connected to the application yet (#25).

**Open:** sandboxing options on macOS, and how to present risk clearly to users.

### Validation Engine (Proposal)

The validation engine checks artifacts against requirements and domain rules, and records the results in the Project IR. Examples of possible checks:

- Schema and consistency checks on the Project IR itself
- Electrical rules checks (ERC) and design rules checks (DRC) via KiCad
- Simulation results from ngspice compared against expected ranges
- Firmware compilation via Arduino CLI or ESP-IDF

Validation results feed the Improve stage. A failed validation should never be silently ignored.

### Artifact Management (Proposal)

Artifacts are the concrete outputs of a project: source files, schematics, simulation decks, firmware, reports. Artifact management is expected to:

- Store artifacts in a user-visible project directory using native tool formats where possible
- Track each artifact in the Project IR with type, version, and provenance
- Detect changes made outside Text2Create (for example, a user editing a file in KiCad)
- Support viewing history and restoring previous versions

Storage, confinement to the project directory, content digests with provenance, and detection of external changes are implemented ([ADR-0017](DECISIONS.md#adr-0017-artifact-file-storage)). History and rollback are specified in [ADR-0018](DECISIONS.md#adr-0018-project-history-and-rollback): earlier artifact contents are kept in the project database, keyed by their SHA-256 digest (for content written by Text2Create, up to 64 MiB), a rollback restores generated files from them, and `user`-owned files are never changed by a rollback. Both are implemented, including a history panel in the application.

## Cross-Cutting Concerns

- **Security:** see [SECURITY.md](../SECURITY.md). Provider API keys are stored in the macOS Keychain and never returned to the frontend ([ADR-0021](DECISIONS.md#adr-0021-api-keys-in-the-macos-keychain)). External content and model output treated as untrusted.
- **Observability:** structured local logs without secrets or sensitive project content by default.
- **Error handling:** failures surfaced to the user with enough context to act on them.
- **Testing:** unit tests for core logic and integration tests for tool adapters, with external tools mocked where they are unavailable in CI.
- **Licensing:** each dependency and integrated tool reviewed for license compatibility. See [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).

## Validation Plan

Before the architecture direction is confirmed, the following should be prototyped (see [Roadmap](ROADMAP.md), Milestone 1):

1. A minimal Tauri 2 + React + TypeScript application that builds and runs on macOS.
2. A Rust command invoked from the frontend, with a Tauri capability restricting it.
3. SQLite read/write from the Rust core.
4. A long-running background task with progress events and cancellation.

The results will be recorded as updates to the relevant ADRs.
