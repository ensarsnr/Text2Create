// The project history and rollbacks (ADR-0018). A rollback is planned first
// without changing anything, shown to the user, and runs only after the user
// approves that plan (ADR-0011).

import { useState } from "react";
import {
  cancelProjectRollback,
  errorMessage,
  planProjectRollback,
  projectHistory,
  recoverProjectRollback,
  rollBackProject,
  type HistoryEntry,
  type InterruptedFile,
  type ProjectDocument,
  type ProjectView,
  type RollbackPlan,
} from "./api";
import { DateText } from "./DateText";
import { FILE_ACTION, activityLabel, actorLabel, operationLabel } from "./labels";

interface Props {
  document: ProjectDocument;
  /** Called with the project after a rollback. */
  onChanged: (project: ProjectView) => void;
}

export function HistoryPanel({ document, onChanged }: Props) {
  const [entries, setEntries] = useState<HistoryEntry[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [plan, setPlan] = useState<RollbackPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);

  async function load() {
    setLoading(true);
    setError(null);
    try {
      setEntries((await projectHistory()).entries);
    } catch (e) {
      setError(`The history could not be loaded. ${errorMessage(e)}`);
    } finally {
      setLoading(false);
    }
  }

  async function review(entry: HistoryEntry) {
    setBusy(true);
    setError(null);
    setDone(null);
    setPlan(null);
    try {
      setPlan(await planProjectRollback(entry.revision));
    } catch (e) {
      setError(`The rollback could not be planned. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function approve(approved: RollbackPlan) {
    setBusy(true);
    setError(null);
    try {
      const project = await rollBackProject(approved);
      setPlan(null);
      setDone(`The project was rolled back to the state after change ${approved.target_revision}.`);
      onChanged(project);
      await load();
    } catch (e) {
      setPlan(null);
      setError(`The project was not rolled back. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function cancel() {
    setBusy(true);
    setError(null);
    try {
      await cancelProjectRollback();
      setPlan(null);
    } catch (e) {
      setError(`The review could not be cancelled. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="panel" aria-labelledby="history-title">
      <h2 id="history-title">History</h2>
      {entries === null ? (
        <button type="button" onClick={() => void load()} disabled={loading}>
          {loading ? "Loading history…" : "Show history"}
        </button>
      ) : (
        <ol className="record-list">
          {entries.map((entry) => (
            <HistoryItem
              key={entry.revision}
              entry={entry}
              disabled={busy}
              onReview={() => void review(entry)}
            />
          ))}
        </ol>
      )}
      {error && (
        <p role="alert" className="message error">
          {error}
        </p>
      )}
      {done && (
        <p role="status" className="message">
          {done}
        </p>
      )}
      {plan && (
        <PlanReview
          plan={plan}
          document={document}
          busy={busy}
          onApprove={() => void approve(plan)}
          onCancel={() => void cancel()}
        />
      )}
    </section>
  );
}

function HistoryItem({
  entry,
  disabled,
  onReview,
}: {
  entry: HistoryEntry;
  disabled: boolean;
  onReview: () => void;
}) {
  const { provenance } = entry;
  const operations = [...new Set(entry.operations.map((o) => operationLabel(o.op)))];
  return (
    <li className="record" aria-label={`Change ${entry.revision}`}>
      <h3>{historyTitle(entry, operations)}</h3>
      <p className="muted small">
        <DateText iso={provenance.at} /> · {actorLabel(provenance.actor)} ·{" "}
        {activityLabel(provenance.activity)} · Change {entry.revision}
      </p>
      {operations.length > 1 && (
        <ul className="acceptance">
          {operations.map((label) => (
            <li key={label}>{label}</li>
          ))}
        </ul>
      )}
      {entry.not_restorable === "current" ? (
        <span className="tag">Current state</span>
      ) : entry.not_restorable === "before_migration" ? (
        <p className="muted small">
          Saved before the project was migrated; it cannot be restored.
        </p>
      ) : (
        <button type="button" onClick={onReview} disabled={disabled}>
          Review rollback to this state
        </button>
      )}
    </li>
  );
}

function historyTitle(entry: HistoryEntry, operations: string[]): string {
  switch (entry.provenance.activity.type) {
    case "migration":
      return "Migrated to a newer project format";
    case "restore":
      return "Rolled back to an earlier state";
  }
  if (entry.revision === 1 && operations.length === 0) return "Created the project";
  return operations.length === 1 ? operations[0] : `${operations.length} changes`;
}

function PlanReview({
  plan,
  document,
  busy,
  onApprove,
  onCancel,
}: {
  plan: RollbackPlan;
  document: ProjectDocument;
  busy: boolean;
  onApprove: () => void;
  onCancel: () => void;
}) {
  const names = recordNames(document);
  const name = (id: string) => names.get(id) ?? id;
  const blocked = plan.blockers.length > 0;
  return (
    <div
      className="plan"
      role="region"
      aria-label={`Rollback to the state after change ${plan.target_revision}`}
    >
      <h3>Roll back to the state after change {plan.target_revision}?</h3>
      <p className="muted small">
        The rollback is saved as a new change, so it can be rolled back too.
      </p>
      {plan.parts.includes("project") && <p>The project name or description changes.</p>}
      <PlanList title="Records that change" items={plan.changed.map(name)} />
      <PlanList title="Records that are removed" items={plan.removed.map(name)} />
      <PlanList title="Records that return" items={plan.returning.map(name)} />
      <PlanList
        title="Files"
        items={plan.files.map((file) => `${file.path}: ${FILE_ACTION[file.action]}`)}
        mono
      />
      <PlanList
        title="Your own files, which are kept as they are"
        items={plan.kept.map((kept) => name(kept.artifact))}
        mono
      />
      <p className="message warning">
        Actions outside the project, such as flashing a device, are not undone by a rollback.
      </p>
      {blocked && (
        <div role="alert" className="message error">
          <p>This rollback cannot run:</p>
          <ul>
            {plan.blockers.map((blocker) => (
              <li key={blocker}>{blocker}</li>
            ))}
          </ul>
        </div>
      )}
      <div className="actions">
        <button type="button" className="primary" onClick={onApprove} disabled={busy || blocked}>
          Roll back
        </button>
        <button type="button" onClick={onCancel} disabled={busy}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function PlanList({ title, items, mono }: { title: string; items: string[]; mono?: boolean }) {
  if (items.length === 0) return null;
  return (
    <>
      <p className="label">{title}</p>
      <ul className={mono ? "acceptance mono" : "acceptance"}>
        {items.map((item) => (
          <li key={item}>{item}</li>
        ))}
      </ul>
    </>
  );
}

/** Readable names of the current records by identifier. */
function recordNames(document: ProjectDocument): Map<string, string> {
  const names = new Map<string, string>();
  for (const requirement of document.requirements) {
    names.set(requirement.id, `Requirement “${requirement.title}”`);
  }
  for (const artifact of document.artifacts) {
    names.set(artifact.id, artifact.path);
  }
  for (const plan of document.plans) {
    names.set(plan.id, `Plan “${plan.goal}”`);
    for (const task of plan.tasks) {
      names.set(task.id, `Task “${task.title}”`);
    }
  }
  return names;
}

/**
 * Shown while a rollback is interrupted: the project cannot be changed until
 * its files have their recorded content again.
 */
export function InterruptedRollback({
  files,
  onChanged,
}: {
  files: InterruptedFile[];
  onChanged: (project: ProjectView) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const blocked = files.filter((f) => f.found === "other" || f.found === "unreadable");

  async function recover() {
    setBusy(true);
    setError(null);
    try {
      onChanged(await recoverProjectRollback());
    } catch (e) {
      setError(`The files were not returned. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="panel" role="alert" aria-labelledby="interrupted-title">
      <h2 id="interrupted-title">A rollback was interrupted</h2>
      <p>
        The rollback was not saved, so the project still records the earlier contents of
        these files. The project cannot be changed until they have them again.
      </p>
      <ul className="acceptance mono">
        {files.map((file) => (
          <li key={file.path}>
            {file.path}: {FOUND[file.found]}
          </li>
        ))}
      </ul>
      {blocked.length > 0 && (
        <div className="message error">
          <p>
            Text2Create cannot return these files, because they were changed outside
            Text2Create or cannot be read. Fix each of them yourself:
          </p>
          <ul className="mono">
            {blocked.map((file) => (
              <li key={file.path}>
                {file.path}:{" "}
                {file.before === null
                  ? "remove it, because it did not exist before the rollback"
                  : "return it to the content it had before the rollback"}
              </li>
            ))}
          </ul>
          <p>Then close the project and open it again.</p>
        </div>
      )}
      <button
        type="button"
        onClick={() => void recover()}
        disabled={busy || blocked.length > 0}
      >
        Return the files to their recorded content
      </button>
      {error && <p className="message error">{error}</p>}
    </section>
  );
}

const FOUND: Record<InterruptedFile["found"], string> = {
  before: "has its recorded content",
  after: "was changed by the rollback",
  other: "was changed outside Text2Create",
  unreadable: "cannot be read",
};
