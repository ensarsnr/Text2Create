// Component tests for the start screen and the project workspace. The Rust
// commands are replaced with Tauri's IPC mock, so these tests check the
// command names and arguments the frontend sends.

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Channel, InvokeArgs } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import App from "./App";
import { MeshSummary } from "./ExecutionPanel";
import type {
  Artifact,
  ArtifactCheck,
  ArtifactStatus,
  Execution,
  ExecutionEvent,
  History,
  Plan,
  ProjectList,
  ProjectView,
  ProvenanceRecord,
  RollbackPlan,
  RunApproval,
  TaskRun,
} from "./api";

type Handler = (args: InvokeArgs | undefined) => unknown;

/** Mocks the Rust commands and records every call. Unknown commands fail. */
function mockCommands(handlers: Record<string, Handler>) {
  const calls: { cmd: string; args: InvokeArgs | undefined }[] = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    const handler = handlers[cmd];
    if (!handler) throw `unexpected command ${cmd}`;
    return handler(args);
  });
  return calls;
}

const uuid = (n: number) => `01930000-0000-7000-8000-${n.toString().padStart(12, "0")}`;
const PROJECT_ID = `prj_${uuid(1)}`;
const CREATED = `prv_${uuid(10)}`;
const EDITED = `prv_${uuid(11)}`;
const WRITTEN = `prv_${uuid(12)}`;
const digest = (c: string) => `sha256:${c.repeat(64)}`;

const provenance: ProvenanceRecord[] = [
  {
    id: CREATED,
    at: "2026-11-20T09:15:00.000Z",
    actor: { type: "user" },
    activity: { type: "user_edit" },
  },
  {
    id: EDITED,
    at: "2026-11-25T14:30:00.000Z",
    actor: { type: "user" },
    activity: { type: "user_edit" },
  },
  {
    id: WRITTEN,
    at: "2026-12-01T08:05:00.000Z",
    actor: { type: "tool", name: "writer", version: "1" },
    activity: { type: "import" },
  },
];

const STATUSES: ArtifactStatus[] = [
  "unchanged",
  "not_produced",
  "missing",
  "changed",
  "unrecorded",
  "unreadable",
];

function artifact(index: number, path: string, recorded: boolean): Artifact {
  return {
    id: `art_${uuid(100 + index)}`,
    provenance: { rev: recorded ? 2 : 1, created: CREATED, modified: recorded ? WRITTEN : CREATED },
    kind: "core.document",
    path,
    ownership: "generated",
    content: recorded ? { digest: digest("a"), size_bytes: 2048, provenance: WRITTEN } : null,
  };
}

/** A project with one requirement and one artifact per file status. */
function projectView(): ProjectView {
  const artifacts = STATUSES.map((status, index) =>
    artifact(index, `docs/${status}.md`, !["not_produced", "unrecorded"].includes(status)),
  );
  const checks: ArtifactCheck[] = STATUSES.map((status, index) => ({
    artifact: artifacts[index].id,
    path: artifacts[index].path,
    status,
    digest: status === "changed" || status === "unrecorded" ? digest("b") : null,
    error: status === "unreadable" ? "the path contains a symbolic link" : null,
  }));
  return {
    id: PROJECT_ID,
    document: {
      project: {
        id: PROJECT_ID,
        provenance: { rev: 2, created: CREATED, modified: EDITED },
        name: "Fan controller",
        description: "Controls a fan from a temperature sensor.",
      },
      provenance,
      requirements: [
        {
          id: `req_${uuid(50)}`,
          provenance: { rev: 2, created: CREATED, modified: EDITED },
          kind: "functional",
          priority: "must",
          status: { state: "proposed" },
          title: "Measure temperature",
          statement: "Read the temperature every 5 seconds.",
          origin: { type: "user", quote: "Measure the temperature." },
          acceptance: ["A reading is logged every 5 seconds."],
        },
      ],
      artifacts,
      plans: [],
    },
    artifacts: checks,
    interrupted_rollback: null,
  };
}

const projects: ProjectList = {
  projects: [
    { id: PROJECT_ID, name: "Fan controller", updated_at: "2026-11-25T14:30:00.000Z" },
    { id: `prj_${uuid(2)}`, name: "Weather station", updated_at: "2026-11-01T10:00:00.000Z" },
  ],
  unreadable: [],
};

beforeEach(() => {
  Object.assign(globalThis, { isTauri: true });
});

afterEach(() => {
  cleanup();
  clearMocks();
  Reflect.deleteProperty(globalThis, "isTauri");
});

/** Opens the first project of the list and waits for the workspace. */
async function openFanController() {
  fireEvent.click(await screen.findByRole("button", { name: /Fan controller/ }));
  await screen.findByRole("heading", { level: 1, name: "Fan controller" });
}

/** The entry of a project section in the sidebar. */
function sectionButton(section: string): HTMLButtonElement {
  const nav = screen.getByRole("navigation", { name: "Project sections" });
  return within(nav).getByRole<HTMLButtonElement>("button", { name: new RegExp(`^${section}`) });
}

/** Shows a section of the open project. */
function goTo(section: string) {
  fireEvent.click(sectionButton(section));
}

/** The list of recent projects on the start screen. */
function recentProjects() {
  return within(screen.getByRole("region", { name: "Recent projects" }));
}

