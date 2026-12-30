// The plan section (#29): generate a draft plan for the confirmed
// requirements with the AI model (ADR-0033), review its tasks, approve or
// archive it (ADR-0031), and run an approved plan (ExecutionPanel, ADR-0035).
//
// Model output is shown as text, never as HTML.

import { useEffect, useRef, useState } from "react";
import {
  cancelAiRequest,
  currentExecution,
  decidePlan,
  errorMessage,
  generatePlan,
  isAiFailure,
  type Execution,
  type Plan,
  type ProjectView,
  type ProvenanceRecord,
  type Requirement,
  type Task,
} from "./api";
import { Icon } from "./icons";
import { actionLabel, actorLabel, findProvenance, planStatusLabel } from "./labels";
import { Detail, Details, EmptyState, ProvenanceDetail } from "./Records";
import { DateText } from "./DateText";
import { ExecutionPanel } from "./ExecutionPanel";

interface Props {
  project: ProjectView;
  /** Whether the project can be changed now. */
  changeable: boolean;
  onChanged: (project: ProjectView) => void;
  /** Shows the requirements, to confirm them. */
  onRequirements: () => void;
}

/** A request that is running. */
interface Running {
  id: string;
  started: boolean;
  received: number;
  cancelling: boolean;
}

type Outcome =
  | { kind: "planned"; tasks: number; limitations: string[] }
  | { kind: "infeasible"; reason: string; limitations: string[] };

const ORDER: Record<Plan["status"]["state"], number> = { draft: 0, approved: 1, archived: 2 };

