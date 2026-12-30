// Component tests for the AI settings screen (#17). The Rust commands are
// replaced with Tauri's IPC mock. A key is sent once with
// `save_provider_key` and no command returns it; the connection test runs in
// the core with the stored key.

import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { InvokeArgs } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import App from "./App";
import type { AiSettings, ModelInfo, ProjectList } from "./api";

type Handler = (args: InvokeArgs | undefined) => unknown;

/** Mocks the Rust commands and records every call. Unknown commands fail. */
function mockCommands(handlers: Record<string, Handler>) {
  const calls: { cmd: string; args: InvokeArgs | undefined }[] = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    const handler = handlers[cmd];
    if (!handler) throw `unexpected command ${cmd}`;
    return handler(args);
  });
  return calls;
}

const KEY = "sk-test-KNOWN-KEY-4f9c2a7e1b";
const projects: ProjectList = { projects: [], unreadable: [] };

function model(id: string, overrides: Partial<ModelInfo> = {}): ModelInfo {
  return {
    id,
    context_tokens: 128000,
    max_output_tokens: 16000,
    structured_output: "json_schema",
    tool_calling: false,
    streaming: true,
    ...overrides,
  };
}

function settings(keyStored: boolean, models: ModelInfo[] = []): AiSettings {
  return {
    providers: [
      {
        id: "openai",
        name: "OpenAI",
        needs_key: true,
        key_stored: keyStored,
        lists_models: false,
        models,
        endpoint: null,
      },
    ],
    selected: null,
  };
}

async function openSettings() {
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "AI settings" }));
  await screen.findByRole("heading", { level: 1, name: "AI settings" });
  await screen.findByLabelText("Provider");
}

function keyInput(): HTMLInputElement {
  return screen.getByLabelText<HTMLInputElement>(/API key$/, { selector: "input" });
}

beforeEach(() => {
  Object.assign(globalThis, { isTauri: true });
  localStorage.clear();
  sessionStorage.clear();
});

afterEach(() => {
  cleanup();
  clearMocks();
  Reflect.deleteProperty(globalThis, "isTauri");
});

