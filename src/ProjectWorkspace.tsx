import { useId, useState, type ReactNode } from "react";
import {
  closeProject,
  errorMessage,
  type Artifact,
  type ArtifactCheck,
  type ProjectView,
  type ProvenanceRecord,
  type Requirement,
} from "./api";
import { AppShell, Avatar, Nav, NavItem, PageHeader } from "./AppShell";
import { DateText } from "./DateText";
import { HistoryPanel, InterruptedRollback } from "./HistoryPanel";
import { Icon, type IconName } from "./icons";
import { ProjectComposer } from "./ProjectComposer";
import {
  OWNERSHIP,
  PRIORITY,
  REQUIREMENT_KIND,
  activityLabel,
  actorLabel,
  artifactKindLabel,
  artifactStatusText,
  findProvenance,
  formatSize,
  originLabel,
  requirementStatusLabel,
} from "./labels";

interface Props {
  project: ProjectView;
  /** Called with the project after it changed, for example by a rollback. */
  onChanged: (project: ProjectView) => void;
  /** Called after the project was closed. */
  onClosed: () => void;
}

type Section = "overview" | "describe" | "requirements" | "files" | "history";

const SECTIONS: Record<Section, { label: string; icon: IconName; intro: string }> = {
  overview: {
    label: "Overview",
    icon: "overview",
    intro: "The state of the project at a glance.",
  },
  describe: {
    label: "Describe",
    icon: "chat",
    intro: "Describe what you want to build. The AI finds requirements and asks about what is unclear.",
  },
  requirements: {
    label: "Requirements",
    icon: "checklist",
    intro: "What the project must do, with where each requirement came from.",
  },
  files: {
    label: "Files",
    icon: "file",
    intro: "The files of the project and whether they still match what Text2Create recorded.",
  },
  history: {
    label: "History",
    icon: "history",
    intro: "Every saved change, and earlier states you can return to.",
  },
};

const ORDER: Section[] = ["overview", "describe", "requirements", "files", "history"];

export function ProjectWorkspace({ project, onChanged, onClosed }: Props) {
  const { document } = project;
  const interrupted = project.interrupted_rollback !== null;
  const [section, setSection] = useState<Section>(
    document.requirements.length === 0 && !interrupted ? "describe" : "overview",
  );
  const [closing, setClosing] = useState(false);
  const [closeError, setCloseError] = useState<string | null>(null);
  const checks = new Map<string, ArtifactCheck>(
    (project.artifacts ?? []).map((check) => [check.artifact, check]),
  );
  const attention = document.artifacts.filter(
    (artifact) => artifactStatusText(checks.get(artifact.id)?.status).tone === "warning",
  ).length;
  // The composer and the history change the project, which an interrupted
  // rollback forbids until its files are returned.
  const locked = (s: Section) => interrupted && (s === "describe" || s === "history");
  const current = locked(section) ? "overview" : section;

  async function close() {
    setCloseError(null);
    setClosing(true);
    try {
      await closeProject();
      onClosed();
    } catch (error) {
      setCloseError(`The project could not be closed. ${errorMessage(error)}`);
      setClosing(false);
    }
  }

  const badges: Partial<Record<Section, number>> = {
    requirements: document.requirements.length,
    files: document.artifacts.length,
  };

  return (
    <AppShell
      sidebar={
        <>
          <button
            type="button"
            className="sidebar-back"
            onClick={() => void close()}
            disabled={closing}
          >
            <Icon name="close" />
            Close project
          </button>
          <div className="sidebar-project">
            <Avatar id={project.id} name={document.project.name} />
            <span className="sidebar-project-text">
              <span className="sidebar-project-name">{document.project.name}</span>
              <span className="muted small">Open project</span>
            </span>
          </div>
          <Nav label="Project sections">
            {ORDER.map((s) => (
              <NavItem
                key={s}
                icon={SECTIONS[s].icon}
                label={SECTIONS[s].label}
                badge={badges[s]}
                attention={s === "files" && attention > 0}
                current={current === s}
                disabled={locked(s)}
                onSelect={() => setSection(s)}
              />
            ))}
          </Nav>
        </>
      }
    >
      <PageHeader
        eyebrow={SECTIONS[current].label}
        title={document.project.name}
        actions={
          current === "overview" &&
          !interrupted && (
            <button type="button" className="primary" onClick={() => setSection("describe")}>
              <Icon name="sparkle" />
              Describe the project
            </button>
          )
        }
      >
        {current === "overview" ? (
          document.project.description ? (
            <p className="description">{document.project.description}</p>
          ) : (
            <p className="muted">No description.</p>
          )
        ) : (
          <p className="muted">{SECTIONS[current].intro}</p>
        )}
      </PageHeader>

      {closeError && (
        <p role="alert" className="message error">
          {closeError}
        </p>
      )}
      {project.interrupted_rollback && (
        <InterruptedRollback files={project.interrupted_rollback} onChanged={onChanged} />
      )}

      {current === "overview" && (
        <Overview
          project={project}
          checks={checks}
          attention={attention}
          onGo={setSection}
        />
      )}
      {current === "describe" && (
        <ProjectComposer key={project.id} project={project} onChanged={onChanged} />
      )}
      {current === "requirements" && (
        <RequirementsSection
          requirements={document.requirements}
          provenance={document.provenance}
          onDescribe={interrupted ? undefined : () => setSection("describe")}
        />
      )}
      {current === "files" && (
        <FilesSection
          artifacts={document.artifacts}
          checks={checks}
          checked={project.artifacts !== null}
          attention={attention}
          provenance={document.provenance}
        />
      )}
      {current === "history" && (
        <HistoryPanel key={project.id} document={document} onChanged={onChanged} />
      )}
    </AppShell>
  );
}