export function PlanSection({ project, changeable, onChanged, onRequirements }: Props) {
  const { document } = project;
  const confirmed = document.requirements.filter((r) => r.status.state === "confirmed");
  const [running, setRunning] = useState<Running | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [error, setError] = useState<string | null>(null);
  const runningId = useRef<string | null>(null);
  const [execution, setExecution] = useState<Execution | null>(null);
  const [executionError, setExecutionError] = useState<string | null>(null);
  const hasApproved = document.plans.some((p) => p.status.state === "approved");

  // The execution that has not finished, for example after a restart.
  useEffect(() => {
    if (!hasApproved) return;
    let current = true;
    currentExecution(project.id).then(
      (found) => {
        if (current && found) setExecution(found);
      },
      (failure) => {
        if (current) setExecutionError(`The execution could not be loaded. ${errorMessage(failure)}`);
      },
    );
    return () => {
      current = false;
    };
  }, [project.id, hasApproved]);

  // A request still running when the section closes is cancelled.
  useEffect(
    () => () => {
      if (runningId.current) void cancelAiRequest(runningId.current).catch(() => {});
    },
    [],
  );

  async function generate() {
    const id = crypto.randomUUID();
    runningId.current = id;
    setRunning({ id, started: false, received: 0, cancelling: false });
    setError(null);
    setOutcome(null);
    try {
      const result = await generatePlan(id, project.id, (event) =>
        setRunning((current) =>
          current?.id !== id
            ? current
            : event.type === "started"
              ? { ...current, started: true }
              : { ...current, received: current.received + event.delta.length },
        ),
      );
      if (result.outcome === "planned") {
        setOutcome({ kind: "planned", tasks: result.tasks, limitations: result.limitations });
        onChanged(result.project);
      } else {
        setOutcome({ kind: "infeasible", reason: result.reason, limitations: result.limitations });
      }
    } catch (failure) {
      if (isAiFailure(failure) && failure.kind === "cancelled") {
        setError("The request was cancelled. Nothing was changed.");
      } else {
        const message = errorMessage(failure);
        setError(
          message.endsWith("Nothing was changed.") ? message : `${message} Nothing was changed.`,
        );
      }
    } finally {
      runningId.current = null;
      setRunning(null);
    }
  }

  async function cancel() {
    if (!running) return;
    setRunning({ ...running, cancelling: true });
    try {
      await cancelAiRequest(running.id);
    } catch (failure) {
      setError(`The request could not be cancelled. ${errorMessage(failure)}`);
    }
  }

  const plans = [...document.plans].sort(
    (a, b) => ORDER[a.status.state] - ORDER[b.status.state],
  );
  const requirementTitles = new Map(document.requirements.map((r) => [r.id, r.title]));

  return (
    <>
      <section className="panel" aria-labelledby="generate-title">
        <div className="panel-title">
          <h2 id="generate-title">Make a plan</h2>
        </div>
        <p className="muted">
          The AI proposes steps for the confirmed requirements, using only the actions Text2Create
          has. The plan is added as a draft for you to review; nothing runs until you approve it.
        </p>
        {confirmed.length === 0 ? (
          <p className="message warning callout">
            <Icon name="alert" />
            <span>
              Confirm at least one requirement first. Plans are made only for confirmed
              requirements.{" "}
              <button type="button" className="link" onClick={onRequirements}>
                Show requirements
              </button>
            </span>
          </p>
        ) : (
          <p className="muted small">
            {confirmed.length === 1
              ? "1 confirmed requirement will be sent to the AI model."
              : `${confirmed.length} confirmed requirements will be sent to the AI model.`}
          </p>
        )}
        <div className="actions">
          <button
            type="button"
            className="primary"
            onClick={() => void generate()}
            disabled={!changeable || confirmed.length === 0 || running !== null}
          >
            <Icon name="sparkle" />
            Generate a plan
          </button>
        </div>
        {running && (
          <div className="message progress" role="status">
            <span>
              {running.cancelling
                ? "Cancelling…"
                : running.started
                  ? `The AI model is planning… (${running.received} characters received)`
                  : "Sending the request…"}
            </span>
            <button type="button" onClick={() => void cancel()} disabled={running.cancelling}>
              Cancel
            </button>
          </div>
        )}
        {error && (
          <p role="alert" className="message error">
            {error}
          </p>
        )}
        {outcome?.kind === "planned" && (
          <div className="message success" role="status">
            <p>
              {outcome.tasks === 1
                ? "A draft plan with 1 task was added. Review it below."
                : `A draft plan with ${outcome.tasks} tasks was added. Review it below.`}
            </p>
            <Limitations items={outcome.limitations} />
          </div>
        )}
        {outcome?.kind === "infeasible" && (
          <div className="message warning" role="status">
            <p>No plan can be made with the actions available now. Nothing was added.</p>
            <p>{outcome.reason}</p>
            <Limitations items={outcome.limitations} />
          </div>
        )}
      </section>

      <section className="panel" aria-labelledby="plans-title">
        <h2 id="plans-title">
          Plans <span className="count">({plans.length})</span>
        </h2>
        {executionError && (
          <p role="alert" className="message error">
            {executionError}
          </p>
        )}
        {plans.length === 0 ? (
          <EmptyState icon="layers" title="No plans yet">
            Generate a plan to see the steps for the confirmed requirements.
          </EmptyState>
        ) : (
          <ul className="record-list">
            {plans.map((plan) => (
              <PlanItem
                key={plan.id}
                plan={plan}
                projectId={project.id}
                changeable={changeable}
                provenance={document.provenance}
                requirementTitles={requirementTitles}
                onChanged={onChanged}
                execution={execution?.plan === plan.id ? execution : null}
                otherUnfinished={
                  execution !== null && execution.plan !== plan.id && execution.state !== "finished"
                }
                onExecution={setExecution}
              />
            ))}
          </ul>
        )}
      </section>
    </>
  );
}

function Limitations({ items }: { items: string[] }) {
  if (items.length === 0) return null;
  return (
    <>
      <p className="label">Not covered by the available actions</p>
      <ul className="limitations">
        {items.map((item, index) => (
          <li key={index}>{item}</li>
        ))}
      </ul>
    </>
  );
}