describe("AI settings", () => {
  it("shows the provider, its key status, and that no models are available yet", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(false),
    });
    await openSettings();
    expect(screen.getByText("No API key stored")).toBeTruthy();
    expect(screen.getByRole("option", { name: "OpenAI" })).toBeTruthy();
    expect(screen.getByText(/No models are available for OpenAI yet/)).toBeTruthy();
    // Without a stored key, there is nothing to test.
    expect(screen.queryByRole("button", { name: "Test connection" })).toBeNull();
    expect(keyInput().type).toBe("password");
    expect(keyInput().autocomplete).toBe("off");
    const save = screen.getByRole<HTMLButtonElement>("button", { name: "Save key" });
    expect(save.disabled).toBe(true);
    fireEvent.change(keyInput(), { target: { value: "   " } });
    expect(save.disabled).toBe(true);
    expect(calls.map((c) => c.cmd)).toEqual(["list_projects", "ai_settings"]);

    fireEvent.click(screen.getByRole("button", { name: "Projects" }));
    await screen.findByRole("heading", { level: 1, name: "Your projects" });
  });

  it("sends a key once, clears it, and never keeps it in the frontend", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(false),
      save_provider_key: () => settings(true),
    });
    await openSettings();
    fireEvent.change(keyInput(), { target: { value: KEY } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));

    await screen.findByText("The OpenAI API key was saved in the Keychain.");
    expect(calls.filter((c) => c.cmd === "save_provider_key")).toEqual([
      { cmd: "save_provider_key", args: { provider: "openai", key: KEY } },
    ]);
    expect(keyInput().value).toBe("");
    expect(screen.getByText("API key stored in the Keychain")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Replace key" })).toBeTruthy();
    expect(screen.getByLabelText("New API key")).toBeTruthy();
    expect(document.body.innerHTML).not.toContain(KEY);
    expect(JSON.stringify({ ...localStorage })).not.toContain(KEY);
    expect(JSON.stringify({ ...sessionStorage })).not.toContain(KEY);
    // Only the save command carried the key.
    const others = calls.filter((c) => c.cmd !== "save_provider_key");
    expect(JSON.stringify(others)).not.toContain(KEY);
  });

  it("replaces a stored key", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(true),
      save_provider_key: () => settings(true),
    });
    await openSettings();
    expect(screen.getByText("API key stored in the Keychain")).toBeTruthy();
    fireEvent.change(keyInput(), { target: { value: "sk-new" } });
    fireEvent.click(screen.getByRole("button", { name: "Replace key" }));
    await screen.findByText(/was saved in the Keychain/);
    expect(calls.at(-1)).toEqual({
      cmd: "save_provider_key",
      args: { provider: "openai", key: "sk-new" },
    });
  });

  it("shows why a key was not saved", async () => {
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(false),
      save_provider_key: () => {
        throw "The API key could not be saved in the Keychain (Keychain error -25293).";
      },
    });
    await openSettings();
    fireEvent.change(keyInput(), { target: { value: KEY } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe(
      "The API key was not saved. The API key could not be saved in the Keychain (Keychain error -25293).",
    );
    expect(screen.getByText("No API key stored")).toBeTruthy();
  });

  it("removes a key only after confirmation", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(true),
      remove_provider_key: () => settings(false),
    });
    await openSettings();
    fireEvent.click(screen.getByRole("button", { name: "Remove key" }));
    const confirm = screen.getByRole("region", { name: "Remove API key" });
    fireEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("region", { name: "Remove API key" })).toBeNull();
    expect(calls.some((c) => c.cmd === "remove_provider_key")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Remove key" }));
    fireEvent.click(
      within(screen.getByRole("region", { name: "Remove API key" })).getByRole("button", {
        name: "Remove",
      }),
    );
    await screen.findByText("The OpenAI API key was removed from the Keychain.");
    expect(calls.at(-1)).toEqual({ cmd: "remove_provider_key", args: { provider: "openai" } });
    expect(screen.getByText("No API key stored")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Remove key" })).toBeNull();
  });

  it("chooses a model from the provider's descriptors and shows its capabilities", async () => {
    const models = [
      model("model-a"),
      model("model-b", { structured_output: "json_object", streaming: false, tool_calling: true }),
    ];
    const chosen: AiSettings = {
      ...settings(true, models),
      selected: { provider: "openai", model: "model-b" },
    };
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(true, models),
      select_model: () => chosen,
    });
    await openSettings();
    const select = screen.getByLabelText<HTMLSelectElement>("Model");
    expect(select.value).toBe("");
    expect(screen.queryByRole("list", { name: "Model capabilities" })).toBeNull();

    fireEvent.change(select, { target: { value: "model-b" } });
    const capabilities = await screen.findByRole("list", { name: "Model capabilities" });
    expect(calls.at(-1)).toEqual({
      cmd: "select_model",
      args: { provider: "openai", model: "model-b" },
    });
    expect(screen.getByLabelText<HTMLSelectElement>("Model").value).toBe("model-b");
    const text = capabilities.textContent ?? "";
    expect(text).toContain("Context: 128,000 tokens");
    expect(text).toContain("Output: up to 16,000 tokens");
    expect(text).toContain("JSON output");
    expect(text).not.toContain("schema");
    expect(text).toContain("without streaming");
    expect(text).toContain("Can call tools");
  });

  it("tests the connection in the core without sending a key", async () => {
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(true, [model("model-a")]),
      test_provider_connection: () => ({ model: "model-a" }),
    });
    await openSettings();
    expect(screen.getByText(/It generates no text/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    const status = await screen.findByRole("status");
    expect(status.textContent).toBe(
      "The connection works: OpenAI accepted the API key and offers model-a.",
    );
    expect(calls.at(-1)).toEqual({
      cmd: "test_provider_connection",
      args: { provider: "openai" },
    });
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows why the connection test failed and allows another test", async () => {
    let attempts = 0;
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => settings(true, [model("model-a")]),
      test_provider_connection: () => {
        attempts += 1;
        if (attempts === 1) {
          throw "The connection test failed: the provider did not accept the API key.";
        }
        return { model: "model-a" };
      },
    });
    await openSettings();
    const button = screen.getByRole<HTMLButtonElement>("button", { name: "Test connection" });
    fireEvent.click(button);
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Testing…" }).disabled).toBe(true);
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe(
      "The connection test failed: the provider did not accept the API key.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    await screen.findByRole("status");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows when the settings cannot be loaded", async () => {
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => {
        throw "The Keychain could not be checked for API keys (Keychain error -25308).";
      },
    });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "AI settings" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("The settings could not be loaded.");
    expect(alert.textContent).toContain("Keychain error -25308");
    await waitFor(() => expect(screen.queryByLabelText("Provider")).toBeNull());
  });
});

