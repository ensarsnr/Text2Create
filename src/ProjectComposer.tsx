// The project composer (#22): the user describes the project, answers the
// clarification questions, and the requirements of the project change. The
// conversation is only shown here; the project's requirements, below the
// composer, are the record of what was decided (ADR-0024, ADR-0025).
//
// Model output is shown as text, never as HTML.

import { useEffect, useId, useRef, useState } from "react";
import {
  answerQuestions,
  cancelAiRequest,
  errorMessage,
  extractRequirements,
  isAiFailure,
  type AiEvent,
  type ProjectView,
  type Question,
  type QuestionReply,
} from "./api";

/** The most characters of a description and of an answer (ADR-0024, ADR-0025). */
const MAX_DESCRIPTION = 4000;
const MAX_ANSWER = 2000;

const DOMAIN: Record<string, string> = {
  electronics: "Electronics",
  embedded: "Embedded systems",
  robotics: "Robotics",
  cad3d: "3D parts",
};

type Turn =
  | { kind: "description"; text: string }
  | { kind: "extracted"; added: number; domains: string[] }
  | { kind: "unsupported"; reason: string }
  | { kind: "replies"; items: { question: string; reply: string }[] }
  | { kind: "clarified"; added: number; edited: number };

/** A request that is running. */
interface Running {
  id: string;
  /** The model has started answering. */
  started: boolean;
  /** Characters of the answer received so far. */
  received: number;
  cancelling: boolean;
}

type Choice = "answer" | "default" | "skip";

interface Draft {
  choice: Choice;
  text: string;
}

interface Props {
  project: ProjectView;
  /** Called with the project after its requirements changed. */
  onChanged: (project: ProjectView) => void;
}