function PlanItem({
  plan,
  projectId,
  changeable,
  provenance,
  requirementTitles,
  onChanged,
  execution,
  otherUnfinished,
  onExecution,
}: {
  plan: Plan;
  projectId: string;
  changeable: boolean;
  provenance: ProvenanceRecord[];
  requirementTitles: Map<string, Requirement["title"]>;
  onChanged: (project: ProjectView) => void;
  execution: Execution | null;
  otherUnfinished: boolean;
  onExecution: (execution: Execution) => void;
}) {
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const created = findProvenance(provenance, plan.provenance.created);
  const titles = new Map(plan.tasks.map((t) => [t.id, t.title]));
  const state = plan.status.state;

  async function decide(decision: "approve" | "archive") {
    setBusy(true);
    setError(null);
    try {
      onChanged(await decidePlan(projectId, plan, decision));
      setConfirming(false);
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <li className={`record plan plan-${state}`} aria-label={plan.goal}>
      <h3>{plan.goal}</h3>
      <div className="tags">
        <span className={`tag status-tag plan-state-${state}`}>{planStatusLabel(plan.status)}</span>
        <span className="tag">
          {plan.tasks.length === 1 ? "1 task" : `${plan.tasks.length} tasks`}
        </span>
        {plan.revises && <span className="tag">New version</span>}
      </div>
      {created && (
        <p className="muted small">
          Made by {actorLabel(created.actor)} · <DateText iso={created.at} />
        </p>
      )}

      <ol className="tasks">
        {plan.tasks.map((task, index) => (
          <TaskItem
            key={task.id}
            task={task}
            index={index}
            titles={titles}
            requirementTitles={requirementTitles}
          />
        ))}
      </ol>

      {state === "approved" && (
        <>
          <p className="muted small">This plan is approved and can no longer change.</p>
          <ExecutionPanel
            projectId={projectId}
            plan={plan}
            execution={execution}
            otherUnfinished={otherUnfinished}
            changeable={changeable}
            onExecution={onExecution}
          />
        </>
      )}
      {error && (
        <p role="alert" className="message error">
          {error}
        </p>
      )}
      {changeable && state !== "archived" && (
        confirming ? (
          <div className="confirm" role="group" aria-label="Approve the plan">
            <p>
              Approve this plan? An approved plan cannot be edited; changes need a new version.
            </p>
            <div className="actions">
              <button type="button" className="primary" onClick={() => void decide("approve")} disabled={busy}>
                Approve
              </button>
              <button type="button" onClick={() => setConfirming(false)} disabled={busy}>
                Keep as draft
              </button>
            </div>
          </div>
        ) : (
          <div className="actions">
            {state === "draft" && (
              <button type="button" className="primary" onClick={() => setConfirming(true)} disabled={busy}>
                <Icon name="check" />
                Approve plan
              </button>
            )}
            <button type="button" onClick={() => void decide("archive")} disabled={busy}>
              Archive
            </button>
          </div>
        )
      )}

      <Details>
        <Detail term="ID" mono>
          {plan.id}
        </Detail>
        <Detail term="Revision">{plan.provenance.rev}</Detail>
        {plan.revises && (
          <Detail term="New version of" mono>
            {plan.revises}
          </Detail>
        )}
        <ProvenanceDetail term="Created by" records={provenance} id={plan.provenance.created} />
        <ProvenanceDetail term="Last changed by" records={provenance} id={plan.provenance.modified} />
      </Details>
    </li>
  );
}

function TaskItem({
  task,
  index,
  titles,
  requirementTitles,
}: {
  task: Task;
  index: number;
  titles: Map<string, string>;
  requirementTitles: Map<string, string>;
}) {
  const params = Object.entries(task.params ?? {});
  const inactive = task.disposition.state !== "active";
  return (
    <li className={inactive ? "task inactive" : "task"}>
      <span className="task-number" aria-hidden="true">
        {index + 1}
      </span>
      <div className="task-body">
        <p className="task-title">
          {task.title}
          {inactive && (
            <span className="tag">{task.disposition.state === "skipped" ? "Skipped" : "Cancelled"}</span>
          )}
        </p>
        <p className="muted small">{actionLabel(task.action)}</p>
        {params.length > 0 && (
          <dl className="params">
            {params.map(([name, value]) => (
              <div key={name} className="param">
                <dt>{name}</dt>
                <dd className="mono">{typeof value === "string" ? value : JSON.stringify(value)}</dd>
              </div>
            ))}
          </dl>
        )}
        {task.depends_on.length > 0 && (
          <p className="small">
            After: {task.depends_on.map((id) => titles.get(id) ?? id).join(", ")}
          </p>
        )}
        {task.addresses.length > 0 && (
          <p className="small">
            For: {task.addresses.map((id) => requirementTitles.get(id) ?? id).join(", ")}
          </p>
        )}
      </div>
    </li>
  );
}
