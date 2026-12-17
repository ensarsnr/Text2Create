//! Provider API keys and the choice of provider and model (#17, ADR-0021).
//!
//! Keys are written to the [`SecretStore`] (the macOS Keychain) and never
//! leave the core: no command returns one, and the settings view only says
//! whether a key is stored. The chosen model is not a secret and is kept in
//! a small JSON file in the application data directory.
//!
//! The providers are those of a [`Registry`] (ADR-0023). AI requests use the
//! chosen model through [`AiSettingsService::prepare_request`], which reads
//! the key only to create the provider's adapter.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use text2create_ai::service::{
    AiError, AiRequest, ConnectedRequest, KeyRequirement, ProviderRegistration, Registry,
};
use text2create_ai::{ModelDescriptor, ProviderError, StructuredOutput};

use crate::secrets::{ApiKey, SecretStore, StoreFailure};

/// The file with the chosen model, in the application data directory.
pub const SETTINGS_FILE: &str = "ai-settings.json";

/// The version of [`SETTINGS_FILE`].
const SETTINGS_VERSION: u32 = 1;

/// The providers the application supports. Their identifiers are used in
/// commands and as the Keychain accounts.
///
/// Model descriptors and adapters belong to the provider adapters
/// (ADR-0020). The OpenAI adapter (#18) is not part of this build, so OpenAI
/// lists no models and cannot be connected; no model data is assumed here.
pub fn providers() -> Registry {
    let mut registry = Registry::new();
    registry
        .register(ProviderRegistration::new(
            "openai",
            "OpenAI",
            Vec::new(),
            KeyRequirement::ApiKey,
            |_| {
                Err(ProviderError::Unavailable {
                    reason: "its adapter is not part of this version".to_owned(),
                })
            },
        ))
        .expect("provider identifiers are unique");
    registry
}

/// The settings shown to the frontend. They never contain a key.
#[derive(Debug, Serialize, PartialEq)]
pub struct AiSettingsView {
    pub providers: Vec<ProviderView>,
    /// The chosen model, if it is still available.
    pub selected: Option<ModelChoice>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct ProviderView {
    pub id: &'static str,
    pub name: &'static str,
    /// Whether an API key for this provider is in the Keychain.
    pub key_stored: bool,
    pub models: Vec<ModelView>,
}

/// A model descriptor for the frontend.
#[derive(Debug, Serialize, PartialEq)]
pub struct ModelView {
    pub id: String,
    pub context_tokens: u32,
    pub max_output_tokens: u32,
    /// `none`, `json_object`, or `json_schema`.
    pub structured_output: &'static str,
    pub tool_calling: bool,
    pub streaming: bool,
}

impl From<&ModelDescriptor> for ModelView {
    fn from(model: &ModelDescriptor) -> Self {
        Self {
            id: model.id.clone(),
            context_tokens: model.context_tokens,
            max_output_tokens: model.max_output_tokens,
            structured_output: match model.structured_output {
                StructuredOutput::None => "none",
                StructuredOutput::JsonObject => "json_object",
                StructuredOutput::JsonSchema => "json_schema",
            },
            tool_calling: model.tool_calling,
            streaming: model.streaming,
        }
    }
}

/// A chosen model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    pub provider: String,
    pub model: String,
}

/// The content of [`SETTINGS_FILE`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    version: u32,
    selected: Option<ModelChoice>,
}

/// Provider keys and the model choice.
pub struct AiSettingsService {
    store: Box<dyn SecretStore>,
    directory: PathBuf,
    providers: Registry,
}

/// Why an AI request could not be prepared.
#[derive(Debug)]
pub enum PrepareError {
    /// No model is chosen, or the chosen one is no longer available.
    NoModelChosen,
    /// The key could not be read from the Keychain.
    KeyStore(StoreFailure),
    /// The request or the provider failed.
    Ai(AiError),
}

const UNKNOWN_PROVIDER: &str = "This provider is not supported.";

impl AiSettingsService {
    /// A service that stores keys in `store` and the model choice in
    /// `directory`.
    pub fn new(store: Box<dyn SecretStore>, directory: PathBuf, providers: Registry) -> Self {
        Self {
            store,
            directory,
            providers,
        }
    }

    /// The providers, whether a key is stored for each, and the chosen
    /// model.
    pub fn view(&self) -> Result<AiSettingsView, String> {
        let mut providers = Vec::with_capacity(self.providers.providers().len());
        for provider in self.providers.providers() {
            let key_stored = self.store.contains(provider.id()).map_err(|failure| {
                format!("The Keychain could not be checked for API keys ({failure}).")
            })?;
            providers.push(ProviderView {
                id: provider.id(),
                name: provider.name(),
                key_stored,
                models: provider.models().iter().map(ModelView::from).collect(),
            });
        }
        let selected = self.view_choice();
        Ok(AiSettingsView {
            providers,
            selected,
        })
    }

