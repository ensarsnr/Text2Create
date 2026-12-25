// Component tests for the start screen and the project workspace. The Rust
// commands are replaced with Tauri's IPC mock, so these tests check the
// command names and arguments the frontend sends.

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { InvokeArgs } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import App from "./App";
import type {
  Artifact,
  ArtifactCheck,
  ArtifactStatus,
  History,
  ProjectList,
  ProjectView,
  ProvenanceRecord,
  RollbackPlan,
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
