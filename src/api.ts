// Typed access to the project commands of the Rust core (src-tauri/src/projects.rs).
// The frontend reads and changes projects only through these commands; it has
// no file system access of its own.

import { Channel, invoke } from "@tauri-apps/api/core";

/** Maximum project name length, in characters (`Text<120>` in Rust). */
export const MAX_NAME_LENGTH = 120;
/** Maximum project description length, in characters (`Text<2000>` in Rust). */
export const MAX_DESCRIPTION_LENGTH = 2000;

export interface RecordProvenance {
  rev: number;
  created: string;
  modified: string;
}

export type Actor =
  | { type: "user" }
  | { type: "model"; provider: string; model: string }
  | { type: "tool"; name: string; version: string }
  | { type: "system"; component: string };

export type Activity =
  | { type: "user_edit" }
  | { type: "interpretation" }
  | { type: "task_run"; task: string; run: string }
  | { type: "import" }
  | { type: "migration"; from: number; to: number }
  | { type: "restore"; target: string };

export interface ProvenanceRecord {
  id: string;
  /** UTC time, `YYYY-MM-DDTHH:MM:SS.mmmZ`. */
  at: string;
  actor: Actor;
  activity: Activity;
}

export type RequirementStatus =
  | { state: "proposed" }
  | { state: "confirmed"; by: string }
  | { state: "rejected"; by: string }
  | { state: "superseded"; replacement: string; by: string };

export type RequirementOrigin =
  | { type: "user"; quote: string }
  | { type: "clarification"; question: string; answer: string }
  | { type: "inferred"; rationale: string };

export interface Requirement {
  id: string;
  provenance: RecordProvenance;
  kind: "functional" | "performance" | "constraint" | "interface" | "safety";
  priority: "must" | "should" | "could";
  status: RequirementStatus;
  title: string;
  statement: string;
  origin: RequirementOrigin;
  acceptance: string[];
}

export interface ContentRecord {
  digest: string;
  size_bytes: number;
  provenance: string;
}

export interface Artifact {
  id: string;
  provenance: RecordProvenance;
  kind: string;
  path: string;
  ownership: "generated" | "user" | "tool_output";
  content: ContentRecord | null;
}

export type PlanStatus =
  | { state: "draft" }
  | { state: "approved"; by: string }
  | { state: "archived"; by: string };

export type TaskDisposition =
  | { state: "active" }
  | { state: "skipped"; by: string }
  | { state: "cancelled"; by: string };

export interface Task {
  id: string;
  title: string;
  /** The action kind, such as `embedded.generate_firmware`. */
  action: string;
  /** The parameters for the tool; omitted when there are none. */
  params?: Record<string, unknown>;
  /** Tasks of the same plan that must be done first. */
  depends_on: string[];
  /** Identifiers of the records the task reads. */
  inputs: string[];
  expected_outputs: string[];
  /** Confirmed requirements the task works towards. */
  addresses: string[];
  disposition: TaskDisposition;
}

/** A plan (ADR-0031). Only a draft can change; approving it fixes it. */
export interface Plan {
  id: string;
  provenance: RecordProvenance;
  goal: string;
  status: PlanStatus;
  /** The plan this plan is a new version of. */
  revises?: string;
  tasks: Task[];
}

/** The parts of a Project IR document that the frontend shows. */
export interface ProjectDocument {
  project: {
    id: string;
    provenance: RecordProvenance;
    name: string;
    description: string | null;
  };
  provenance: ProvenanceRecord[];
  requirements: Requirement[];
  artifacts: Artifact[];
  plans: Plan[];
}

export type ArtifactStatus =
  | "unchanged"
  | "not_produced"
  | "missing"
  | "changed"
  | "unrecorded"
  | "unreadable";

/** The state of an artifact file compared with its recorded content. */
export interface ArtifactCheck {
  artifact: string;
  path: string;
  status: ArtifactStatus;
  /** The digest of the file as found, for `changed` and `unrecorded`. */
  digest: string | null;
  /** Why the file could not be checked, for `unreadable`. */
  error: string | null;
}

export interface ProjectView {
  id: string;
  document: ProjectDocument;
  /**
   * Checked when a project is opened and after a rollback or its recovery;
   * `null` after other commands.
   */
  artifacts: ArtifactCheck[] | null;
  /**
   * The files of a rollback that was interrupted before it was saved, or
   * `null`. While it is set, the project cannot be changed until the files
   * are returned with `recoverProjectRollback`.
   */
  interrupted_rollback: InterruptedFile[] | null;
}