    /// Saves the key of a provider in the Keychain, replacing a stored one.
    pub fn save_key(&self, provider: &str, key: ApiKey) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        self.store.save(provider.id(), &key).map_err(|failure| {
            format!("The API key could not be saved in the Keychain ({failure}).")
        })?;
        drop(key);
        self.view()
    }

    /// Removes the key of a provider from the Keychain. Removing a key that
    /// is not stored is not an error.
    pub fn remove_key(&self, provider: &str) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        self.store.delete(provider.id()).map_err(|failure| {
            format!("The API key could not be removed from the Keychain ({failure}).")
        })?;
        self.view()
    }

    /// Chooses a model of a provider.
    pub fn select_model(&self, provider: &str, model: &str) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        let model = self
            .model(provider.id(), model)
            .ok_or("This model is not available from the provider.")?;
        let file = SettingsFile {
            version: SETTINGS_VERSION,
            selected: Some(ModelChoice {
                provider: provider.id().to_owned(),
                model: model.id.clone(),
            }),
        };
        self.write_settings(&file)
            .map_err(|e| format!("The model choice could not be saved ({e})."))?;
        self.view()
    }

    /// Prepares a request for the chosen model and creates the adapter of
    /// its provider.
    ///
    /// The request is validated before the Keychain is asked for the key,
    /// and the key is dropped as soon as the adapter has it. Nothing is sent
    /// until the returned request runs.
    pub fn prepare_request(&self, request: AiRequest) -> Result<ConnectedRequest, PrepareError> {
        let choice = self.view_choice().ok_or(PrepareError::NoModelChosen)?;
        let prepared = self
            .providers
            .prepare(&choice.provider, &choice.model, request)
            .map_err(PrepareError::Ai)?;
        let key = if prepared.needs_key() {
            self.store
                .load(prepared.provider())
                .map_err(PrepareError::KeyStore)?
        } else {
            None
        };
        let connected = prepared.connect(key.as_ref().map(ApiKey::expose));
        drop(key);
        connected.map_err(PrepareError::Ai)
    }

    /// The saved choice, if its model is still available.
    fn view_choice(&self) -> Option<ModelChoice> {
        self.read_choice()
            .filter(|choice| self.model(&choice.provider, &choice.model).is_some())
    }

    fn provider(&self, id: &str) -> Option<&ProviderRegistration> {
        self.providers.provider(id)
    }

    fn model(&self, provider: &str, model: &str) -> Option<&ModelDescriptor> {
        self.provider(provider)?.model(model)
    }

    /// The saved choice. A missing, unreadable, or invalid file means that
    /// no model is chosen; it is replaced when the user chooses one.
    fn read_choice(&self) -> Option<ModelChoice> {
        let text = fs::read(self.directory.join(SETTINGS_FILE)).ok()?;
        let file: SettingsFile = serde_json::from_slice(&text).ok()?;
        (file.version == SETTINGS_VERSION)
            .then_some(file.selected)
            .flatten()
    }

    /// Replaces the settings file: written next to it, then renamed over it.
    fn write_settings(&self, file: &SettingsFile) -> io::Result<()> {
        fs::create_dir_all(&self.directory)?;
        let json = serde_json::to_vec_pretty(file).map_err(io::Error::other)?;
        let staged = self.directory.join(format!("{SETTINGS_FILE}.new"));
        fs::write(&staged, json)?;
        fs::rename(&staged, self.directory.join(SETTINGS_FILE))
    }
}

/// The managed state of the settings commands.
pub type AiSettingsState = Mutex<AiSettingsService>;

fn lock(state: &AiSettingsState) -> Result<std::sync::MutexGuard<'_, AiSettingsService>, String> {
    state
        .lock()
        .map_err(|_| "The settings are unavailable.".to_owned())
}

#[tauri::command]
pub fn ai_settings(state: tauri::State<'_, AiSettingsState>) -> Result<AiSettingsView, String> {
    lock(&state)?.view()
}

/// Saves a provider's API key in the Keychain. The key is checked and moved
/// into an [`ApiKey`] before anything else, so it is cleared on every path,
/// and it is never returned.
#[tauri::command]
pub fn save_provider_key(
    state: tauri::State<'_, AiSettingsState>,
    provider: String,
    key: String,
) -> Result<AiSettingsView, String> {
    let key = ApiKey::parse(key).map_err(|e| e.to_string())?;
    lock(&state)?.save_key(&provider, key)
}

#[tauri::command]
pub fn remove_provider_key(
    state: tauri::State<'_, AiSettingsState>,
    provider: String,
) -> Result<AiSettingsView, String> {
    lock(&state)?.remove_key(&provider)
}

