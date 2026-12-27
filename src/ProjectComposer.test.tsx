// Component tests for the project composer. The Rust commands are replaced
// with Tauri's IPC mock, standing in for the core with a fake provider.

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Channel, InvokeArgs } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import type { AiEvent, Clarification, Extraction, ProjectView, Question } from "./api";
import { ProjectComposer } from "./ProjectComposer";

type Handler = (args: Record<string, unknown>) => unknown;

function mockCommands(handlers: Record<string, Handler>) {
  const calls: { cmd: string; args: Record<string, unknown> }[] = [];
  mockIPC((cmd, args: InvokeArgs | undefined) => {
    const record = (args ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args: record });
    const handler = handlers[cmd];
    if (!handler) throw `unexpected command ${cmd}`;
    return handler(record);
  });
  return calls;
}

function send(args: Record<string, unknown>, event: AiEvent) {
  (args.events as Channel<AiEvent>).onmessage(event);
}

const PROJECT_ID = "prj_01930000-0000-7000-8000-000000000001";

function project(requirements = 0): ProjectView {
  return {
    id: PROJECT_ID,
    document: {
      project: {
        id: PROJECT_ID,
        provenance: { rev: 1, created: "prv_1", modified: "prv_1" },
        name: "Greenhouse",
        description: "A fan for my greenhouse.",
      },
      provenance: [],
      requirements: Array.from({ length: requirements }, (_, i) => ({
        id: `req_${i}`,
        provenance: { rev: 1, created: "prv_2", modified: "prv_2" },
        kind: "functional" as const,
        priority: "must" as const,
        status: { state: "proposed" as const },
        title: `Requirement ${i}`,
        statement: "Statement.",
        origin: { type: "inferred" as const, rationale: "Needed." },
        acceptance: [],
      })),
      artifacts: [],
      plans: [],
    },
    artifacts: null,
    interrupted_rollback: null,
  };
}

const QUESTIONS: Question[] = [
  { id: 1, question: "What temperature is too warm?", reason: "It is the threshold.", default: "30 °C" },
  { id: 2, question: "How is the fan powered?", reason: "It decides the driver.", default: null },
  { id: 3, question: "Should it log readings?", reason: "It needs storage.", default: "No" },
];

function extraction(questions = QUESTIONS): Extraction {
  return {
    outcome: "supported",
    domains: ["electronics", "embedded"],
    added: 2,
    questions,
    complete: questions.length === 0,
    project: project(2),
  };
}

function renderComposer(view = project()) {
  const onChanged = vi.fn();
  render(<ProjectComposer project={view} onChanged={onChanged} />);
  return onChanged;
}

afterEach(() => {
  cleanup();
  clearMocks();
});

async function describeProject(text = "An ESP32 fan controller.") {
  const field = screen.getByLabelText("What do you want to build?");
  fireEvent.change(field, { target: { value: `  ${text}  ` } });
  fireEvent.click(screen.getByRole("button", { name: "Find requirements" }));
}

it("prefills the description of a new project and shows progress while waiting", async () => {
  let resolve: (value: Extraction) => void = () => {};
  const calls = mockCommands({
    extract_requirements: (args) => {
      send(args, { type: "started", provider: "fake", model: "model" });
      send(args, { type: "text", delta: '{"supported":' });
      return new Promise((r) => (resolve = r));
    },
  });
  const onChanged = renderComposer();

  expect(screen.getByLabelText("What do you want to build?")).toHaveProperty(
    "value",
    "A fan for my greenhouse.",
  );
  await describeProject();
  const status = await screen.findByText(/The AI model is answering… \(13 characters received\)/);
  expect(status).toBeTruthy();
  expect(screen.getByRole("button", { name: "Find requirements" })).toHaveProperty("disabled", true);
  expect(calls[0].cmd).toBe("extract_requirements");
  expect(calls[0].args.project).toBe(PROJECT_ID);
  expect(calls[0].args.description).toBe("An ESP32 fan controller.");
  expect(typeof calls[0].args.id).toBe("string");

  resolve(extraction());
  const conversation = await screen.findByRole("list", { name: "Conversation" });
  expect(within(conversation).getByText("An ESP32 fan controller.")).toBeTruthy();
  expect(
    within(conversation).getByText(
      "Added 2 proposed requirements. Domains: Electronics, Embedded systems.",
    ),
  ).toBeTruthy();
  expect(onChanged).toHaveBeenCalledWith(project(2));
  expect(screen.getByRole("group", { name: "1. What temperature is too warm?" })).toBeTruthy();
  expect(screen.getByLabelText("Use the suggestion: 30 °C")).toBeTruthy();
  // The second question has no suggestion.
  const second = screen.getByRole("group", { name: "2. How is the fan powered?" });
  expect(within(second).queryByText(/Use the suggestion/)).toBeNull();
  expect(screen.queryByRole("status")).toBeNull();
});

