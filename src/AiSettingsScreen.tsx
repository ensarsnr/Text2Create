// Provider API keys and the model choice (#17, ADR-0021). A key is sent to
// the Rust core once, when it is saved, and is kept only in the macOS
// Keychain; this screen never receives it back and does not store it. The
// connection test (#18) runs in the core with the stored key. A local
// provider such as Ollama (#19) needs no key; its models are the ones the
// user installed, listed when the user asks. Ollama can also run on another
// computer of the user's Tailscale network (ADR-0026).

import { useEffect, useState } from "react";
import {
  aiSettings,
  errorMessage,
  refreshProviderModels,
  removeProviderKey,
  saveProviderKey,
  selectModel,
  setOllamaEndpoint,
  testProviderConnection,
  type AiSettings,
  type ModelInfo,
  type ProviderInfo,
} from "./api";
import { AppShell, Nav, NavItem, PageHeader } from "./AppShell";

const STRUCTURED_OUTPUT: Record<ModelInfo["structured_output"], string> = {
  none: "No structured output",
  json_object: "JSON output",
  json_schema: "JSON output that follows a schema",
};

interface Props {
  onBack: () => void;
}

export function AiSettingsScreen({ onBack }: Props) {
  const [settings, setSettings] = useState<AiSettings | null>(null);
  const [providerId, setProviderId] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    aiSettings().then(
      (result) => {
        if (!current) return;
        setSettings(result);
        setProviderId(result.selected?.provider ?? result.providers[0]?.id ?? null);
      },
      (error: unknown) => {
        if (current) setLoadError(`The settings could not be loaded. ${errorMessage(error)}`);
      },
    );
    return () => {
      current = false;
    };
  }, []);

  const provider = settings?.providers.find((p) => p.id === providerId) ?? null;

  return (
    <AppShell
      sidebar={
        <Nav label="Main">
          <NavItem icon="folder" label="Projects" onSelect={onBack} />
          <NavItem icon="settings" label="AI settings" current onSelect={() => {}} />
        </Nav>
      }
    >
        <PageHeader eyebrow="Settings" title="AI settings">
          <p className="muted">
            Choose the AI provider and model that Text2Create uses. API keys are stored in the
            macOS Keychain and are never shown again. Local models run on this Mac and need no
            key.
          </p>
        </PageHeader>
        {loadError && (
          <p role="alert" className="message error">
            {loadError}
          </p>
        )}
        {settings === null && !loadError && <p className="muted">Loading settings…</p>}
        {settings && provider && (
          <>
            <section className="panel" aria-labelledby="provider-title">
              <h2 id="provider-title">
                {provider.needs_key ? "Provider and API key" : "Local provider"}
              </h2>
              <div className="field">
                <label htmlFor="provider">Provider</label>
                <select
                  id="provider"
                  value={provider.id}
                  onChange={(event) => setProviderId(event.currentTarget.value)}
                >
                  {settings.providers.map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name}
                    </option>
                  ))}
                </select>
              </div>
              {provider.needs_key ? (
                <ProviderKey key={provider.id} provider={provider} onChanged={setSettings} />
              ) : (
                <LocalProvider key={provider.id} provider={provider} onChanged={setSettings} />
              )}
            </section>
            <ModelPanel
              key={`model-${provider.id}`}
              provider={provider}
              selected={settings.selected}
              onChanged={setSettings}
            />
          </>
        )}
    </AppShell>
  );
}

