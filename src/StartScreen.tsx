import { useCallback, useEffect, useState } from "react";
import {
  MAX_DESCRIPTION_LENGTH,
  MAX_NAME_LENGTH,
  createProject,
  errorMessage,
  listProjects,
  openProject,
  type ProjectList,
  type ProjectView,
} from "./api";
import { DateText } from "./DateText";
import { AppShell, Avatar, Nav, NavItem, PageHeader } from "./AppShell";
import { Icon } from "./icons";

/** Control characters other than a line break, which Rust rejects in text. */
const CONTROL_CHARACTER = /[\u0000-\u0009\u000B-\u001F\u007F-\u009F]/;

/** Length in characters (Unicode scalar values), as Rust counts it. */
function length(text: string): number {
  return Array.from(text).length;
}

/**
 * Checks a project name and description with the rules of the Rust core
 * (`Text<120>` and `Text<2000>`: not empty, no leading or trailing
 * whitespace, no control characters except line breaks). The values are
 * trimmed first. Returns an error message, or `null` if they are valid.
 */
export function validateProject(name: string, description: string): string | null {
  if (name === "") return "Enter a project name.";
  if (length(name) > MAX_NAME_LENGTH) {
    return `The project name can be at most ${MAX_NAME_LENGTH} characters.`;
  }
  if (name.includes("\n") || CONTROL_CHARACTER.test(name)) {
    return "The project name cannot contain tabs or other control characters.";
  }
  if (length(description) > MAX_DESCRIPTION_LENGTH) {
    return `The description can be at most ${MAX_DESCRIPTION_LENGTH} characters.`;
  }
  if (CONTROL_CHARACTER.test(description)) {
    return "The description cannot contain tabs or other control characters.";
  }
  return null;
}

type ListState =
  | { kind: "loading" }
  | { kind: "error"; message: string }
  | { kind: "ready"; list: ProjectList };

interface Props {
  /** Called with a project that was created or opened. */
  onOpen: (project: ProjectView) => void;
  /** Opens the AI settings. */
  onSettings: () => void;
}

export function StartScreen({ onOpen, onSettings }: Props) {
  const [list, setList] = useState<ListState>({ kind: "loading" });
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [openError, setOpenError] = useState<string | null>(null);
  /** A create or open command is running. */
  const [busy, setBusy] = useState(false);

  const load = useCallback(async (isCurrent: () => boolean = () => true) => {
    setList({ kind: "loading" });
    try {
      const result = await listProjects();
      if (isCurrent()) setList({ kind: "ready", list: result });
    } catch (error) {
      if (isCurrent()) setList({ kind: "error", message: errorMessage(error) });
    }
  }, []);

  useEffect(() => {
    let current = true;
    void load(() => current);
    return () => {
      current = false;
    };
  }, [load]);

  async function create() {
    const trimmedName = name.trim();
    const trimmedDescription = description.trim();
    const invalid = validateProject(trimmedName, trimmedDescription);
    setFormError(invalid);
    setOpenError(null);
    if (invalid) return;
    setBusy(true);
    try {
      onOpen(await createProject(trimmedName, trimmedDescription || null));
    } catch (error) {
      setFormError(`The project could not be created. ${errorMessage(error)}`);
      setBusy(false);
    }
  }

  async function open(id: string) {
    setOpenError(null);
    setBusy(true);
    try {
      onOpen(await openProject(id));
    } catch (error) {
      setOpenError(`The project could not be opened. ${errorMessage(error)}`);
      setBusy(false);
    }
  }

  const empty = list.kind === "ready" && list.list.projects.length === 0;

  return (
    <AppShell
      sidebar={
        <>
          <Nav label="Main">
            <NavItem icon="folder" label="Projects" current onSelect={() => {}} />
            <NavItem icon="settings" label="AI settings" disabled={busy} onSelect={onSettings} />
          </Nav>
          <p className="sidebar-note">
            <Icon name="lock" />
            Projects are saved in a folder on this computer.
          </p>
        </>
      }
    >
      <PageHeader eyebrow="Workspace" title="Your projects">
        <p className="muted">Open a project to continue, or create a new one.</p>
      </PageHeader>

      {list.kind === "ready" && !empty && <ProjectStats list={list.list} />}

      <div className={empty ? "start-grid no-projects" : "start-grid"}>
        <section className="panel projects-panel" aria-labelledby="projects-title">
          <h2 id="projects-title">Recent projects</h2>
          {openError && (
            <p role="alert" className="message error">
              {openError}
            </p>
          )}
          <ProjectListView
            state={list}
            busy={busy}
            onOpen={open}
            onRetry={() => void load()}
          />
        </section>

        <section className="panel create-panel" aria-labelledby="new-project-title">
          <div className="panel-heading">
            <span className="panel-icon" aria-hidden="true">
              <Icon name="folderPlus" />
            </span>
            <h2 id="new-project-title">New project</h2>
            <p className="muted">Start with a name. The description is optional.</p>
          </div>
          <form
            className="create-form"
            noValidate
            onSubmit={(event) => {
              event.preventDefault();
              void create();
            }}
          >
            <div className="field">
              <label htmlFor="project-name">Project name</label>
              <input
                id="project-name"
                value={name}
                required
                autoComplete="off"
                placeholder="For example, Fan controller"
                aria-describedby="project-name-hint"
                onChange={(event) => setName(event.currentTarget.value)}
              />
              <span id="project-name-hint" className="hint">
                Required, up to {MAX_NAME_LENGTH} characters.
              </span>
            </div>
            <div className="field">
              <label htmlFor="project-description">Description (optional)</label>
              <textarea
                id="project-description"
                value={description}
                rows={4}
                placeholder="What is this project about?"
                aria-describedby="project-description-hint"
                onChange={(event) => setDescription(event.currentTarget.value)}
              />
              <span id="project-description-hint" className="hint counter">
                {length(description)} / {MAX_DESCRIPTION_LENGTH}
              </span>
            </div>
            {formError && (
              <p role="alert" className="message error">
                {formError}
              </p>
            )}
            <button type="submit" className="primary wide" disabled={busy}>
              Create project
            </button>
          </form>
        </section>
      </div>

      <Workflow />
    </AppShell>
  );
}