describe("start screen", () => {
  it("loads and lists the projects with their last update", async () => {
    mockCommands({ list_projects: () => projects });
    render(<App />);
    expect(screen.getByRole("status").textContent).toBe("Loading projects…");

    const entries = await recentProjects().findAllByRole("listitem");
    expect(entries.map((entry) => entry.querySelector(".project-entry-name")?.textContent)).toEqual([
      "Fan controller",
      "Weather station",
    ]);
    const time = entries[0].querySelector("time");
    expect(time?.getAttribute("dateTime")).toBe("2026-11-25T14:30:00.000Z");
    expect(time?.textContent).toContain("2026");
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("explains an empty project list", async () => {
    mockCommands({ list_projects: () => ({ projects: [], unreadable: [] }) });
    render(<App />);
    expect(await screen.findByText(/You have no projects yet/)).toBeTruthy();
    expect(recentProjects().queryAllByRole("listitem")).toHaveLength(0);
  });

  it("shows a failed list and loads it again on request", async () => {
    let fail = true;
    mockCommands({
      list_projects: () => {
        if (fail) throw "file system error: permission denied";
        return projects;
      },
    });
    render(<App />);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("The projects could not be loaded.");
    expect(alert.textContent).toContain("permission denied");

    fail = false;
    fireEvent.click(within(alert).getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("button", { name: /Weather station/ })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("lists project directories that could not be read", async () => {
    mockCommands({
      list_projects: () => ({ projects: [], unreadable: ["prj_x: the project database is damaged"] }),
    });
    render(<App />);
    expect(await screen.findByText(/Some project folders could not be read/)).toBeTruthy();
    expect(screen.getByText("prj_x: the project database is damaged")).toBeTruthy();
  });
});

describe("creating a project", () => {
  it("validates the name before calling the core", async () => {
    const calls = mockCommands({ list_projects: () => projects });
    render(<App />);
    await screen.findAllByRole("listitem");
    const submit = screen.getByRole("button", { name: "Create project" });

    fireEvent.change(screen.getByLabelText("Project name"), { target: { value: "   " } });
    fireEvent.click(submit);
    expect(screen.getByRole("alert").textContent).toBe("Enter a project name.");

    fireEvent.change(screen.getByLabelText("Project name"), { target: { value: "ü".repeat(121) } });
    fireEvent.click(submit);
    expect(screen.getByRole("alert").textContent).toContain("at most 120 characters");

    fireEvent.change(screen.getByLabelText("Project name"), { target: { value: "Valid" } });
    fireEvent.change(screen.getByLabelText("Description (optional)"), {
      target: { value: "x".repeat(2001) },
    });
    fireEvent.click(submit);
    expect(screen.getByRole("alert").textContent).toContain("at most 2000 characters");

    fireEvent.change(screen.getByLabelText("Description (optional)"), {
      target: { value: "a\tb" },
    });
    fireEvent.click(submit);
    expect(screen.getByRole("alert").textContent).toContain("control characters");

    expect(calls.map((call) => call.cmd)).toEqual(["list_projects"]);
  });

  it("creates a project with trimmed values and opens it", async () => {
    const created: ProjectView = {
      ...projectView(),
      document: {
        ...projectView().document,
        project: { ...projectView().document.project, name: "New project", description: null },
        requirements: [],
        artifacts: [],
      },
      artifacts: null,
    };
    const calls = mockCommands({ list_projects: () => projects, create_project: () => created });
    render(<App />);
    fireEvent.change(screen.getByLabelText("Project name"), { target: { value: "  New project " } });
    fireEvent.change(screen.getByLabelText("Description (optional)"), { target: { value: "  " } });
    fireEvent.click(screen.getByRole("button", { name: "Create project" }));

    expect(await screen.findByRole("heading", { level: 1, name: "New project" })).toBeTruthy();
    expect(calls.find((call) => call.cmd === "create_project")?.args).toEqual({
      name: "New project",
      description: null,
    });
    // A project without requirements opens on the composer.
    expect(sectionButton("Describe").getAttribute("aria-current")).toBe("page");
    expect(screen.getByLabelText("What do you want to build?")).toBeTruthy();
    goTo("Overview");
    expect(screen.getByText("No description.")).toBeTruthy();
    expect(screen.getByText("This project has no requirements yet.")).toBeTruthy();
    expect(screen.getByRole("heading", { name: "Describe what you want to build" })).toBeTruthy();
    goTo("Files");
    expect(screen.getByText("No files yet")).toBeTruthy();
  });

  it("shows why the core refused to create a project", async () => {
    mockCommands({
      list_projects: () => projects,
      create_project: () => {
        throw "Project name: invalid text: too long";
      },
    });
    render(<App />);
    fireEvent.change(screen.getByLabelText("Project name"), { target: { value: "Name" } });
    fireEvent.change(screen.getByLabelText("Description (optional)"), {
      target: { value: "Line one\nLine two" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create project" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("The project could not be created. Project name: invalid text: too long");
    expect(screen.getByRole("heading", { level: 1, name: "Your projects" })).toBeTruthy();
  });
});

describe("opening and closing a project", () => {
  it("opens a project from the list and shows its contents", async () => {
    const calls = mockCommands({ list_projects: () => projects, open_project: () => projectView() });
    render(<App />);
    await openFanController();

    expect(calls.find((call) => call.cmd === "open_project")?.args).toEqual({ id: PROJECT_ID });
    expect(screen.getByText("Controls a fan from a temperature sensor.")).toBeTruthy();
    // The overview counts the records and the files that need attention.
    expect(sectionButton("Requirements").textContent).toContain("1");
    expect(sectionButton("Files").textContent).toContain("6");
    expect(screen.getByText("4 need your attention")).toBeTruthy();
    goTo("Requirements");
    const requirement = screen.getByRole("listitem", { name: "Measure temperature" });
    expect(within(requirement).getByText("Read the temperature every 5 seconds.")).toBeTruthy();
    expect(within(requirement).getByText("Functional")).toBeTruthy();
    expect(within(requirement).getByText("Must have")).toBeTruthy();
    expect(within(requirement).getByText("Proposed")).toBeTruthy();
    expect(within(requirement).getByText("A reading is logged every 5 seconds.")).toBeTruthy();
    goTo("Files");
    expect(screen.getByRole("heading", { name: /Files/ }).textContent).toContain("(6)");
    expect(screen.getByText("4 files need your attention.")).toBeTruthy();
  });

  it("shows why a project could not be opened", async () => {
    mockCommands({
      list_projects: () => projects,
      open_project: () => {
        throw "This project was saved by an older version of Text2Create and must be migrated.";
      },
    });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: /Fan controller/ }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("The project could not be opened.");
    expect(alert.textContent).toContain("must be migrated");
    expect(screen.getByRole("button", { name: /Fan controller/ })).toHaveProperty("disabled", false);
  });

  it("closes the project and returns to an updated project list", async () => {
    let listed = 0;
    const calls = mockCommands({
      list_projects: () => {
        listed += 1;
        return projects;
      },
      open_project: () => projectView(),
      close_project: () => null,
    });
    render(<App />);
    await openFanController();
    const before = listed;

    fireEvent.click(screen.getByRole("button", { name: "Close project" }));
    expect(await screen.findByRole("heading", { level: 2, name: "New project" })).toBeTruthy();
    expect(calls.some((call) => call.cmd === "close_project")).toBe(true);
    await waitFor(() => expect(listed).toBe(before + 1));
    expect(await screen.findByRole("button", { name: /Fan controller/ })).toBeTruthy();
  });

  it("stays in the project if closing fails", async () => {
    mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      close_project: () => {
        throw "database error: disk I/O error";
      },
    });
    render(<App />);
    await openFanController();
    fireEvent.click(screen.getByRole("button", { name: "Close project" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("The project could not be closed. database error: disk I/O error");
    expect(screen.getByRole("heading", { level: 1, name: "Fan controller" })).toBeTruthy();
  });
});

describe("project workspace", () => {
  it("offers the composer, which updates the requirements of the workspace", async () => {
    const updated = projectView();
    updated.document.requirements = [
      { ...updated.document.requirements[0], id: `req_${uuid(51)}`, title: "Turn on the fan" },
    ];
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      extract_requirements: () => ({
        outcome: "supported",
        domains: ["electronics"],
        added: 1,
        questions: [],
        complete: true,
        project: updated,
      }),
    });
    render(<App />);
    await openFanController();
    goTo("Describe");
    // The project has requirements, so the description is not prefilled.
    const field = screen.getByLabelText("What do you want to build?");
    expect(field).toHaveProperty("value", "");
    fireEvent.change(field, { target: { value: "Also turn on a fan." } });
    fireEvent.click(screen.getByRole("button", { name: "Find requirements" }));

    await screen.findByText(/Added 1 proposed requirement\./);
    goTo("Requirements");
    expect(screen.getByRole("listitem", { name: "Turn on the fan" })).toBeTruthy();
    expect(screen.queryByRole("listitem", { name: "Measure temperature" })).toBeNull();
    expect(calls.at(-1)?.args).toMatchObject({ project: PROJECT_ID, description: "Also turn on a fan." });
  });

  it("hides technical details until they are opened", async () => {
    mockCommands({ list_projects: () => projects, open_project: () => projectView() });
    render(<App />);
    await openFanController();
    goTo("Requirements");
    const requirement = screen.getByRole("listitem", { name: "Measure temperature" });
    const toggle = within(requirement).getByRole("button", { name: "Show technical details" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(within(requirement).queryByText(`req_${uuid(50)}`)).toBeNull();

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(toggle.textContent).toBe("Hide technical details");
    const details = document.getElementById(toggle.getAttribute("aria-controls") ?? "");
    expect(details?.tagName).toBe("DL");
    expect(requirement.contains(details)).toBe(true);
    const text = details?.textContent ?? "";
    expect(text).toContain(`req_${uuid(50)}`);
    expect(text).toContain("Revision2");
    expect(text).toContain(CREATED);
    expect(text).toContain(EDITED);
    expect(text).toContain("User, User edit");
    expect(text).toContain("Measure the temperature.");

    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(within(requirement).queryByText(`req_${uuid(50)}`)).toBeNull();

    // Artifact details include the recorded and the found digest.
    goTo("Files");
    const changed = screen.getByRole("listitem", { name: "docs/changed.md" });
    expect(within(changed).queryByText(digest("a"))).toBeNull();
    fireEvent.click(within(changed).getByRole("button", { name: "Show technical details" }));
    expect(within(changed).getByText(digest("a"))).toBeTruthy();
    expect(within(changed).getByText(digest("b"))).toBeTruthy();
    expect(within(changed).getByText("2 KB")).toBeTruthy();
  });

  it("shows every artifact status in plain language", async () => {
    mockCommands({ list_projects: () => projects, open_project: () => projectView() });
    render(<App />);
    await openFanController();
    const expected: Record<ArtifactStatus, string> = {
      unchanged: "Up to date",
      not_produced: "Not created yet",
      missing: "Missing",
      changed: "Changed outside Text2Create",
      unrecorded: "Not recorded",
      unreadable: "Cannot be read",
    };
    goTo("Files");
    for (const status of STATUSES) {
      const item = screen.getByRole("listitem", { name: `docs/${status}.md` });
      expect(item.querySelector(".status-label")?.textContent).toBe(expected[status]);
      const tone =
        status === "unchanged" ? "ok" : status === "not_produced" ? "neutral" : "warning";
      expect(item.querySelector(".status")?.className).toBe(`status ${tone}`);
      expect(within(item).getByText("Document")).toBeTruthy();
    }
    const unreadable = screen.getByRole("listitem", { name: "docs/unreadable.md" });
    fireEvent.click(within(unreadable).getByRole("button", { name: "Show technical details" }));
    expect(within(unreadable).getByText("the path contains a symbolic link")).toBeTruthy();
  });

  it("takes last updates from provenance records and invents no status or date", async () => {
    const view = projectView();
    // A file without a check result, and a record whose provenance is missing.
    view.artifacts = (view.artifacts ?? []).filter((check) => check.status !== "missing");
    view.document.requirements[0].provenance.modified = `prv_${uuid(99)}`;
    mockCommands({ list_projects: () => projects, open_project: () => view });
    render(<App />);
    await openFanController();

    goTo("Files");
    const written = screen.getByRole("listitem", { name: "docs/unchanged.md" });
    expect(written.querySelector("time")?.getAttribute("dateTime")).toBe("2026-12-01T08:05:00.000Z");
    const notProduced = screen.getByRole("listitem", { name: "docs/not_produced.md" });
    expect(notProduced.querySelector("time")?.getAttribute("dateTime")).toBe(
      "2026-11-20T09:15:00.000Z",
    );
    const unchecked = screen.getByRole("listitem", { name: "docs/missing.md" });
    expect(unchecked.querySelector(".status-label")?.textContent).toBe("Status unknown");
    goTo("Requirements");
    const requirement = screen.getByRole("listitem", { name: "Measure temperature" });
    expect(requirement.querySelector("time")).toBeNull();
    expect(within(requirement).getByText("Unknown")).toBeTruthy();
  });
});

it("explains that projects are only available in the desktop app", () => {
  Reflect.deleteProperty(globalThis, "isTauri");
  const calls = mockCommands({});
  render(<App />);
  expect(screen.getByRole("alert").textContent).toContain("desktop app");
  expect(calls).toHaveLength(0);
});

describe("history and rollbacks", () => {
  const RESTORED = `prv_${uuid(13)}`;
  const MIGRATED = `prv_${uuid(14)}`;
  const record = (id: string, activity: ProvenanceRecord["activity"]): ProvenanceRecord => ({
    id,
    at: "2026-12-01T08:05:00.000Z",
    actor: { type: "user" },
    activity,
  });
  const history: History = {
    entries: [
      {
        revision: 5,
        provenance: record(EDITED, { type: "user_edit" }),
        operations: [{ op: "set_project_info", name: "Fan controller", description: null }],
        not_restorable: "current",
      },
      {
        revision: 4,
        provenance: record(RESTORED, { type: "restore", target: CREATED }),
        operations: [],
        not_restorable: null,
      },
      {
        revision: 3,
        provenance: record(WRITTEN, { type: "user_edit" }),
        operations: [{ op: "record_artifact_content" }, { op: "add_requirement" }],
        not_restorable: null,
      },
      {
        revision: 2,
        provenance: record(MIGRATED, { type: "migration", from: 1, to: 2 }),
        operations: [],
        not_restorable: null,
      },
      {
        revision: 1,
        provenance: record(CREATED, { type: "user_edit" }),
        operations: [],
        not_restorable: "before_migration",
      },
    ],
  };
  const changedFile = artifact(3, "docs/changed.md", true);
  const plan = (blockers: string[] = []): RollbackPlan => ({
    target_revision: 3,
    current_revision: 5,
    parts: ["project"],
    changed: [`req_${uuid(50)}`],
    removed: [changedFile.id],
    returning: [`req_${uuid(51)}`],
    kept: [{ artifact: `art_${uuid(103)}`, target: "absent" }],
    files: [
      { artifact: `art_${uuid(102)}`, path: "docs/missing.md", action: "replace" },
      { artifact: changedFile.id, path: "docs/changed.md", action: "remove" },
    ],
    irreversible_actions: "not_recorded",
    blockers,
  });

  async function showHistory() {
    await openFanController();
    goTo("History");
    fireEvent.click(screen.getByRole("button", { name: "Show history" }));
    await screen.findByRole("listitem", { name: "Change 5" });
  }

  it("lists the history on request and marks what cannot be restored", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      project_history: () => history,
    });
    render(<App />);
    await openFanController();
    goTo("History");
    expect(calls.some((c) => c.cmd === "project_history")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Show history" }));
    await screen.findByRole("listitem", { name: "Change 5" });

    const current = screen.getByRole("listitem", { name: "Change 5" });
    expect(within(current).getByRole("heading").textContent).toBe(
      "Changed the project name or description",
    );
    expect(within(current).getByText("Current state")).toBeTruthy();
    expect(within(current).queryByRole("button")).toBeNull();
    const restored = screen.getByRole("listitem", { name: "Change 4" });
    expect(within(restored).getByRole("heading").textContent).toBe(
      "Rolled back to an earlier state",
    );
    const several = screen.getByRole("listitem", { name: "Change 3" });
    expect(within(several).getByRole("heading").textContent).toBe("2 changes");
    expect(within(several).getByText("Wrote a file")).toBeTruthy();
    expect(within(several).getByText("Added a requirement")).toBeTruthy();
    const migrated = screen.getByRole("listitem", { name: "Change 2" });
    expect(within(migrated).getByRole("heading").textContent).toBe(
      "Migrated to a newer project format",
    );
    const created = screen.getByRole("listitem", { name: "Change 1" });
    expect(within(created).getByRole("heading").textContent).toBe("Created the project");
    expect(within(created).getByText(/cannot be restored/)).toBeTruthy();
    expect(within(created).queryByRole("button")).toBeNull();
  });

  it("runs a rollback only after the user approves the plan", async () => {
    const rolledBack = { ...projectView(), artifacts: [] };
    rolledBack.document = { ...rolledBack.document, artifacts: [] };
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      project_history: () => history,
      plan_project_rollback: () => plan(),
      roll_back_project: () => rolledBack,
    });
    render(<App />);
    await showHistory();
    fireEvent.click(
      within(screen.getByRole("listitem", { name: "Change 3" })).getByRole("button", {
        name: "Review rollback to this state",
      }),
    );
    const review = await screen.findByRole("region", {
      name: "Rollback to the state after change 3",
    });
    expect(calls.at(-1)).toEqual({ cmd: "plan_project_rollback", args: { revision: 3 } });
    const text = review.textContent ?? "";
    expect(text).toContain("The project name or description changes.");
    expect(text).toContain("Requirement “Measure temperature”");
    expect(text).toContain(`req_${uuid(51)}`);
    expect(text).toContain("docs/missing.md: Restored to its earlier content");
    expect(text).toContain("docs/changed.md: Removed");
    expect(text).toContain("Your own files, which are kept as they are");
    expect(text).toContain("are not undone by a rollback");
    expect(calls.some((c) => c.cmd === "roll_back_project")).toBe(false);

    fireEvent.click(within(review).getByRole("button", { name: "Roll back" }));
    await screen.findByText(/was rolled back to the state after change 3/);
    expect(calls.find((c) => c.cmd === "roll_back_project")?.args).toEqual({
      targetRevision: 3,
      currentRevision: 5,
    });
    // The workspace shows the project after the rollback, and the history is
    // loaded again.
    expect(screen.queryByRole("listitem", { name: "docs/changed.md" })).toBeNull();
    expect(calls.filter((c) => c.cmd === "project_history")).toHaveLength(2);
    expect(screen.queryByRole("region", { name: /Rollback to/ })).toBeNull();
  });

  it("does not offer to approve a blocked plan, and cancelling runs nothing", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      project_history: () => history,
      plan_project_rollback: () => plan(["`g.txt` was changed outside Text2Create"]),
      cancel_project_rollback: () => null,
    });
    render(<App />);
    await showHistory();
    fireEvent.click(
      within(screen.getByRole("listitem", { name: "Change 4" })).getByRole("button", {
        name: "Review rollback to this state",
      }),
    );
    const review = await screen.findByRole("region", { name: /Rollback to/ });
    const approve = within(review).getByRole<HTMLButtonElement>("button", { name: "Roll back" });
    expect(approve.disabled).toBe(true);
    expect(within(review).getByRole("alert").textContent).toContain(
      "`g.txt` was changed outside Text2Create",
    );
    fireEvent.click(within(review).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: /Rollback to/ })).toBeNull());
    // The reviewed plan is forgotten by the backend too.
    expect(calls.at(-1)?.cmd).toBe("cancel_project_rollback");
    expect(calls.some((c) => c.cmd === "roll_back_project")).toBe(false);
  });

  it("shows when cancelling a review fails and keeps the plan", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      project_history: () => history,
      plan_project_rollback: () => plan(),
      cancel_project_rollback: () => {
        throw "The project service is unavailable.";
      },
    });
    render(<App />);
    await showHistory();
    fireEvent.click(
      within(screen.getByRole("listitem", { name: "Change 3" })).getByRole("button", {
        name: "Review rollback to this state",
      }),
    );
    const review = await screen.findByRole("region", { name: /Rollback to/ });
    fireEvent.click(within(review).getByRole("button", { name: "Cancel" }));
    const alert = await screen.findByText(/review could not be cancelled/);
    expect(alert.textContent).toContain("The project service is unavailable.");
    expect(screen.getByRole("region", { name: /Rollback to/ })).toBeTruthy();
    expect(calls.some((c) => c.cmd === "roll_back_project")).toBe(false);
  });

  it("shows why a rollback failed and keeps the project", async () => {
    mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      project_history: () => history,
      plan_project_rollback: () => plan(),
      roll_back_project: () => {
        throw "The project or one of its files changed after you reviewed the rollback. Review it again.";
      },
    });
    render(<App />);
    await showHistory();
    fireEvent.click(
      within(screen.getByRole("listitem", { name: "Change 3" })).getByRole("button", {
        name: "Review rollback to this state",
      }),
    );
    const review = await screen.findByRole("region", { name: /Rollback to/ });
    fireEvent.click(within(review).getByRole("button", { name: "Roll back" }));
    const alert = await screen.findByText(/was not rolled back/);
    expect(alert.textContent).toContain("Review it again.");
    goTo("Files");
    expect(screen.getByRole("listitem", { name: "docs/changed.md" })).toBeTruthy();
  });

  it("asks to return the files of an interrupted rollback before anything else", async () => {
    const interrupted: ProjectView = {
      ...projectView(),
      interrupted_rollback: [
        { path: "docs/changed.md", before: digest("a"), after: null, found: "after" },
        { path: "docs/missing.md", before: digest("a"), after: digest("c"), found: "before" },
      ],
    };
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => interrupted,
      recover_project_rollback: () => projectView(),
    });
    render(<App />);
    await openFanController();
    const banner = screen.getByRole("alert", { name: "A rollback was interrupted" });
    expect(banner.textContent).toContain("docs/changed.md: was changed by the rollback");
    expect(banner.textContent).toContain("docs/missing.md: has its recorded content");
    // The project cannot be changed, so the history and the composer are not offered.
    expect(sectionButton("History").disabled).toBe(true);
    expect(sectionButton("Describe").disabled).toBe(true);
    expect(screen.queryByRole("button", { name: "Describe the project" })).toBeNull();

    fireEvent.click(
      within(banner).getByRole("button", { name: "Return the files to their recorded content" }),
    );
    await waitFor(() => expect(sectionButton("History").disabled).toBe(false));
    goTo("History");
    expect(screen.getByRole("button", { name: "Show history" })).toBeTruthy();
    goTo("Describe");
    expect(screen.getByRole("heading", { name: "Describe your project" })).toBeTruthy();
    expect(calls.at(-1)?.cmd).toBe("recover_project_rollback");
    expect(screen.queryByRole("alert", { name: "A rollback was interrupted" })).toBeNull();
  });

  it("does not offer recovery while a file has content Text2Create cannot return", async () => {
    const interrupted: ProjectView = {
      ...projectView(),
      interrupted_rollback: [
        { path: "docs/changed.md", before: digest("a"), after: null, found: "other" },
        { path: "docs/new.md", before: null, after: digest("c"), found: "unreadable" },
        { path: "docs/missing.md", before: digest("a"), after: digest("c"), found: "after" },
      ],
    };
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => interrupted,
      recover_project_rollback: () => projectView(),
    });
    render(<App />);
    await openFanController();
    const banner = screen.getByRole("alert", { name: "A rollback was interrupted" });
    const recover = within(banner).getByRole<HTMLButtonElement>("button", {
      name: "Return the files to their recorded content",
    });
    expect(recover.disabled).toBe(true);
    const text = banner.textContent ?? "";
    expect(text).toContain("Text2Create cannot return these files");
    expect(text).toContain("docs/changed.md: return it to the content it had before the rollback");
    expect(text).toContain("docs/new.md: remove it, because it did not exist before the rollback");
    expect(text).not.toContain("docs/missing.md: return it");
    expect(text).toContain("close the project and open it again");
    fireEvent.click(recover);
    expect(calls.some((c) => c.cmd === "recover_project_rollback")).toBe(false);
  });
});