it("sends an answer, an accepted suggestion, and a skip, and shows the outcome", async () => {
  const done: Clarification = {
    added: 1,
    edited: 1,
    questions: [],
    complete: true,
    project: project(3),
  };
  const calls = mockCommands({
    extract_requirements: () => extraction(),
    answer_questions: () => done,
  });
  const onChanged = renderComposer();
  await describeProject();

  const first = await screen.findByRole("group", { name: "1. What temperature is too warm?" });
  // An answer is kept when another choice is made and undone.
  fireEvent.change(within(first).getByLabelText("Answer to question 1"), {
    target: { value: " 28 °C " },
  });
  fireEvent.click(within(first).getByLabelText("Skip this question"));
  expect(within(first).queryByLabelText("Answer to question 1")).toBeNull();
  fireEvent.click(within(first).getByLabelText("Answer"));
  expect(within(first).getByLabelText("Answer to question 1")).toHaveProperty("value", " 28 °C ");
  const second = screen.getByRole("group", { name: "2. How is the fan powered?" });
  fireEvent.click(within(second).getByLabelText("Skip this question"));
  const third = screen.getByRole("group", { name: "3. Should it log readings?" });
  fireEvent.click(within(third).getByLabelText("Use the suggestion: No"));
  fireEvent.click(screen.getByRole("button", { name: "Send answers" }));

  await screen.findByText("Added 1 requirement and changed 1 requirement.");
  const call = calls.find((c) => c.cmd === "answer_questions")!;
  expect(call.args.project).toBe(PROJECT_ID);
  expect(call.args.finish).toBe(false);
  expect(call.args.replies).toEqual([
    { type: "answer", question: 1, text: "28 °C" },
    { type: "skip", question: 2 },
    { type: "default", question: 3 },
  ]);
  const conversation = screen.getByRole("list", { name: "Conversation" });
  expect(within(conversation).getByText("No (suggestion)")).toBeTruthy();
  expect(within(conversation).getByText("Skipped")).toBeTruthy();
  expect(onChanged).toHaveBeenLastCalledWith(done.project);
  expect(
    screen.getByText("The questions are answered. Review the proposed requirements below."),
  ).toBeTruthy();
  expect(screen.getByLabelText("Describe more of the project")).toHaveProperty("value", "");
});

it("asks to answer, use the suggestion, or skip before sending", async () => {
  const calls = mockCommands({ extract_requirements: () => extraction() });
  renderComposer();
  await describeProject();
  fireEvent.click(await screen.findByRole("button", { name: "Send answers" }));
  expect(screen.getByRole("alert").textContent).toBe(
    "Answer question 1, use its suggestion, or skip it.",
  );
  expect(calls.map((c) => c.cmd)).toEqual(["extract_requirements"]);
});

