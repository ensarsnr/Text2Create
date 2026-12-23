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
import { DateText } from "./DateText";
import { HistoryPanel, InterruptedRollback } from "./HistoryPanel";
import { ProjectComposer } from "./ProjectComposer";
import { TopBar } from "./TopBar";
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

export function ProjectWorkspace({ project, onChanged, onClosed }: Props) {
  const { document } = project;
  const [closing, setClosing] = useState(false);
  const [closeError, setCloseError] = useState<string | null>(null);
  const provenance = document.provenance;
  const checks = new Map<string, ArtifactCheck>(
    (project.artifacts ?? []).map((check) => [check.artifact, check]),
  );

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

  const requirementCount = document.requirements.length;
  const fileCount = document.artifacts.length;

  return (
    <div className="app">
      <TopBar>
        <button type="button" onClick={() => void close()} disabled={closing}>
          Close project
        </button>
      </TopBar>
      <main className="page">
      <header className="panel project-header">
        <h1>{document.project.name}</h1>
        {document.project.description ? (
          <p className="description">{document.project.description}</p>
        ) : (
          <p className="muted">No description.</p>
        )}
        <p className="meta muted small">
          <span>
            {requirementCount === 1 ? "1 requirement" : `${requirementCount} requirements`}
          </span>
          <span>{fileCount === 1 ? "1 file" : `${fileCount} files`}</span>
          <span>
            Last updated{" "}
            <LastUpdate records={provenance} id={document.project.provenance.modified} />
          </span>
        </p>
      </header>
      {closeError && (
        <p role="alert" className="message error">
          {closeError}
        </p>
      )}
      {project.interrupted_rollback && (
        <InterruptedRollback files={project.interrupted_rollback} onChanged={onChanged} />
      )}

      {!project.interrupted_rollback && (
        <ProjectComposer key={project.id} project={project} onChanged={onChanged} />
      )}

      <section className="panel" aria-labelledby="requirements-title">
        <h2 id="requirements-title">
          Requirements <span className="count">({document.requirements.length})</span>
        </h2>
        {document.requirements.length === 0 ? (
          <p className="empty">This project has no requirements yet.</p>
        ) : (
          <ul className="record-list">
            {document.requirements.map((requirement) => (
              <RequirementItem
                key={requirement.id}
                requirement={requirement}
                provenance={provenance}
              />
            ))}
          </ul>
        )}
      </section>

      <section className="panel" aria-labelledby="artifacts-title">
        <h2 id="artifacts-title">
          Files <span className="count">({document.artifacts.length})</span>
        </h2>
        {document.artifacts.length === 0 ? (
          <p className="empty">This project has no files yet.</p>
        ) : (
          <ul className="record-list">
            {document.artifacts.map((artifact) => (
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

      {!project.interrupted_rollback && (
        <HistoryPanel key={project.id} document={document} onChanged={onChanged} />
      )}
      </main>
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
    <li className="record" aria-label={requirement.title}>
      <h3>{requirement.title}</h3>
      <p className="statement">{requirement.statement}</p>
      <div className="tags">
        <span className="tag">{REQUIREMENT_KIND[requirement.kind] ?? requirement.kind}</span>
        <span className="tag">{PRIORITY[requirement.priority] ?? requirement.priority}</span>
        <span className="tag">{requirementStatusLabel(requirement.status)}</span>
      </div>
      {requirement.acceptance.length > 0 && (
        <>
          <p className="label">Acceptance criteria</p>
          <ul className="acceptance">
            {requirement.acceptance.map((criterion, index) => (
              <li key={index}>{criterion}</li>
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
    <li className="record" aria-label={artifact.path}>
      <h3 className="mono path">{artifact.path}</h3>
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
