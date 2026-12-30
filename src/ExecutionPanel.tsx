// Running an approved plan (#29, #25, #26): start an execution, follow its
// tasks as they end, approve or reject runs that have effects outside the
// project, and pause, resume, retry, or cancel.
//
// A run that needs approval is shown exactly as the execution broker would
// run it (ADR-0034); the decision names the request the user saw, and the
// backend refuses it if the run changed since. Program output is shown as
// text, never as HTML.

import { useState } from "react";
import {
  cancelExecution,
  cancelTask,
  decideRun,
  errorMessage,
  pauseExecution,
  resumeExecution,
  retryTask,
  runExecution,
  startExecution,
  stopRunningTask,
  type Execution,
  type ExecutionEvent,
  type ExecutionRun,
  type MeshCheck,
  type Plan,
  type RunApproval,
  type TaskRun,
} from "./api";
import { Icon } from "./icons";
import { taskRunLabel } from "./labels";

interface Props {
  projectId: string;
  plan: Plan;
  /** The latest execution of this plan that this window knows, if any. */
  execution: Execution | null;
  /** Whether an execution of another plan has not finished. */
  otherUnfinished: boolean;
  changeable: boolean;
  onExecution: (execution: Execution) => void;
}

/** What the last run of the execution stopped at, for the user. */
type Stop = Exclude<ExecutionRun["outcome"], "needs_approval">;

