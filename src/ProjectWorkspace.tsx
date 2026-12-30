import { useState, type ReactNode } from "react";
import {
  closeProject,
  decideRequirement,
  errorMessage,
  type Artifact,
  type ArtifactCheck,
  type Plan,
  type ProjectView,
  type ProvenanceRecord,
  type Requirement,
} from "./api";
import { AppShell, Avatar, Nav, NavItem, PageHeader } from "./AppShell";
import { DateText } from "./DateText";
import { HistoryPanel, InterruptedRollback } from "./HistoryPanel";
import { PlanSection } from "./PlanSection";
import { Icon, type IconName } from "./icons";
import { ProjectComposer } from "./ProjectComposer";
import { Detail, Details, EmptyState, ProvenanceDetail } from "./Records";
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

type Section = "overview" | "describe" | "requirements" | "plan" | "files" | "history";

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
  plan: {
    label: "Plan",
    icon: "layers",
    intro: "The steps that turn the confirmed requirements into the project. Approve a plan before anything runs.",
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

const ORDER: Section[] = ["overview", "describe", "requirements", "plan", "files", "history"];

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
    plan: document.plans.filter((p) => p.status.state !== "archived").length,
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
          projectId={project.id}
          requirements={document.requirements}
          provenance={document.provenance}
          onDescribe={interrupted ? undefined : () => setSection("describe")}
          onChanged={interrupted ? undefined : onChanged}
        />
      )}
      {current === "plan" && (
        <PlanSection
          key={project.id}
          project={project}
          changeable={!interrupted}
          onChanged={onChanged}
          onRequirements={() => setSection("requirements")}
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
            requirements={requirements}
            plans={document.plans}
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
  plans,
  attention,
  onGo,
}: {
  interrupted: boolean;
  requirements: Requirement[];
  plans: Plan[];
  attention: number;
  onGo: (section: Section) => void;
}) {
  const proposed = requirements.filter((r) => r.status.state === "proposed").length;
  const confirmed = requirements.filter((r) => r.status.state === "confirmed").length;
  const state = (s: Plan["status"]["state"]) => plans.some((p) => p.status.state === s);
  let step: { title: string; text: string; action: string; section: Section } | null;
  if (interrupted) {
    step = null;
  } else if (requirements.length === 0) {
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
  } else if (proposed > 0 || confirmed === 0) {
    step = {
      title: "Review the requirements",
      text: "Confirm the requirements you agree with and reject the others. Plans are made only for confirmed requirements.",
      action: "Show requirements",
      section: "requirements",
    };
  } else if (state("draft")) {
    step = {
      title: "Review the draft plan",
      text: "Check the steps the AI proposed, then approve the plan or archive it.",
      action: "Show plan",
      section: "plan",
    };
  } else if (state("approved")) {
    step = {
      title: "Run the approved plan",
      text: "Run its tasks from the plan section. Runs with effects outside the project ask for your approval first.",
      action: "Show plan",
      section: "plan",
    };
  } else {
    step = {
      title: "Make a plan",
      text: "The AI proposes steps for the confirmed requirements, using only the actions Text2Create has.",
      action: "Make a plan",
      section: "plan",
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
  projectId,
  requirements,
  provenance,
  onDescribe,
  onChanged,
}: {
  projectId: string;
  requirements: Requirement[];
  provenance: ProvenanceRecord[];
  /** Opens the composer, if the project can be changed. */
  onDescribe?: () => void;
  /** Called after a decision, if the project can be changed. */
  onChanged?: (project: ProjectView) => void;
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
            <RequirementItem
              key={requirement.id}
              projectId={projectId}
              requirement={requirement}
              provenance={provenance}
              onChanged={onChanged}
            />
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

/** The time of a provenance record, or "Unknown" if the record is not found. */
function LastUpdate({ records, id }: { records: ProvenanceRecord[]; id: string }) {
  const record = findProvenance(records, id);
  return record ? <DateText iso={record.at} /> : <span>Unknown</span>;
}

function RequirementItem({
  projectId,
  requirement,
  provenance,
  onChanged,
}: {
  projectId: string;
  requirement: Requirement;
  provenance: ProvenanceRecord[];
  onChanged?: (project: ProjectView) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const state = requirement.status.state;

  async function decide(decision: "confirm" | "reject") {
    if (!onChanged) return;
    setBusy(true);
    setError(null);
    try {
      onChanged(await decideRequirement(projectId, requirement, decision));
    } catch (failure) {
      setError(`The decision was not saved. ${errorMessage(failure)}`);
    } finally {
      setBusy(false);
    }
  }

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
      {onChanged && state !== "superseded" && (
        <div className="actions decision">
          {state !== "confirmed" && (
            <button type="button" className="primary" onClick={() => void decide("confirm")} disabled={busy}>
              <Icon name="check" />
              Confirm
            </button>
          )}
          {state !== "rejected" && (
            <button type="button" onClick={() => void decide("reject")} disabled={busy}>
              Reject
            </button>
          )}
        </div>
      )}
      {error && (
        <p role="alert" className="message error">
          {error}
        </p>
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