/** The summary of the project, the suggested next step, and recent activity. */
function Overview({
  project,
  checks,
  attention,
  onGo,
}: {
  project: ProjectView;
  checks: Map<string, ArtifactCheck>;
  attention: number;
  onGo: (section: Section) => void;
}) {
  const { document } = project;
  const requirements = document.requirements;
  const files = document.artifacts;
  const upToDate = files.filter((a) => checks.get(a.id)?.status === "unchanged").length;
  const proposed = requirements.filter((r) => r.status.state === "proposed").length;
  const recent = [...document.provenance]
    .sort((a, b) => Date.parse(b.at) - Date.parse(a.at))
    .slice(0, 6);

  return (
    <>
      <dl className="stats" aria-label="Summary">
        <Stat icon="checklist" term="Requirements" value={requirements.length}>
          {requirements.length === 0
            ? "None found yet"
            : `${proposed} proposed, ${requirements.length - proposed} decided`}
        </Stat>
        <Stat icon="file" term="Files" value={files.length} tone={attention > 0 ? "warning" : undefined}>
          {files.length === 0
            ? "No files yet"
            : project.artifacts === null
              ? "Not checked"
              : attention > 0
                ? `${attention} need your attention`
                : `${upToDate} up to date`}
        </Stat>
        <Stat icon="clock" term="Last updated" text>
          <LastUpdate records={document.provenance} id={document.project.provenance.modified} />
        </Stat>
      </dl>

      <div className="overview-grid">
        <div className="overview-main">
          <NextStep
            interrupted={project.interrupted_rollback !== null}
            requirements={requirements.length}
            attention={attention}
            onGo={onGo}
          />
          <section className="panel" aria-labelledby="priorities-title">
            <h2 id="priorities-title">Requirements by priority</h2>
            {requirements.length === 0 ? (
              <p className="empty">This project has no requirements yet.</p>
            ) : (
              <ul className="bars">
                {(["must", "should", "could"] as const).map((priority) => {
                  const count = requirements.filter((r) => r.priority === priority).length;
                  return (
                    <li key={priority} className={`bar bar-${priority}`}>
                      <span className="bar-label">{PRIORITY[priority]}</span>
                      <span className="bar-track" aria-hidden="true">
                        <span
                          className="bar-fill"
                          style={{ width: `${(count / requirements.length) * 100}%` }}
                        />
                      </span>
                      <span className="bar-count">{count}</span>
                    </li>
                  );
                })}
              </ul>
            )}
          </section>
        </div>

        <section className="panel" aria-labelledby="activity-title">
          <h2 id="activity-title">Recent activity</h2>
          {recent.length === 0 ? (
            <p className="empty">No activity recorded.</p>
          ) : (
            <ol className="timeline">
              {recent.map((record) => (
                <li key={record.id} className="timeline-entry">
                  <span className={`timeline-dot actor-${record.actor.type}`} aria-hidden="true" />
                  <span className="timeline-text">
                    <span className="timeline-title">{activityLabel(record.activity)}</span>
                    <span className="muted small">
                      {actorLabel(record.actor)} · <DateText iso={record.at} />
                    </span>
                  </span>
                </li>
              ))}
            </ol>
          )}
        </section>
      </div>
    </>
  );
}

