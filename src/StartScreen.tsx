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
import { TopBar } from "./TopBar";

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
    <div className="app">
      <TopBar>
        <button type="button" onClick={onSettings} disabled={busy}>
          AI settings
        </button>
      </TopBar>
      <main className="page">
        <header className="intro">
          <h1>Your projects</h1>
          <p className="muted">Open a project to continue, or create a new one.</p>
        </header>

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
      </main>
    </div>
  );
}

/** The first letter of a name, for its avatar. */
function initial(name: string): string {
  return Array.from(name)[0]?.toUpperCase() ?? "?";
}

/** One of six avatar colors, chosen from the project identifier. */
function avatarColor(id: string): string {
  let hash = 0;
  for (const character of id) hash = (hash * 31 + character.charCodeAt(0)) % 6;
  return `avatar avatar-${hash}`;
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
          <svg className="empty-icon" viewBox="0 0 24 24" aria-hidden="true">
            <path d="M3 6.5A1.5 1.5 0 0 1 4.5 5h4.38a1.5 1.5 0 0 1 1.06.44L11.5 7h8A1.5 1.5 0 0 1 21 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z" />
            <path d="M12 10.5v5M9.5 13h5" />
          </svg>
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
                <span className={avatarColor(project.id)} aria-hidden="true">
                  {initial(project.name)}
                </span>
                <span className="project-entry-text">
                  <span className="project-entry-name">{project.name}</span>
                  <span className="muted small">
                    Last updated <DateText iso={project.updated_at} />
                  </span>
                </span>
                <span className="chevron" aria-hidden="true">
                  ›
                </span>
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