export function ExecutionPanel({
  projectId,
  plan,
  execution,
  otherUnfinished,
  changeable,
  onExecution,
}: Props) {
  const [running, setRunning] = useState(false);
  const [busy, setBusy] = useState(false);
  const [approvals, setApprovals] = useState<RunApproval[]>([]);
  const [stop, setStop] = useState<Stop | null>(null);
  const [events, setEvents] = useState<ExecutionEvent[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [stopping, setStopping] = useState(false);
  const titles = new Map(plan.tasks.map((t) => [t.id, t.title]));
  const title = (task: string) => titles.get(task) ?? task;

  async function run() {
    setRunning(true);
    setError(null);
    setStop(null);
    setApprovals([]);
    try {
      const result = await runExecution(projectId, (event) =>
        setEvents((current) => [...current, event]),
      );
      onExecution(result.execution);
      if (result.outcome === "needs_approval") {
        setApprovals(result.approvals);
      } else {
        setStop(result.outcome);
      }
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setRunning(false);
      setStopping(false);
    }
  }

  async function stopProgram() {
    setStopping(true);
    try {
      await stopRunningTask();
    } catch (failure) {
      setError(errorMessage(failure));
      setStopping(false);
    }
  }

  /** Runs a command that changes the execution and shows the result. */
  async function act(command: () => Promise<Execution>, thenRun = false) {
    setBusy(true);
    setError(null);
    try {
      onExecution(await command());
    } catch (failure) {
      setError(errorMessage(failure));
      return;
    } finally {
      setBusy(false);
    }
    if (thenRun) await run();
  }

  async function start() {
    setEvents([]);
    await act(() => startExecution(projectId, plan.id), true);
  }

  async function decide(approval: RunApproval, decision: "approve" | "reject") {
    setBusy(true);
    setError(null);
    try {
      onExecution(await decideRun(projectId, approval.task, approval.request, decision));
    } catch (failure) {
      setError(errorMessage(failure));
      setBusy(false);
      return;
    }
    setBusy(false);
    const rest = approvals.filter((a) => a.request !== approval.request);
    setApprovals(rest);
    if (rest.length === 0) await run();
  }

  const disabled = !changeable || running || busy;

  if (!execution || (execution.state === "finished" && execution.plan !== plan.id)) {
    return (
      <div className="execution">
        <p className="muted small">
          Tasks run one at a time, in order. A run with effects outside the project, such as the
          network or a connected device, asks for your approval first.
        </p>
        {otherUnfinished && (
          <p className="muted small">Another plan is running. Finish or cancel it first.</p>
        )}
        <div className="actions">
          <button
            type="button"
            className="primary"
            onClick={() => void start()}
            disabled={disabled || otherUnfinished}
          >
            <Icon name="play" />
            Run plan
          </button>
        </div>
        {error && (
          <p role="alert" className="message error">
            {error}
          </p>
        )}
      </div>
    );
  }

  const unfinished = execution.state !== "finished";
  const open = execution.tasks.some((t) => !isFinal(t));
  return (
    <section className="execution" aria-label="Execution">
      <div className="execution-header">
        <h4>Execution</h4>
        <span className={`tag execution-state-${execution.state}`}>
          {execution.state === "running"
            ? "In progress"
            : execution.state === "paused"
              ? "Paused"
              : "Finished"}
        </span>
      </div>

      <ol className="task-runs">
        {execution.tasks.map((run) => (
          <li key={run.run} className={`task-run task-run-${run.state}`}>
            <div>
              <p className="task-title">{title(run.task)}</p>
              <p className="small">
                <span className="tag">{taskRunLabel(run)}</span>
                {run.attempt > 1 && <span className="muted"> Attempt {run.attempt}</span>}
              </p>
              {"reason" in run && <p className="small">{run.reason}</p>}
            </div>
            {unfinished && (
              <div className="actions">
                {(run.state === "failed" || run.state === "cancelled") && (
                  <button
                    type="button"
                    onClick={() => void act(() => retryTask(projectId, run.task))}
                    disabled={disabled}
                    aria-label={`Retry ${title(run.task)}`}
                  >
                    Retry
                  </button>
                )}
                {(run.state === "pending" || run.state === "waiting_for_approval") && (
                  <button
                    type="button"
                    onClick={() => void act(() => cancelTask(projectId, run.task))}
                    disabled={disabled}
                    aria-label={`Cancel ${title(run.task)}`}
                  >
                    Cancel
                  </button>
                )}
              </div>
            )}
          </li>
        ))}
      </ol>

      {running && (
        <div className="message progress running-note" role="status">
          <span>
            {stopping
              ? "Stopping the running task…"
              : "Running tasks… Each task that ends appears here. A program that runs longer than its time limit is stopped. A step that uses the AI model can take several minutes with a local model."}
          </span>
          <button type="button" onClick={() => void stopProgram()} disabled={stopping}>
            Stop the running task
          </button>
        </div>
      )}
      {stop === "finished" && (
        <p className="message success" role="status">
          Every task succeeded or was skipped. The execution has finished.
        </p>
      )}
      {stop === "blocked" && (
        <p className="message warning" role="status">
          Some tasks failed or were cancelled, so the tasks after them cannot run. Retry them, or
          cancel the execution.
        </p>
      )}
      {stop === "paused" && (
        <p className="message" role="status">
          The execution is paused. No task starts until you resume it.
        </p>
      )}
      {error && (
        <p role="alert" className="message error">
          {error}
        </p>
      )}

      {unfinished && (
        <div className="actions">
          {execution.state === "running" && open && approvals.length === 0 && (
            <button type="button" className="primary" onClick={() => void run()} disabled={disabled}>
              <Icon name="play" />
              Continue
            </button>
          )}
          {execution.state === "running" && (
            <button
              type="button"
              onClick={() => void act(() => pauseExecution(projectId))}
              disabled={!changeable || busy}
            >
              Pause
            </button>
          )}
          {execution.state === "paused" && (
            <button
              type="button"
              className="primary"
              onClick={() => void act(() => resumeExecution(projectId), true)}
              disabled={disabled}
            >
              Resume
            </button>
          )}
          <button
            type="button"
            onClick={() => void act(() => cancelExecution(projectId))}
            disabled={disabled}
          >
            Cancel execution
          </button>
        </div>
      )}

      {events.some((e) => e.mesh) && (
        <div className="mesh-checks">
          {events.map((event, index) =>
            event.mesh ? <MeshSummary key={index} mesh={event.mesh} /> : null,
          )}
        </div>
      )}

      {events.some((e) => e.output) && (
        <div className="outputs">
          {events.map((event, index) =>
            event.output ? (
              <details key={index}>
                <summary>
                  Output of {title(event.task)}
                  {event.output.exit_code !== null && ` (exit code ${event.output.exit_code})`}
                </summary>
                {event.output.stdout && <pre className="output">{event.output.stdout}</pre>}
                {event.output.stderr && <pre className="output error-output">{event.output.stderr}</pre>}
                {event.output.truncated && (
                  <p className="muted small">The output was too long and was shortened.</p>
                )}
              </details>
            ) : null,
          )}
        </div>
      )}

      {approvals[0] && (
        <ApprovalDialog
          approval={approvals[0]}
          title={title(approvals[0].task)}
          busy={busy}
          onDecide={(decision) => void decide(approvals[0], decision)}
        />
      )}
    </section>
  );
}

/** A time limit in words: "90 seconds", "10 minutes". */
function duration(seconds: number) {
  const [n, unit] = seconds >= 60 && seconds % 60 === 0 ? [seconds / 60, "minute"] : [seconds, "second"];
  return `${n} ${unit}${n === 1 ? "" : "s"}`;
}

function isFinal(run: TaskRun) {
  return ["succeeded", "failed", "cancelled", "skipped"].includes(run.state);
}

const IMPACT: Record<RunApproval["impact"], string> = {
  read_only: "Reads project files only",
  project_change: "Changes project files",
  consequential: "Has effects outside the project",
};

const HARDWARE: Record<RunApproval["hardware"][number], string> = {
  serial_port: "A serial port",
  usb_device: "A USB device",
};

/** Asks the user to allow or reject one run, showing exactly what it does. */
function ApprovalDialog({
  approval,
  title,
  busy,
  onDecide,
}: {
  approval: RunApproval;
  title: string;
  busy: boolean;
  onDecide: (decision: "approve" | "reject") => void;
}) {
  return (
    <div
      className="approval"
      role="dialog"
      aria-modal="false"
      aria-labelledby="approval-title"
      aria-describedby="approval-summary"
    >
      <h4 id="approval-title">
        <Icon name="alert" />
        Allow this run?
      </h4>
      <p id="approval-summary">
        <strong>{title}</strong> needs your approval: {IMPACT[approval.impact].toLowerCase()}.
        Nothing runs until you decide. If anything below changes, you will be asked again.
      </p>
      <dl className="approval-details">
        <Row term="Tool">
          {approval.tool} (version {approval.version})
        </Row>
        {approval.program && (
          <Row term="Program" mono>
            {approval.program}
          </Row>
        )}
        {approval.args.length > 0 && (
          <Row term="Arguments">
            <ol className="args">
              {approval.args.map((arg, index) => (
                <li key={index} className="mono">
                  {arg}
                </li>
              ))}
            </ol>
          </Row>
        )}
        {approval.working_directory && (
          <Row term="Folder" mono>
            {approval.working_directory}
          </Row>
        )}
        {approval.reads.length > 0 && (
          <Row term="Reads" mono>
            {approval.reads.join(", ")}
          </Row>
        )}
        {approval.writes.length > 0 && (
          <Row term="Writes" mono>
            {approval.writes.join(", ")}
          </Row>
        )}
        {approval.network.length > 0 && (
          <Row term="Network" mono>
            {approval.network.join(", ")}
          </Row>
        )}
        {approval.hardware.length > 0 && (
          <Row term="Devices">{approval.hardware.map((h) => HARDWARE[h]).join(", ")}</Row>
        )}
        <Row term="Time limit">{duration(approval.time_limit_seconds)}</Row>
        {approval.ai_model && (
          <Row term="AI model">Project content is sent to the AI model in your AI settings.</Row>
        )}
        {approval.program_digest && (
          <Row term="Program digest" mono>
            {approval.program_digest}
          </Row>
        )}
      </dl>
      <div className="actions">
        <button type="button" className="primary" onClick={() => onDecide("approve")} disabled={busy}>
          Allow
        </button>
        <button type="button" onClick={() => onDecide("reject")} disabled={busy}>
          Reject
        </button>
      </div>
    </div>
  );
}

function Row({
  term,
  mono,
  children,
}: {
  term: string;
  mono?: boolean;
  children: React.ReactNode;
}) {
  return (
    <div className="approval-row">
      <dt>{term}</dt>
      <dd className={mono ? "mono" : undefined}>{children}</dd>
    </div>
  );
}

/** The size of a rendered mesh and whether it is closed, for the user to compare with the requirements. */
export function MeshSummary({ mesh }: { mesh: MeshCheck }) {
  const millimetres = (value: number) =>
    value.toLocaleString("en", { maximumFractionDigits: 2 });
  if (mesh.problem !== null || mesh.size_mm === null) {
    return (
      <p className="message error" role="status">
        The 3D model <code>{mesh.path}</code> could not be checked: {mesh.problem}.
      </p>
    );
  }
  const [x, y, z] = mesh.size_mm;
  return (
    <div className={`message ${mesh.open_edges === 0 ? "success" : "error"}`} role="status">
      <p>
        The 3D model <code>{mesh.path}</code> is {millimetres(x)} × {millimetres(y)} ×{" "}
        {millimetres(z)} mm, with {mesh.triangles.toLocaleString("en")} triangles.{" "}
        {mesh.open_edges === 0
          ? "Its surface is closed."
          : `Its surface is not closed (${mesh.open_edges.toLocaleString("en")} open edges), so a slicer may not print it correctly.`}
      </p>
      <p className="muted small">
        Compare the size with the requirements before you print it. The file is in the project's{" "}
        <code>files/models</code> folder; open it in a slicer or a 3D viewer.
      </p>
    </div>
  );
}