function Stat({
  icon,
  term,
  value,
  text = false,
  tone,
  children,
}: {
  icon: IconName;
  term: string;
  value?: number;
  /** The value is text, such as a date, rather than a number. */
  text?: boolean;
  tone?: "warning";
  children: ReactNode;
}) {
  return (
    <div className={tone ? `stat ${tone}` : "stat"}>
      <dt>
        <Icon name={icon} />
        {term}
      </dt>
      {text ? (
        <dd className="stat-value stat-text">{children}</dd>
      ) : (
        <>
          <dd className="stat-value">{value}</dd>
          <dd className="stat-note">{children}</dd>
        </>
      )}
    </div>
  );
}

/** What the user can do next, from the state of the project. */
function NextStep({
  interrupted,
  requirements,
  attention,
  onGo,
}: {
  interrupted: boolean;
  requirements: number;
  attention: number;
  onGo: (section: Section) => void;
}) {
  let step: { title: string; text: string; action: string; section: Section } | null;
  if (interrupted) {
    step = null;
  } else if (requirements === 0) {
    step = {
      title: "Describe what you want to build",
      text: "Write a few sentences about the project. The AI turns them into requirements and asks about what is unclear.",
      action: "Describe the project",
      section: "describe",
    };
  } else if (attention > 0) {
    step = {
      title: "Check the files that changed",
      text: "Some files no longer match what Text2Create recorded. Look at them before you continue.",
      action: "Show files",
      section: "files",
    };
  } else {
    step = {
      title: "Review the requirements",
      text: "Read each requirement and where it came from. Describe the project again to add or correct them. Plans and builds are not available yet.",
      action: "Show requirements",
      section: "requirements",
    };
  }
  if (!step) return null;
  return (
    <section className="panel next-step" aria-labelledby="next-step-title">
      <span className="panel-icon" aria-hidden="true">
        <Icon name="sparkle" />
      </span>
      <div className="next-step-text">
        <p className="eyebrow">Next step</p>
        <h2 id="next-step-title">{step.title}</h2>
        <p className="muted">{step.text}</p>
      </div>
      <button type="button" onClick={() => onGo(step.section)}>
        {step.action}
        <Icon name="arrow" />
      </button>
    </section>
  );
}

type PriorityFilter = "all" | Requirement["priority"];

