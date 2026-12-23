# Project Status

**Stage:** Early development — Project Core and Project IR (Milestone 2) and the AI Provider Layer (Milestone 3); one Application Foundation item (Milestone 1) remains open

**Last updated:** 2026-12-17

## Summary

The repository contains documentation, policies, repository tooling, and a minimal desktop application skeleton. The skeleton validates the technology direction. The first user-facing screens exist: users can create, open, browse, and close projects (#15). The provider-neutral AI interface exists as a library (#16) with an OpenAI adapter (#18), and users can store an OpenAI API key in the macOS Keychain, choose a model, and test the connection (#17, #18). A provider-neutral service runs AI requests for the chosen model (ADR-0023), and the first AI feature turns a project description into proposed requirements (#20), but it has no screen yet (#22), and no planning or tool execution features are implemented.

## What Exists

- A Tauri 2 desktop application skeleton for macOS (Apple Silicon) with a React + TypeScript frontend and a Rust core
- One demo command (`greet`) that verifies frontend-to-Rust communication, with input validation and unit tests. The frontend no longer calls it and has no permission for it
- A project start screen and workspace (#15): the start screen lists the stored projects with their last update, creates a project (required name, optional description, checked against the limits of the Rust core), and opens a project. The workspace shows the project name and description, its requirements, and its artifact files with their kind, last update (from their provenance records), and file status (up to date, not created yet, missing, changed outside Text2Create, not recorded, or cannot be read). Technical details such as identifiers, revisions, provenance records, and content hashes are hidden until the user opens them. Closing a project returns to the start screen, and projects stay listed after a restart. The frontend reads project data only through the project commands and has no file system access. Requirements and files cannot be added or edited in the interface yet
- Separate Content Security Policies for production builds and development
- Default-deny command permissions: the main window may only call `create_project`, `list_projects`, `open_project`, `close_project`, `project_history`, `plan_project_rollback`, `roll_back_project`, `cancel_project_rollback`, `recover_project_rollback`, `ai_settings`, `save_provider_key`, `remove_provider_key`, `select_model`, `test_provider_connection`, `run_ai_request`, `cancel_ai_request`, and `extract_requirements`; it cannot call `apply_project_changes` or `greet`, and no core plugin permissions are granted
- A history panel in the project workspace (#14): it lists the changes of a project, newest first, with their time, actor, activity, and operations, and marks the current state and states before a migration as not restorable. Reviewing a rollback shows its plan (records and files that change, return, or are removed, the user's own files that are kept, that actions outside the project are not undone, and anything that blocks it); the rollback runs only when the user approves that plan, and cancelling the review discards it. A rollback that was interrupted is shown when the project is opened, and the project cannot be changed until the user returns its files to their recorded content; a file changed outside Text2Create or unreadable must first be fixed by the user
- CI checks for the frontend (type-check, component tests, build, `npm audit`, registry signature verification) and the desktop app on macOS (formatting, Clippy, tests, release bundle build)
- A Project IR v1 library crate (`src-tauri/crates/text2create-ir`) without a Tauri dependency: data model, strict JSON loading, version checks, invariants, a domain codec interface, canonical serialization, committed fixtures, and a write path that applies typed change sets atomically and creates their provenance. CI verifies that it does not depend on Tauri.
- A provider-neutral AI interface crate (`src-tauri/crates/text2create-ai`, #16, [ADR-0020](DECISIONS.md#adr-0020-ai-provider-interface-and-http-transport)) without a Tauri dependency: requests with structured output, streamed events, model capability descriptors checked before a request is sent, an error model, time limits and cancellation, and a scripted fake provider for tests
- An OpenAI adapter in the `text2create-providers` crate (#18, [ADR-0022](DECISIONS.md#adr-0022-openai-adapter-and-http-client)) without a Tauri dependency: streamed text and schema-constrained JSON from the Responses API, cancellation that closes the connection, OpenAI's errors mapped to the common error model without OpenAI's messages, HTTPS only without redirects, and size and time limits. It describes four current OpenAI models. Its tests use a local HTTP server with scripted replies and need no network connection or API key; it has not been tested against the real API by the automated tests
- AI settings (#17, [ADR-0021](DECISIONS.md#adr-0021-api-keys-in-the-macos-keychain)), opened from the start screen: the user saves, replaces, and removes the OpenAI API key, which the Rust core stores only in the macOS Keychain and no command returns; the screen shows only whether a key is stored. The user chooses a model from the descriptors of the provider's adapter and tests the connection, which checks with the stored key that OpenAI offers the model and generates nothing (#18). The model choice, which is not secret, is kept in `ai-settings.json` in the application data directory
- A provider-neutral AI service ([ADR-0023](DECISIONS.md#adr-0023-ai-application-service-and-ai-request-commands)): providers are registered with their models and a function that creates their adapter; a request for the chosen model is validated and checked against its capabilities before the key is read from the Keychain, then runs with time limits, cancellation, and an output limit, without retries. The frontend can send a request with `run_ai_request`, receive the text on a channel, and stop it with `cancel_ai_request`. OpenAI is registered with its adapter and connection check; the service is tested with fake providers and with the OpenAI adapter against a local test server, not yet against the real OpenAI API, and no screen sends requests
- Requirement extraction (#20, [ADR-0024](DECISIONS.md#adr-0024-requirement-extraction-and-the-understand-crate)) in the `text2create-understand` crate without a Tauri dependency: `extract_requirements` sends the user's description of the open project to the chosen model with a versioned prompt and schema, validates the answer strictly (exact quotes from the description, IR text limits, no fields the model may not set), and adds the requirements to the project as `proposed`, with the model, the prompt digest, and the answer digest in their provenance. Projects outside electronics, embedded systems, and robotics get an explicit "not supported yet" and no changes. Open questions are returned but not stored; the domains are reported but not declared until their schemas exist (#30, #44). Tested with committed examples and fixed answers, including malformed and adversarial ones; the evaluation against the real OpenAI API is manual and has not been run yet. No screen uses it yet (#22)

- Project documentation describing vision, scope, and the proposed architecture
- A decision log separating accepted, provisional, and proposed decisions
- A milestone-based roadmap
- Contribution guidelines, a code of conduct, and a security policy
- Issue and pull request templates
- A CI workflow that checks repository structure, Markdown, and YAML
- An empty `tests/` directory reserved for cross-cutting tests

## What Does Not Exist Yet

| Area | Status |
| --- | --- |
| Product features | Requirement extraction from a project description (#20) in the core, without a screen yet (#22) |
| Project IR | v1 specified ([Project IR](PROJECT_IR.md)); model, strict loading with error locations, invariants, canonical serialization, the write path (#43), and versioned migrations (#11; no format migrations are needed yet, and the application does not migrate projects until the approval flow #26 exists) implemented in the `text2create-ir` crate with tests; persistence (#12) and artifact file storage (#13) implemented in the `text2create-store` crate; persistence is exposed as Tauri commands; the frontend may create, list, open, and close projects (#15), but not apply changes. Opening a project reports artifact files changed outside Text2Create; no command writes artifact files yet |
| Local database (SQLite) | One database per project for the Project IR ([ADR-0015](DECISIONS.md#adr-0015-sqlite-library-schema-migrations-and-project-layout)), its change history, and retained artifact content ([ADR-0018](DECISIONS.md#adr-0018-project-history-and-rollback)); no task history or settings yet |
| AI provider integrations | Provider interface (#16), API key storage in the macOS Keychain with provider settings (#17), the OpenAI adapter with a connection test (#18), and the provider-neutral AI service with request commands (ADR-0023) implemented; and requirement extraction (#20) implemented; no Ollama adapter (#19), clarification questions (#21), or composer screen (#22) yet |
| Engineering tool integrations (KiCad, ngspice, Arduino CLI, ESP-IDF) | Not started; candidates only |
| Frontend tests | Component tests with Vitest and React Testing Library for the start screen and the project workspace ([ADR-0019](DECISIONS.md#adr-0019-frontend-component-tests-with-vitest-and-react-testing-library)); no end-to-end tests of the desktop app |
| Releases, code signing, notarization | None |
| Application icons | Tauri template placeholders |

## Current Focus

1. Complete the remaining Milestone 1 validation item (background task with progress events and cancellation), which is part of the task orchestration work in #25.
2. Collect feedback on the architecture direction, the Project IR concept, and the MVP scope.
3. Milestone 2: artifact file storage (#13) is implemented. Change history and rollback (#14) are specified in [ADR-0018](DECISIONS.md#adr-0018-project-history-and-rollback); the restore logic of the Project IR, history entries for creation, saved change sets, and saved migrations, retained artifact content, rebuilding verified earlier states from the history (states before the last migration are refused with an explicit error), read-only rollback plans, running an approved rollback of the Project IR and its artifact files, recovery of interrupted rollbacks, and the history screen with plan approval are implemented. Irreversible actions are not recorded yet, because task runs do not exist (#25).

## How to Help Now

- Review the [Architecture](ARCHITECTURE.md) and [Project IR](PROJECT_IR.md) documents and open issues with questions or concerns.
- Suggest concrete first workflows for electronics, embedded systems, or robotics.
- Improve documentation clarity.

See [CONTRIBUTING.md](../CONTRIBUTING.md) for details.