const OLLAMA_MODELS = [
  model("llama3.2:latest", { context_tokens: 16384, max_output_tokens: 8192 }),
  model("qwen3:8b", { context_tokens: 8192, max_output_tokens: 4096, tool_calling: true }),
];

function localSettings(
  models: ModelInfo[] = [],
  selected: string | null = null,
  endpoint = "http://127.0.0.1:11434",
): AiSettings {
  return {
    providers: [
      settings(false).providers[0],
      {
        id: "ollama",
        name: "Ollama",
        needs_key: false,
        key_stored: false,
        lists_models: true,
        models,
        endpoint,
      },
    ],
    selected: selected ? { provider: "ollama", model: selected } : null,
  };
}

async function chooseOllama() {
  await openSettings();
  fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "ollama" } });
  await screen.findByText("Runs on this Mac · No API key needed");
}

describe("AI settings for Ollama", () => {
  it("needs no key, lists the installed models, and chooses one", async () => {
    let current = localSettings();
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => current,
      refresh_provider_models: () => {
        current = localSettings(OLLAMA_MODELS);
        return current;
      },
      select_model: (args) => {
        current = localSettings(OLLAMA_MODELS, (args as { model: string }).model);
        return current;
      },
      test_provider_connection: () => ({ model: "qwen3:8b" }),
    });
    await chooseOllama();
    expect(screen.queryByLabelText(/API key$/, { selector: "input" })).toBeNull();
    expect(screen.getByRole("heading", { level: 2, name: "Local provider" })).toBeTruthy();
    expect(screen.getByText(/often less reliable than those of cloud models/)).toBeTruthy();
    expect(screen.getByText(/No models of Ollama are listed/)).toBeTruthy();
    // Nothing to test before a model is listed.
    expect(screen.queryByRole("button", { name: "Test connection" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Refresh models" }));
    await screen.findByText("Ollama has 2 models.");
    expect(calls.filter((c) => c.cmd === "refresh_provider_models")).toEqual([
      { cmd: "refresh_provider_models", args: { provider: "ollama" } },
    ]);
    const options = within(screen.getByLabelText<HTMLSelectElement>("Model"))
      .getAllByRole("option")
      .map((o) => o.textContent);
    expect(options).toEqual(["Choose a model", "llama3.2:latest", "qwen3:8b"]);

    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "qwen3:8b" } });
    const capabilities = await screen.findByRole("list", { name: "Model capabilities" });
    expect(within(capabilities).getByText("Context: 8,192 tokens")).toBeTruthy();
    expect(within(capabilities).getByText("Can call tools")).toBeTruthy();
    expect(calls.filter((c) => c.cmd === "select_model")).toEqual([
      { cmd: "select_model", args: { provider: "ollama", model: "qwen3:8b" } },
    ]);

    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    await screen.findByText("The connection works: Ollama is running and has qwen3:8b.");
    expect(calls.some((c) => c.cmd === "save_provider_key")).toBe(false);
  });

  it("explains how to start Ollama when it is not running", async () => {
    const message =
      "The models could not be listed: the provider is not available: Ollama is not running at " +
      "http://127.0.0.1:11434; start the Ollama app or run `ollama serve`, then try again.";
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => localSettings(),
      refresh_provider_models: () => {
        throw message;
      },
    });
    await chooseOllama();
    fireEvent.click(screen.getByRole("button", { name: "Refresh models" }));
    expect((await screen.findByRole("alert")).textContent).toBe(message);
    expect(screen.getByText(/No models of Ollama are listed/)).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>("button", { name: "Refresh models" }).disabled).toBe(
      false,
    );
  });

  it("says when Ollama has no models that can answer", async () => {
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => localSettings(),
      refresh_provider_models: () => localSettings(),
    });
    await chooseOllama();
    fireEvent.click(screen.getByRole("button", { name: "Refresh models" }));
    await screen.findByText("Ollama has no models that can answer requests.");
  });

  it("keeps a chosen model that was listed before a restart", async () => {
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => localSettings([OLLAMA_MODELS[1]], "qwen3:8b"),
    });
    await openSettings();
    // The chosen model's provider is shown first.
    await screen.findByText("Runs on this Mac · No API key needed");
    expect(screen.getByLabelText<HTMLSelectElement>("Model").value).toBe("qwen3:8b");
    expect(screen.getByRole("button", { name: "Refresh models" })).toBeTruthy();
  });
});