function RequirementsSection({
  requirements,
  provenance,
  onDescribe,
}: {
  requirements: Requirement[];
  provenance: ProvenanceRecord[];
  /** Opens the composer, if the project can be changed. */
  onDescribe?: () => void;
}) {
  const [filter, setFilter] = useState<PriorityFilter>("all");
  const shown =
    filter === "all" ? requirements : requirements.filter((r) => r.priority === filter);
  const filters: PriorityFilter[] = ["all", "must", "should", "could"];

  return (
    <section className="panel" aria-labelledby="requirements-title">
      <div className="panel-title">
        <h2 id="requirements-title">
          Requirements <span className="count">({requirements.length})</span>
        </h2>
        {requirements.length > 0 && (
          <div className="segmented" role="group" aria-label="Show priority">
            {filters.map((f) => {
              const count =
                f === "all" ? requirements.length : requirements.filter((r) => r.priority === f).length;
              return (
                <button
                  key={f}
                  type="button"
                  aria-pressed={filter === f}
                  onClick={() => setFilter(f)}
                >
                  {f === "all" ? "All" : PRIORITY[f]} <span className="count">{count}</span>
                </button>
              );
            })}
          </div>
        )}
      </div>
      {requirements.length === 0 ? (
        <EmptyState icon="checklist" title="No requirements yet">
          Describe the project and the AI finds its requirements.
          {onDescribe && (
            <button type="button" className="primary" onClick={onDescribe}>
              Describe the project
            </button>
          )}
        </EmptyState>
      ) : shown.length === 0 ? (
        <p className="empty">No requirement has this priority.</p>
      ) : (
        <ul className="record-list">
          {shown.map((requirement) => (
            <RequirementItem key={requirement.id} requirement={requirement} provenance={provenance} />
          ))}
        </ul>
      )}
    </section>
  );
}

function FilesSection({
  artifacts,
  checks,
  checked,
  attention,
  provenance,
}: {
  artifacts: Artifact[];
  checks: Map<string, ArtifactCheck>;
  /** Whether the files were checked when the project was opened. */
  checked: boolean;
  attention: number;
  provenance: ProvenanceRecord[];
}) {
  return (
    <section className="panel" aria-labelledby="artifacts-title">
      <h2 id="artifacts-title">
        Files <span className="count">({artifacts.length})</span>
      </h2>
      {attention > 0 && (
        <p className="message warning callout">
          <Icon name="alert" />
          {attention === 1
            ? "1 file needs your attention."
            : `${attention} files need your attention.`}
        </p>
      )}
      {!checked && artifacts.length > 0 && (
        <p className="muted small">
          The files were not checked after the last change. Open the project again to check them.
        </p>
      )}
      {artifacts.length === 0 ? (
        <EmptyState icon="file" title="No files yet">
          Files appear here when Text2Create creates them. Building files is not available yet.
        </EmptyState>
      ) : (
        <ul className="record-list">
          {artifacts.map((artifact) => (
            <ArtifactItem
              key={artifact.id}
              artifact={artifact}
              check={checks.get(artifact.id)}
              provenance={provenance}
            />
          ))}
        </ul>
      )}
    </section>
  );
}

function EmptyState({
  icon,
  title,
  children,
}: {
  icon: IconName;
  title: string;
  children: ReactNode;
}) {
  return (
    <div className="empty-state">
      <Icon name={icon} className="empty-icon" />
      <p className="empty-title">{title}</p>
      <div className="empty-text muted">{children}</div>
    </div>
  );
}

/** The time of a provenance record, or "Unknown" if the record is not found. */
function LastUpdate({ records, id }: { records: ProvenanceRecord[]; id: string }) {
  const record = findProvenance(records, id);
  return record ? <DateText iso={record.at} /> : <span>Unknown</span>;
}

function RequirementItem({
  requirement,
  provenance,
}: {
  requirement: Requirement;
  provenance: ProvenanceRecord[];
}) {
  return (
    <li className={`record requirement priority-${requirement.priority}`} aria-label={requirement.title}>
      <h3>{requirement.title}</h3>
      <p className="statement">{requirement.statement}</p>
      <div className="tags">
        <span className="tag">{REQUIREMENT_KIND[requirement.kind] ?? requirement.kind}</span>
        <span className={`tag priority-tag priority-${requirement.priority}`}>
          {PRIORITY[requirement.priority] ?? requirement.priority}
        </span>
        <span className={`tag status-tag state-${requirement.status.state}`}>
          {requirementStatusLabel(requirement.status)}
        </span>
      </div>
      {requirement.acceptance.length > 0 && (
        <>
          <p className="label">Acceptance criteria</p>
          <ul className="criteria">
            {requirement.acceptance.map((criterion, index) => (
              <li key={index}>
                <Icon name="check" />
                <span>{criterion}</span>
              </li>
            ))}
          </ul>
        </>
      )}
      <p className="muted small">
        Last updated{" "}
        <LastUpdate records={provenance} id={requirement.provenance.modified} />
      </p>
      <Details>
        <Detail term="ID" mono>
          {requirement.id}
        </Detail>
        <Detail term="Revision">{requirement.provenance.rev}</Detail>
        <ProvenanceDetail term="Created by" records={provenance} id={requirement.provenance.created} />
        <ProvenanceDetail term="Last changed by" records={provenance} id={requirement.provenance.modified} />
        <Detail term="Origin">{originLabel(requirement.origin)}</Detail>
      </Details>
    </li>
  );
}