export function ProjectComposer({ project, onChanged }: Props) {
  const [description, setDescription] = useState(
    project.document.requirements.length === 0 ? (project.document.project.description ?? "") : "",
  );
  const [turns, setTurns] = useState<Turn[]>([]);
  const [questions, setQuestions] = useState<Question[]>([]);
  const [drafts, setDrafts] = useState<Record<number, Draft>>({});
  const [running, setRunning] = useState<Running | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const runningId = useRef<string | null>(null);

  // A request still running when the workspace closes is cancelled.
  useEffect(
    () => () => {
      if (runningId.current) void cancelAiRequest(runningId.current).catch(() => {});
    },
    [],
  );

  /** Runs a request, shows its progress, and returns its result, or null. */
  async function run<T>(
    call: (id: string, onEvent: (event: AiEvent) => void) => Promise<T>,
  ): Promise<T | null> {
    const id = crypto.randomUUID();
    runningId.current = id;
    setRunning({ id, started: false, received: 0, cancelling: false });
    setError(null);
    setNotice(null);
    try {
      return await call(id, (event) =>
        setRunning((current) =>
          current?.id !== id
            ? current
            : event.type === "started"
              ? { ...current, started: true }
              : { ...current, received: current.received + event.delta.length },
        ),
      );
    } catch (failure) {
      if (isAiFailure(failure) && failure.kind === "cancelled") {
        setNotice("The request was cancelled. Nothing was changed.");
      } else {
        // Extraction and clarification change the project all or nothing,
        // so a failed request changed nothing.
        const message = errorMessage(failure);
        setError(
          message.endsWith("Nothing was changed.") ? message : `${message} Nothing was changed.`,
        );
      }
      return null;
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

  function showQuestions(next: Question[]) {
    setQuestions(next);
    setDrafts(Object.fromEntries(next.map((q) => [q.id, { choice: "answer", text: "" }])));
  }

  async function describe() {
    const text = description.trim();
    if (!text) {
      setError("Describe the project first.");
      return;
    }
    const result = await run((id, onEvent) =>
      extractRequirements(id, project.id, text, onEvent),
    );
    if (!result) return;
    if (result.outcome === "unsupported") {
      setTurns((t) => [
        ...t,
        { kind: "description", text },
        { kind: "unsupported", reason: result.reason },
      ]);
      showQuestions([]);
      return;
    }
    setTurns((t) => [
      ...t,
      { kind: "description", text },
      { kind: "extracted", added: result.added, domains: result.domains },
    ]);
    setDescription("");
    showQuestions(result.questions);
    onChanged(result.project);
  }

  async function answer(finish: boolean, useSuggestions: boolean) {
    const replies: QuestionReply[] = [];
    const shown: { question: string; reply: string }[] = [];
    for (const [index, question] of questions.entries()) {
      const draft = drafts[question.id];
      const text = draft.text.trim();
      let choice = draft.choice;
      if (useSuggestions && !(choice === "answer" && text)) {
        choice = question.default !== null ? "default" : "skip";
      }
      if (choice === "answer") {
        if (!text) {
          setError(`Answer question ${index + 1}, use its suggestion, or skip it.`);
          return;
        }
        replies.push({ type: "answer", question: question.id, text });
        shown.push({ question: question.question, reply: text });
      } else if (choice === "default" && question.default !== null) {
        replies.push({ type: "default", question: question.id });
        shown.push({ question: question.question, reply: `${question.default} (suggestion)` });
      } else {
        replies.push({ type: "skip", question: question.id });
        shown.push({ question: question.question, reply: "Skipped" });
      }
    }
    const result = await run((id, onEvent) =>
      answerQuestions(id, project.id, replies, finish, onEvent),
    );
    if (!result) return;
    setTurns((t) => [
      ...t,
      { kind: "replies", items: shown },
      { kind: "clarified", added: result.added, edited: result.edited },
    ]);
    showQuestions(result.complete ? [] : result.questions);
    onChanged(result.project);
  }

  const busy = running !== null;
  const clarifying = questions.length > 0;
  const finished =
    !clarifying && turns.length > 0 && turns[turns.length - 1].kind !== "unsupported";

  return (
    <section className="panel composer" aria-labelledby="composer-title">
      <h2 id="composer-title">Describe your project</h2>
      <p className="muted small">
        Text2Create turns your description into proposed requirements and asks about what is
        missing. You review every requirement below; nothing is confirmed for you.
      </p>

      {turns.length > 0 && (
        <ol className="conversation" aria-label="Conversation">
          {turns.map((turn, index) => (
            <TurnItem key={index} turn={turn} />
          ))}
        </ol>
      )}

      {finished && (
        <p role="status" className="message success">
          The questions are answered. Review the proposed requirements below.
        </p>
      )}

      {running && (
        <div role="status" className="message progress">
          <span>
            {running.cancelling
              ? "Cancelling…"
              : running.started
                ? `The AI model is answering… (${running.received} characters received)`
                : "Waiting for the AI model…"}
          </span>
          <button type="button" onClick={() => void cancel()} disabled={running.cancelling}>
            Cancel
          </button>
        </div>
      )}
      {notice && (
        <p role="status" className="message warning">
          {notice}
        </p>
      )}
      {error && (
        <p role="alert" className="message error">
          {error}
        </p>
      )}

      {clarifying ? (
        <form
          className="questions"
          onSubmit={(event) => {
            event.preventDefault();
            void answer(false, false);
          }}
        >
          <h3>Questions</h3>
          {questions.map((question, index) => (
            <QuestionItem
              key={question.id}
              number={index + 1}
              question={question}
              draft={drafts[question.id]}
              disabled={busy}
              onChange={(draft) => setDrafts((d) => ({ ...d, [question.id]: draft }))}
            />
          ))}
          <div className="actions">
            <button type="submit" className="primary" disabled={busy}>
              Send answers
            </button>
            <button type="button" onClick={() => void answer(true, true)} disabled={busy}>
              Use the suggestions and finish
            </button>
          </div>
          <p className="muted small">
            “Use the suggestions and finish” keeps your written answers, uses the suggestion for
            the other questions (or skips them if there is none), and asks nothing more.
          </p>
        </form>
      ) : (
        <form
          className="create-form"
          onSubmit={(event) => {
            event.preventDefault();
            void describe();
          }}
        >
          <div className="field">
            <label htmlFor="composer-description">
              {finished ? "Describe more of the project" : "What do you want to build?"}
            </label>
            <textarea
              id="composer-description"
              value={description}
              maxLength={MAX_DESCRIPTION}
              rows={5}
              disabled={busy}
              placeholder="For example: An ESP32 that turns on a 12 V fan when the greenhouse is too warm."
              aria-describedby="composer-description-hint"
              onChange={(event) => setDescription(event.target.value)}
            />
            <span id="composer-description-hint" className="hint counter">
              {description.length} / {MAX_DESCRIPTION}
            </span>
          </div>
          <div className="actions">
            <button type="submit" className="primary" disabled={busy}>
              Find requirements
            </button>
          </div>
        </form>
      )}
    </section>
  );
}

function TurnItem({ turn }: { turn: Turn }) {
  switch (turn.kind) {
    case "description":
      return (
        <li className="turn user">
          <span className="turn-who">You</span>
          <p className="turn-text">{turn.text}</p>
        </li>
      );
    case "extracted":
      return (
        <li className="turn">
          <span className="turn-who">Text2Create</span>
          <p className="turn-text">
            {turn.added === 1
              ? "Added 1 proposed requirement."
              : `Added ${turn.added} proposed requirements.`}
            {turn.domains.length > 0 &&
              ` Domains: ${turn.domains.map((d) => DOMAIN[d] ?? d).join(", ")}.`}
          </p>
        </li>
      );
    case "unsupported":
      return (
        <li className="turn">
          <span className="turn-who">Text2Create</span>
          <p className="turn-text">
            This project is not supported yet. Nothing was added. {turn.reason}
          </p>
        </li>
      );
    case "replies":
      return (
        <li className="turn user">
          <span className="turn-who">You</span>
          <dl className="replies">
            {turn.items.map((item, index) => (
              <div key={index}>
                <dt>{item.question}</dt>
                <dd>{item.reply}</dd>
              </div>
            ))}
          </dl>
        </li>
      );
    case "clarified":
      return (
        <li className="turn">
          <span className="turn-who">Text2Create</span>
          <p className="turn-text">{clarifiedText(turn.added, turn.edited)}</p>
        </li>
      );
  }
}

function clarifiedText(added: number, edited: number): string {
  if (added === 0 && edited === 0) return "The answers did not change the requirements.";
  const parts = [];
  if (added > 0) parts.push(added === 1 ? "added 1 requirement" : `added ${added} requirements`);
  if (edited > 0) parts.push(edited === 1 ? "changed 1 requirement" : `changed ${edited} requirements`);
  const text = parts.join(" and ");
  return `${text[0].toUpperCase()}${text.slice(1)}.`;
}

function QuestionItem({
  number,
  question,
  draft,
  disabled,
  onChange,
}: {
  number: number;
  question: Question;
  draft: Draft;
  disabled: boolean;
  onChange: (draft: Draft) => void;
}) {
  const id = useId();
  const choose = (choice: Choice) => onChange({ ...draft, choice });
  return (
    <fieldset className="question" disabled={disabled}>
      <legend>
        {number}. {question.question}
      </legend>
      <p className="muted small">{question.reason}</p>
      <label className="choice">
        <input
          type="radio"
          name={`${id}-choice`}
          checked={draft.choice === "answer"}
          onChange={() => choose("answer")}
        />
        Answer
      </label>
      {draft.choice === "answer" && (
        <textarea
          aria-label={`Answer to question ${number}`}
          value={draft.text}
          maxLength={MAX_ANSWER}
          rows={2}
          onChange={(event) => onChange({ choice: "answer", text: event.target.value })}
        />
      )}
      {question.default !== null && (
        <label className="choice">
          <input
            type="radio"
            name={`${id}-choice`}
            checked={draft.choice === "default"}
            onChange={() => choose("default")}
          />
          Use the suggestion: {question.default}
        </label>
      )}
      <label className="choice">
        <input
          type="radio"
          name={`${id}-choice`}
          checked={draft.choice === "skip"}
          onChange={() => choose("skip")}
        />
        Skip this question
      </label>
    </fieldset>
  );
}