/** A file of an interrupted rollback. */
export interface InterruptedFile {
  path: string;
  /** The recorded content, or `null` if there was no file. */
  before: string | null;
  /** The content the rollback gave the file, or `null` if it removed it. */
  after: string | null;
  /** Which content the file has now; `other` means neither, which blocks recovery. */
  found: "before" | "after" | "other" | "unreadable";
}

/** One operation of a change set. Only its name is used here. */
export interface Operation {
  op: string;
  [field: string]: unknown;
}

export interface HistoryEntry {
  revision: number;
  provenance: ProvenanceRecord;
  /** Empty for the creation, a migration, and a rollback. */
  operations: Operation[];
  /** Why the project cannot be rolled back to this entry, or `null`. */
  not_restorable: "current" | "before_migration" | null;
}

export interface History {
  /** Newest first. */
  entries: HistoryEntry[];
}

/** What a rollback would do, for the user to approve. */
export interface RollbackPlan {
  target_revision: number;
  current_revision: number;
  /** `format`, `domains`, or `project`, if they change. */
  parts: string[];
  /** Identifiers of the records that change, are removed, or return. */
  changed: string[];
  removed: string[];
  returning: string[];
  /** User-owned artifacts, which are kept as they are. */
  kept: { artifact: string; target: "absent" | "different" | "same" }[];
  /** The artifact files that change. */
  files: { artifact: string; path: string; action: "create" | "replace" | "remove" }[];
  irreversible_actions: "not_recorded";
  /** Why the rollback cannot run; a plan with blockers cannot be approved. */
  blockers: string[];
}

export interface ProjectListEntry {
  id: string;
  name: string;
  updated_at: string;
}

export interface ProjectList {
  /** Most recently updated first. */
  projects: ProjectListEntry[];
  /** Project directories that could not be read, with the reason. */
  unreadable: string[];
}

export function listProjects(): Promise<ProjectList> {
  return invoke<ProjectList>("list_projects");
}

export function createProject(
  name: string,
  description: string | null,
): Promise<ProjectView> {
  return invoke<ProjectView>("create_project", { name, description });
}

export function openProject(id: string): Promise<ProjectView> {
  return invoke<ProjectView>("open_project", { id });
}

/**
 * Confirms or rejects a requirement of the open project `project`. `rev` is
 * the revision the user saw; the core refuses the decision if the
 * requirement changed since.
 */
export function decideRequirement(
  project: string,
  requirement: Requirement,
  decision: "confirm" | "reject",
): Promise<ProjectView> {
  return invoke<ProjectView>("decide_requirement", {
    project,
    requirement: requirement.id,
    rev: requirement.provenance.rev,
    decision,
  });
}

/**
 * Approves or archives a plan of the open project `project`. The core
 * approves a plan only if every task passes the check of its tool.
 */
export function decidePlan(
  project: string,
  plan: Plan,
  decision: "approve" | "archive",
): Promise<ProjectView> {
  return invoke<ProjectView>("decide_plan", {
    project,
    plan: plan.id,
    rev: plan.provenance.rev,
    decision,
  });
}

export function closeProject(): Promise<void> {
  return invoke<void>("close_project");
}

export function projectHistory(): Promise<History> {
  return invoke<History>("project_history");
}

/** Plans a rollback without changing anything. Only this plan can be approved. */
export function planProjectRollback(revision: number): Promise<RollbackPlan> {
  return invoke<RollbackPlan>("plan_project_rollback", { revision });
}

/** Runs the rollback the user approved: the plan last returned by `planProjectRollback`. */
export function rollBackProject(plan: RollbackPlan): Promise<ProjectView> {
  return invoke<ProjectView>("roll_back_project", {
    targetRevision: plan.target_revision,
    currentRevision: plan.current_revision,
  });
}

/**
 * Cancels the review of a rollback, so the plan last returned by
 * `planProjectRollback` can no longer be approved. Nothing else changes.
 */
export function cancelProjectRollback(): Promise<void> {
  return invoke<void>("cancel_project_rollback");
}

/** Returns the files of an interrupted rollback to their recorded content. */
export function recoverProjectRollback(): Promise<ProjectView> {
  return invoke<ProjectView>("recover_project_rollback");
}

/** A model as described by its provider adapter (ADR-0020). */
export interface ModelInfo {
  id: string;
  context_tokens: number;
  max_output_tokens: number;
  structured_output: "none" | "json_object" | "json_schema";
  tool_calling: boolean;
  streaming: boolean;
}