function ArtifactItem({
  artifact,
  check,
  provenance,
}: {
  artifact: Artifact;
  check: ArtifactCheck | undefined;
  provenance: ProvenanceRecord[];
}) {
  const status = artifactStatusText(check?.status);
  return (
    <li className={`record artifact tone-${status.tone}`} aria-label={artifact.path}>
      <div className="artifact-title">
        <Icon name="file" />
        <h3 className="mono path">{artifact.path}</h3>
      </div>
      <div className="tags">
        <span className="tag">{artifactKindLabel(artifact.kind)}</span>
        <span className="tag">{OWNERSHIP[artifact.ownership] ?? artifact.ownership}</span>
      </div>
      <p className={`status ${status.tone}`}>
        <span className="status-label">{status.label}</span>
        <span className="muted">{status.description}</span>
      </p>
      <p className="muted small">
        Last updated <LastUpdate records={provenance} id={artifact.provenance.modified} />
      </p>
      <Details>
        <Detail term="ID" mono>
          {artifact.id}
        </Detail>
        <Detail term="Kind" mono>
          {artifact.kind}
        </Detail>
        <Detail term="Revision">{artifact.provenance.rev}</Detail>
        {artifact.content ? (
          <>
            <Detail term="Recorded content hash" mono>
              {artifact.content.digest}
            </Detail>
            <Detail term="Recorded size">{formatSize(artifact.content.size_bytes)}</Detail>
            <ProvenanceDetail term="Content written by" records={provenance} id={artifact.content.provenance} />
          </>
        ) : (
          <Detail term="Recorded content">None</Detail>
        )}
        {check?.digest && (
          <Detail term="Hash of the file found" mono>
            {check.digest}
          </Detail>
        )}
        {check?.error && <Detail term="Error">{check.error}</Detail>}
        <ProvenanceDetail term="Created by" records={provenance} id={artifact.provenance.created} />
        <ProvenanceDetail term="Last changed by" records={provenance} id={artifact.provenance.modified} />
      </Details>
    </li>
  );
}

/** Technical details of a record, hidden until the user opens them. */
function Details({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <div className="details">
      <button
        type="button"
        className="link"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen(!open)}
      >
        {open ? "Hide technical details" : "Show technical details"}
      </button>
      {open && (
        <dl id={id} className="details-list">
          {children}
        </dl>
      )}
    </div>
  );
}

function Detail({ term, mono, children }: { term: string; mono?: boolean; children: ReactNode }) {
  return (
    <div className="detail">
      <dt>{term}</dt>
      <dd className={mono ? "mono" : undefined}>{children}</dd>
    </div>
  );
}

function ProvenanceDetail({
  term,
  records,
  id,
}: {
  term: string;
  records: ProvenanceRecord[];
  id: string;
}) {
  const record = findProvenance(records, id);
  return (
    <Detail term={term}>
      {record ? (
        <>
          {actorLabel(record.actor)}, {activityLabel(record.activity)},{" "}
          <DateText iso={record.at} />
          <br />
          <span className="mono">{id}</span>
        </>
      ) : (
        <>
          Record not found <span className="mono">{id}</span>
        </>
      )}
    </Detail>
  );
}