const REQUIREMENT_ID = `req_${uuid(50)}`;
const PLAN_ID = `pln_${uuid(60)}`;
const MODEL = `prv_${uuid(13)}`;

/** The project with its requirement confirmed, and the plans given. */
function confirmedView(plans: Plan[] = []): ProjectView {
  const view = projectView();
  const [requirement] = view.document.requirements;
  return {
    ...view,
    document: {
      ...view.document,
      provenance: [
        ...provenance,
        {
          id: MODEL,
          at: "2026-12-02T10:00:00.000Z",
          actor: { type: "model", provider: "openai", model: "gpt-test" },
          activity: { type: "interpretation" },
        },
      ],
      requirements: [
        { ...requirement, provenance: { ...requirement.provenance, rev: 3 }, status: { state: "confirmed", by: EDITED } },
      ],
      plans,
    },
  };
}

function draftPlan(status: Plan["status"] = { state: "draft" }): Plan {
  return {
    id: PLAN_ID,
    provenance: { rev: 1, created: MODEL, modified: MODEL },
    goal: "Write the fan firmware.",
    status,
    tasks: [
      {
        id: `tsk_${uuid(61)}`,
        title: "Write the sketch",
        action: "embedded.generate_firmware",
        params: { sketch: "firmware/fan/fan.ino" },
        depends_on: [],
        inputs: [],
        expected_outputs: [],
        addresses: [REQUIREMENT_ID],
        disposition: { state: "active" },
      },
      {
        id: `tsk_${uuid(62)}`,
        title: "Write the display code",
        action: "embedded.generate_firmware",
        params: { sketch: "firmware/display/display.ino" },
        depends_on: [`tsk_${uuid(61)}`],
        inputs: [],
        expected_outputs: [],
        addresses: [],
        disposition: { state: "active" },
      },
    ],
  };
}