function geminiSettings(keyStored: boolean, models: ModelInfo[] = []): AiSettings {
  return {
    providers: [
      settings(false).providers[0],
      {
        id: "gemini",
        name: "Gemini",
        needs_key: true,
        key_stored: keyStored,
        lists_models: true,
        models,
        endpoint: null,
      },
    ],
    selected: null,
  };
}

describe("AI settings for Gemini", () => {
  it("needs a key and lists the models that the key can use", async () => {
    let current = geminiSettings(false);
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => current,
      save_provider_key: () => {
        current = geminiSettings(true);
        return current;
      },
      refresh_provider_models: () => {
        current = geminiSettings(true, [
          model("gemini-test-flash", { context_tokens: 1114112, max_output_tokens: 65536 }),
        ]);
        return current;
      },
    });
    await openSettings();
    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "gemini" } });
    await screen.findByRole("heading", { level: 2, name: "Provider and API key" });
    expect(screen.getByText(/Save an API key and refresh the list/)).toBeTruthy();

    fireEvent.change(keyInput(), { target: { value: KEY } });
    fireEvent.click(screen.getByRole("button", { name: "Save key" }));
    await screen.findByText("The Gemini API key was saved in the Keychain.");
    expect(keyInput().value).toBe("");

    fireEvent.click(screen.getByRole("button", { name: "Refresh models" }));
    await screen.findByText("Gemini has 1 model.");
    // The key is sent once, to the Keychain, and not with the listing.
    expect(calls.filter((c) => c.cmd === "refresh_provider_models")).toEqual([
      { cmd: "refresh_provider_models", args: { provider: "gemini" } },
    ]);
    expect(calls.filter((c) => JSON.stringify(c.args ?? {}).includes(KEY))).toHaveLength(1);
    const options = within(screen.getByLabelText<HTMLSelectElement>("Model"))
      .getAllByRole("option")
      .map((o) => o.textContent);
    expect(options).toEqual(["Choose a model", "gemini-test-flash"]);
  });
});

describe("the address of Ollama", () => {
  it("moves Ollama to a computer in the Tailscale network and back", async () => {
    let current = localSettings();
    const calls = mockCommands({
      list_projects: () => projects,
      ai_settings: () => current,
      set_ollama_endpoint: (args) => {
        const endpoint = (args as { endpoint: string }).endpoint.trim();
        current = localSettings([], null, endpoint === "" ? "http://127.0.0.1:11434" : endpoint);
        return current;
      },
    });
    await chooseOllama();
    const field = screen.getByLabelText("Address of Ollama") as HTMLInputElement;
    expect(field.value).toBe("http://127.0.0.1:11434");
    expect((screen.getByRole("button", { name: "Save address" }) as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(field, { target: { value: "http://100.101.102.103:11434" } });
    fireEvent.click(screen.getByRole("button", { name: "Save address" }));
    expect(
      await screen.findByText(
        "Ollama is now used at http://100.101.102.103:11434. Refresh the models to see the ones installed there.",
      ),
    ).toBeTruthy();
    expect(screen.getByText("Runs on another computer · No API key needed")).toBeTruthy();
    expect(calls.find((c) => c.cmd === "set_ollama_endpoint")?.args).toEqual({
      endpoint: "http://100.101.102.103:11434",
    });

    fireEvent.click(screen.getByRole("button", { name: "Use this Mac" }));
    expect(await screen.findByText("Runs on this Mac · No API key needed")).toBeTruthy();
    expect(calls.filter((c) => c.cmd === "set_ollama_endpoint").at(-1)?.args).toEqual({ endpoint: "" });
  });

  it("shows why an address is refused", async () => {
    mockCommands({
      list_projects: () => projects,
      ai_settings: () => localSettings(),
      set_ollama_endpoint: () => {
        throw "This address cannot be used: the provider endpoint must use HTTPS, unless it is on this computer or in your Tailscale network.";
      },
    });
    await chooseOllama();
    fireEvent.change(screen.getByLabelText("Address of Ollama"), {
      target: { value: "http://192.168.1.20:11434" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save address" }));
    expect((await screen.findByRole("alert")).textContent).toContain("in your Tailscale network");
    expect(screen.getByText("Runs on this Mac · No API key needed")).toBeTruthy();
  });
});