/** The number of projects and the most recent update. */
function ProjectStats({ list }: { list: ProjectList }) {
  let latest: string | null = null;
  for (const project of list.projects) {
    if (latest === null || Date.parse(project.updated_at) > Date.parse(latest)) {
      latest = project.updated_at;
    }
  }
  return (
    <dl className="stats" aria-label="Summary">
      <div className="stat">
        <dt>Projects</dt>
        <dd className="stat-value">{list.projects.length}</dd>
      </div>
      <div className="stat">
        <dt>Last activity</dt>
        <dd className="stat-value stat-text">{latest ? <DateText iso={latest} /> : "None"}</dd>
      </div>
    </dl>
  );
}

const STEPS: { title: string; text: string; available: boolean }[] = [
  {
    title: "Describe",
    text: "Write what you want to build in your own words.",
    available: true,
  },
  {
    title: "Clarify",
    text: "Answer the questions the AI asks about what is unclear.",
    available: true,
  },
  {
    title: "Review requirements",
    text: "Read the requirements it found and where each one came from.",
    available: true,
  },
  {
    title: "Plan and build",
    text: "Approve a plan and let tools create the project files.",
    available: false,
  },
];

/** The steps of the workflow, and which of them are available. */
function Workflow() {
  return (
    <section className="panel workflow" aria-labelledby="workflow-title">
      <h2 id="workflow-title">How Text2Create works</h2>
      <ol className="steps">
        {STEPS.map((step, index) => (
          <li key={step.title} className={step.available ? "step" : "step unavailable"}>
            <span className="step-number" aria-hidden="true">
              {index + 1}
            </span>
            <span className="step-title">{step.title}</span>
            <span className="muted small">{step.text}</span>
            <span className={step.available ? "pill ok" : "pill neutral"}>
              {step.available ? "Available" : "Not available yet"}
            </span>
          </li>
        ))}
      </ol>
    </section>
  );
}

function ProjectListView({
  state,
  busy,
  onOpen,
  onRetry,
}: {
  state: ListState;
  busy: boolean;
  onOpen: (id: string) => void;
  onRetry: () => void;
}) {
  if (state.kind === "loading") {
    return (
      <p role="status" className="muted">
        Loading projects…
      </p>
    );
  }
  if (state.kind === "error") {
    return (
      <div role="alert" className="message error">
        <p>The projects could not be loaded. {state.message}</p>
        <button type="button" onClick={onRetry}>
          Try again
        </button>
      </div>
    );
  }
  const { projects, unreadable } = state.list;
  return (
    <>
      {projects.length === 0 ? (
        <div className="empty-state">
          <Icon name="folderPlus" className="empty-icon" />
          <p className="empty-title">No projects yet</p>
          <p className="muted">
            You have no projects yet. Create your first project with the New project form.
          </p>
        </div>
      ) : (
        <ul className="project-list">
          {projects.map((project) => (
            <li key={project.id}>
              <button
                type="button"
                className="project-entry"
                disabled={busy}
                onClick={() => onOpen(project.id)}
              >
                <Avatar id={project.id} name={project.name} />
                <span className="project-entry-text">
                  <span className="project-entry-name">{project.name}</span>
                  <span className="muted small">
                    Last updated <DateText iso={project.updated_at} />
                  </span>
                </span>
                <Icon name="arrow" className="chevron" />
              </button>
            </li>
          ))}
        </ul>
      )}
      {unreadable.length > 0 && (
        <div className="message warning">
          <p>Some project folders could not be read:</p>
          <ul>
            {unreadable.map((entry) => (
              <li key={entry} className="mono">
                {entry}
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  );
}