function ProviderKey({
  provider,
  onChanged,
}: {
  provider: ProviderInfo;
  onChanged: (settings: AiSettings) => void;
}) {
  // The key exists only in this input until it is saved, and is cleared
  // then. It is not kept anywhere else in the frontend.
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [testing, setTesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);

  async function save() {
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      const result = await saveProviderKey(provider.id, key);
      setKey("");
      onChanged(result);
      setDone(`The ${provider.name} API key was saved in the Keychain.`);
    } catch (e) {
      setError(`The API key was not saved. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  async function test() {
    setBusy(true);
    setTesting(true);
    setError(null);
    setDone(null);
    try {
      const result = await testProviderConnection(provider.id);
      setDone(
        `The connection works: ${provider.name} accepted the API key and offers ${result.model}.`,
      );
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
      setTesting(false);
    }
  }

  async function remove() {
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      onChanged(await removeProviderKey(provider.id));
      setConfirmRemove(false);
      setDone(`The ${provider.name} API key was removed from the Keychain.`);
    } catch (e) {
      setError(`The API key was not removed. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <p>
        <span className="tag">
          {provider.key_stored ? "API key stored in the Keychain" : "No API key stored"}
        </span>
      </p>
      <form
        className="create-form"
        noValidate
        onSubmit={(event) => {
          event.preventDefault();
          void save();
        }}
      >
        <div className="field">
          <label htmlFor="api-key">
            {provider.key_stored ? "New API key" : "API key"}
          </label>
          <input
            id="api-key"
            type="password"
            value={key}
            autoComplete="off"
            spellCheck={false}
            aria-describedby="api-key-hint"
            onChange={(event) => setKey(event.currentTarget.value)}
          />
          <span id="api-key-hint" className="hint">
            The key is saved in the macOS Keychain and cannot be shown again.
          </span>
        </div>
        <div className="actions">
          <button type="submit" className="primary" disabled={busy || key.trim() === ""}>
            {provider.key_stored ? "Replace key" : "Save key"}
          </button>
          {provider.key_stored && !confirmRemove && (
            <button type="button" onClick={() => setConfirmRemove(true)} disabled={busy}>
              Remove key
            </button>
          )}
          {provider.key_stored && (
            <button type="button" onClick={() => void test()} disabled={busy}>
              {testing ? "Testing…" : "Test connection"}
            </button>
          )}
        </div>
      </form>
      {confirmRemove && (
        <div className="plan" role="region" aria-label="Remove API key">
          <p>
            Remove the {provider.name} API key from the Keychain? Text2Create cannot use{" "}
            {provider.name} until you enter a key again.
          </p>
          <div className="actions">
            <button type="button" className="primary" onClick={() => void remove()} disabled={busy}>
              Remove
            </button>
            <button type="button" onClick={() => setConfirmRemove(false)} disabled={busy}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {provider.key_stored && (
        <p className="muted small">
          The connection test asks {provider.name} with the stored key whether it offers the chosen
          model, or its first model if none is chosen. It generates no text.
        </p>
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
    </>
  );
}

/** Ollama's address when it runs on this Mac. */
const LOCAL_ENDPOINT = "http://127.0.0.1:11434";

function LocalProvider({
  provider,
  onChanged,
}: {
  provider: ProviderInfo;
  onChanged: (settings: AiSettings) => void;
}) {
  const [testing, setTesting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const [address, setAddress] = useState(provider.endpoint ?? "");
  const [saving, setSaving] = useState(false);
  const remote = provider.endpoint !== null && provider.endpoint !== LOCAL_ENDPOINT;

  async function saveAddress(value: string) {
    setSaving(true);
    setError(null);
    setDone(null);
    try {
      const result = await setOllamaEndpoint(value);
      const saved = result.providers.find((p) => p.id === provider.id)?.endpoint ?? "";
      setAddress(saved);
      onChanged(result);
      setDone(
        saved === provider.endpoint
          ? "The address did not change."
          : `${provider.name} is now used at ${saved}. Refresh the models to see the ones installed there.`,
      );
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setSaving(false);
    }
  }

  async function test() {
    setTesting(true);
    setError(null);
    setDone(null);
    try {
      const result = await testProviderConnection(provider.id);
      setDone(`The connection works: ${provider.name} is running and has ${result.model}.`);
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setTesting(false);
    }
  }

  return (
    <>
      <p>
        <span className="tag">
          {remote ? "Runs on another computer" : "Runs on this Mac"} · No API key needed
        </span>
      </p>
      <p className="muted small">
        {remote
          ? `${provider.name} runs models on the computer at the address below, so projects are sent there and not to a cloud provider.`
          : `${provider.name} runs models on this Mac, so projects are not sent to a cloud provider.`}{" "}
        Install {provider.name} and a model yourself, for example with{" "}
        <code>ollama pull gemma3</code>, and keep {provider.name} running while you use it.
      </p>
      {provider.endpoint !== null && (
        <form
          className="field"
          onSubmit={(event) => {
            event.preventDefault();
            void saveAddress(address);
          }}
        >
          <label htmlFor="ollama-endpoint">Address of {provider.name}</label>
          <div className="inline-field">
            <input
              id="ollama-endpoint"
              type="url"
              value={address}
              placeholder={LOCAL_ENDPOINT}
              spellCheck={false}
              autoComplete="off"
              onChange={(event) => setAddress(event.currentTarget.value)}
              disabled={saving}
            />
            <button type="submit" disabled={saving || address.trim() === provider.endpoint}>
              {saving ? "Saving…" : "Save address"}
            </button>
            {remote && (
              <button type="button" onClick={() => void saveAddress("")} disabled={saving}>
                Use this Mac
              </button>
            )}
          </div>
          <p className="muted small">
            To use a computer in your Tailscale network, enter its Tailscale address, such as{" "}
            <code>http://100.101.102.103:11434</code> or{" "}
            <code>http://home-pc.your-tailnet.ts.net:11434</code>. On that computer, let{" "}
            {provider.name} listen on the network by setting <code>OLLAMA_HOST=0.0.0.0</code>{" "}
            and restarting it. Plain <code>http://</code> is accepted only for this Mac and for
            Tailscale, whose traffic is encrypted; any other address must use{" "}
            <code>https://</code>.
          </p>
        </form>
      )}
      <p className="muted small">
        Local models follow the requested answer format, but their answers are often less
        reliable than those of cloud models, and small models often miss details. Every answer is
        checked before it is used, and an unusable answer changes nothing.
      </p>
      {provider.models.length > 0 && (
        <div className="actions">
          <button type="button" onClick={() => void test()} disabled={testing}>
            {testing ? "Testing…" : "Test connection"}
          </button>
        </div>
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
    </>
  );
}

function ModelPanel({
  provider,
  selected,
  onChanged,
}: {
  provider: ProviderInfo;
  selected: AiSettings["selected"];
  onChanged: (settings: AiSettings) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<string | null>(null);
  const current = selected?.provider === provider.id ? selected.model : "";
  const model = provider.models.find((m) => m.id === current);

  async function refresh() {
    setBusy(true);
    setRefreshing(true);
    setError(null);
    setDone(null);
    try {
      const result = await refreshProviderModels(provider.id);
      onChanged(result);
      const count = result.providers.find((p) => p.id === provider.id)?.models.length ?? 0;
      setDone(
        count === 0
          ? `${provider.name} has no models that can answer requests.`
          : `${provider.name} has ${count} ${count === 1 ? "model" : "models"}.`,
      );
    } catch (e) {
      setError(errorMessage(e));
    } finally {
      setBusy(false);
      setRefreshing(false);
    }
  }

  async function choose(id: string) {
    setBusy(true);
    setError(null);
    setDone(null);
    try {
      onChanged(await selectModel(provider.id, id));
    } catch (e) {
      setError(`The model was not chosen. ${errorMessage(e)}`);
    } finally {
      setBusy(false);
    }
  }

  return (
    <section className="panel" aria-labelledby="model-title">
      <h2 id="model-title">Model choice</h2>
      {provider.models.length === 0 && provider.lists_models && (
        <p className="muted">
          {provider.needs_key
            ? `No models of ${provider.name} are listed. Save an API key and refresh the list to see the models it can use.`
            : `No models of ${provider.name} are listed. Start ${provider.name}, install a model, and refresh the list.`}
        </p>
      )}
      {provider.models.length === 0 && !provider.lists_models && (
        <p className="muted">
          No models are available for {provider.name} yet. They become available with its
          adapter.
        </p>
      )}
      {provider.models.length > 0 && (
        <div className="field">
          <label htmlFor="model">Model</label>
          <select
            id="model"
            value={current}
            disabled={busy}
            onChange={(event) => void choose(event.currentTarget.value)}
          >
            {current === "" && <option value="">Choose a model</option>}
            {provider.models.map((m) => (
              <option key={m.id} value={m.id}>
                {m.id}
              </option>
            ))}
          </select>
        </div>
      )}
      {provider.lists_models && (
        <div className="actions">
          <button type="button" onClick={() => void refresh()} disabled={busy}>
            {refreshing ? "Refreshing…" : "Refresh models"}
          </button>
        </div>
      )}
      {model && (
        <ul className="acceptance" aria-label="Model capabilities">
          <li>Context: {model.context_tokens.toLocaleString("en-US")} tokens</li>
          <li>Output: up to {model.max_output_tokens.toLocaleString("en-US")} tokens</li>
          <li>{STRUCTURED_OUTPUT[model.structured_output]}</li>
          <li>{model.streaming ? "Streams its answers" : "Answers at once, without streaming"}</li>
          <li>{model.tool_calling ? "Can call tools" : "Cannot call tools"}</li>
        </ul>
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
    </section>
  );
}
