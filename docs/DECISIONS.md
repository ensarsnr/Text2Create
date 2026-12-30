# Decision Log

This log records architecture and project decisions using lightweight Architecture Decision Records (ADRs).

## How to Use This Log

- Each ADR has a number, title, status, date, context, decision, and consequences.
- ADRs are never deleted. If a decision changes, a new ADR supersedes the old one and both statuses are updated.
- Significant technical changes should reference an ADR in their pull request.
- To propose a new decision, open an issue with the `architecture` label or submit a pull request adding an ADR with status **Proposed**.

### Status Values

| Status | Meaning |
| --- | --- |
| **Proposed** | Under discussion. Not yet agreed. |
| **Accepted** | Agreed and in effect. |
| **Accepted (provisional)** | Preferred direction, adopted for planning, but must be confirmed by a prototype or evidence before it is considered final. |
| **Superseded** | Replaced by a later ADR. |
| **Rejected** | Considered and declined. |

## Index

| ADR | Title | Status |
| --- | --- | --- |
| [ADR-0001](#adr-0001-record-decisions-in-a-decision-log) | Record decisions in a decision log | Accepted |
| [ADR-0002](#adr-0002-license-under-apache-20) | License under Apache 2.0 | Accepted |
| [ADR-0003](#adr-0003-local-first-desktop-application-with-tauri-2) | Local-first desktop application with Tauri 2 | Accepted (provisional) |
| [ADR-0004](#adr-0004-react-and-typescript-for-the-frontend) | React and TypeScript for the frontend | Accepted (provisional) |
| [ADR-0005](#adr-0005-rust-for-the-application-core) | Rust for the application core | Accepted (provisional) |
| [ADR-0006](#adr-0006-sqlite-for-local-persistence) | SQLite for local persistence | Accepted (provisional) |
| [ADR-0007](#adr-0007-hybrid-ai-provider-adapter-layer) | Hybrid AI provider adapter layer | Accepted (provisional) |
| [ADR-0008](#adr-0008-structured-project-state-through-a-project-ir) | Structured project state through a Project IR | Accepted (provisional) |
| [ADR-0009](#adr-0009-macos-as-the-initial-target-platform) | macOS as the initial target platform | Accepted |
| [ADR-0010](#adr-0010-monolithic-single-orchestrator-architecture) | Monolithic, single-orchestrator architecture | Accepted |
| [ADR-0011](#adr-0011-explicit-approval-for-consequential-operations) | Explicit approval for consequential operations | Accepted |
| [ADR-0012](#adr-0012-vite-and-npm-for-the-frontend-toolchain) | Vite and npm for the frontend toolchain | Accepted |
| [ADR-0013](#adr-0013-application-bundle-identifier) | Application bundle identifier | Accepted (provisional) |
| [ADR-0014](#adr-0014-project-ir-schema-definition-domain-extensions-and-strict-loading) | Project IR schema definition, domain extensions, and strict loading | Accepted (provisional) |
| [ADR-0015](#adr-0015-sqlite-library-schema-migrations-and-project-layout) | SQLite library, schema migrations, and project layout | Accepted (provisional) |
| [ADR-0016](#adr-0016-project-ir-error-locations-and-versioned-migrations) | Project IR error locations and versioned migrations | Accepted (provisional) |
| [ADR-0017](#adr-0017-artifact-file-storage) | Artifact file storage | Accepted (provisional) |
| [ADR-0018](#adr-0018-project-history-and-rollback) | Project history and rollback | Accepted (provisional) |
| [ADR-0019](#adr-0019-frontend-component-tests-with-vitest-and-react-testing-library) | Frontend component tests with Vitest and React Testing Library | Accepted |
| [ADR-0020](#adr-0020-ai-provider-interface-and-http-transport) | AI provider interface and HTTP transport | Accepted (provisional) |
| [ADR-0021](#adr-0021-api-keys-in-the-macos-keychain) | API keys in the macOS Keychain | Accepted (provisional) |
| [ADR-0022](#adr-0022-openai-adapter-and-http-client) | OpenAI adapter and HTTP client | Accepted (provisional) |
| [ADR-0023](#adr-0023-ai-application-service-and-ai-request-commands) | AI application service and AI request commands | Accepted (provisional) |
| [ADR-0024](#adr-0024-requirement-extraction-and-the-understand-crate) | Requirement extraction and the Understand crate | Accepted (provisional) |
| [ADR-0025](#adr-0025-clarification-questions) | Clarification questions | Accepted (provisional) |
| [ADR-0026](#adr-0026-ollama-adapter-and-listed-models) | Ollama adapter and listed models | Accepted (provisional) |
| [ADR-0027](#adr-0027-gemini-adapter) | Gemini adapter | Accepted (provisional) |
| [ADR-0028](#adr-0028-typed-tool-declarations-and-the-tool-registry) | Typed tool declarations and the tool registry | Accepted (provisional) |
| [ADR-0029](#adr-0029-electronics-domain-and-reviewed-board-definitions) | Electronics domain and reviewed board definitions | Accepted (provisional) |
| [ADR-0030](#adr-0030-embedded-domain-firmware-builds-and-signal-mapping) | Embedded domain: firmware, builds, and signal mapping | Accepted (provisional) |
| [ADR-0031](#adr-0031-task-parameters-plan-editing-and-plan-versions) | Task parameters, plan editing, and plan versions | Accepted (provisional) |
| [ADR-0032](#adr-0032-application-actions-in-the-tool-registry) | Application actions in the tool registry | Accepted (provisional) |
| [ADR-0033](#adr-0033-plan-generation) | Plan generation | Accepted (provisional) |
| [ADR-0034](#adr-0034-execution-broker-and-approval-by-impact) | Execution broker and approval by impact | Accepted (provisional) |
| [ADR-0035](#adr-0035-task-run-state-machine-and-executions) | Task run state machine and executions | Accepted (provisional) |
| [ADR-0036](#adr-0036-3d-models-with-openscad) | 3D models with OpenSCAD | Accepted (provisional) |

---

## ADR-0001: Record decisions in a decision log

- **Status:** Accepted
- **Date:** 2026-11-26

**Context:** The project is at an early stage and many technical choices are preferences rather than validated decisions. Contributors need to know which choices are settled and which are open.

**Decision:** Record decisions as ADRs in this file. Distinguish accepted, provisional, and proposed decisions explicitly.

**Consequences:** Technology preferences are visible and open to challenge. If the log grows large, ADRs may be moved into individual files under `docs/adr/`.

---

## ADR-0002: License under Apache 2.0

- **Status:** Accepted
- **Date:** 2026-11-26

**Context:** The project is intended to be open source, to welcome contributions, and to be usable in both personal and commercial settings.

**Decision:** License the project under the Apache License 2.0.

**Consequences:** Contributions are accepted under Apache 2.0 terms. The explicit patent grant provides clarity for users and contributors. Dependencies and integrated tools must have compatible licenses. Integration with copyleft-licensed tools (for example GPL-licensed engineering tools) must be designed carefully, for example by invoking them as separate programs rather than linking them. See [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).

---

## ADR-0003: Local-first desktop application with Tauri 2

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26

**Context:** Text2Create needs to operate on local files, run local engineering tools, access local hardware, and optionally use local AI models. A web-only application cannot do this well.

**Decision:** Build a local-first desktop application. Tauri 2 is the preferred framework.

**Alternatives considered:** Electron (larger footprint, JavaScript backend), a native Swift application (macOS only, smaller contributor pool), a local web server with a browser UI (weaker integration and security model).

**Validation required:** A Milestone 1 prototype must confirm macOS build and packaging, Rust–frontend communication, Tauri capability configuration, and long-running background tasks.

**Consequences:** Contributors need both Rust and TypeScript toolchains. The webview differs between platforms, which matters if other platforms are added later.

---

## ADR-0004: React and TypeScript for the frontend

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26

**Context:** The UI needs rich interaction: conversations, plan editors, approval dialogs, and artifact previews.

**Decision:** Use React with TypeScript.

**Open:** state management, component library, and styling approach. The build tool is decided in [ADR-0012](#adr-0012-vite-and-npm-for-the-frontend-toolchain).

**Consequences:** A large ecosystem and contributor pool. Frontend dependencies must be kept deliberate to limit supply-chain risk.

---

## ADR-0005: Rust for the application core

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26

**Context:** The core handles project state, process execution, file access, and secrets. It must be reliable and secure.

**Decision:** Implement the application core in Rust.

**Consequences:** Memory safety and strong typing for security-relevant code. Natural fit with Tauri. A steeper learning curve for some contributors.

---

## ADR-0006: SQLite for local persistence

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26

**Context:** Projects need durable local storage for structured state, history, and settings, without requiring users to run a database server.

**Decision:** Use SQLite as the local database.

**Open:** resolved by [ADR-0015](#adr-0015-sqlite-library-schema-migrations-and-project-layout) (library, migrations, and layout).

**Consequences:** A single-file, embedded, widely supported store. Large tool-native artifacts remain as files in the project directory.

---

## ADR-0007: Hybrid AI provider adapter layer

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26

**Context:** Users differ in cost, privacy, and capability needs. Dependence on a single AI provider is a risk.

**Decision:** Access AI models through a provider-neutral adapter interface supporting cloud providers (OpenAI, Anthropic, Google Gemini, and OpenAI-compatible APIs) and local models via Ollama.

**Open:** resolved by [ADR-0020](#adr-0020-ai-provider-interface-and-http-transport) (interface shape, capability differences, and HTTP transport).

**Consequences:** More work than a single integration, but no lock-in. The core must not depend on provider-specific behavior.

---

## ADR-0008: Structured project state through a Project IR

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26 (proposed), 2026-11-27 (revised and accepted provisionally)

**Context:** Chat history is not a reliable foundation for project state. See [PROJECT_IR.md](PROJECT_IR.md). The original proposal left the storage model, the schema definition approach, change history granularity, and rollback semantics open.

**Decision:** Represent project state as a durable, versioned, structured Project IR that serves as the source of truth for the UI, orchestrator, tools, and validation. Specifically:

- **Logical model:** the IR is a single document (an aggregate of typed records with stable identifiers and references) that is loaded, validated, and checked for invariants as a whole.
- **Persistence is separate:** the logical model does not depend on how it is stored. The physical layout is decided in [#12](https://github.com/ensarsnr/Text2Create/issues/12); SQLite remains the preferred store ([ADR-0006](#adr-0006-sqlite-for-local-persistence)).
- **Records:** project information, requirements, entities, artifacts, links, plans with tasks, validation results, and provenance records. Native tool files stay authoritative for their content; artifacts reference them by path and content digest.
- **Provenance is separate from history:** provenance records in the document record who or what caused each change. They are append-only and never removed. The change history, which records the operations of each change and enables rollback, is a separate component ([#14](https://github.com/ensarsnr/Text2Create/issues/14), [ADR-0018](#adr-0018-project-history-and-rollback)) that references provenance records instead of duplicating them.
- **Planned work is separate from execution:** tasks describe planned work only. Task runs, execution status, and logs are stored outside the IR ([#27](https://github.com/ensarsnr/Text2Create/issues/27)).

The schema definition approach is decided in [ADR-0014](#adr-0014-project-ir-schema-definition-domain-extensions-and-strict-loading).

**Alternatives considered:**

- **Normalized relational model as the logical model** (a table per record type and domain): every domain change becomes a SQL migration, and the expected project sizes do not need relational queries.
- **Generic property graph** (nodes, edges, and property bags): loses type safety, scatters domain structures such as netlists across many edges, and widens the surface for unvalidated model output.
- **Event sourcing with the log as the source of truth:** old events must remain replayable forever, which makes migrations the hardest kind, and files edited outside Text2Create cannot be represented as events.

**Validation required:** the #10 implementation must confirm the model with committed fixtures, byte-identical round trips, and invariant tests, including an illustrative ESP32 project.

**Consequences:** the whole project is held in memory, which is expected to be acceptable for single-user local projects of hundreds to a few thousand records. Because provenance is append-only, the document grows with every change. Provenance retention, change history granularity, and rollback semantics are decided in [ADR-0018](#adr-0018-project-history-and-rollback).

---

## ADR-0009: macOS as the initial target platform

- **Status:** Accepted
- **Date:** 2026-11-26

**Context:** Supporting several operating systems from the start would slow down core development.

**Decision:** Target macOS first. Avoid unnecessary platform-specific assumptions so that Windows and Linux support can be evaluated later.

**Consequences:** CI for application code will need macOS runners. Some engineering tools behave differently across platforms, which must be considered before expanding.

---

## ADR-0010: Monolithic, single-orchestrator architecture

- **Status:** Accepted
- **Date:** 2026-11-26

**Context:** Distributed architectures and multi-agent frameworks add significant complexity before the core workflow has been proven.

**Decision:** Build a single desktop application with a single task orchestrator. Do not introduce microservices or multi-agent frameworks at this stage.

**Consequences:** Simpler development, debugging, and security review. This decision may be revisited later with evidence of a concrete need.

---

## ADR-0011: Explicit approval for consequential operations

- **Status:** Accepted
- **Date:** 2026-11-26

**Context:** Text2Create is intended to execute operations on the user's machine based on AI-generated plans. AI output can be wrong or manipulated through prompt injection.

**Decision:** Consequential operations require explicit user approval. Tools operate with least privilege. The exact classification of operations and approval granularity will be defined during Milestone 4.

**Consequences:** Some friction for users in exchange for safety and trust. The approval system is a core component, not an optional feature.

---

## ADR-0012: Vite and npm for the frontend toolchain

- **Status:** Accepted
- **Date:** 2026-11-26

**Context:** The application skeleton needs a frontend build tool and a package manager. ADR-0004 left the build tool open.

**Decision:** Use Vite as the frontend dev server and bundler, and npm as the package manager. TypeScript is type-checked with `tsc -b` using project references. Package install scripts are disabled through `.npmrc` (`ignore-scripts=true`).

**Consequences:** Vite is the default choice in the Tauri templates, which keeps the setup close to upstream documentation. npm ships with Node.js, so contributors need no additional package manager. State management, component library, and styling remain open.

---

## ADR-0013: Application bundle identifier

- **Status:** Accepted (provisional)
- **Date:** 2026-11-26

**Context:** Tauri requires a unique reverse-domain bundle identifier. On macOS it becomes the application's permanent identity: it determines the bundle ID, the application data directory, Keychain item scope, code signing, notarization, and update channels.

**Decision:** Use `io.github.ensarsnr.text2create`.

**Consequences:** Changing the identifier after users exist makes macOS treat the application as a different app and requires data and settings migration. The identifier is tied to the current GitHub account; if the project moves to an organization or acquires its own domain, the identifier should be reconsidered **before the Public Alpha (Milestone 7)**, after which it should be treated as final.

---

## ADR-0014: Project IR schema definition, domain extensions, and strict loading

- **Status:** Accepted (provisional)
- **Date:** 2026-11-27

**Context:** [ADR-0008](#adr-0008-structured-project-state-through-a-project-ir) defines what the Project IR contains. The IR must support many domains (electronics, embedded systems, robotics, CAD) without making the shared core complex, and it receives untrusted input from models, files, and tools.

**Decision:**

- **Rust types are the source of truth.** Core records are closed Rust types that reject unknown fields. Any JSON Schema is generated from these types, never maintained by hand. There is no runtime JSON Schema validation.
- **Compiled-in, versioned domain codecs.** Each domain is a Rust codec with its own identifier and version, compiled into the application. Domain payloads are decoded into typed Rust structures, validated, and re-encoded; stored payloads must equal their re-encoded form. Domains report the record identifiers their payloads contain so that the core can enforce referential integrity. Third-party schema loading remains a non-goal ([Architecture](ARCHITECTURE.md#non-goals-for-now)).
- **Strict loading.** Input is parsed with a strict JSON parser that rejects repeated object keys at any depth, non-integer numbers, and out-of-range integers before conversion into JSON values. Version checks run before typed parsing.
- **Unknown data is rejected, not preserved.** Unknown fields, unknown enum values, unavailable domains, and newer format or domain versions cause loading to fail without modifying the file. Older versions are migrated after a backup ([ADR-0016](#adr-0016-project-ir-error-locations-and-versioned-migrations)). There is no mechanism that carries unknown data through a save.
- **No floating-point numbers and no core unit type.** Exact non-integer values are canonical decimal strings. Units and their semantics belong to domains.
- **Canonical serialization.** The same state always produces the same bytes, and fixtures are compared byte for byte.

**Alternatives considered:**

- **One closed Rust type tree containing all domains:** strongest compile-time checks, but every domain change becomes a core schema change, and the core accumulates every domain's dependencies.
- **Runtime JSON Schema per domain:** domains could be added without code, but invariants beyond structure still need Rust code, which creates two validation layers, and Rust code loses type safety.
- **Preserving unknown fields on save:** avoids data loss when an older application opens a newer file, but lets unvalidated data persist in the IR. Rejecting the file achieves the same goal of not losing data.

**Validation required:** the #10 implementation must demonstrate the domain interface with a test-only domain and must include negative tests for every rejection rule in [PROJECT_IR.md](PROJECT_IR.md).

**Consequences:** domain payloads pass through an untyped boundary between the core and the domain codec, which must be covered by tests. Opening a project created by a newer application version fails until the application is updated. Adding a domain requires a new application release. Specification details and the decisions taken while specifying v1 are in [PROJECT_IR.md](PROJECT_IR.md#specification-decisions).

---

## ADR-0015: SQLite library, schema migrations, and project layout

- **Status:** Accepted (provisional)
- **Date:** 2026-11-27

**Context:** ADR-0006 selects SQLite but leaves the access library, migration approach, and database layout open (#12). Projects should be easy to move and back up, the stored IR must stay validated, and a failed write must not damage a project.

**Decision:**

- **Library:** `rusqlite` with its `bundled` feature, in a separate `text2create-store` crate without a Tauri dependency. The bundled SQLite is built from source, so the SQLite version does not depend on the system. It must be at least 3.54.0 (`libsqlite3-sys` 0.39, `rusqlite` 0.41), which fixes RUSTSEC-2026-0459 for databases opened together with a `-wal` file.
- **Layout:** one self-contained directory per project, named by its project ID, under `projects/` in the application data directory (`~/Library/Application Support/io.github.ensarsnr.text2create/` on macOS, per ADR-0013). Each directory contains `project.sqlite` and, after a Project IR migration, its backups in `backups/` (ADR-0016). Artifact files are stored in `files/` in the same directory (ADR-0017). There is no global database. The project list is built by reading each project database.
- **Storage of the IR:** the database stores the Project IR document in canonical JSON in a single row, together with copies of the project ID, name, and update time for listing. Stored data is written only from the output of the write path and read only through `Project::load`, so every IR validation rule applies. Relational tables can be added later through schema migrations when a feature needs them.
- **Migrations:** ordered SQL scripts compiled into the application. The schema version is the SQLite `user_version`, and the SQLite `application_id` identifies project databases. Pending migrations run automatically when a project is opened, in one transaction. Databases from a newer schema version, and SQLite files that are not project databases, are refused without modification.
- **Writes:** WAL mode with `synchronous = FULL`. Each save is one transaction, and the open project changes in memory only after it commits. A revision counter rejects a save from a connection that opened the project before another connection saved it. A new project is written to a staging directory that is renamed into place only after the database has been committed.

**Alternatives considered:** a global database for all projects, which makes projects hard to move and back up; a relational mapping of every IR record, which duplicates the model before any feature needs queries; `sqlx` or `diesel`, which add an async runtime or an ORM with code generation; and the `rusqlite_migration` crate, which adds a dependency for a few lines of code.

**Consequences:** projects can be copied as directories once they are closed. Saving rewrites the whole document, which is acceptable for the expected project sizes (measured in #43). Listing reads every project database. Opening a project from an arbitrary location requires a later change. Concurrent writers are detected but not merged.

---

## ADR-0016: Project IR error locations and versioned migrations

- **Status:** Accepted (provisional)
- **Date:** 2026-11-27

**Context:** ADR-0014 rejects documents from older format or domain versions until migrations exist, and promises that they will be migrated after a backup ([#11](https://github.com/ensarsnr/Text2Create/issues/11)). Errors must also say where invalid data is, so that the user interface and a model repair loop can point at it. ADR-0014 keeps the Rust types as the only definition of the schema.

**Decision:**

- **No JSON Schema validation.** The Rust types, the domain codecs, and the invariants stay the only validation layer. No schema library is added.
- **Error locations are JSON Pointers.** Every rejection, from strict parsing to the invariants and domain rules, reports the location of the invalid data as a JSON Pointer (RFC 6901), both as a value and inside a message that can be shown to the user. Locations are recorded with `serde_path_to_error` only after a parse has failed, by parsing the same input again, so valid input pays nothing for them.
- **Domain rules.** A domain codec can check project-wide rules (`check_project`) in addition to its payload rules. They run after the core invariants, when loading and on the write path.
- **Migrations run on the strictly parsed JSON value**, because an older document does not match the current types. Format steps are compiled into the IR crate and run first, in order; each domain then migrates its own payloads one version at a time (`migrate_entity`), and the core normalizes the result with the current codec. Format version 1 is the first version, so there are no format steps yet; the framework is tested with a synthetic older format.
- **Migrations are recorded and revalidated.** Each step adds a provenance record with the `system` actor (`project-ir` for format steps, `domain:<id>` for domain steps) and a `migration` activity, and is the new `modified` of every record whose data it changed. For format steps, the core finds these records by comparing each record before and after the step. Existing provenance records are kept. The result must pass the complete loading pipeline. Newer and unknown versions are refused without modification. Migrations are deterministic and use no external services.
- **Migration requires the user's approval** (ADR-0011): it changes the stored project permanently, and older builds can no longer open the result. The store first returns a migration plan (the project revision and the steps) without changing anything, and migrates only with that plan; if the project or the available versions changed since, it refuses. The approval flow does not exist yet ([#26](https://github.com/ensarsnr/Text2Create/issues/26)), so until then the application does not open projects that need a migration and never migrates them. It explains which migration would be needed.
- **Backup before saving.** The store migrates in memory first. Only if that succeeds does it copy the database with SQLite `VACUUM INTO`, which includes committed data still in the WAL file, into `backups/` in the project directory. It then verifies the copy and moves it into place, and saves the migrated document in one transaction. Loading never migrates.

**Alternatives considered:** a JSON Schema library, which would create a second definition of the schema (ADR-0014); hand-written path tracking, which duplicates a small, widely used library; keeping a Rust type tree for every old version, which grows with every release; copying the database file directly, which misses data in the WAL file; the SQLite online backup API, which needs an additional `rusqlite` feature for the same result; and migrating automatically when a project is opened, which would change user data permanently without approval.

**Consequences:** callers of `Project::load` handle `LoadError::needs_migration` explicitly. Until [#26](https://github.com/ensarsnr/Text2Create/issues/26) provides an approval flow, projects that need a migration cannot be opened in the application. A migrated project cannot be opened by an older build. Backups accumulate in the project directory and are not cleaned up automatically. Domain kinds cannot be renamed by a domain migration; that requires a format step.

## ADR-0017: Artifact file storage

- **Status:** Accepted (provisional)
- **Date:** 2026-11-28

**Context:** Artifacts are recorded in the Project IR with a path, ownership, and the digest and size of their last recorded content (ADR-0014), but their files were not stored yet ([#13](https://github.com/ensarsnr/Text2Create/issues/13)). Writing files on behalf of models and tools must not reach outside the project directory, must not overwrite the user's work, and must never leave the IR claiming content that is not on disk. A file system operation and a SQLite transaction cannot be one atomic operation.

**Decision:**

- **Layout.** Artifact files are stored in `files/` inside the project directory, and an artifact path is relative to it. Internal files (`project.sqlite`, `backups/`) cannot be named by an artifact path, also on case-insensitive file systems. New content is prepared in `.staging/` in the project directory.
- **Confinement.** Paths are validated lexically by the IR (`ProjectPath`) and again by the store. Files are opened one component at a time, relative to the handle of the containing directory, with `O_NOFOLLOW` (`openat`, through `rustix`). A symbolic link anywhere in an artifact path, including `files/`, is refused, even if it points inside the project. Because checking and opening are one operation, a link created concurrently cannot redirect an access. Existing files are never written through, only replaced by a new file, so hard links cannot be used to change files elsewhere. Two artifacts whose paths differ only in letter case are refused, because they name one file on the default macOS file system.
- **Writes go through the write path.** `OpenProject::write_artifact` computes the SHA-256 digest and size of the bytes it writes and records them with `record_artifact_content`. The producer is the change's source, so the provenance record names the user, model, tool, or system component, and the task run when there is one. The change is validated before any file is touched, and saved only after the file is in place.
- **Order of a write.** The content is written to `.staging/` and flushed. It is then moved into place in one step: with "no replace" semantics (`RENAME_EXCL`) when the file must not exist, or by exchanging it with the current file (`RENAME_SWAP`) when replacing. After an exchange, the previous file is checked against the expected digest and exchanged back if it differs. Both the target directory and `.staging/` are flushed, and the record is saved. If a flush or the save fails, the new file is removed or exchanged back, and the directories changed by that are flushed again.
- **Explicit replacement.** A write states whether the file must not exist (`Create`) or replaces a file with the recorded digest the caller expects (`Replace`). A file that exists without recorded content, or that differs from its recorded content, is never overwritten. The file of a `user`-owned artifact can be replaced only by a change whose source is the user, until the approval flow ([#26](https://github.com/ensarsnr/Text2Create/issues/26)) can authorize other sources. A file that already has exactly the new content is not rewritten; only the record is added.
- **External changes are reported, not repaired.** `OpenProject::check_artifacts` compares every file with its recorded content and reports it as unchanged, missing, changed, present without recorded content, or unreadable (for example because of a symbolic link). The application runs it when a project is opened and returns the result with the project. Nothing is recorded or rewritten because of a difference.
- **Crashes.** If the process stops during a write, `.staging/` can keep a file named after the artifact: unfinished new content, or, after an interrupted replacement, the previous content, whose digest is the recorded one. Staged files are never used as artifact content and are not removed automatically. If the process stops after the file is in place but before the record is saved, the check reports the artifact as changed, or as present without recorded content. Writing the same content again records it without rewriting the file.

**Alternatives considered:** canonicalizing a path and checking that it stays inside the project before opening it, which leaves a window in which a link can be replaced; allowing symbolic links that point inside the project, which requires resolving them safely and gains little for generated files; storing artifact files directly in the project directory, which requires reserving the names of internal files in a way that also holds on case- and normalization-insensitive file systems; recording the content before writing the file, which can leave a record without a file; a transaction log spanning files and the database, which adds complexity that the ordering above avoids; implementing `openat` with `unsafe` calls to `libc`, which the store crate forbids; and implementing SHA-256 in the project.

**Consequences:** two packages are added at runtime (`rustix`, `errno`), and the `sha2` packages, which were already used at build time, are also linked. Artifact paths cannot contain symbolic links. Checking a project on open reads every artifact file, so its cost grows with the total artifact size. Content history and restoring earlier versions are specified in [ADR-0018](#adr-0018-project-history-and-rollback) and not implemented yet; until then, a replacement keeps only the new content. Unicode normalization differences between paths are not detected as conflicts.

---

## ADR-0018: Project history and rollback

- **Status:** Accepted (provisional)
- **Date:** 2026-11-28

**Context:** Users need to see what changed in a project and return to a known-good state after a bad generation or execution, for both the Project IR and its artifact files ([#14](https://github.com/ensarsnr/Text2Create/issues/14)). Provenance records say who or what caused a change, but not what it changed (ADR-0008), and replacing an artifact file keeps only the new content (ADR-0017). Change sets have no operations that remove records, provenance records are append-only, and `rev` only increases. Some effects, such as flashing firmware to a device, cannot be undone at all.

**Decision:**

- **One history entry per saved change.** Every save of a project (creation, `OpenProject::apply`, `OpenProject::write_artifact`, and migrations) adds one entry to a `history` table in the project database, in the same transaction as the document. An entry records the new revision, the provenance record of the change, the change set with its operations in their original order, the previous version of every record the change modified (or that it did not exist), and the SHA-256 digest of the resulting state without the provenance list. A failed or conflicting save adds no entry.
- **Earlier states are rebuilt from previous versions.** The state after the selected entry is rebuilt from the current document by undoing every later entry, newest first: each record it changed is replaced with its previous version, and each record it created is removed. Operations are never inverted one by one, so new operations need no inverse. The rebuilt state must match the digest stored in the selected entry. If any entry in between is missing or cannot be read, or the digest does not match, the rollback stops before anything is changed and reports why.
- **A rollback is a new change.** A rollback is not a change set operation, so models cannot remove records through change sets. It is applied by the IR core (`Project::restore`, without I/O) and accepted only from the user. It keeps every existing provenance record and adds one provenance record with a new `restore` activity that names the provenance record of the target state. The activity is added to format version 1 without a version change, because no version of Text2Create has been released. A record whose content changes gets `rev + 1` and the new record as `modified`; `created` does not change; unchanged records keep their provenance. A record that returns after an earlier rollback removed it continues from its highest earlier revision, so a pinned revision never names two different contents. The final document passes the complete loading checks and is recorded as a new history entry with its own digest, so the rollback can itself be rolled back.
- **Provenance records are kept indefinitely.** They stay append-only after a rollback, because restored records reference them.
- **Artifact content is kept in the project database**, in a table keyed by its SHA-256 digest, so each content is stored once and is saved in the same transaction as the history entry. `write_artifact` stores the new content when it records it. Content larger than 64 MiB is not retained, and states that need it cannot be restored.
- **A plan is approved before a rollback.** The store first produces a rollback plan without changing anything: the records that change, are removed, or return; the files that will be replaced, created, or removed; the `user`-owned artifacts that are kept; the irreversible actions that will not be undone; and anything that blocks the rollback. The user approves the plan (ADR-0011), and the rollback runs only if the project still matches it.
- **`user`-owned artifacts are kept.** A rollback never changes, creates, or removes the file of a `user`-owned artifact, and keeps its record and recorded content as they are, also when the target state does not contain the artifact or records other content for it. The rollback plan and the history screen list them as kept. Because of this, the final document can differ from the target state, and the two are checked separately, in this order:
  1. The target state rebuilt from the history must match the digest stored in the selected entry; otherwise the rollback stops before anything is changed.
  2. The current records, recorded content, and files of `user`-owned artifacts are kept in the rebuilt state.
  3. The resulting final document must pass the complete loading checks; otherwise the rollback stops before anything is changed.
  4. The final document is saved with a new history entry and the digest of the final state. The digest of the target entry is not expected to match it.
- **Generated files are restored without overwriting external changes.** Every file the rollback changes must match its recorded content, and every content it writes must be retained and match its digest. Otherwise nothing is changed and every reason is reported. Files are written with the ADR-0017 steps: staged in `.staging/`, moved into place with an exchange or "no replace" rename, and flushed together with their directories before the database is saved. A file that the target state does not contain is moved to `.staging/` and deleted only after the save; its content stays retained. No file outside `files/` and `.staging/` in the project directory is touched.
- **Interrupted rollbacks are recovered explicitly.** Before any file is changed, the current content of every affected file and a journal row describing the rollback are saved in one transaction. The final save deletes the row in the same transaction as the restored document. If the row still exists when the project is opened, the save did not happen: changes to the project are refused until the user returns the files to their recorded content. Recovery also refuses to change a file that has neither the previous nor the new content.
- **Migrations are a boundary.** Previous versions are stored in the format and domain versions of their time, so entries before the last migration are listed but cannot be restored. A saved migration adds one history entry, however many steps it has, with the provenance record of its last step, no change set, no previous versions, and the digest of the migrated state; its state and later ones can be rebuilt. Rebuilding a state before it fails with an error that names the migration, without undoing anything, and previous versions recorded before it are not read. The backup in `backups/` (ADR-0016) holds the state before the migration.
- **Irreversible actions are shown, not undone.** Domains declare which action kinds have effects outside the project, and history entries of task runs with such actions are marked as irreversible. Such an entry is not offered for rollback. Rolling back to a state before it is allowed after approval, and the rollback plan and the history screen state that its physical or external effects are not undone.
- **No automatic pruning in v1.** History entries and retained content are never deleted automatically. The store reports the size of the history.
- **A basic history screen.** The application lists the history entries with their time, actor, activity, and operations, marks entries that cannot be restored with the reason, and shows the rollback plan for approval.

**Alternatives considered:** a full snapshot of the document per change, whose storage grows with the project size times the number of changes; storing an inverse for every operation, which every new operation would need and which cannot cover external file changes; Git, which adds an external program and a second store; artifact versions as files in the project directory, which bring back consistency problems between files and the database; resetting `rev` and `modified` to their values in the target state, which would let a pinned revision name two different contents; and forbidding rollbacks past irreversible actions, which would block rollbacks for the rest of the project.

**Validation required:** the #14 implementation must show with integration tests that a sequence of changes can be rolled back to every earlier entry and the result validates, that artifact contents and their provenance are restored consistently, that the target state is checked against the digest of the selected entry before `user`-owned artifacts are kept, that the final document with the kept `user`-owned artifacts (also ones the target state does not contain) passes the loading checks and is recorded with its own history entry and digest, and that missing, damaged, or mismatching history, external file changes, and interruptions at every step change nothing or are recovered.

**Consequences:** a schema migration adds the history, content, and journal tables. The project database grows with every change and with retained artifact content, and so does the backup taken before a migration. Rollbacks keep growing the document, because provenance records are never removed. History before #14 is not available, and artifact content recorded before #14 can only be restored while the file still has it.

---

## ADR-0019: Frontend component tests with Vitest and React Testing Library

- **Status:** Accepted
- **Date:** 2026-12-03

**Context:** The project start screen and workspace ([#15](https://github.com/ensarsnr/Text2Create/issues/15)) are the first frontend views with behavior worth testing, and the issue asks for a frontend test tool to be chosen. The tests must run without the desktop app and without a Rust build.

**Decision:** Test React components with Vitest in a jsdom environment and React Testing Library, which queries the rendered page by role, label, and text. Vitest reuses the Vite configuration (ADR-0012). Tauri commands are replaced in tests with `mockIPC` from `@tauri-apps/api/mocks`, so the tests check the command names and arguments that the frontend sends. `@testing-library/user-event` and `@testing-library/jest-dom` are not used, to keep dependencies to a minimum. Tests run with `npm test` and in CI.

**Alternatives considered:** Jest, which needs a separate TypeScript and module transform next to Vite; happy-dom instead of jsdom, which is faster but less complete; end-to-end tests of the desktop app with WebDriver, which remain open for later milestones and do not replace component tests.

**Consequences:** Adds four npm development dependencies and their transitive packages, none of which are distributed (see [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)). Behavior of the real Rust commands is covered by the Rust tests, not by the component tests.

---

## ADR-0020: AI provider interface and HTTP transport

- **Status:** Accepted (provisional)
- **Date:** 2026-12-13

**Context:** ADR-0007 decided that all AI access goes through a provider-neutral adapter layer, but left open the shape of the interface, how capability differences are handled, and whether adapters use provider SDKs or plain HTTP ([#16](https://github.com/ensarsnr/Text2Create/issues/16)). The first adapters (OpenAI #18, Ollama #19) and the first AI feature (requirement understanding #20) need this interface. Model output is untrusted input, API keys must never reach the frontend, logs, or prompts, and agent or orchestration frameworks are not adopted without a separate research issue.

**Decision:**

- **A separate crate.** The interface is the `text2create-ai` crate in the Rust workspace, without Tauri, Project IR, or HTTP dependencies. Only the Rust core calls providers; the frontend never sees API keys or provider requests.
- **One object-safe `Provider` trait.** An adapter reports its name and a static list of model descriptors, and answers a chat request by returning a stream of events (`TextDelta`, then `Finished` with the finish reason and token usage). Streaming is the only call shape: a model without streaming yields its whole text as one delta. The trait has no `async fn`, so the application can hold providers as `Box<dyn Provider>` without a macro crate. Nothing is sent before the stream is first polled, and dropping the stream aborts the request.
- **Requests** have a model identifier, optional system instructions, the conversation (user and assistant messages, ending with the user's), the output form (text, or JSON with a name and a JSON schema), and an output token limit. Tool requests are not part of the interface yet; they are added with their first user.
- **Capability descriptors make differences explicit.** Each model declares its context size, output token limit, structured output support (none, valid JSON only, or schema-constrained), tool calling, and streaming. Before anything is sent, a request is refused with a clear error if the model is unknown, the output limit is out of range, or the model lacks a capability the request needs: JSON output needs at least valid-JSON support, and a request can require schema enforcement. Callers choose models by their capabilities instead of the interface reducing every provider to the lowest common denominator.
- **Output is validated in every case.** Schema-constrained output is still parsed strictly into a Rust type (with unknown fields denied), output that was cut off at its token limit or refused is rejected, and the result is validated again like any other input before it is used (for project changes, by the Project IR). A stream that sends far more text than its token limit allows is stopped.
- **Time limits and cancellation are applied once, by the caller, not by each adapter.** A request has a total limit and an idle limit (the longest time without an event, including the first one), and a cancellation handle that stops it immediately. The handle is a small type on Tokio's `Notify`, so `tokio-util` is not needed.
- **One error model:** authentication, rate limit (with the requested delay), timeout, cancellation, invalid output, refusal, provider unavailable, invalid request, unknown model, and unsupported capability. Rate limits, timeouts, and unavailability are marked as retryable; retries are left to the caller. Error messages are written by the adapter and never contain API keys, request headers, or response bodies verbatim.
- **Direct HTTP instead of provider SDKs.** Adapters call the providers' HTTP APIs through one shared asynchronous HTTP client and parse their streaming responses themselves. The client is chosen with the first adapter (#18). Rust SDKs for these providers are mostly community-maintained, differ in coverage and release cadence, and each brings its own HTTP stack, error types, and logging, which would make it harder to map errors consistently and to keep keys out of logs. OpenAI-compatible endpoints let one adapter serve several providers and local servers.
- **The runtime is Tokio**, which Tauri already uses.
- **A scripted test double.** The crate's `fake` feature provides a fake provider that answers with scripted events, errors, waits, and hangs, records the requests it receives, and counts responses that were not dropped. Tests use paused Tokio time, so time limits are tested deterministically.

**Alternatives considered:** `async fn` in the trait, which is not object safe without the `async-trait` macro crate; separate methods for complete and streamed responses, which every adapter would implement twice; a blocking interface on threads, which does not fit Tauri's asynchronous commands; provider SDKs (see above); time limits in each adapter, which would differ between adapters; a dynamic model registry, which is not needed yet (static descriptors are enough); and agent frameworks, which are out of scope.

**Validation required:** the OpenAI (#18) and Ollama (#19) adapters implement the trait without changes to it, with streaming, structured output, and errors mapped as specified, and requests are aborted when their stream is dropped. If an adapter needs a change, this ADR is updated.

**Update (#19):** the Ollama adapter implements the trait without changes to it (tested against a local server in the form of Ollama's API). Its model list is not static: the registry of ADR-0023 gained listed providers ([ADR-0026](#adr-0026-ollama-adapter-and-listed-models)), and the adapter reports the listed descriptors like any other.

**Consequences:** Adds `futures-core` (one package without dependencies) and Tokio's `time` feature to the workspace; the application does not link the crate until the first adapter uses it. Every adapter must parse its provider's streaming format itself. Structured output is only available from models that declare it.

---

## ADR-0021: API keys in the macOS Keychain

- **Status:** Accepted (provisional)
- **Date:** 2026-12-17

**Context:** Cloud providers need API keys, and SECURITY.md requires them to be kept in the operating system's secure storage, never in plain-text files, the project database, the Project IR, the frontend, logs, or prompts ([#17](https://github.com/ensarsnr/Text2Create/issues/17)). The decision log listed the Keychain integration approach as an open question. The users must be able to add, replace, and remove keys, and to choose a provider and model from the capability descriptors of ADR-0020.

**Decision:**

- **One generic password item per provider in the login keychain.** Its service is the bundle identifier (`io.github.ensarsnr.text2create`, ADR-0013), its account is the provider identifier (`openai`), and its label is `Text2Create API key (<provider>)`. Saving replaces an existing item. Nothing about a key is written anywhere else by Text2Create.
- **`security-framework` binds the Keychain.** The application uses its generic password and item search functions directly, behind a small `SecretStore` trait (save, load, contains, delete) with a Keychain implementation on macOS and an in-memory implementation for tests. On other platforms every operation fails, so keys are never written elsewhere.
- **Keys go in, never out.** The frontend sends a key once, with `save_provider_key`. The key is checked (1 to 512 visible ASCII characters, surrounding whitespace removed) and moved into an `ApiKey` before anything else, and written to the Keychain. No command returns a key: the settings view says only whether one is stored, which is found by a search that reads neither the key nor its attributes. Reading a key (`load`) is for provider adapters (#18) inside the core.
- **Keys stay out of messages.** `ApiKey` cannot be cloned, serialized, or displayed, its `Debug` output is redacted, and its bytes are overwritten when it is dropped. Errors carry only the Keychain status code and fixed text, never a key, and input that is not a known provider is not repeated in errors. Copies outside `ApiKey` (the IPC message, the frontend input until it is cleared, and buffers of the Keychain framework) cannot be cleared from the core.
- **No caching.** Every operation asks the Keychain, so removing a key takes effect immediately.
- **The model choice is not a secret.** It is kept in `ai-settings.json` in the application data directory, replaced by writing a new file and renaming it. A missing, unreadable, or outdated file means that no model is chosen.
- **Models come from the adapters.** The settings list only providers the application supports (OpenAI for now) and the models their adapters describe (ADR-0020). Until the OpenAI adapter exists (#18), it lists no models, and the connection test is added with the adapter.
- **Narrow commands.** `ai_settings`, `save_provider_key`, `remove_provider_key`, and `select_model` are allowed for the main window; there is no general Keychain command.

**Alternatives considered:**

- `keyring` 4.2.0 (MIT OR Apache-2.0, maintained). It is a cross-platform layer whose macOS store uses `security-framework` 3.7 itself, and it adds `keyring-core`, `apple-native-keyring-store`, and `log`. Text2Create targets macOS only, so the extra layer brings no benefit.
- The data protection keychain (`kSecUseDataProtectionKeychain`), which needs a signed application with entitlements. It can be revisited with code signing (Milestone 7).
- Encrypting keys into a file with a key from the Keychain, which adds a second store with no gain.
- Keeping keys in memory only, which makes users enter them again after every start.

**Validation required:** a manual test on macOS shows that keys are saved, replaced, read, and removed in the login keychain by the development build and by the bundled application (see [DEVELOPMENT.md](DEVELOPMENT.md#testing-the-macos-keychain)), and that the OpenAI adapter (#18) reads the key without exposing it.

**Consequences:**

- Adds `security-framework` 3.7.0 and `security-framework-sys` 2.17.0 (MIT OR Apache-2.0). Their other dependencies are already part of Tauri.
- The application now links `text2create-ai` for its model descriptors, which adds `futures-core`.
- The Keychain grants access to the program that created an item. Unsigned development builds change with every build, so macOS may ask the user to allow access to a stored key after a rebuild.
- Keys are not shared between macOS user accounts or machines.

## ADR-0022: OpenAI adapter and HTTP client

- **Status:** Accepted (provisional)
- **Date:** 2026-12-17

**Context:** The minimum working flow needs one capable cloud provider ([#18](https://github.com/ensarsnr/Text2Create/issues/18)). ADR-0020 left the HTTP client to the first adapter. The adapter must stream, support structured output and cancellation, map errors to the common error model, read its key only from the Keychain (ADR-0021), send requests only to the configured endpoint, and be tested without a network connection or API key. ADR-0021 deferred the model list and the connection test to this adapter.

**Decision:**

- **A crate for adapters.** Adapters live in `text2create-providers`, which depends on `text2create-ai` and the HTTP client but not on Tauri (verified in CI). `text2create-ai` stays free of HTTP. The `Provider` trait was implemented without changes.
- **`reqwest` 0.13 over rustls.** Default features are off; only `rustls` is enabled: rustls 0.23 with the `aws-lc-rs` cryptography provider, and server certificates verified by macOS through `rustls-platform-verifier`, so the system's trust settings apply. HTTP/1.1 only; no cookies, compression, or proxies from the macOS system settings.
- **Narrow network access.** An endpoint must be HTTPS; plain HTTP is accepted only on this computer (`localhost`, `127.0.0.1`, `::1`), for tests. Redirects are not followed. Connections time out after 15 seconds and connection tests after 30 seconds; the total and idle limits of requests are applied by `run` (ADR-0020). One event may be at most 8 MiB, a streamed response 64 MiB, and an error response is read up to 64 KiB.
- **The Responses API.** Requests go to `POST /v1/responses` with `stream: true` and `store: false` (OpenAI does not keep the response for later retrieval), the system instructions as `instructions`, the conversation as `input` messages, `max_output_tokens`, and `text.format`: `text`, or `json_schema` with the request's name and schema and `strict` set when the request requires the schema (`json_object` for models that only guarantee JSON). Of the server-sent events, `response.output_text.delta` carries the text; `response.refusal.*` marks the response as refused; `response.completed` ends it with the token usage; `response.incomplete` ends it at the output limit (`max_output_tokens`) or as refused (`content_filter`) and fails otherwise; `response.failed` and `error` fail it. Other events are ignored, so new event types do not break the adapter. The event shapes follow OpenAI's API reference and the type definitions of its official Python SDK.
- **Error mapping.** HTTP 401 and 403 are authentication errors. HTTP 429 is a rate limit with the delay from `retry-after-ms` or `retry-after`; for exhausted quotas, credits, or spending limits no delay is given. HTTP 404 and the code `model_not_found` mean an unknown model; other 4xx statuses are invalid requests; 5xx statuses make the provider unavailable; policy codes (`invalid_prompt`, `bio_policy`, `misalignment_policy_violation`) are refusals. Connection failures, interrupted responses, and time limits map to unavailability and timeouts, and cancellation is reported by `run`. Messages from OpenAI and its response bodies are never shown, because they can repeat part of the key or the request; only short error codes such as `invalid_json_schema` are added to messages.
- **Models.** The adapter describes the four current models that OpenAI's model overview recommends: `gpt-6.3-astra`, `gpt-6.2-sol`, `gpt-6.1-terra`, and `gpt-6-luna`. Each has a context window of 1,050,000 tokens (at most 922,000 of them input), at most 128,000 output tokens, and supports Structured Outputs, streaming, function calling, and the Responses API, according to their model pages on 2026-12-17. Older models are left out: most are deprecated or shut down. The list is static (ADR-0020) and must be updated when OpenAI changes its models.
- **Keys.** The application reads the key from the Keychain for every use and creates an adapter with it; the adapter keeps it only in a sensitive `Authorization` header, which is redacted in debug output, and overwrites the temporary buffer that built the header. The header's own copy and the buffers of the HTTP and TLS libraries are freed but cannot be overwritten.
- **Connection test.** `test_provider_connection` retrieves the chosen model, or the provider's first model if none is chosen, with `GET /v1/models/<id>`, which generates nothing. It returns only the model's identifier, never the key, and does not hold the settings lock while it waits. The main window may call it; no other permission is added.
- **Tests without a network.** The `test-server` feature provides a small HTTP server on `127.0.0.1` with scripted replies. Tests check requests, streaming, JSON and JSON Schema output, the error mapping, broken responses, redirects, size limits, and that cancelling, timing out, or dropping a request closes its connection. A manual test with a real key reads the key from the Keychain and is never run in CI.

**Alternatives considered:**

- `native-tls`, which uses Apple's Secure Transport: deprecated by Apple and without TLS 1.3.
- rustls with the `ring` provider: about as many packages, but `reqwest` then needs a process-wide default provider or a hand-built TLS configuration.
- `hyper` without `reqwest`: fewer abstractions, but connection handling, TLS setup, and time limits would be written here.
- The Chat Completions API: OpenAI recommends the Responses API for new integrations.
- OpenAI's or community SDK crates (see ADR-0020), and mock server crates such as `wiremock` or `mockito`, which bring more dependencies than the small test server.
- Listing more models, including deprecated ones.

**Validation required:** the manual test with a real key ([DEVELOPMENT.md](DEVELOPMENT.md#testing-the-openai-adapter)) shows that the connection test, streamed text, schema-constrained JSON, and cancellation work against the real API with the key from the Keychain, in the development build and the bundled application. The Ollama adapter (#19) completes the validation of ADR-0020.

**Consequences:**

- Adds 34 runtime packages (`reqwest`, `hyper`, `rustls`, `aws-lc-rs`, and their dependencies) and 2 build-time packages, all under permissive licenses (see [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)). `aws-lc-sys` compiles C code, which needs the Xcode command line tools that Tauri already needs.
- Exhausted quotas are reported as rate limits, which the error model marks as retryable, although waiting does not help; their message does not say that the quota is exhausted. A 403 for an unsupported region is reported as an authentication error.
- Proxies configured in the macOS system settings are not used.
- The model list ages with OpenAI's releases and deprecations.

---

## ADR-0023: AI application service and AI request commands

- **Status:** Accepted (provisional)
- **Date:** 2026-12-17

**Context:** ADR-0020 defines how adapters answer requests and how a request is run with time limits and cancellation; ADR-0021 stores API keys in the Keychain, without caching, and keeps the user's model choice. The AI features (#20 to #24) need one way to send a request to whichever model the user chose, without provider-specific code, and the provider adapters (OpenAI #18, Ollama #19) need a place to plug in without changes to the application. The frontend needs to send requests and receive streamed text without seeing keys or provider details.

**Decision:**

- **A service module in `text2create-ai`**, not a new crate, and still without a Tauri dependency. The application registers each provider in a `Registry` with an identifier, a name, the model descriptors of its adapter, whether it needs an API key, and a function that creates the adapter. A new adapter is added by registering it; the service and the commands do not change. A provider can also register a connection check, which creates its adapter with the key and confirms that the provider accepts the key and offers a model without generating text; the settings' connection test (#18) uses it, so the application has no provider-specific code.
- **Three steps.** `prepare` finds the provider and model and validates the request: at least one message, at most 256, no empty message, at most 1 MiB of instructions, messages, and schema together, a structured output name of 1 to 64 letters, digits, `_`, or `-`, and the capability check of ADR-0020. A request without an output limit gets 4,096 tokens, or the model's limit if it is lower. `connect` creates the adapter, with the key only for providers that need one. `run` runs the request with ADR-0020's `run`. Invalid requests are refused before the Keychain is asked for a key, and nothing is sent before `run`.
- **Keys are read per request.** The application core reads the key from the Keychain just before `connect` and drops it right after, so removing a key takes effect for the next request. A provider that needs a key and has none fails with a "not configured" error, and its adapter is not created.
- **No retries and no tools.** A request is sent once; errors say whether a later retry may succeed and how long the provider asked to wait, and the caller decides. Model output is returned as data: the service executes nothing, has no access to projects, and grants no permissions. Features that turn output into project changes go through the Project IR's validation and the user's approval like any other change.
- **Structured output is parsed as JSON**, and output that was cut off, refused, or is not JSON fails. The service does not validate it against the schema; each feature parses it into its own Rust types (with unknown fields denied) and validates it before use (ADR-0020). Text that was cut off or refused is returned with its finish reason.
- **One error model for the application:** the kinds of the provider errors plus "not configured", each with a stable identifier (such as `rate_limited`), a message for the user, whether it is retryable, and the requested delay. Messages are the adapters' safe messages (ADR-0020) and repeat neither keys nor unknown provider identifiers.
- **Two commands.** `run_ai_request` takes a request identifier from the frontend, the request (instructions, conversation, output form, and output limit), and a Tauri channel. The request names no provider or model: it uses the model chosen in the AI settings, so choosing a model and running a request stay separate. The channel receives a `started` event with the provider and model, then the text as it arrives; the command returns the complete result or a failure with its kind. `cancel_ai_request` cancels a running request by its identifier. At most four requests run at once, an identifier can be used by one running request at a time, and a request whose channel can no longer be delivered (the frontend is gone) is cancelled. The commands use ADR-0020's default limits: ten minutes in total and two minutes without an event.

**Alternatives considered:**

- A separate service crate, which would add a crate for a few hundred lines that depend only on `text2create-ai`.
- Keeping adapters or keys in memory between requests, which would let a removed key be used until the application restarts (ADR-0021 requires removal to take effect at once).
- Tauri events instead of a channel. Events are global and can be received by any listener; a channel belongs to one command call and delivers its messages in order.
- Letting each request name its provider and model, which mixes the model choice into every feature.
- A JSON Schema validation crate, which adds dependencies while features must still parse the output into their own types.
- Automatic retries, which can repeat costs and hide rate limits from the user.

**Validation required:** the OpenAI adapter (#18) is registered with its models, adapter, and connection check, and an AI request reaches it with the stored key (tested against a local test server, not yet against the real API). The Ollama adapter (#19) is registered without changes to the service or the commands, and the first AI feature (#20) uses the service.

**Update (#19):** the Ollama adapter needed one change to the service, because its models are the ones the user installed and cannot be registered in advance: a provider can be registered with a function that lists its models instead of a fixed list, and its adapter is created with the descriptor of the requested model. The request commands did not change; the settings gained one command to list models. See [ADR-0026](#adr-0026-ollama-adapter-and-listed-models).

**Update (#83):** the function that lists a provider's models receives the API key like the adapter, so that Gemini, a cloud provider whose models change often, can list the models of the user's key. See [ADR-0027](#adr-0027-gemini-adapter).

**Consequences:**

- No new dependencies: the channel is part of Tauri, and the application's tests use the fake provider of `text2create-ai`.
- The main window may call `run_ai_request` and `cancel_ai_request`. The frontend can send any request text with the user's key; each request costs what the provider charges, so features must make clear when they send one. The size and concurrency limits bound a single request, not the total cost.
- The application has no logging; the commands write no request, response, or key anywhere.

## ADR-0024: Requirement extraction and the Understand crate

- **Status:** Accepted (provisional)
- **Date:** 2026-12-23

**Context:** The first AI feature turns a user's description of a project into requirements in the Project IR ([#20](https://github.com/ensarsnr/Text2Create/issues/20)), the "Understand" step of the workflow. The issue requires validated records with provenance, an explicit "not supported yet" for projects outside the supported domains, detection of ambiguities, separation of instructions from the user's text, prompts versioned in the repository, tests with fixed model outputs including malformed and adversarial ones, and a manual evaluation against real providers. Model output is untrusted input (ADR-0020), and the Project IR accepts model changes only through the write path with a model interpretation source (ADR-0014, #43). The Project IR has no schemas for the MVP domains yet (#30, #44), and v1 has no record type for open questions.

**Decision:**

- **A `text2create-understand` crate** holds the AI features of the Understand step: prompts, output schemas, validation, and the conversion into change sets. It depends on `text2create-ai` and `text2create-ir`, has no Tauri dependency (checked in CI), and sends nothing itself: features build requests for the AI service (ADR-0023) and read its responses. `text2create-ai` stays free of the Project IR, and the Project IR stays free of AI. Clarification questions (#21) are expected to follow here.
- **Versioned prompt and schema.** The instructions are a Markdown file in the crate (`prompts/requirements-v1.md`), compiled into the application, with a version (`requirements-v1`) that changes with the prompt or the schema. The schema follows the subset that providers accept for constrained output (all properties required, nullable optional values, no other properties), and the request requires schema-constrained output, so models with valid JSON only are refused until an evaluation shows that they work.
- **Instructions and data apart.** The instructions are the system message; the description is the only user message, sent unchanged after its line breaks and surrounding whitespace are normalized. Descriptions have at most 4,000 characters and no control characters other than line breaks. The instructions tell the model to treat the description as data.
- **The answer is validated strictly and as a whole.** It is parsed with the Project IR's strict JSON parser, unknown fields are refused (so the model cannot set a status, identifier, or provenance), every text must fit its IR type, and the counts are limited (25 requirements, 10 acceptance criteria each, 10 open questions). A requirement from the user must quote the description exactly, ignoring only differences in whitespace; an inferred requirement must give a rationale. A supported project needs at least one domain and one requirement; an unsupported one has a reason and nothing else. An answer that breaks any rule is refused as a whole, without repair; error messages name the rule and never repeat the answer.
- **Requirements are added as `proposed`** through the write path, in one change set, with a model interpretation source: the provider, the model, and SHA-256 digests of the prompt (version, instructions, description, and schema) and of the answer. The user confirms or rejects them later; nothing else is changed. They are added without a separate review step, because proposed requirements are suggestions that the user decides on, and the change can be rolled back (ADR-0018).
- **Domains.** The supported domains are the MVP domains: electronics, embedded systems, and robotics. A project outside them is reported as not supported yet, with the model's reason, and the project is not changed. The domains of a supported project are reported but not declared in the project until their schemas exist (#30, #44).
- **Open questions are returned, not stored.** The Project IR v1 has no record for them; the clarification flow (#21) decides how they are asked and how answers become requirements.
- **One command.** `extract_requirements` takes a request identifier, the identifier of the open project, the description, and an event channel, and runs like any AI request (ADR-0023): cancellable, streamed, with the chosen model. The project is checked before the request is sent and again before the change is applied, so a project that was closed or replaced in the meantime is not changed.
- **Tests and evaluation.** Committed examples (`fixtures/requirements/`) have a description, expectations, and a hand-written answer; the automated tests apply each answer to a new project and check malformed and adversarial answers. A manual evaluation, an ignored test, sends the examples to the real OpenAI API and checks the answers against the expectations and the Project IR; it is not part of CI.

**Alternatives considered:**

- The feature in the application crate, which would put pure validation logic behind Tauri in tests, or in `text2create-ai`, which would tie the provider interface to the Project IR.
- Repairing answers (dropping invalid requirements, turning a wrong quote into an inferred requirement), which would add records that the model did not give as such.
- Fuzzy quote matching, which cannot tell a paraphrase from a fabricated quote.
- A review step before anything is written, which duplicates the confirmation of proposed requirements.
- Storing open questions in the Project IR, which needs a new record type (a format change) before the clarification flow defines what it needs.

**Validation required:** the manual evaluation passes for the committed examples with a current OpenAI model, and the composer (#22) shows the outcome. If models often paraphrase quotes, the matching rule is revisited.

**Consequences:**

- No new packages: `sha2` is already used by `text2create-store`.
- The main window may call `extract_requirements`. Each extraction is one paid request; nothing is retried.
- Requirements extracted twice from the same description are added twice; detecting duplicates is left to the clarification flow.
- Robotics is accepted although no robotics issue exists yet; its requirements are stored like any other.
- [ADR-0025](#adr-0025-clarification-questions) adds a suggested default to each open question (prompt `requirements-v2`) and starts a clarification with the open questions.

## ADR-0025: Clarification questions

- **Status:** Accepted (provisional)
- **Date:** 2026-12-23

**Context:** Requirement extraction (ADR-0024) returns open questions about missing or unclear information but does not store them. [#21](https://github.com/ensarsnr/Text2Create/issues/21) asks for a small number of prioritized questions, answers that update the requirements traceably, a stopping rule (proceed when the information is complete or when the user accepts defaults), defaults that are shown and never applied silently, and a loop that ends and never asks the same question twice. The Project IR v1 has a requirement origin for clarifications (a question and its answer), an operation that edits a requirement (the model may edit only `proposed` ones), and inputs of a change set, but no record for questions or conversations.

**Decision:**

- **A clarification session** in `text2create-understand` (`clarification` module) holds the questions of one description: the questions shown, the user's replies, the questions found but not shown yet, and the number of rounds. It starts with the open questions of an extraction. The prompt and schema are versioned like extraction's (`clarification-v1`).
- **Rounds.** At most three questions are shown at a time. The user replies to every shown question: with an answer, by accepting the suggested default, or by skipping it. A round sends one request: the instructions as the system message, and as the only user message a JSON object with the description, the current `proposed` and `confirmed` requirements with their identifiers, the replies of this round, the questions and answers of earlier rounds, the questions not shown yet, and whether further questions may be asked. Rejected and superseded requirements are not sent.
- **Validation and traceability.** The answer is validated as in ADR-0024, strictly and as a whole. Each change names a question answered in this round, and Rust sets the requirement's origin to that question and the user's answer (or the accepted default), so the model cannot invent the user's words. A change adds a `proposed` requirement or edits a `proposed` requirement that was sent, at most once per requirement; confirmed requirements are never changed by the model, and an answer that contradicts one becomes a new proposed requirement for the user to decide. The edited requirements are the inputs of the change set, pinned to their revision, and the provenance record holds the model and the digests of the prompt and answer. An answer that changes nothing applies no change.
- **Defaults.** Extraction and clarification questions have a suggested default or none (extraction prompt `requirements-v2`). A default is shown to the user and becomes an answer only when the user accepts it; the request marks it as an accepted default.
- **Stopping rule.** The session is complete when the model says nothing important is missing, when it has no question that was not asked before, when the user finishes (accepting defaults where the user chooses, and the model is told to ask nothing more), or after five rounds, the last of which asks nothing more. A question is never shown twice: questions are compared after normalization (case, punctuation, whitespace) with every question of the session, and repeats are dropped. At most three questions per round and five rounds bound the length of the loop. Semantic repeats in other words cannot be detected exactly; the instructions forbid them.
- **Session state in memory.** The application keeps one session, for the project it belongs to, in memory; a new extraction replaces it, and it ends when the application quits. The questions are not stored in the Project IR: their effect is stored in the requirements and their origin, and v1 has no record for them.
- **Command.** `answer_questions` takes a request identifier, the identifier of the open project, the replies, whether to finish, and an event channel, and runs like any AI request (ADR-0023). Replies are checked before the request is sent. The changes are applied and the round is recorded together, under the session lock, only if the same project is still open and the session has not moved on; a failed or refused round leaves the project and the questions unchanged, so the same replies can be sent again. `extract_requirements` returns the first questions with identifiers and defaults.

**Alternatives considered:**

- Storing questions and answers in the Project IR, which needs a new record type (a format change) for information whose effect is already recorded in the requirements' origin.
- Keeping the conversation in the frontend and sending it with each request, which would let the frontend state, not the core, decide what was asked and answered.
- Letting the model write the origin of a change, which would let it attribute words to the user.
- Refusing an answer that repeats a question, which would lose valid changes for a repeat that can be dropped safely.

**Validation required:** the manual evaluation runs a clarification round with a current OpenAI model; the composer (#22) shows questions, defaults, and the outcome, and its manual end-to-end test completes describe, clarify, and requirements.

**Consequences:**

- The main window may call `answer_questions`. Each round is one paid request; nothing is retried.
- A clarification does not survive a restart of the application; the requirements it produced do.
- No new packages.

---

## ADR-0026: Ollama adapter and listed models

- **Status:** Accepted (provisional)
- **Date:** 2026-12-24

**Context:** ADR-0007 includes local models through Ollama, for users who need privacy or offline use. [#19](https://github.com/ensarsnr/Text2Create/issues/19) asks for an adapter with streaming and cancellation, a helpful message when Ollama is missing or stopped, capability descriptors that report when a local model is less reliable at structured output, and a connection only to a local endpoint by default. Unlike a cloud API, Ollama has no fixed list of models: the user installs them. The registry of ADR-0023 registers each provider with a fixed list of model descriptors, and adapters check requests against their own descriptors (ADR-0020).

**Decision:**

- **An `ollama` adapter** in `text2create-providers`, on the shared HTTP client (ADR-0022), without new dependencies. It speaks Ollama's native API: `POST /api/chat` with `stream: true`, whose answer is newline-delimited JSON (`message.content` pieces, and a last line with `done: true`, `done_reason`, and token counts). It sends no key. Dropping the stream drops the connection, which stops the response.
- **Only this computer.** The default endpoint is `http://127.0.0.1:11434` (not `localhost`, which may resolve to an IPv6 address Ollama does not listen on), and the adapter refuses any endpoint that is not plain HTTP on this computer. A refused connection reports that Ollama is not running at that address and how to start it. The update below lets the user move Ollama to another computer of their Tailscale network.
- **Listed models.** A provider can be registered with a function that lists its models instead of a fixed list (`ProviderRegistration::listed`). It has no models until the user selects **Refresh models**; the application then calls `GET /api/tags` and `POST /api/show` for each model (at most 200), and stores the descriptors in the registry, replacing the previous ones. Descriptors from outside are checked (identifier length and characters, output limit within the context, no repeats, at most 500). Models whose capabilities lack `completion` (embedding models) are left out. A listed provider's adapter is created with the descriptor of the requested model, so its own capability check works as for other providers.
- **Descriptors.** The context is the model's `<architecture>.context_length`, or 4,096 tokens if its description has none, limited to 16,384 tokens, and each request sets `num_ctx` to it: without it, Ollama uses its own default context and silently drops the start of longer prompts, and Ollama reserves memory for the whole context. The output limit is half the context, at most 8,192 tokens. Tool calling follows the `tools` capability.
- **Structured output.** Ollama constrains the output to a JSON schema given in `format`, so its models are described as schema-constrained, and structured features can use them. That constrains the form of the answer, not its quality: local models are often less reliable, and the settings screen says so. Every answer is validated as for any provider (ADR-0020, ADR-0024), and an unusable answer changes nothing; nothing is retried automatically (ADR-0023).
- **The chosen model survives a restart.** When the user chooses a model of a listed provider, its descriptor is saved with the choice in `ai-settings.json` (it is not a secret). At startup, it becomes the provider's only model until the models are listed again, so requests work without listing first. Listing again updates the saved descriptor, or, if the model is gone, the model is no longer chosen.
- **Errors.** Ollama's error messages are not passed on (ADR-0022): a `404` for a chat request means the model is not installed; other client errors are rejected requests; server errors usually mean that the model could not be loaded, for example for lack of memory; an `error` line ends the response. A server that answers but not like Ollama is reported as such.
- **Settings.** The settings view says whether a provider needs a key and whether it lists its models. A provider without a key shows no key field and refuses to save one. The connection test reads the chosen model's description (`POST /api/show`), which loads and generates nothing. The new command `refresh_provider_models` lists the models without holding the settings lock while Ollama answers.

**Alternatives considered:**

- A fixed list of recommended models, which needs no change to the registry but refuses every other installed model and goes out of date.
- Ollama's OpenAI-compatible endpoint (`/v1`) with the OpenAI adapter, which uses the Responses or Chat Completions API that Ollama implements only in part, and does not describe installed models.
- Listing models automatically when the application starts or the settings open, which contacts Ollama without the user asking and slows the settings when it is stopped.
- Setting `num_ctx` to the size of each prompt, which makes Ollama reload the model whenever the size changes.
- Letting the user set the endpoint, which is not needed for the default installation; it can be added later with the same local-only check.

**Validation required:** the manual test with a local Ollama installation ([DEVELOPMENT.md](DEVELOPMENT.md#testing-the-ollama-adapter)) shows that models are listed, a structured request returns validated output or a clear failure, a stopped Ollama gives the actionable error, and cancellation stops a response. The automated tests use a local server with responses in the form of Ollama's documented API; details that the API reference does not document (the error line, the `404` for a missing model, `done_reason: "length"`, and `<architecture>.context_length`) follow Ollama's behavior as known and are handled defensively, but have not been checked against a real installation yet.

**Consequences:**

- The main window may call `refresh_provider_models`. It contacts only Ollama at its address, this computer unless the user moved it (see the update below).
- Requests to local models cost nothing per request, but use the Mac's memory and processor; a 16,384-token context needs several gigabytes of memory for a mid-sized model.
- Model quality varies widely. The documentation names models to try without promising results.
- No new packages.

**Update (2026-12-30): Ollama on another computer.** The user runs a model (Gemma) on a computer at home and reaches it through Tailscale, so the address of Ollama can now be changed in the AI settings (`set_ollama_endpoint`). Plain HTTP is not encrypted, and prompts contain project content, so:

- **Plain HTTP** is accepted only on this computer and in the user's Tailscale network, whose traffic Tailscale encrypts (WireGuard). That means an address in `100.64.0.0/10` or `fd7a:115c:a1e0::/48`, or a name under `.ts.net`. A `.ts.net` name is used only if the system resolves it to Tailscale addresses; a resolver of the HTTP client refuses it otherwise, so plain HTTP never leaves the Tailscale network.
- **Every other address** must use HTTPS, for example `http://192.168.1.20:11434` on a home network is refused. Redirects are still not followed, and plain HTTP goes to no proxy.
- **Saving:** the address is not a secret and is saved in `ai-settings.json` (`ollama_endpoint`, only when it is not the default). An empty address means this computer. Changing it drops the listed models, because another computer has other models; the user lists them again. The model choice is kept.
- **Errors:** an address that cannot be reached reports that the computer must be on and connected to Tailscale, and that Ollama must listen on the network (`OLLAMA_HOST=0.0.0.0`).
- **Dependencies:** `text2create-providers` uses `tokio` (already a dependency of the HTTP client) to resolve names off the async threads.
- **Alternatives considered:**
  - Any address over plain HTTP, which would send prompts unencrypted on home and public networks.
  - Only an SSH tunnel to this computer, which needs no change but must be started by hand every time.
- **Not tested** against a real Ollama on another computer; the tests use local servers and unit tests of the address ranges.

## ADR-0027: Gemini adapter

- **Status:** Accepted (provisional)
- **Date:** 2026-12-24

**Context:** ADR-0007 includes Google Gemini among the cloud providers, and users want to use their own Gemini API key ([#83](https://github.com/ensarsnr/Text2Create/issues/83)). The key must stay in the Rust core and the Keychain (ADR-0021), and CI must not need the internet or a real key. Gemini's model names change often and older models are shut down within months, and Google's documentation did not settle every detail of the API when the adapter was written: which models are current, the exact form of error bodies, and which finish reasons occur in practice.

**Decision:**

- **A `gemini` adapter** in `text2create-providers`, on the shared HTTP client (ADR-0022), without new dependencies. It calls `POST /v1beta/models/<model>:streamGenerateContent?alt=sse` and reads its server-sent events: each event is a partial response whose candidate carries text parts, and the last one has a finish reason and token counts. The response is complete when the server ends the stream after a finish reason; a stream that ends without one is incomplete. Dropping the stream drops the connection.
- **The key only in a header.** The key is sent in the sensitive `x-goog-api-key` header, never as the `key` query parameter that Google's examples use, so that it cannot appear in a URL, a log, or an error. It is read from the Keychain for each use, as for OpenAI.
- **Listed models.** Gemini is a listed provider (ADR-0026) that needs a key: the function that lists its models now receives the key like the adapter and the connection check (`ProviderRegistration::list_models` refuses without one). **Refresh models** calls `GET /v1beta/models` (at most five pages) and keeps the models named `gemini-…` that support `generateContent` and are not image, speech, embedding, live, robotics, or computer-use models, at most 200. The context of a model is its input and output limits together, and its output limit is Google's `outputTokenLimit`. The chosen model's descriptor is saved with the choice, as for Ollama.
- **Requests.** Messages become `contents` with the roles `user` and `model`, and the system prompt becomes `systemInstruction`. `generationConfig` sets `maxOutputTokens` and, for structured output, `responseMimeType: application/json` with the schema in `responseJsonSchema`. The answer is validated as for any provider (ADR-0020). Thinking is left at the model's default; its tokens count toward the output, and thought parts are not output.
- **Finish reasons.** `STOP` completes, `MAX_TOKENS` reaches the output limit, safety, recitation, blocklist, prohibited content, and personal data reasons are refusals, and a blocked prompt (`promptFeedback.blockReason`) is refused. Any other reason, including future ones, fails with "the model did not finish its answer".
- **Errors.** Gemini's messages are never passed on (ADR-0022). Only the HTTP status, the error's status or code in words (such as `invalid_argument`), the reasons of its details (`API_KEY_INVALID`), and a retry delay (`RetryInfo`) are read, in either of the documented body forms. `401`, `403`, and an invalid key are authentication errors; `429` is a rate limit, without a delay if a quota is exhausted; `404` is an unknown model; `FAILED_PRECONDITION` says that the API is not available for the key or region; other client errors are rejected requests and server errors say that Gemini had an error or is overloaded.
- **Connection test.** `GET /v1beta/models/<model>`, which generates nothing. Model identifiers must be lowercase letters, digits, `.`, `_`, and `-`, because they are part of the URL.

**Alternatives considered:**

- A fixed list of models, as for OpenAI. It needs no change to the registry, but the model names could not be confirmed and would go out of date quickly.
- Gemini's OpenAI-compatible endpoint with the OpenAI adapter, which uses the Chat Completions API that the OpenAI adapter does not speak, and still needs its own model list.
- The `key` query parameter, which puts the key into every URL.
- Vertex AI, which needs Google Cloud credentials instead of an API key.

**Validation required:** the manual test with a real Gemini API key ([DEVELOPMENT.md](DEVELOPMENT.md#testing-the-gemini-adapter)) shows that the models are listed, the connection test passes, a structured request returns validated output, an invalid key is reported, and cancellation stops a response. The automated tests use a local server with responses in the form of the documented API. The header for the key, `responseJsonSchema`, the error bodies, and the finish reasons have not been checked against the real API yet. Thinking models may stay silent for a while before their first text; if that exceeds the idle limit of 120 seconds (ADR-0020), the limit or the thinking level needs to change.

**Consequences:**

- Requests are billed by Google, or limited by the free tier of the key.
- The settings lists and the requests reach `generativelanguage.googleapis.com` only when the user lists models, tests the connection, or sends a request.
- No new packages and no new commands or permissions.

## ADR-0028: Typed tool declarations and the tool registry

- **Status:** Accepted (provisional)
- **Date:** 2026-12-24

**Context:** Text2Create will run engineering programs (Arduino CLI, ESP-IDF, KiCad, ngspice) on the user's computer, from plans that a model proposes and the user approves. Model output can be wrong or manipulated (ADR-0011), so programs must not be reachable through free-form shell commands: [#23](https://github.com/ensarsnr/Text2Create/issues/23) asks for typed, declared tools whose parameters are validated before anything runs, whose permissions and impact are declared and exposed, and for plans that name an unregistered tool to fail validation. ADR-0011 left the classification of operations to Milestone 4. The execution broker and approvals (#26), and execution logs, time limits, and cancellation (#27), are separate issues. The Project IR already names a task's work with a registered action kind (`embedded.arduino_cli.compile`), but a task has no parameters yet.

**Decision:**

- **A `text2create-tools` crate** without a Tauri dependency (checked in CI) and without new packages. It depends on `text2create-ir` for kinds, project paths, and plans.
- **A tool is identified by the action kind it performs** and a declaration version (from 1, increased when the parameters, outputs, permissions, or impact change). The registry holds tools by both, returns a version or the latest one, and lists every declaration. A version is not stored in plans yet; tasks use the latest version until plans pin one (#24).
- **Explicit declarations.** A tool's descriptor has a title and summary for the user, typed parameters, outputs, permissions, and an impact. Parameters are text (with a character limit, without control characters other than tab and line feed), a choice of texts, a whole number in a range, a boolean, a project path, or a list of one of these. Outputs are artifacts of a kind, diagnostics, or a value. Permissions list the project files a tool may read and write (the whole project, a directory, or a file; paths outside the project cannot be declared), the programs it may run (by name, never a path), the network hosts it may reach, and the hardware it may use (serial port, USB device). Declarations are compiled into the application; nothing is loaded from elsewhere. The registry refuses an inconsistent declaration (invalid names, repeated parameters, empty choices, an empty range, a list of lists, invalid program or host names).
- **Impact.** `ReadOnly` (only reads project files), `ProjectChange` (creates or changes files inside the project, which the history can restore), and `Consequential` (effects outside the project, such as network or hardware). A declaration may not state a lower impact than its permissions imply: network or hardware access is consequential, and writing files is a project change. The broker (#26) decides from the impact which runs need approval; the architecture's proposal that read-only runs inside the project may run without it stays to be confirmed there.
- **Validation before anything runs.** Parameters are a JSON object; every problem is reported with a JSON Pointer to the value (`/defines/2: longer than 20 characters`), including unknown and missing parameters, wrong types, choices, ranges, and invalid project paths. Parameters from outside the application must be parsed with the Project IR's strict parser first, which refuses repeated keys. The parameters' JSON Schema is generated from the declaration, for models that propose parameters (#24).
- **Tools prepare runs; they do not run anything.** A tool turns validated parameters into an invocation: one declared program, an argument list (texts, and project files kept as paths for the broker to resolve inside the project directory), and the files, hosts, and hardware the run uses. A tool may refuse parameters that are valid one by one but not together. The registry refuses an invocation beyond the declaration (an undeclared program, file, host, or hardware; a path argument that is neither read nor written; a NUL character; more than 1,024 arguments), as an error in the tool. There is no generic tool that runs any command, and no argument is ever given to a shell.
- **Plan checks.** `Registry::check_plan` reports every active task of a plan whose action has no registered tool. Skipped and cancelled tasks do not run and are not checked.
- **A fake tool** (`fake` feature) with a given declaration and a function that prepares its runs, for tests.

**Alternatives considered:**

- JSON Schema as the parameter declaration, with a general validator package. It allows more than tools need, makes declarations harder to review, and adds a dependency; the typed parameters produce a JSON Schema for models instead.
- Parameters as Rust types decoded with serde. Errors would be less precise, and the declaration could not be shown or given to models without a second description.
- A trait method that runs the program itself. Each tool would then spawn processes on its own, and the broker could not show or check the exact run before approval.
- MCP, Wasmtime, or a plugin framework, which #23 excludes without a separate research issue.

**Consequences:**

- Every engineering tool (#33, #35) is a small adapter with a reviewed declaration; adding a capability changes the declaration and its version.
- The broker (#26) receives prepared runs that already match their declarations, and still has to resolve programs, confine paths to the project directory on disk, ask for approval, run, and record the run.
- Plan tasks need parameters before tools can run from plans; that is part of plan generation (#24) and changes the Project IR (added in ADR-0031).
- The application does not use the registry yet; no tools are registered.

## ADR-0029: Electronics domain and reviewed board definitions

- **Status:** Accepted (provisional)
- **Date:** 2026-12-25

**Context:** The first workflow (an ESP32 climate fan controller, #31) needs boards, components, pins, and their connections in the Project IR, with rules that catch wiring mistakes before anything is built ([#30](https://github.com/ensarsnr/Text2Create/issues/30)). The domain mechanism exists (ADR-0014): compiled-in codecs with typed payloads and project-wide checks. Plan tasks may only use action kinds of registered domains, so plan generation (#24) waits for the domains (decided with the maintainer on 2026-12-25: #30, then #44, then #24). Board data that is wrong leads to wrong wiring, so it must cite official sources and say what was not verified. The firmware target belongs to the embedded domain (#44, [Project IR decision 7](PROJECT_IR.md#specification-decisions)).

**Decision:**

- **A `text2create-domains` crate** (no Tauri dependency, checked in CI, no new packages) with one module per domain and a `registry()` of every domain of the build. The application registers it for every project. The embedded domain (#44) will follow in the same crate, because it refers to electronics boards and pins.
- **Three entity kinds** in `electronics` version 1:
  - `board`: `definition`, the identifier of a reviewed board definition. Pins are not copied into projects.
  - `component`: `designator` (such as `U2`), `part`, `supply` (a voltage range, required with power pins), `logic_voltage` (required with signal pins), and `pins`, each with a name and a function (`power_in`, `ground`, `digital_in`, `digital_out`, `bidirectional`, `analog_in`, `analog_out`, `pwm_in`, `i2c_sda`, `i2c_scl`, `uart_rx`, `uart_tx`). Functions are seen from the component.
  - `net`: a `name` and two or more `endpoints`, each an entity and one of its pin names.
  - Voltages are IR decimals in volts, compared exactly. Optional fields are present as `null`, as in the core.
- **Project-wide rules** (`check_project`), over entities that are not rejected:
  - endpoints are pins of boards and components;
  - a pin is in at most one net, except board supply and ground pins, which are one node;
  - ground connects only to ground;
  - a board supply connects only to component power inputs whose range includes its voltage, and never to another voltage;
  - power inputs are only on a supply;
  - in signal nets, a pin that must be driven (inputs, I2C, bidirectional, PWM, serial input) is not on an input-only pin or a non-GPIO pin, an analog output is on a pin with an ADC, an analog input on a pin with a DAC, and a component that drives the net does not exceed the board's I/O voltage.
  - Every error names the net, the pins, and the reason, with a JSON Pointer to the endpoint.
- **Reviewed board definitions** are JSON files compiled into the crate, with typed loading that rejects unknown fields. Each lists its GPIOs (label, input-only, ADC channel, DAC, touch channel, strapping, usual reserved use), supplies, ground, and other pins; its notes cite source identifiers; its sources are official URLs; and a review section states what was verified and what was not. The first is `esp32_devkit_v1`: the functions of every GPIO and the 3.3 V supply were checked against Espressif's ESP-IDF GPIO summary, touch channel table, hardware design guidelines, esptool boot-mode page, and the ESP32-DevKitC user guide. Which GPIOs the DOIT board breaks out, their labels, and the 5 V VIN voltage could not be checked against a vendor document; the definition says so and asks for a check against the physical board. A test checks the definition against the documented facts.
- **What the rules do not cover yet:** strapping pins, the JTAG and serial console pins, and ADC2 with Wi-Fi are recorded in the board data but produce no warning, because domain checks can only reject a project; warnings belong to the validation framework (#28). Resistors, pull-ups, level shifters, current limits, and component-to-component signals are not checked.

**Alternatives considered:**

- Copying board pins into each project as entities: projects would carry unreviewed copies that drift from the reviewed data.
- A separate crate per domain: the embedded domain needs the electronics types, and one crate keeps the registry in one place.
- Rules that warn instead of rejecting: the domain interface has no warnings, and a wiring mistake that is only a warning is easy to miss.
- Using Espressif's ESP32-DevKitC, which has an official pinout, instead of the DOIT DevKit V1 that the first workflow names; it can be added later as data.

**Validation required:** a check of the DOIT DevKit V1 header list and VIN against a physical board or a vendor document.

**Consequences:**

- Projects can now declare the `electronics` domain and record a design that passes the rules. Nothing proposes such entities yet; extraction reports domains but does not declare them.
- New boards are added as reviewed data with sources; new rules or fields change the domain version and need a migration (ADR-0016).
- No new packages.

## ADR-0030: Embedded domain: firmware, builds, and signal mapping

- **Status:** Accepted (provisional)
- **Date:** 2026-12-25

**Context:** The first workflow builds firmware for the ESP32 DevKit V1 ([#44](https://github.com/ensarsnr/Text2Create/issues/44)). Firmware generation (#34), the Arduino CLI adapter (#33), and plan generation (#24) need the firmware project, its build settings, and the pins its signals use in the Project IR. The electronics domain (ADR-0029) owns boards, pins, and nets; the firmware side belongs to its own domain ([Project IR decision 7](PROJECT_IR.md#specification-decisions)). Where checks that span domains run was still open; firmware pin usage is one of them. Board identifiers and versions must cite official sources, like the board data.

**Decision:**

- **An `embedded` domain, version 1**, in the `text2create-domains` crate next to `electronics`, registered for every project.
- **Two entity kinds:**
  - `firmware`: `board` (an `electronics.board` entity, so board data is not duplicated), `framework` (`arduino` or `esp_idf`), `sources` (artifact IDs, sorted; empty until they exist), and `signals`, each a C identifier `name`, a board `pin`, and a `mode` (`digital_in`, `digital_out`, `analog_in`, `analog_out`, `pwm_out`, `i2c_sda`, `i2c_scl`, `uart_rx`, `uart_tx`), sorted by name, at most one per pin. The firmware is its own target: the chip and every pin come from the board's definition, so a separate target kind would only hold the board reference.
  - `build`: `firmware` (an `embedded.firmware` entity) and `toolchain`, either `arduino_cli` with an `fqbn` (board options included) and a `platform_version`, or `esp_idf` with a `target` and a `version`. Versions are strings (`MAJOR.MINOR[.PATCH]`). A firmware may have several builds.
- **Other kinds:** artifact kinds `sketch` (an Arduino `.ino` file) and `source`; action kinds `generate_firmware` and `compile_firmware`; check kind `compile`. Flashing (#39) is added with its own work.
- **Project-wide rules**, over records that are not rejected:
  - a firmware's board is an `electronics.board` that is not rejected, and its sources are sketches or source files, sketches only for the Arduino framework;
  - each signal uses a GPIO of the board definition that can do what it needs: not an input-only pin for a signal the firmware drives, an ADC for an analog input, a DAC for an analog output;
  - where the signal's pin is in a net, every component pin in the net is compatible with the signal (for example a component's digital or PWM input for a firmware PWM output, the same I2C line, crossed serial lines);
  - a build's firmware exists and is not rejected; the framework and toolchain combination is supported (`arduino` with `arduino_cli`, `esp_idf` with `esp_idf`);
  - an Arduino CLI FQBN follows `VENDOR:ARCHITECTURE:BOARD_ID[:MENU_ID=OPTION_ID[,...]]`, names the platform and board of the board definition, and only sets options the definition lists; an ESP-IDF build uses the definition's target.
- **Cross-domain checks run in the domain that owns the reference.** The embedded codec reads electronics entities from the document in its `check_project`; the electronics domain does not know about firmware. Both are in one crate, so no interface is added.
- **Board definitions say how firmware tools name the board.** `esp32_devkit_v1` gains a `firmware` section: Arduino platform `esp32:esp32`, board `esp32doit-devkit-v1`, and its options (`DebugLevel`, `EraseFlash`, `FlashFreq`, `UploadSpeed` with their values), checked against `boards.txt` and the Boards Manager index of the Arduino core for ESP32 4.0.0 (released 2026-11-19, based on ESP-IDF v6.1.1); and ESP-IDF target `esp32`, checked against the ESP-IDF v6.1.1 `idf.py` documentation. The FQBN grammar cites the Arduino CLI 1.6 platform specification. Whether the Arduino board `esp32doit-devkit-v1` is the physical board is left to #31.

**Alternatives considered:**

- Separate `target` and `signal` entity kinds: more records and references with nothing to hold beyond what the firmware has; signals of one firmware are decided together.
- A version range or a list of supported platform versions: over-modeling before the Arduino CLI adapter (#33) runs a build; the fixture uses the cited 4.0.0.
- Running cross-domain checks in the core or the validation framework (#28): the core has no domain knowledge, and #28 produces warnings for results, not rules for writes.
- Arduino as an ESP-IDF component (`arduino` with `esp_idf`): not needed for the first workflow, and rejected as unsupported until it is.

**Validation required:** none before #31 confirms the board; the first real compile (#33) checks the FQBN and platform version in practice.

**Consequences:**

- Projects can declare `embedded` and record the firmware and builds of the ESP32 example; nothing proposes them yet (#34).
- Rejecting a board needs its firmware rejected first, as with its nets.
- New boards add their firmware identifiers as reviewed data; new frameworks, toolchains, or fields change the domain version.
- No new packages.

## ADR-0031: Task parameters, plan editing, and plan versions

- **Status:** Accepted (provisional)
- **Date:** 2026-12-25

**Context:** Plan generation and review ([#24](https://github.com/ensarsnr/Text2Create/issues/24)) needs plans whose tasks can run: a task names an action, but tools need parameters (ADR-0028), and the plan check only looked for a registered tool. The user must be able to edit a draft (reorder, remove, adjust parameters) with provenance, and an approved plan must stay as approved, with changes in a new version. The Project IR already has plans, dependencies without cycles, confirmed requirements only, and approval by the user. On 2026-12-25 the maintainer decided that task parameters go into format v1 as an optional field, without format v2, because no release exists yet and the application cannot migrate projects before the approval flow (#26). No tool is registered in the application yet (Arduino CLI is #33), and some actions, such as generating firmware with a model (#34), are not programs; how plans name those is left to the generation work.

**Decision:**

- **`Task.params`**: a JSON object for the tool that performs the action, with at most 32 entries named `[a-z][a-z0-9_]*`, no floating-point numbers, and at most 16 KiB in compact JSON. The IR checks only this form; the meaning belongs to the tool's declaration.
- **`Plan.revises`**: the plan a plan is a new version of. It references another plan that is approved or archived (invariant 14).
- **Both fields are optional and omitted when empty**, never written as `{}` or `null`, so documents written before them load unchanged and the canonical form stays unique. They are the documented exceptions to "every field is present".
- **Editing a draft:** `edit_task` replaces a task's title, action, parameters, dependencies, inputs, outputs, and addressed requirements; `remove_task` removes a task that no other task depends on. Reordering is editing dependencies, because tasks have no order other than their dependencies. Every edit is a change set with its provenance (the user's edits have the user as actor) and is checked by every invariant, so cycles, dependencies outside the plan, and unconfirmed requirements are rejected. `add_plan` accepts parameters for its tasks.
- **Approved plans are immutable.** `edit_task` and `remove_task` refuse tasks of approved and archived plans. `revise_plan` creates a draft that revises an approved or archived plan, with its goal and copies of its active tasks under new IDs (dependencies on tasks that are not copied are dropped). Approving the new version archives the approved plan it revises, in the same change. Skipping and cancelling tasks of an approved plan stay allowed: they record a decision not to run a task, not a change of the plan.
- **The plan check prepares every active task.** `Registry::check_plan` now does what a run would do before approval: it finds the tool for the action (its latest version), validates the parameters against the declaration with JSON Pointers, and lets the tool prepare the run and checks it against the permissions. Every failing task is reported with the reason. Nothing runs.

**Alternatives considered:**

- Format v2 with a migration: the application cannot apply migrations before the approval flow (#26), and no released documents need one.
- `params` as a required field written as `{}`: earlier v1 documents would fail to load.
- Parameters validated by the IR against the tool declaration: the IR would depend on the tools crate, and invariants would change when a tool's declaration changes.
- Editing an approved plan in place with a version counter: the approved content would be lost, and history would show the approval on content the user did not approve.
- Keeping skipped tasks in a new version: they would be active again in the copy; the user can add them back.

**Validation required:** none; the plan generation work (#24) and the review screen (#29) use these operations.

**Consequences:**

- Plans can carry runnable parameters, and the user can edit drafts and create new versions of approved plans. No command exposes these operations to the frontend yet, and nothing generates plans yet.
- A plan passes the plan check only when every active task has a registered tool; with no tools registered in the application, no plan passes yet. Actions that are not programs need a decision before plan generation.
- Plans do not pin a tool version; the check uses the latest version.
- No new packages.

## ADR-0032: Application actions in the tool registry

- **Status:** Accepted (provisional)
- **Date:** 2026-12-25

**Context:** Plans for the first workflow contain steps that are programs, such as compiling with Arduino CLI (#33), and steps that Text2Create performs itself, such as generating the firmware with the AI model (#34). The tool registry (ADR-0028) only knows tools that prepare one program run, and the plan check (ADR-0031) requires a registered tool with valid parameters for every active task, so steps of the application could not appear in a valid plan. On 2026-12-25 the maintainer chose to declare them in the same registry, as application actions, rather than keep them out of plans or postpone the decision.

**Decision:**

- **A tool declares who performs it:** `performer` is `Program` or `Application`. Both have the same identifier (an action kind), version, title, summary, typed parameters, outputs, permissions, and impact, so plans, the plan check, the parameters' JSON Schema for models, and the broker treat them alike.
- **A new permission, `ai_model`:** the tool sends project content to the AI model chosen in the AI settings, through its provider and with the stored key (ADR-0021, ADR-0023). Only application actions may declare it. It does not raise the least impact by itself, because the user chose the provider and the model; the broker (#26) shows it with the run.
- **Consistent declarations:** a program tool declares at least one program and never `ai_model`; an application action declares no program, network host, or hardware. The registry refuses other declarations.
- **Runs:** `Tool::prepare` returns a `Run`: an `Invocation` of the tool's program (unchanged), or an `AppRun` with the project files the step reads and writes and whether it uses the AI model. The registry refuses a run that does not match the performer, uses the AI model without declaring it, or touches files outside the permissions. Nothing runs.
- **Built-in tools** are registered by `builtin::registry()` in the tools crate. The first is `embedded.generate_firmware` (version 1): an application action with one parameter, `sketch`, which must be `firmware/<name>/<name>.ino` (Arduino requires a sketch's main file to be named after its folder). Its output is an `embedded.sketch` artifact. It writes under `firmware/` and uses the AI model, with impact `ProjectChange`. Generating the sketch is #34; this only declares the action and prepares its steps. A test in the domains crate checks that every built-in tool performs an action kind, and outputs artifact kinds, that a domain declares.

**Alternatives considered:**

- Keeping steps of the application out of plans: the plan would not show the whole work, and its approval would not cover the generation.
- A separate registry of application actions: two lookups, two plan checks, and two declaration formats for the same purpose.
- An application step as a program run of Text2Create itself: it would need a command-line entry point, and the files and model use would be hidden behind it.
- Treating AI model use as consequential: every generation would need an approval of its own, although the user chose the provider and the generated files can be restored from the history.

**Validation required:** none; #34 implements the generation and #26 decides how runs of application actions are approved.

**Consequences:**

- Plans can mix program tools and application actions; a plan with a `generate_firmware` task passes the plan check when its parameters are valid.
- No program tool is registered yet, so a plan that also compiles fails the plan check until #33 registers the Arduino CLI tool. The application does not use the registry yet.
- `PreparedRun` now carries a `Run` instead of an `Invocation`.
- No new packages; the domains crate gains a development dependency on the tools crate of this repository.

## ADR-0033: Plan generation

- **Status:** Accepted (provisional)
- **Date:** 2026-12-25

**Context:** [#24](https://github.com/ensarsnr/Text2Create/issues/24) asks Text2Create to generate a structured plan from validated requirements, stored in the Project IR for the user to review, edit, and approve. Plans may only use registered tools, cycles must be rejected, and plans that look plausible but name impossible steps are the main risk. Tasks have parameters and drafts can be edited (ADR-0031), and steps of the application are tools too (ADR-0032). Requirement extraction and clarification (ADR-0024, ADR-0025) set the pattern for AI features: a versioned prompt, a constrained schema, strict validation, and a change set attributed to the model.

**Decision:**

- **A `planning` module in `text2create-understand`** with a versioned prompt (`prompts/planning-v1.md`) and schema. The crate depends on `text2create-tools` to read the actions and check parameters.
- **What is sent:**
  - only **confirmed** requirements (`R1`, `R2`, …), because tasks may only address confirmed requirements;
  - the records of the design and files that are not rejected (`E1`, `A1`, …), by kind and name or path;
  - the project's name and description;
  - the **latest version of every tool of the registry**, with its title, summary, performer, AI model use, impact, the JSON Schema of its parameters, and its outputs.

  Short references keep identifiers out of the model's hands. Everything goes in the user message as a JSON document; the instructions say it is data. No request is sent without confirmed requirements or without actions.
- **What the model answers:**
  - `feasible`, with a `reason` when it is not;
  - a `goal`;
  - up to 30 `tasks`. Each task has a key, a title, one of the listed action identifiers (an `enum` in the schema), its parameters as a JSON object in a string (constrained output does not allow free-form objects), dependencies by key, inputs and addressed requirements by reference;
  - up to 5 `limitations`: work the requirements need that no listed action performs. Limitations are shown to the user and not stored.
- **Strict validation, all or nothing:**
  - Texts must fit their IR types and keys must be valid temporary references.
  - References must be ones that were sent, and a task may not depend on itself.
  - Parameters are parsed with the strict parser and must be valid task parameters.
  - Each task's run must be prepared by its tool (`Registry::prepare`), so the plan passes `check_plan`.
  - Error messages name the rule and never quote the answer; for parameters, only the kinds of problems are named.
  - Cycles and requirements that stopped being confirmed are refused by the Project IR when the change is applied.
  - Nothing is repaired, guessed, or retried.
- **The change set** declares the domains of the plan's actions that the project does not list yet, then adds one `draft` plan. It is applied with the model as the actor, the prompt and answer digests, and the confirmed requirements with their revisions as inputs. The model cannot approve plans; the user approves a draft (ADR-0031).
- **The command `generate_plan`** runs the request like any AI request (cancellable, with events; ADR-0023), checks before sending and before applying that the project is open and changeable, and returns the number of tasks, the limitations, and the project, or the reason no plan can be made. The frontend may not call it yet: its permission is added to the window's capability with the screen that uses it (#29). *Update:* the plan section of #29 added it to the capability, with `decide_requirement` and `decide_plan`, which approve a plan only if it passes the tool registry's check.

**Alternatives considered:**

- Sending proposed requirements too: tasks could not address them, and the user has not agreed to them.
- Letting the model write plan records or IR change sets directly: identifiers, statuses, and provenance would come from the model.
- Repairing invalid answers (dropping bad tasks or parameters): the plan would differ from what the model proposed without anyone seeing why.
- A per-action schema for parameters (`anyOf`): providers' constrained output supports it unevenly, and the tool check validates the parameters anyway.

**Validation required:** a manual evaluation with a real model, as for requirement extraction, once the plan screen exists (#29).

**Consequences:**

- With the built-in registry, plans can only contain `embedded.generate_firmware` tasks until program tools such as Arduino CLI (#33) are registered; the limitations tell the user what is missing.
- Requirements can only be confirmed through change sets that the frontend cannot send yet. A screen to confirm requirements and the plan screen are needed before plans can be generated in the app.
- No new packages.

## ADR-0034: Execution broker and approval by impact

- **Status:** Accepted (provisional)
- **Date:** 2026-12-27

**Context:** AI-planned operations will run programs on the user's computer. ADR-0011 requires explicit approval for consequential operations and least privilege, and left the approval granularity open. ADR-0028 has tools prepare runs (a program and an argument list, or an application step) that match their declarations, but nothing runs them yet. [#26](https://github.com/ensarsnr/Text2Create/issues/26) asks for a broker that every execution goes through: it enforces the declared permissions, asks for approval of consequential operations, and records its decisions. On 2026-12-27 the maintainer chose approval by impact.

**Decision:**

- **A `text2create-broker` crate** without a Tauri dependency. It depends on the IR, the store, and the tools crate, and adds no new packages.
- **Only approved plans run.** The broker prepares the run of a task only if the plan is approved and the task is active. It uses the registry (`Registry::prepare` with the tool's latest version), which refuses parameters and runs outside the tool's declaration.
- **Approval by impact:**
  - Approving a plan (ADR-0031) covers its `ReadOnly` and `ProjectChange` runs. They stay inside the project directory, and the project history can restore their changes.
  - Every `Consequential` run (network, hardware, effects outside the project) needs its own approval. The approval shows the exact program, arguments, and working directory, and the files, hosts, and hardware it uses.
  - An approval names the request by its SHA-256 digest, so a request that differs in anything, such as another task, other arguments, or another program file, needs a new approval.
  - A rejection stops the task.
  - Approvals are created only by the application from the user's decision, never from model output.
- **Programs:**
  - Programs are found by name in search directories that the application fixes. They are absolute paths, never the user's `PATH`, and never inside the project.
  - The program must be a regular executable file that only its owner can change. Symbolic links are resolved, and the request records the program's real path and the digest of its file. The digest is checked again just before the program starts, so a program replaced after the request does not run.
- **Files:**
  - Project files are given to programs as absolute paths in the project's `files/` directory.
  - No existing component of such a path may be a symbolic link. This is checked when the request is made and again before the run (`text2create_store::confine_path`).
  - The working directory is `files/`.
- **Environment:**
  - Programs start with an empty environment except an allow-list (`HOME`, `LANG`, `LC_ALL`, `LC_CTYPE`, `TMPDIR`, `USER`), with `PATH` set to the search directories, so secrets in the application's environment never reach them.
  - They get no standard input, and arguments never pass through a shell.
- **Audit:** every refusal, approval, rejection, start, and end is reported to an audit sink with the plan, the task, and the request digest. Recording can fail: a program starts only after its start was recorded, and the broker stops with an error when an event cannot be recorded.
- **Output:** the broker keeps at most 1 MiB of standard output and of standard error and marks truncation. Stored logs are [#27](https://github.com/ensarsnr/Text2Create/issues/27).
- **Time limits and stopping** (#27): each tool declares a time limit, from 1 second to 1 hour, checked when it is registered. The limit is part of the request and its digest, so an approval covers it and the dialog shows it. Each program runs in a process group of its own. When it runs longer than its limit, or the user stops it, the broker sends `SIGTERM` to the group and `SIGKILL` after 2 seconds; when the program ends, the broker kills whatever is left in its group, so no process of the run outlives it. Output that a process outside the group keeps open is waited for at most 2 seconds and marked as truncated. A process that leaves the group on purpose is not stopped; containing it needs the operating-system sandbox. The application stops the running program with a shared flag (`stop_running_task`), without the project lock that the running step holds.
- **Application actions** (ADR-0032) are prepared and checked like other runs, but the application performs them; the broker refuses to run them.
- **Where records are stored:** approval decisions and audit events refer to runs on one computer (program paths and digests), and task runs are stored outside the Project IR (ADR-0008, #27). They are therefore stored in the project database (schema version 5), not in the Project IR document as #26 first suggested:
  - `approvals` holds each decision with the plan, the task, the request digest, and the request's description as the user saw it (`RunRequest::description`), whose digest must be the request digest. A decision is accepted only for an active task of an approved plan of the project.
  - An approval is used by one run only: the application takes it (`OpenProject::take_approval`) before the run, and a later run of the same request needs a new decision. A request has at most one unused decision.
  - `audit_log` is append-only, with the time of each event (`ProjectAudit`).
  - Approval records are not Project IR provenance records, because they change nothing in the document. They name the plan and the task, whose approval provenance is in the IR. The store cannot tell who decided; only the application creates decisions, from the user's answer in the approval dialog.
- **Still to come:** the application commands, events, and the approval dialog (#29) come with the orchestrator (#25), which takes approvals and runs tasks in order.

**Alternatives considered:**

- Approval records in the Project IR, as #26 first suggested: they would put program paths and file digests of one computer into the project document, which is meant to be portable, and every run would add a document revision and a history entry.
- Approval of every run, even after the plan is approved: safer, but it asks the user again for changes that the history can undo.
- Plan approval for everything: fewer prompts, but consequential runs would happen without the user seeing the exact operation, which ADR-0011 forbids.
- Searching the user's `PATH`: a changed `PATH` or a directory such as `.` could substitute a program.
- Following symbolic links inside the project when they point inside it: as for artifact files (#13), refusing every link is simpler to reason about.

**Consequences:**

- A program that ignores its arguments can still read or write other files or reach the network, because there is no operating-system sandbox; that is a separate research issue. The broker limits what runs and what it is given, and the approval shows what it declares.
- A program can only run if it is in one of the search directories. Users with tools elsewhere need the application to add that directory (to be designed with the tool adapters, #33).
- The broker uses Unix file APIs; the application targets macOS.

---

## ADR-0035: Task run state machine and executions

- **Status:** Accepted (provisional)
- **Date:** 2026-12-30

**Context:** [#25](https://github.com/ensarsnr/Text2Create/issues/25) asks for a single orchestrator that runs approved plans through a persisted task state machine, with pause, resume, cancel, and retry, and that resumes after a restart. ADR-0008 keeps task runs and execution status outside the Project IR, whose tasks describe planned work only; the IR already has a `TaskRunId` for the provenance of changes made by a task run. The broker (ADR-0034) runs one prepared request at a time and asks for approvals of consequential runs.

**Decision:**

- **Executions and task runs are stored in the project database** (schema version 6), next to approvals and the audit log:
  - An execution runs one approved plan. At most one execution of a project is unfinished; it is `running` or `paused`, and then `finished`.
  - An execution has one task run per task of the plan. A task run is one attempt, identified by a `TaskRunId`, so changes it makes can name it in their provenance. A retry adds a new attempt, and earlier attempts are kept.
- **A typed state machine:** a task run is `pending`, `waiting_for_approval`, `running`, `succeeded`, `failed`, `cancelled`, or `skipped`. States that need a request digest or a reason carry it. Its state changes only through transitions that `TaskState::after` accepts, and the store has no other way to change it:

  | From | Transition | To |
  | --- | --- | --- |
  | `pending` | await approval | `waiting_for_approval` |
  | `pending` | start | `running` |
  | `waiting_for_approval` | start (the same request) | `running` |
  | `running` | succeed | `succeeded` |
  | `pending`, `waiting_for_approval`, `running` | fail | `failed` |
  | `pending`, `waiting_for_approval` | cancel | `cancelled` |

  - A failed or cancelled task can be retried. Succeeded and skipped runs are final.
  - A rejected approval cancels the task run (ADR-0034: a rejection stops the task).
  - Tasks that the plan skips or cancels start as `skipped`.
  - A task whose dependency has not succeeded stays `pending`, so retrying the dependency lets it run.
  - A running task is not cancelled; its program is stopped (#27), and the task fails with the reason, so it can be retried like any failed task and keeps the request that ran.
- **Pause** stops new tasks from starting; a running task ends normally. Only a `running` execution starts tasks. An execution finishes only when every latest attempt has ended.
- **Restarts:** a task run is `running` in the database only while the application runs it. When a project is opened, such runs are marked as failed because they were interrupted (`recover_interrupted_runs`). They are not run again automatically, because nothing tells whether the program completed, and running a consequential step twice could repeat its effects. The user can retry them. Waiting approvals, pending tasks, and pause survive a restart unchanged.
- **The orchestrator** (`text2create-orchestrator` crate, no Tauri dependency) drives an execution one step at a time, sequentially:
  - Each step takes the first task in the plan's order whose dependencies have succeeded or are skipped by the plan and that is pending or waiting for a decided approval. While a task runs, no other task starts.
  - It prepares the task through the broker; a refusal fails the task with the broker's reason.
  - A run that needs approval is recorded as waiting, and the step returns the exact request for the approval dialog. Once the user's decision is stored, the next step takes it (each decision is used once). A rejection cancels the task. An approval runs the request only if preparing the task again gives the same request digest; otherwise the task fails and a retry shows the new request.
  - A step of the application (ADR-0032) is recorded as running and handed to the application, which reports the outcome.
  - Any other run is recorded as running before the broker starts the program, and as succeeded or failed (with the exit code) after it ended.
  - The execution finishes on its own when every task succeeded or was skipped. When failed or cancelled tasks block the rest, the step reports them; the user retries them or cancels the execution, which cancels every task that has not started and finishes it.
  - The orchestrator never runs a tool except through the broker.
- **Application commands:** `run_execution` runs steps until the user is needed (approval, pause, blocked, or finished) and reports each task that ends on a channel. The project lock is taken for one step at a time, so a pause between steps takes effect; one `run_execution` runs at a time. A run that waits for approval is returned with exactly what it would do. `decide_run` prepares the run again and stores the decision only if it is still the request the user saw; after a restart, `run_execution` shows the waiting requests again and fails a task whose request changed. The plan section shows each run that needs approval in a dialog with exactly what it would do, and sends the decision for the request it showed (#29).
- **The project's `files/` directory** is the working directory of programs. The broker creates it if a new project has none yet, and refuses it if it is not a directory, for example a symbolic link.

**Alternatives considered:**

- Execution status in the Project IR: rejected by ADR-0008; every state change would add a document revision and a history entry.
- Running interrupted tasks again automatically: simpler resumption, but it could repeat effects outside the project.
- One type per state (typestate): states are read back from the database at run time, so a checked transition function with a test of every pair of state and transition gives the same guarantee at the only place where states change.
- Marking the dependents of a failed task as skipped: retrying the failed task would then need to reopen them.
- Blocking the dependents of a task the plan skips: the user reviewed the plan and chose to skip it, and its dependents could then never run.
- Using an approval without preparing the task again: the plan, the tool, the program, or the files could have changed since the user saw the request; the broker would refuse a changed program, but not a request that changed in another way and was no longer the one approved.

**Consequences:**

- An execution survives restarts, but a task that was running when the application stopped must be retried by the user.
- Executions and task runs are local to the project database, like approvals: copying only the Project IR to another computer does not copy them.

## ADR-0036: 3D models with OpenSCAD

- **Status:** Accepted (provisional)
- **Date:** 2026-12-30

**Context:** Text2Create's goal is to turn a description into something that can be built. The maintainer wants a printable 3D part, written by the AI model of their choice (Gemma on Ollama on their own computer, reached through Tailscale; ADR-0026). [#102](https://github.com/ensarsnr/Text2Create/issues/102) asks for a `cad3d` domain, an application step that writes OpenSCAD source with the AI model, and a program tool that renders it to STL with OpenSCAD, which the user installs. On 2026-12-30 the maintainer chose to do this before the rest of Milestone 4 (#27 logs, #28 validation). OpenSCAD source written by a model is untrusted (ADR-0011), and OpenSCAD can read other files.

**Decision:**

- **A `cad3d` domain, version 1**, in the `text2create-domains` crate:
  - artifact kinds `scad_model` (OpenSCAD source, `.scad`) and `stl_mesh` (the rendered mesh, `.stl`);
  - action kinds `generate_scad` and `openscad.render`;
  - no entity kinds yet: a part's dimensions are requirements of the project, and its geometry is the source.
- **Two built-in tools:**
  - `cad3d.generate_scad` (version 1), an application action. Its one parameter, `model`, must be `models/<name>.scad`, with a name of lowercase letters, digits, and underscores. It writes under `models/` and uses the AI model; impact `ProjectChange`.
  - `cad3d.openscad.render` (version 1), a program tool with the same parameter. It runs `openscad -o models/<name>.stl models/<name>.scad`, reads and writes under `models/`, and uses no network or hardware; impact `ProjectChange`, so approving the plan covers it. Its time limit is 10 minutes.
- **Where OpenSCAD is found:** until search directories can be configured (#33), programs are searched in `/Applications/OpenSCAD.app/Contents/MacOS` and `~/Applications/OpenSCAD.app/Contents/MacOS`, where OpenSCAD's macOS application keeps its program. Its file is named `OpenSCAD`; macOS volumes ignore case by default, so the declared name `openscad` finds it. On a volume that distinguishes case, it is not found. OpenSCAD (GPL-2.0) is not bundled or linked; the broker only runs it.
- **Generated source must be self-contained.** `include` and `use` load other source, `import()` and `surface()` load meshes and images, and the `dxf_*` functions and the `file` parameter read drawings. Before generated source is written, `cad3d::scad::check_source` refuses source that uses any of these words outside comments and strings, that is empty or larger than 64 KiB, or that contains control characters. Messages name the word and the line, never the source. The program runs with the broker's limits (working directory `files/`, an allow-listed environment without `OPENSCADPATH`, no standard input).
- **No automatic repair.** When OpenSCAD refuses the source, its error output is shown with the task, which fails. The source is not sent back to the model on its own, because nothing is retried automatically (ADR-0023). Retrying the generation task asks the model again; sending the error with that retry is left to a later decision.

**Alternatives considered:**

- Allowing `include` and `use` of files under `models/`: generated models do not need libraries, and a file there could itself be generated.
- A `cad3d.part` entity with dimensions: nothing proposes entities yet, and the requirements already state the dimensions. Checking a mesh against them is validation (#28).
- Searching Homebrew's `bin` directories: they are configured with #33; OpenSCAD's application is the documented installation on macOS.
- Asking the model to repair failed source automatically: a retry the user did not ask for (ADR-0023).

- **The generation step** (`text2create-understand` `modeling`, the application's `app_steps`): when the orchestrator hands over a `cad3d.generate_scad` step, the application releases the project lock and sends the project's name and description, its confirmed requirements, the task's title, and the file name to the chosen model, with a versioned prompt (`scad-v1`) and a schema: `feasible`, a `reason`, the `source`, and up to 30 named `parameters` (name, value, description). The answer is parsed strictly; the source must pass `check_source`, and every parameter must be assigned at the start of a line of the source; its name is an identifier or an OpenSCAD special variable such as `$fn`. An infeasible answer, a refused answer, or a failed request fails the task with the reason; error messages never quote the source. The source is then written as a `cad3d.scad_model` artifact (added first if the project has none at that path, owned by Text2Create): its provenance is the model as actor, the task run as activity, the prompt and answer digests, and the confirmed requirements at their revisions as inputs. The project must still be open and changeable when the answer arrives. **Stop the running task** cancels the AI request, and the task fails with "You stopped the step."

- **Program outputs become artifacts.** A tool's invocation can name files it writes that become artifacts of a kind when the run succeeds (`Invocation::artifacts`); the registry refuses one that the run does not write or whose kind is not an artifact output of the tool. They are part of the request and its digest. The render names `models/<name>.stl` as a `cad3d.stl_mesh`. After a successful run, the orchestrator records each such file with `OpenProject::record_output`: the file is read without following symbolic links (at most 256 MiB) and its content is recorded, adding the artifact first, owned by tools, if the project has none at that path. Its provenance is the tool (its action kind and declaration version) as actor and the task run as activity, with the project artifacts the run read, at their revisions and digests, as inputs. A file that is missing, linked, of another kind, or too large fails the task with the reason, such as "The program ended without writing `models/box.stl`."
- **The mesh is measured.** When a `cad3d.openscad.render` task succeeds, the application reads the recorded STL (binary or ASCII) with `cad3d::stl::check` and reports with the task: its size along X, Y, and Z, its number of triangles, and its open edges (edges not shared by exactly two triangles, compared by exact coordinates); a closed mesh has none. A file that is not an STL, has no triangles, has more than 5,000,000 triangles, or has a coordinate that is not a finite number is reported as not checked. The plan section shows the result and asks the user to compare the size with the requirements; the check does not say whether the part meets them, and comparing the size with the requirements automatically is left to the validation framework (#28). The result is reported with the task's end and is not stored yet.
- **Projects about 3D parts are recognized.** Requirement extraction lists `cad3d` among the domains it supports ("3D parts that are modeled and then printed or machined"), with an instruction to record each dimension and its unit as a constraint and to ask about missing dimensions (prompt `requirements-v3`). The planning and clarification prompts name 3D parts among the projects Text2Create helps with (`planning-v2`, `clarification-v2`); the planning prompt also asks that a task that uses a file another task writes names the same path and depends on that task.

**Validation required:** a manual run with a real OpenSCAD installation and a real model (#102), described in [Development](DEVELOPMENT.md#testing-text-to-3d-with-openscad).

**Consequences:**

- Plans can contain `cad3d.generate_scad` and `cad3d.openscad.render` tasks, and the plan check accepts them; an approved plan writes the source with the AI model and renders it. The size of the mesh is shown, not compared with the requirements (#28).
- `Orchestrator::step` takes the ID generator, because recording outputs adds records.
- Steps of the application run without the project lock, so other project commands are not blocked while the model answers. Other steps of the application, such as `embedded.generate_firmware` (#34), still fail with "Text2Create cannot perform this step yet".
- The domains crate gains a dependency on `thiserror`, and the understand crate a normal dependency on the domains crate; no new packages.

---

## Open Questions

These questions do not yet have ADRs. They should be resolved through discussion or prototypes, then recorded as ADRs.

| Topic | Question | Expected milestone |
| --- | --- | --- |
| Frontend tooling | Which state management and component library? (Build tool decided in ADR-0012.) | 1–2 |
| Sandboxing | What isolation is practical for tool execution on macOS? | 4 |
| First workflow | Which concrete electronics or embedded workflow is the first end-to-end target? | 5 |
| Distribution | Code signing, notarization, and update mechanism for macOS | 7 |