/**
 * A provider. The view says whether a key is stored, never the key. A
 * provider that needs no key, such as Ollama, runs its models on this Mac,
 * and a provider that lists its models has those the user installed, which
 * `refreshProviderModels` lists.
 */
export interface ProviderInfo {
  id: string;
  name: string;
  needs_key: boolean;
  key_stored: boolean;
  lists_models: boolean;
  models: ModelInfo[];
  /** The provider's address, if it can be changed (Ollama). */
  endpoint: string | null;
}

export interface ModelChoice {
  provider: string;
  model: string;
}

export interface AiSettings {
  providers: ProviderInfo[];
  selected: ModelChoice | null;
}

export function aiSettings(): Promise<AiSettings> {
  return invoke<AiSettings>("ai_settings");
}

/**
 * Sends an API key to the Rust core, which saves it in the macOS Keychain.
 * The key is never returned by any command.
 */
export function saveProviderKey(provider: string, key: string): Promise<AiSettings> {
  return invoke<AiSettings>("save_provider_key", { provider, key });
}

/** Removes a provider's API key from the Keychain. */
export function removeProviderKey(provider: string): Promise<AiSettings> {
  return invoke<AiSettings>("remove_provider_key", { provider });
}

export function selectModel(provider: string, model: string): Promise<AiSettings> {
  return invoke<AiSettings>("select_model", { provider, model });
}

/** A successful connection test: the model that the provider offers to the stored key. */
export interface ConnectionTest {
  model: string;
}

/**
 * Tests the connection to a provider with its API key from the Keychain. The
 * key is read and used in the Rust core only; it is not sent or returned here.
 */
export function testProviderConnection(provider: string): Promise<ConnectionTest> {
  return invoke<ConnectionTest>("test_provider_connection", { provider });
}

/**
 * Lists the models that a provider offers now, such as the models installed in
 * Ollama, and returns the settings with them.
 */
export function refreshProviderModels(provider: string): Promise<AiSettings> {
  return invoke<AiSettings>("refresh_provider_models", { provider });
}

/**
 * Changes the address of Ollama, for example to a computer at home in the
 * user's Tailscale network; an empty address means this Mac. Plain HTTP is
 * accepted only on this Mac and in Tailscale; other addresses need HTTPS.
 */
export function setOllamaEndpoint(endpoint: string): Promise<AiSettings> {
  return invoke<AiSettings>("set_ollama_endpoint", { endpoint });
}

// AI requests (ADR-0023). The core answers with the model chosen in the AI
// settings; the request names no provider or model, and no key or provider
// message reaches the frontend.

export interface AiMessage {
  role: "user" | "assistant";
  content: string;
}

export type AiOutput =
  | { type: "text" }
  | {
      type: "json";
      /** 1 to 64 letters, digits, `_`, or `-`. */
      name: string;
      /** A JSON schema object. */
      schema: Record<string, unknown>;
      /** Whether the model must be constrained to the schema. */
      require_schema: boolean;
    };

export interface AiRequest {
  system: string | null;
  /** Oldest first, ending with the user's message. */
  messages: AiMessage[];
  output: AiOutput;
  /** `null` for the default limit. */
  max_output_tokens: number | null;
}

/** An event of a running request. */
export type AiEvent =
  | { type: "started"; provider: string; model: string }
  | { type: "text"; delta: string };

export interface AiResult {
  provider: string;
  model: string;
  text: string;
  /** The parsed output of a JSON request. It is untrusted input. */
  json: unknown;
  finish: "completed" | "output_limit" | "refused";
  usage: { input_tokens: number; output_tokens: number } | null;
}

export type AiFailureKind =
  | "not_configured"
  | "key_store"
  | "busy"
  | "project"
  | "clarification"
  | "authentication"
  | "rate_limited"
  | "timed_out"
  | "cancelled"
  | "invalid_output"
  | "refused"
  | "unavailable"
  | "invalid_request"
  | "unknown_model"
  | "unsupported";

/** Why an AI request failed; `runAiRequest` rejects with it. */
export interface AiFailure {
  kind: AiFailureKind;
  message: string;
  retryable: boolean;
  retry_after_seconds: number | null;
}

export function isAiFailure(error: unknown): error is AiFailure {
  return (
    typeof error === "object" &&
    error !== null &&
    typeof (error as AiFailure).kind === "string" &&
    typeof (error as AiFailure).message === "string"
  );
}

/**
 * Runs an AI request with the chosen model. `onEvent` receives the events
 * as they arrive; the promise resolves with the complete result or rejects
 * with an `AiFailure`. `id` identifies the request for `cancelAiRequest`
 * (1 to 64 letters, digits, or `-`, such as `crypto.randomUUID()`).
 */