#[tauri::command]
pub fn select_model(
    state: tauri::State<'_, AiSettingsState>,
    provider: String,
    model: String,
) -> Result<AiSettingsView, String> {
    lock(&state)?.select_model(&provider, &model)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secrets::memory::MemoryStore;

    const KEY: &str = "sk-test-KNOWN-KEY-4f9c2a7e1b";
    const OTHER_KEY: &str = "sk-test-OTHER-KEY-8d3e6f0a5c";

    pub(crate) struct TempDir(pub(crate) PathBuf);

    impl TempDir {
        pub(crate) fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "t2c-ai-settings-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = fs::remove_dir_all(&path);
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn model(id: &str) -> ModelDescriptor {
        ModelDescriptor {
            id: id.to_owned(),
            context_tokens: 128_000,
            max_output_tokens: 16_000,
            structured_output: StructuredOutput::JsonSchema,
            tool_calling: true,
            streaming: true,
        }
    }

    /// Registers providers that cannot be connected; the settings never
    /// connect them.
    fn registry(entries: &[(&'static str, &'static str, &[&str])]) -> Registry {
        let mut registry = Registry::new();
        for &(id, name, models) in entries {
            let models = models.iter().map(|m| model(m)).collect();
            registry
                .register(ProviderRegistration::new(
                    id,
                    name,
                    models,
                    KeyRequirement::ApiKey,
                    |_| Err(ProviderError::Authentication),
                ))
                .unwrap();
        }
        registry
    }

    const OPENAI: (&str, &str, &[&str]) = ("openai", "OpenAI", &["model-a", "model-b"]);
    const OTHER: (&str, &str, &[&str]) = ("other", "Other", &["model-c"]);

    fn test_providers() -> Registry {
        registry(&[OPENAI, OTHER])
    }

    fn service(dir: &TempDir) -> (AiSettingsService, MemoryStore) {
        let store = MemoryStore::default();
        let service =
            AiSettingsService::new(Box::new(store.clone()), dir.0.clone(), test_providers());
        (service, store)
    }

    fn key(text: &str) -> ApiKey {
        ApiKey::parse(text.to_owned()).unwrap()
    }

    fn stored(view: &AiSettingsView) -> Vec<(&str, bool)> {
        view.providers
            .iter()
            .map(|p| (p.id, p.key_stored))
            .collect()
    }

    #[test]
    fn keys_are_saved_replaced_and_removed_in_the_store() {
        let dir = TempDir::new("keys");
        let (service, store) = service(&dir);
        assert_eq!(
            stored(&service.view().unwrap()),
            [("openai", false), ("other", false)]
        );

        let view = service.save_key("openai", key(KEY)).unwrap();
        assert_eq!(stored(&view), [("openai", true), ("other", false)]);
        let loaded = store.load("openai").unwrap().unwrap();
        assert_eq!(loaded.expose(), KEY.as_bytes());

        service.save_key("openai", key(OTHER_KEY)).unwrap();
        assert_eq!(
            store.load("openai").unwrap().unwrap().expose(),
            OTHER_KEY.as_bytes()
        );
        assert_eq!(store.0.lock().unwrap().keys.len(), 1);

        // Removal takes effect at once: nothing is cached.
        let view = service.remove_key("openai").unwrap();
        assert_eq!(stored(&view), [("openai", false), ("other", false)]);
        assert!(store.load("openai").unwrap().is_none());
        assert!(!store.contains("openai").unwrap());
        // Removing again is not an error.
        service.remove_key("openai").unwrap();
    }

    #[test]
    fn unknown_providers_are_refused() {
        let dir = TempDir::new("unknown");
        let (service, store) = service(&dir);
        for provider in ["", "OpenAI", "openai ", "../openai", "ollama"] {
            assert_eq!(
                service.save_key(provider, key(KEY)).unwrap_err(),
                UNKNOWN_PROVIDER
            );
            assert_eq!(service.remove_key(provider).unwrap_err(), UNKNOWN_PROVIDER);
            assert_eq!(
                service.select_model(provider, "model-a").unwrap_err(),
                UNKNOWN_PROVIDER
            );
        }
        assert!(store.0.lock().unwrap().keys.is_empty());
    }

    #[test]
    fn keychain_failures_are_reported_without_the_key() {
        let dir = TempDir::new("failures");
        let (service, store) = service(&dir);
        service.save_key("openai", key(KEY)).unwrap();
        store.0.lock().unwrap().fail = Some(-25293);

        let error = service.save_key("openai", key(OTHER_KEY)).unwrap_err();
        assert_eq!(
            error,
            "The API key could not be saved in the Keychain (Keychain error -25293)."
        );
        let error = service.remove_key("openai").unwrap_err();
        assert!(
            error.starts_with("The API key could not be removed"),
            "{error}"
        );
        let error = service.view().unwrap_err();
        assert!(
            error.starts_with("The Keychain could not be checked"),
            "{error}"
        );

        // The stored key is unchanged, and still there after the failures.
        store.0.lock().unwrap().fail = None;
        assert_eq!(
            store.load("openai").unwrap().unwrap().expose(),
            KEY.as_bytes()
        );
    }

    #[test]
    fn a_model_of_a_provider_can_be_chosen_and_is_kept() {
        let dir = TempDir::new("models");
        let (service, _) = service(&dir);
        assert_eq!(service.view().unwrap().selected, None);

        let view = service.select_model("openai", "model-b").unwrap();
        let choice = ModelChoice {
            provider: "openai".to_owned(),
            model: "model-b".to_owned(),
        };
        assert_eq!(view.selected, Some(choice.clone()));
        assert_eq!(view.providers[0].models.len(), 2);
        assert_eq!(view.providers[0].models[1].structured_output, "json_schema");
        // A new service, as after a restart, reads the choice.
        let (restarted, _) = service_with(&dir, test_providers());
        assert_eq!(restarted.view().unwrap().selected, Some(choice));

        // Models of another provider, and unknown models, are refused.
        for (provider, model) in [("openai", "model-c"), ("openai", "MODEL-A"), ("openai", "")] {
            assert!(service.select_model(provider, model).is_err());
        }
        assert_eq!(service.view().unwrap().selected.unwrap().model, "model-b");
    }

    fn service_with(dir: &TempDir, providers: Registry) -> (AiSettingsService, MemoryStore) {
        let store = MemoryStore::default();
        let service = AiSettingsService::new(Box::new(store.clone()), dir.0.clone(), providers);
        (service, store)
    }

    #[test]
    fn a_choice_that_is_no_longer_available_or_unreadable_is_ignored() {
        let dir = TempDir::new("stale");
        let (service, _) = service(&dir);
        service.select_model("other", "model-c").unwrap();
        let (without_other, _) = service_with(&dir, registry(&[OPENAI]));
        assert_eq!(without_other.view().unwrap().selected, None);

        for content in [
            "not json",
            "{\"version\":2,\"selected\":null}",
            "{\"version\":1}",
        ] {
            fs::write(dir.0.join(SETTINGS_FILE), content).unwrap();
            assert_eq!(service.view().unwrap().selected, None, "{content}");
        }
        // Choosing again replaces the unreadable file.
        service.select_model("openai", "model-a").unwrap();
        assert_eq!(service.view().unwrap().selected.unwrap().model, "model-a");
    }

    #[test]
    fn the_application_lists_openai_without_assumed_models() {
        let registry = providers();
        let providers = registry.providers();
        assert_eq!(providers.len(), 1);
        assert_eq!(
            (providers[0].id(), providers[0].name()),
            ("openai", "OpenAI")
        );
        assert_eq!(providers[0].key(), KeyRequirement::ApiKey);
        assert!(providers[0].models().is_empty());
    }

    /// The test key appears in no result, error, or file of any operation.
    /// The application has no logging yet; this covers everything that
    /// leaves the core.
    #[test]
    fn no_output_or_file_contains_the_key() {
        let dir = TempDir::new("leaks");
        let (service, store) = service(&dir);
        let mut outputs: Vec<String> = Vec::new();
        let mut record = |result: Result<AiSettingsView, String>| {
            outputs.push(match result {
                Ok(view) => serde_json::to_string(&view).unwrap(),
                Err(error) => error,
            });
        };

        record(service.save_key("openai", key(KEY)));
        record(service.save_key(KEY, key(KEY)));
        record(service.remove_key(KEY));
        record(service.select_model("openai", KEY));
        record(service.select_model(KEY, "model-a"));
        record(service.select_model("openai", "model-a"));
        record(service.view());
        store.0.lock().unwrap().fail = Some(-25308);
        record(service.save_key("openai", key(KEY)));
        record(service.remove_key("openai"));
        record(service.view());
        for input in [
            format!("{KEY} {KEY}"),
            format!("{KEY}\u{e9}"),
            KEY.repeat(40),
        ] {
            outputs.push(ApiKey::parse(input).unwrap_err().to_string());
        }
        outputs.push(format!("{:?}", key(KEY)));

        assert_eq!(outputs.len(), 14);
        for output in &outputs {
            assert!(!output.contains(KEY), "{output}");
            assert!(!output.contains("KNOWN-KEY"), "{output}");
        }
        for entry in fs::read_dir(&dir.0).unwrap() {
            let content = fs::read(entry.unwrap().path()).unwrap();
            let text = String::from_utf8_lossy(&content);
            assert!(!text.contains("KNOWN-KEY"), "{text}");
        }
        // Only the model choice is written to disk.
        let names: Vec<_> = fs::read_dir(&dir.0)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, [SETTINGS_FILE]);
    }
}
