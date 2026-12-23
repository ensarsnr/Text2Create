// Tests of the AI request functions (ADR-0023). The Rust commands are
// replaced with Tauri's IPC mock, which hands the event channel to the mock
// as it is, so the test can send events on it like the core.

import { Channel, type InvokeArgs } from "@tauri-apps/api/core";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  type AiEvent,
  type AiFailure,
  type AiRequest,
  type AiResult,
  cancelAiRequest,
  errorMessage,
  type Clarification,
  type Extraction,
  answerQuestions,
  extractRequirements,
  isAiFailure,
  runAiRequest,
} from "./api";

const request: AiRequest = {
  system: "You help to describe projects.",
  messages: [{ role: "user", content: "A fan controller" }],
  output: { type: "text" },
  max_output_tokens: null,
};

const result: AiResult = {
  provider: "openai",
  model: "model-a",
  text: "Hello",
  json: null,
  finish: "completed",
  usage: { input_tokens: 12, output_tokens: 2 },
};

beforeEach(() => {
  Object.assign(globalThis, { isTauri: true });
});

afterEach(() => {
  clearMocks();
});

describe("AI requests", () => {
  it("sends the request with an event channel and passes the events on", async () => {
    const calls: { cmd: string; args: InvokeArgs | undefined }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      const events = (args as { events: Channel<AiEvent> }).events;
      events.onmessage({ type: "started", provider: "openai", model: "model-a" });
      events.onmessage({ type: "text", delta: "Hel" });
      events.onmessage({ type: "text", delta: "lo" });
      return result;
    });
    const received: AiEvent[] = [];

    await expect(runAiRequest("request-1", request, (e) => received.push(e))).resolves.toEqual(
      result,
    );

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("run_ai_request");
    const args = calls[0].args as Record<string, unknown>;
    // The request names no provider, model, or key: the core uses the model
    // chosen in the settings and reads the key itself.
    expect(Object.keys(args).sort()).toEqual(["events", "id", "request"]);
    expect(args.id).toBe("request-1");
    expect(args.request).toEqual(request);
    expect(args.events).toBeInstanceOf(Channel);
    expect(received).toEqual([
      { type: "started", provider: "openai", model: "model-a" },
      { type: "text", delta: "Hel" },
      { type: "text", delta: "lo" },
    ]);
  });

  it("rejects with the failure of the core and shows its message", async () => {
    const failure: AiFailure = {
      kind: "rate_limited",
      message: "The AI request failed: the provider limits requests at the moment.",
      retryable: true,
      retry_after_seconds: 20,
    };
    mockIPC(() => {
      throw failure;
    });

    const error: unknown = await runAiRequest("request-2", request, () => {}).catch(
      (e: unknown) => e,
    );

    expect(isAiFailure(error)).toBe(true);
    expect(error).toEqual(failure);
    expect(errorMessage(error)).toBe(failure.message);
    expect(isAiFailure("The settings are unavailable.")).toBe(false);
    expect(isAiFailure(null)).toBe(false);
  });

  it("cancels a request by its identifier", async () => {
    const calls: { cmd: string; args: InvokeArgs | undefined }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      return true;
    });

    await expect(cancelAiRequest("request-3")).resolves.toBe(true);
    expect(calls).toEqual([{ cmd: "cancel_ai_request", args: { id: "request-3" } }]);
  });

  it("extracts requirements for the open project with an event channel", async () => {
    const extraction: Extraction = {
      outcome: "unsupported",
      domains: [],
      reason: "This is a website, which is not supported yet.",
    };
    const calls: { cmd: string; args: InvokeArgs | undefined }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      const events = (args as { events: Channel<AiEvent> }).events;
      events.onmessage({ type: "started", provider: "openai", model: "model-a" });
      return extraction;
    });
    const received: AiEvent[] = [];

    await expect(
      extractRequirements("request-4", "project-1", "An online shop", (e) => received.push(e)),
    ).resolves.toEqual(extraction);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("extract_requirements");
    const args = calls[0].args as Record<string, unknown>;
    expect(Object.keys(args).sort()).toEqual(["description", "events", "id", "project"]);
    expect(args.project).toBe("project-1");
    expect(args.description).toBe("An online shop");
    expect(received).toEqual([{ type: "started", provider: "openai", model: "model-a" }]);
  });

  it("sends replies to the open questions with an event channel", async () => {
    const clarification = { added: 1, edited: 0, questions: [], complete: true } as unknown as Clarification;
    const calls: { cmd: string; args: InvokeArgs | undefined }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      return clarification;
    });

    await expect(
      answerQuestions(
        "request-5",
        "project-1",
        [
          { type: "answer", question: 1, text: "28 °C" },
          { type: "default", question: 2 },
          { type: "skip", question: 3 },
        ],
        true,
        () => {},
      ),
    ).resolves.toEqual(clarification);

    expect(calls).toHaveLength(1);
    expect(calls[0].cmd).toBe("answer_questions");
    const args = calls[0].args as Record<string, unknown>;
    expect(Object.keys(args).sort()).toEqual(["events", "finish", "id", "project", "replies"]);
    expect(args.finish).toBe(true);
    expect(args.replies).toEqual([
      { type: "answer", question: 1, text: "28 °C" },
      { type: "default", question: 2 },
      { type: "skip", question: 3 },
    ]);
  });
});