it("uses the suggestions and finishes, keeping written answers", async () => {
  const calls = mockCommands({
    extract_requirements: () => extraction(),
    answer_questions: () => ({
      added: 0,
      edited: 0,
      questions: [],
      complete: true,
      project: project(2),
    }),
  });
  renderComposer();
  await describeProject();
  const second = await screen.findByRole("group", { name: "2. How is the fan powered?" });
  fireEvent.change(within(second).getByLabelText("Answer to question 2"), {
    target: { value: "A 12 V adapter" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Use the suggestions and finish" }));

  await screen.findByText("The answers did not change the requirements.");
  const call = calls.find((c) => c.cmd === "answer_questions")!;
  expect(call.args.finish).toBe(true);
  expect(call.args.replies).toEqual([
    { type: "default", question: 1 },
    { type: "answer", question: 2, text: "A 12 V adapter" },
    { type: "default", question: 3 },
  ]);
});

it("shows further questions after a round", async () => {
  const next: Question = { id: 4, question: "Indoor or outdoor?", reason: "Enclosure.", default: null };
  mockCommands({
    extract_requirements: () => extraction([QUESTIONS[1]]),
    answer_questions: () => ({
      added: 0,
      edited: 1,
      questions: [next],
      complete: false,
      project: project(2),
    }),
  });
  renderComposer();
  await describeProject();
  fireEvent.change(await screen.findByLabelText("Answer to question 1"), {
    target: { value: "Mains" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send answers" }));
  expect(await screen.findByRole("group", { name: "1. Indoor or outdoor?" })).toBeTruthy();
  expect(screen.getByText("Changed 1 requirement.")).toBeTruthy();
  expect(screen.getByLabelText("Answer to question 1")).toHaveProperty("value", "");
  expect(screen.queryByText(/The questions are answered/)).toBeNull();
});

it("says when a project is not supported, as text, and keeps the description", async () => {
  mockCommands({
    extract_requirements: () => ({
      outcome: "unsupported",
      domains: [],
      reason: "This is a <b>website</b>, which is not supported yet.",
    }),
  });
  const onChanged = renderComposer();
  await describeProject("An online shop");
  const text = await screen.findByText(/This project is not supported yet\. Nothing was added\./);
  expect(text.textContent).toContain("This is a <b>website</b>, which is not supported yet.");
  expect(text.querySelector("b")).toBeNull();
  expect(onChanged).not.toHaveBeenCalled();
  expect(screen.getByLabelText("What do you want to build?")).toHaveProperty(
    "value",
    "  An online shop  ",
  );
  expect(screen.queryByText(/The questions are answered/)).toBeNull();
});

it("cancels a running request and changes nothing", async () => {
  let reject: (reason: unknown) => void = () => {};
  const calls = mockCommands({
    extract_requirements: () => new Promise((_, r) => (reject = r)),
    cancel_ai_request: () => {
      reject({ kind: "cancelled", message: "The request was cancelled.", retryable: false, retry_after_seconds: null });
      return true;
    },
  });
  const onChanged = renderComposer();
  await describeProject();
  await screen.findByText("Waiting for the AI model…");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));

  await screen.findByText("The request was cancelled. Nothing was changed.");
  const cancel = calls.find((c) => c.cmd === "cancel_ai_request")!;
  expect(cancel.args.id).toBe(calls[0].args.id);
  expect(onChanged).not.toHaveBeenCalled();
  expect(screen.getByRole("button", { name: "Find requirements" })).toHaveProperty("disabled", false);
  expect(screen.getByLabelText("What do you want to build?")).toHaveProperty(
    "value",
    "  An ESP32 fan controller.  ",
  );
});

it("shows a failed request and keeps the answers for another try", async () => {
  let fail = true;
  const calls = mockCommands({
    extract_requirements: () => extraction([QUESTIONS[1]]),
    answer_questions: () => {
      if (fail) {
        fail = false;
        throw {
          kind: "invalid_output",
          message: "The AI request failed: the model's requirements cannot be used: change 1: it does not name a question answered in this round.",
          retryable: false,
          retry_after_seconds: null,
        };
      }
      return { added: 0, edited: 0, questions: [], complete: true, project: project(2) };
    },
  });
  renderComposer();
  await describeProject();
  fireEvent.change(await screen.findByLabelText("Answer to question 1"), {
    target: { value: "Mains" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send answers" }));
  const alert = await screen.findByRole("alert");
  expect(alert.textContent).toBe(
    "The AI request failed: the model's requirements cannot be used: change 1: it does not name a question answered in this round. Nothing was changed.",
  );
  expect(screen.getByLabelText("Answer to question 1")).toHaveProperty("value", "Mains");

  fireEvent.click(screen.getByRole("button", { name: "Send answers" }));
  await screen.findByText("The questions are answered. Review the proposed requirements below.");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(calls.filter((c) => c.cmd === "answer_questions")).toHaveLength(2);
});

it("cancels a running request when the composer closes", async () => {
  const calls = mockCommands({
    extract_requirements: () => new Promise(() => {}),
    cancel_ai_request: () => true,
  });
  const { unmount } = render(<ProjectComposer project={project()} onChanged={() => {}} />);
  await describeProject();
  await screen.findByText("Waiting for the AI model…");
  unmount();
  await waitFor(() => expect(calls.map((c) => c.cmd)).toContain("cancel_ai_request"));
  expect(calls.find((c) => c.cmd === "cancel_ai_request")!.args.id).toBe(calls[0].args.id);
});