describe("requirement decisions and plans", () => {
  it("confirms and rejects requirements with the revision the user saw", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      decide_requirement: () => confirmedView(),
    });
    render(<App />);
    await openFanController();
    goTo("Requirements");
    const item = screen.getByRole("listitem", { name: "Measure temperature" });
    expect(within(item).getByRole("button", { name: "Reject" })).toBeTruthy();
    fireEvent.click(within(item).getByRole("button", { name: "Confirm" }));

    const confirmed = await screen.findByText("Confirmed");
    expect(confirmed).toBeTruthy();
    expect(calls.find((call) => call.cmd === "decide_requirement")?.args).toEqual({
      project: PROJECT_ID,
      requirement: REQUIREMENT_ID,
      rev: 2,
      decision: "confirm",
    });
    const updated = screen.getByRole("listitem", { name: "Measure temperature" });
    expect(within(updated).queryByRole("button", { name: "Confirm" })).toBeNull();
    expect(within(updated).getByRole("button", { name: "Reject" })).toBeTruthy();
  });

  it("shows why a decision was not saved", async () => {
    mockCommands({
      list_projects: () => projects,
      open_project: () => projectView(),
      decide_requirement: () => {
        throw "The requirement changed after it was shown. Review it again.";
      },
    });
    render(<App />);
    await openFanController();
    goTo("Requirements");
    fireEvent.click(screen.getByRole("button", { name: "Confirm" }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "The decision was not saved. The requirement changed after it was shown. Review it again.",
    );
    expect(screen.getByText("Proposed")).toBeTruthy();
  });

  it("asks for confirmed requirements before a plan can be generated", async () => {
    const calls = mockCommands({ list_projects: () => projects, open_project: () => projectView() });
    render(<App />);
    await openFanController();
    goTo("Plan");
    expect(screen.getByText(/Confirm at least one requirement first/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Generate a plan" })).toHaveProperty("disabled", true);
    expect(screen.getByText("No plans yet")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show requirements" }));
    expect(screen.getByRole("heading", { level: 2, name: /Requirements/ })).toBeTruthy();
    expect(calls.some((call) => call.cmd === "generate_plan")).toBe(false);
  });

  it("generates a draft plan and shows its tasks, parameters, and limitations", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => confirmedView(),
      generate_plan: () => ({
        outcome: "planned",
        tasks: 2,
        limitations: ["Nothing compiles the firmware yet."],
        project: confirmedView([draftPlan()]),
      }),
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    expect(screen.getByText("1 confirmed requirement will be sent to the AI model.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Generate a plan" }));

    expect(await screen.findByText("A draft plan with 2 tasks was added. Review it below.")).toBeTruthy();
    expect(screen.getByText("Nothing compiles the firmware yet.")).toBeTruthy();
    const call = calls.find((c) => c.cmd === "generate_plan");
    expect((call?.args as { project: string }).project).toBe(PROJECT_ID);

    const plan = screen.getByRole("listitem", { name: "Write the fan firmware." });
    expect(within(plan).getByText("Draft")).toBeTruthy();
    expect(within(plan).getByText("Write the sketch")).toBeTruthy();
    expect(within(plan).getByText("firmware/fan/fan.ino")).toBeTruthy();
    expect(within(plan).getByText("After: Write the sketch")).toBeTruthy();
    expect(within(plan).getByText("For: Measure temperature")).toBeTruthy();
    expect(within(plan).getAllByText("Write the firmware with the AI model")).toHaveLength(2);
    expect(within(plan).getByText(/Made by Model \(openai \/ gpt-test\)/)).toBeTruthy();
  });

  it("explains an infeasible plan and a failed generation without changing the project", async () => {
    let fail = false;
    mockCommands({
      list_projects: () => projects,
      open_project: () => confirmedView(),
      generate_plan: () => {
        if (fail) {
          throw {
            kind: "invalid_output",
            message: "The model's plan cannot be used: task 1: the action is not an available action.",
            retryable: false,
            retry_after_seconds: null,
          };
        }
        return { outcome: "infeasible", reason: "No action can measure temperature.", limitations: [] };
      },
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(screen.getByRole("button", { name: "Generate a plan" }));
    expect(await screen.findByText("No action can measure temperature.")).toBeTruthy();
    expect(screen.getByText(/No plan can be made with the actions available now/)).toBeTruthy();

    fail = true;
    fireEvent.click(screen.getByRole("button", { name: "Generate a plan" }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "The model's plan cannot be used: task 1: the action is not an available action. Nothing was changed.",
    );
    expect(screen.getByText("No plans yet")).toBeTruthy();
  });

  it("approves a draft only after the user confirms", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => confirmedView([draftPlan()]),
      decide_plan: () => confirmedView([draftPlan({ state: "approved", by: EDITED })]),
      current_execution: () => null,
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(screen.getByRole("button", { name: "Approve plan" }));
    const confirm = screen.getByRole("group", { name: "Approve the plan" });
    fireEvent.click(within(confirm).getByRole("button", { name: "Keep as draft" }));
    expect(calls.some((call) => call.cmd === "decide_plan")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Approve plan" }));
    fireEvent.click(within(screen.getByRole("group", { name: "Approve the plan" })).getByRole("button", { name: "Approve" }));
    expect(await screen.findByText(/This plan is approved and can no longer change/)).toBeTruthy();
    expect(calls.find((call) => call.cmd === "decide_plan")?.args).toEqual({
      project: PROJECT_ID,
      plan: PLAN_ID,
      rev: 1,
      decision: "approve",
    });
    expect(screen.queryByRole("button", { name: "Approve plan" })).toBeNull();
    expect(screen.getByRole("button", { name: "Archive" })).toBeTruthy();
  });

  it("shows why a plan cannot be approved", async () => {
    mockCommands({
      list_projects: () => projects,
      open_project: () => confirmedView([draftPlan()]),
      decide_plan: () => {
        throw "The plan cannot be approved: task tsk_x (embedded.generate_firmware): the parameters are not valid.";
      },
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(screen.getByRole("button", { name: "Approve plan" }));
    fireEvent.click(screen.getByRole("button", { name: "Approve" }));
    expect((await screen.findByRole("alert")).textContent).toContain("The plan cannot be approved");
    expect(screen.getByText("Draft")).toBeTruthy();
  });

  it("suggests the next step from the requirements and plans", async () => {
    // Without files that need attention, which come first.
    const withoutFiles = (v: ProjectView): ProjectView => ({
      ...v,
      document: { ...v.document, artifacts: [] },
      artifacts: [],
    });
    let view = projectView();
    mockCommands({ list_projects: () => projects, open_project: () => withoutFiles(view) });
    render(<App />);
    await openFanController();
    expect(screen.getByRole("heading", { level: 2, name: "Review the requirements" })).toBeTruthy();
    cleanup();

    view = confirmedView();
    render(<App />);
    await openFanController();
    expect(screen.getByRole("heading", { level: 2, name: "Make a plan" })).toBeTruthy();
    cleanup();

    view = confirmedView([draftPlan()]);
    render(<App />);
    await openFanController();
    expect(screen.getByRole("heading", { level: 2, name: "Review the draft plan" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Show plan/ }));
    expect(screen.getByRole("listitem", { name: "Write the fan firmware." })).toBeTruthy();
  });
});

describe("running an approved plan", () => {
  const TASK_1 = `tsk_${uuid(61)}`;
  const TASK_2 = `tsk_${uuid(62)}`;
  const approvedView = () => confirmedView([draftPlan({ state: "approved", by: EDITED })]);

  function run(task: string, rest: Partial<TaskRun> & Pick<TaskRun, "state">): TaskRun {
    return {
      task,
      run: `run_${task.slice(4)}`,
      attempt: 1,
      updated_at: "2026-12-30T10:00:00.000Z",
      ...rest,
    } as TaskRun;
  }

  function execution(tasks: TaskRun[], state: Execution["state"] = "running"): Execution {
    return {
      id: 1,
      plan: PLAN_ID,
      state,
      started_at: "2026-12-30T10:00:00.000Z",
      updated_at: "2026-12-30T10:01:00.000Z",
      tasks,
    };
  }

  const approval: RunApproval = {
    task: TASK_1,
    request: digest("c"),
    tool: "embedded.flash_firmware",
    version: 1,
    impact: "consequential",
    program: "/opt/tools/flasher",
    program_digest: digest("d"),
    args: ["--port", "/dev/cu.usbserial", "/projects/p/files/build/fan.bin"],
    working_directory: "/projects/p/files",
    reads: ["build/fan.bin"],
    writes: [],
    network: [],
    hardware: ["serial_port"],
    ai_model: false,
    time_limit_seconds: 600,
  };

  function send(args: InvokeArgs | undefined, event: ExecutionEvent) {
    ((args as Record<string, unknown>).events as Channel<ExecutionEvent>).onmessage(event);
  }

  it("runs the plan, shows each task as it ends, and its output", async () => {
    const pending = execution([run(TASK_1, { state: "pending" }), run(TASK_2, { state: "pending" })]);
    const done = execution(
      [
        run(TASK_1, { state: "succeeded", request: digest("a") }),
        run(TASK_2, { state: "succeeded", request: digest("b") }),
      ],
      "finished",
    );
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => approvedView(),
      current_execution: () => null,
      start_execution: () => pending,
      run_execution: (args) => {
        send(args, {
          type: "task_ended",
          task: TASK_1,
          state: "succeeded",
          reason: null,
          output: { exit_code: 0, stdout: "Sketch uses 1024 bytes.", stderr: "", truncated: false },
          mesh: null,
        });
        send(args, {
          type: "task_ended",
          task: TASK_2,
          state: "succeeded",
          reason: null,
          output: null,
          mesh: {
            path: "models/box.stl",
            size_mm: [80, 60, 40.5],
            triangles: 1204,
            open_edges: 0,
            problem: null,
          },
        });
        return { outcome: "finished", execution: done };
      },
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(await screen.findByRole("button", { name: "Run plan" }));

    expect(
      await screen.findByText("Every task succeeded or was skipped. The execution has finished."),
    ).toBeTruthy();
    const panel = screen.getByRole("region", { name: "Execution" });
    expect(within(panel).getByText("Finished")).toBeTruthy();
    expect(within(panel).getAllByText("Done")).toHaveLength(2);
    expect(within(panel).getByText(/Output of Write the sketch \(exit code 0\)/)).toBeTruthy();
    expect(within(panel).getByText("Sketch uses 1024 bytes.")).toBeTruthy();
    // The rendered mesh is measured for the user to compare.
    expect(
      within(panel).getByText(/is 80 × 60 × 40.5 mm, with 1,204 triangles\. Its surface is closed\./),
    ).toBeTruthy();
    expect(within(panel).getByText("models/box.stl")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "start_execution")?.args).toEqual({
      project: PROJECT_ID,
      plan: PLAN_ID,
    });
    expect((calls.find((c) => c.cmd === "run_execution")?.args as { project: string }).project).toBe(
      PROJECT_ID,
    );
  });

  it("shows a run that needs approval exactly and sends the decision for it", async () => {
    const waiting = execution([
      run(TASK_1, { state: "waiting_for_approval", request: digest("c") }),
      run(TASK_2, { state: "pending" }),
    ]);
    const done = execution(
      [
        run(TASK_1, { state: "succeeded", request: digest("c") }),
        run(TASK_2, { state: "succeeded", request: digest("e") }),
      ],
      "finished",
    );
    let decided = false;
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => approvedView(),
      current_execution: () => waiting,
      run_execution: () =>
        decided
          ? { outcome: "finished", execution: done }
          : { outcome: "needs_approval", approvals: [approval], execution: waiting },
      decide_run: () => {
        decided = true;
        return waiting;
      },
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    // An execution found after a restart can be continued.
    expect(await screen.findByText("Waits for your approval")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    const dialog = await screen.findByRole("dialog", { name: "Allow this run?" });
    expect(within(dialog).getByText(/has effects outside the project/)).toBeTruthy();
    expect(within(dialog).getByText("/opt/tools/flasher")).toBeTruthy();
    expect(within(dialog).getByText("/dev/cu.usbserial")).toBeTruthy();
    expect(within(dialog).getByText("/projects/p/files")).toBeTruthy();
    expect(within(dialog).getByText("A serial port")).toBeTruthy();
    expect(within(dialog).getByText(digest("d"))).toBeTruthy();
    expect(within(dialog).getByText("10 minutes")).toBeTruthy();
    expect(calls.some((c) => c.cmd === "decide_run")).toBe(false);

    fireEvent.click(within(dialog).getByRole("button", { name: "Allow" }));
    expect(
      await screen.findByText("Every task succeeded or was skipped. The execution has finished."),
    ).toBeTruthy();
    expect(calls.find((c) => c.cmd === "decide_run")?.args).toEqual({
      project: PROJECT_ID,
      task: TASK_1,
      request: digest("c"),
      decision: "approve",
    });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("keeps the dialog and explains when the run changed after it was shown", async () => {
    const waiting = execution([run(TASK_1, { state: "waiting_for_approval", request: digest("c") })]);
    mockCommands({
      list_projects: () => projects,
      open_project: () => approvedView(),
      current_execution: () => waiting,
      run_execution: () => ({ outcome: "needs_approval", approvals: [approval], execution: waiting }),
      decide_run: () => {
        throw "The run changed after it was shown. Review it again.";
      },
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(await screen.findByRole("button", { name: "Continue" }));
    const dialog = await screen.findByRole("dialog", { name: "Allow this run?" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Reject" }));
    expect((await screen.findByRole("alert")).textContent).toBe(
      "The run changed after it was shown. Review it again.",
    );
    expect(screen.getByRole("dialog", { name: "Allow this run?" })).toBeTruthy();
  });

  it("retries a failed task and cancels the execution", async () => {
    const blocked = execution([
      run(TASK_1, { state: "failed", reason: "The program ended with exit code 1.", request: digest("a") }),
      run(TASK_2, { state: "pending" }),
    ]);
    const retried = execution([
      run(TASK_1, { state: "pending", attempt: 2, run: "run_retry" }),
      run(TASK_2, { state: "pending" }),
    ]);
    const cancelled = execution(
      [
        run(TASK_1, { state: "cancelled", attempt: 2, run: "run_retry", reason: "You cancelled the execution." }),
        run(TASK_2, { state: "cancelled", reason: "You cancelled the execution." }),
      ],
      "finished",
    );
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => approvedView(),
      current_execution: () => blocked,
      retry_task: () => retried,
      cancel_execution: () => cancelled,
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    expect(await screen.findByText("The program ended with exit code 1.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Retry Write the sketch" }));
    expect(await screen.findByText("Attempt 2")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "retry_task")?.args).toEqual({ project: PROJECT_ID, task: TASK_1 });

    fireEvent.click(screen.getByRole("button", { name: "Cancel execution" }));
    expect(await screen.findByText("Finished")).toBeTruthy();
    expect(screen.getAllByText("You cancelled the execution.")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Cancel execution" })).toBeNull();
  });

  it("pauses and resumes the execution", async () => {
    const pending = execution([run(TASK_1, { state: "pending" })]);
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => approvedView(),
      current_execution: () => pending,
      pause_execution: () => ({ ...pending, state: "paused" }),
      resume_execution: () => pending,
      run_execution: () => ({ outcome: "paused", execution: { ...pending, state: "paused" } }),
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(await screen.findByRole("button", { name: "Pause" }));
    expect(await screen.findByText("Paused")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    expect(
      await screen.findByText("The execution is paused. No task starts until you resume it."),
    ).toBeTruthy();
    expect(calls.filter((c) => c.cmd === "run_execution")).toHaveLength(1);
  });

  it("stops the running program while the tasks run", async () => {
    const pending = execution([run(TASK_1, { state: "pending" })]);
    const failed = execution([run(TASK_1, { state: "failed", reason: "You stopped the program.", request: digest("a") })]);
    let finish: (value: unknown) => void = () => {};
    const calls = mockCommands({
      list_projects: () => projects,
      open_project: () => approvedView(),
      current_execution: () => pending,
      run_execution: () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
      stop_running_task: () => {
        finish({ outcome: "blocked", tasks: [TASK_1], execution: failed });
        return null;
      },
    });
    render(<App />);
    await openFanController();
    goTo("Plan");
    fireEvent.click(await screen.findByRole("button", { name: "Continue" }));
    fireEvent.click(await screen.findByRole("button", { name: "Stop the running task" }));
    expect(await screen.findByText("You stopped the program.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Stop the running task" })).toBeNull();
    expect(calls.filter((c) => c.cmd === "stop_running_task")).toHaveLength(1);
  });
});

describe("mesh check", () => {
  it("warns about an open surface and a mesh that could not be checked", () => {
    const { unmount } = render(
      <MeshSummary
        mesh={{ path: "models/box.stl", size_mm: [10, 10, 10], triangles: 11, open_edges: 3, problem: null }}
      />,
    );
    expect(
      screen.getByText(/Its surface is not closed \(3 open edges\), so a slicer may not print it correctly\./),
    ).toBeTruthy();
    unmount();
    render(
      <MeshSummary
        mesh={{ path: "models/box.stl", size_mm: null, triangles: 0, open_edges: 0, problem: "the mesh has no triangles" }}
      />,
    );
    expect(screen.getByText(/could not be checked: the mesh has no triangles\./)).toBeTruthy();
  });
});