export function runAiRequest(
  id: string,
  request: AiRequest,
  onEvent: (event: AiEvent) => void,
): Promise<AiResult> {
  const events = new Channel<AiEvent>(onEvent);
  return invoke<AiResult>("run_ai_request", { id, request, events });
}

/** Cancels a running AI request. Resolves with whether it was running. */
export function cancelAiRequest(id: string): Promise<boolean> {
  return invoke<boolean>("cancel_ai_request", { id });
}

// Requirement extraction and clarification (#20, #21, ADR-0024, ADR-0025).
// The core sends the description to the chosen model and adds the
// requirements it finds to the open project as proposed requirements, which
// the user confirms or rejects later. Its questions about missing or unclear
// information are answered with `answerQuestions`, which updates the
// requirements and may ask further questions.

export interface Question {
  /** Unique within the clarification. */
  id: number;
  question: string;
  /** Why the answer matters. */
  reason: string;
  /** The model's suggestion; show it, and use it only if the user accepts it. */
  default: string | null;
}

export type Extraction =
  | {
      outcome: "supported";
      domains: string[];
      /** The number of requirements added. */
      added: number;
      /** The first questions to ask; not stored in the project. */
      questions: Question[];
      /** Whether there is nothing to clarify. */
      complete: boolean;
      project: ProjectView;
    }
  | {
      /** The project is not supported yet; nothing was added. */
      outcome: "unsupported";
      domains: string[];
      reason: string;
    };

/**
 * Extracts requirements from a description of the open project `project`
 * with the chosen model, and starts a new clarification with its questions.
 * Rejects with an `AiFailure`; its kind is `project` when the project is not
 * open or cannot be changed. `id` identifies the request for
 * `cancelAiRequest`.
 */
export function extractRequirements(
  id: string,
  project: string,
  description: string,
  onEvent: (event: AiEvent) => void,
): Promise<Extraction> {
  const events = new Channel<AiEvent>(onEvent);
  return invoke<Extraction>("extract_requirements", { id, project, description, events });
}

/** The reply to one question. Every open question needs exactly one. */
export type QuestionReply =
  | { type: "answer"; question: number; text: string }
  /** Use the question's suggested default. */
  | { type: "default"; question: number }
  /** Do not answer; the question is not asked again. */
  | { type: "skip"; question: number };

export interface Clarification {
  /** The number of requirements added. */
  added: number;
  /** The number of proposed requirements changed. */
  edited: number;
  /** Further questions; empty when the clarification is complete. */
  questions: Question[];
  complete: boolean;
  project: ProjectView;
}

/**
 * Sends the replies to the open questions of the open project `project` and
 * applies the resulting changes to its requirements. With `finish`, no
 * further questions are asked. Rejects with an `AiFailure`; its kind is
 * `clarification` when no questions are open for the project.
 */
export function answerQuestions(
  id: string,
  project: string,
  replies: QuestionReply[],
  finish: boolean,
  onEvent: (event: AiEvent) => void,
): Promise<Clarification> {
  const events = new Channel<AiEvent>(onEvent);
  return invoke<Clarification>("answer_questions", { id, project, replies, finish, events });
}

// Plan generation (#24, ADR-0033). The core sends the confirmed requirements
// and the available actions to the chosen model and adds the plan it
// proposes as a draft, which the user reviews and approves.

export type PlanGeneration =
  | {
      outcome: "planned";
      /** The number of tasks of the new draft plan. */
      tasks: number;
      /** Work the requirements need that no available action does yet. */
      limitations: string[];
      project: ProjectView;
    }
  | {
      /** No plan can be made with the available actions; nothing was added. */
      outcome: "infeasible";
      reason: string;
      limitations: string[];
    };

/**
 * Generates a draft plan for the confirmed requirements of the open project
 * `project`. Rejects with an `AiFailure`; its kind is `invalid_request` when
 * the project has no confirmed requirements.
 */
export function generatePlan(
  id: string,
  project: string,
  onEvent: (event: AiEvent) => void,
): Promise<PlanGeneration> {
  const events = new Channel<AiEvent>(onEvent);
  return invoke<PlanGeneration>("generate_plan", { id, project, events });
}

// ------------------------------------------------------------- executions

/** The state of the latest attempt of a task in an execution (ADR-0035). */
export type TaskRunState =
  | { state: "pending" }
  | { state: "waiting_for_approval"; request: string }
  | { state: "running"; request: string }
  | { state: "succeeded"; request: string }
  | { state: "failed"; reason: string; request: string | null }
  | { state: "cancelled"; reason: string }
  | { state: "skipped"; reason: string };

export type TaskRun = TaskRunState & {
  task: string;
  run: string;
  attempt: number;
  updated_at: string;
};

/** An execution of an approved plan, with each task's latest attempt. */
export interface Execution {
  id: number;
  plan: string;
  state: "running" | "paused" | "finished";
  started_at: string;
  updated_at: string;
  tasks: TaskRun[];
}

/** Exactly what a run that needs the user's approval would do (ADR-0034). */
export interface RunApproval {
  task: string;
  /** The digest that names the request; a decision must name it. */
  request: string;
  tool: string;
  version: number;
  impact: "read_only" | "project_change" | "consequential";
  program: string | null;
  program_digest: string | null;
  args: string[];
  working_directory: string | null;
  reads: string[];
  writes: string[];
  network: string[];
  hardware: ("serial_port" | "usb_device")[];
  ai_model: boolean;
  /** How long the program may run before it is stopped, in seconds. */
  time_limit_seconds: number;
}

/** Why `runExecution` stopped, with the execution as it is now. */
export type ExecutionRun = (
  | { outcome: "needs_approval"; approvals: RunApproval[] }
  | { outcome: "paused" }
  | { outcome: "blocked"; tasks: string[] }
  | { outcome: "finished" }
) & { execution: Execution };

/** A task of the execution ended. */
export interface ExecutionEvent {
  type: "task_ended";
  task: string;
  state: TaskRunState["state"];
  reason: string | null;
  output: {
    exit_code: number | null;
    stdout: string;
    stderr: string;
    truncated: boolean;
  } | null;
  /** The check of the 3D mesh the task rendered, if it rendered one. */
  mesh: MeshCheck | null;
}

/**
 * The size of a rendered STL mesh and whether its surface is closed. It does
 * not say whether the part meets the requirements.
 */
export interface MeshCheck {
  path: string;
  /** X, Y, and Z in millimetres, if the mesh could be measured. */
  size_mm: [number, number, number] | null;
  triangles: number;
  /** Edges not shared by exactly two triangles; 0 when the mesh is closed. */
  open_edges: number;
  /** Why the mesh could not be checked. */
  problem: string | null;
}

/** Starts an execution of the approved plan `plan` of the open project. */
export function startExecution(project: string, plan: string): Promise<Execution> {
  return invoke<Execution>("start_execution", { project, plan });
}

/** The unfinished execution of the open project, if there is one. */
export function currentExecution(project: string): Promise<Execution | null> {
  return invoke<Execution | null>("current_execution", { project });
}

/**
 * Runs the execution of the open project until the user is needed. Every
 * task that ends is reported to `onEvent`.
 */
export function runExecution(
  project: string,
  onEvent: (event: ExecutionEvent) => void,
): Promise<ExecutionRun> {
  const events = new Channel<ExecutionEvent>(onEvent);
  return invoke<ExecutionRun>("run_execution", { project, events });
}

/**
 * Stores the user's decision about a run that waits for approval. `request`
 * is the digest of the `RunApproval` the user saw; a run that changed since
 * is refused.
 */
export function decideRun(
  project: string,
  task: string,
  request: string,
  decision: "approve" | "reject",
): Promise<Execution> {
  return invoke<Execution>("decide_run", { project, task, request, decision });
}

export function pauseExecution(project: string): Promise<Execution> {
  return invoke<Execution>("pause_execution", { project });
}

export function resumeExecution(project: string): Promise<Execution> {
  return invoke<Execution>("resume_execution", { project });
}

/** Cancels every task that has not started and finishes the execution. */
export function cancelExecution(project: string): Promise<Execution> {
  return invoke<Execution>("cancel_execution", { project });
}

/** Cancels a task that has not started. */
export function cancelTask(project: string, task: string): Promise<Execution> {
  return invoke<Execution>("cancel_task", { project, task });
}

/** Makes a new attempt of a failed or cancelled task. */
export function retryTask(project: string, task: string): Promise<Execution> {
  return invoke<Execution>("retry_task", { project, task });
}

/**
 * Stops the program that is running, if any, with every process it started
 * (#27). Its task fails, and `runExecution` goes on with the tasks that do
 * not depend on it.
 */
export function stopRunningTask(): Promise<void> {
  return invoke<void>("stop_running_task");
}

/**
 * The message of a rejected command. Rust commands reject with a string, and
 * AI requests with an `AiFailure`.
 */
export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  if (isAiFailure(error)) return error.message;
  return String(error);
}
