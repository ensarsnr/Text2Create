//! Provider API keys and the choice of provider and model (#17, ADR-0021).
//!
//! Keys are written to the [`SecretStore`] (the macOS Keychain) and never
//! leave the core: no command returns one, and the settings view only says
//! whether a key is stored. The chosen model is not a secret and is kept in
//! a small JSON file in the application data directory.
//!
//! The providers are those of a [`Registry`] (ADR-0023). AI requests use the
//! chosen model through [`AiSettingsService::prepare_request`], and the
//! connection test (#18) through [`AiSettingsService::connection_test`];
//! both read the key from the Keychain each time, only to create the
//! provider's adapter in the core, and return no key.
//!
//! Ollama (#19, ADR-0026) needs no key, and its models are the ones the user
//! has installed: they are listed when the user asks
//! ([`refresh_provider_models`]) and kept in memory. The description of the
//! chosen model is saved with the choice, so that it can be used after a
//! restart without listing the models again.
//!
//! Gemini (#83, ADR-0027) lists its models in the same way, with the key
//! from the Keychain, because its model names change often.
//!
//! Ollama's address can be changed, for example to a computer at home in
//! the user's Tailscale network ([`AiSettingsService::set_ollama_endpoint`],
//! ADR-0026). It is not a secret and is saved with the model choice.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};
use text2create_ai::service::{
    AiError, AiRequest, ConnectedRequest, ConnectionCheck, KeyRequirement, ModelListing,
    ProviderRegistration, Registry,
};
use text2create_ai::{ModelDescriptor, ProviderError, StructuredOutput};
use text2create_providers::gemini::{self, Gemini};
use text2create_providers::ollama::{self, Ollama};
use text2create_providers::openai::{self, OpenAi};

use crate::secrets::{ApiKey, SecretStore, StoreFailure};

/// The file with the chosen model, in the application data directory.
pub const SETTINGS_FILE: &str = "ai-settings.json";

/// The version of [`SETTINGS_FILE`].
const SETTINGS_VERSION: u32 = 1;

/// The address of Ollama that its adapters use, shared by the registry and
/// the settings, which change it.
pub type OllamaEndpoint = Arc<RwLock<String>>;

/// The providers the application supports, with the models and adapters of
/// their adapter crates (ADR-0020, ADR-0022). Their identifiers are used in
/// commands and as the Keychain accounts. Ollama is at the returned address,
/// its default until the settings change it.
pub fn providers() -> (Registry, OllamaEndpoint) {
    let ollama = OllamaEndpoint::new(RwLock::new(ollama::ENDPOINT.to_owned()));
    let registry = providers_at(Endpoints {
        openai: openai::ENDPOINT,
        gemini: gemini::ENDPOINT,
        ollama: ollama.clone(),
    });
    (registry, ollama)
}

/// The endpoints of the providers; tests use local servers.
struct Endpoints<'a> {
    openai: &'a str,
    gemini: &'a str,
    ollama: OllamaEndpoint,
}

/// The address in `endpoint` now.
fn current(endpoint: &OllamaEndpoint) -> String {
    endpoint
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

fn providers_at(endpoints: Endpoints<'_>) -> Registry {
    let openai_endpoint = endpoints.openai;
    let ollama_endpoint = endpoints.ollama;
    let connect_at = openai_endpoint.to_owned();
    let check_at = openai_endpoint.to_owned();
    let openai = ProviderRegistration::new(
        "openai",
        "OpenAI",
        openai::models(),
        KeyRequirement::ApiKey,
        move |key| {
            let adapter = OpenAi::with_endpoint(&connect_at, key.unwrap_or_default())?;
            Ok(Box::new(adapter))
        },
    )
    .with_connection_check(move |key, model| {
        let adapter = OpenAi::with_endpoint(&check_at, key.unwrap_or_default())?;
        let model = model.to_owned();
        Ok(Box::pin(
            async move { adapter.check_connection(&model).await },
        ))
    });
    let (list_at, connect_at, check_at) = (
        endpoints.gemini.to_owned(),
        endpoints.gemini.to_owned(),
        endpoints.gemini.to_owned(),
    );
    let gemini = ProviderRegistration::listed(
        "gemini",
        "Gemini",
        KeyRequirement::ApiKey,
        move |key| {
            let adapter = Gemini::with_endpoint(&list_at, key.unwrap_or_default(), Vec::new())?;
            Ok(Box::pin(async move { adapter.list_models().await }))
        },
        move |key, model| {
            let adapter =
                Gemini::with_endpoint(&connect_at, key.unwrap_or_default(), vec![model.clone()])?;
            Ok(Box::new(adapter))
        },
    )
    .with_connection_check(move |key, model| {
        let adapter = Gemini::with_endpoint(&check_at, key.unwrap_or_default(), Vec::new())?;
        let model = model.to_owned();
        Ok(Box::pin(
            async move { adapter.check_connection(&model).await },
        ))
    });
    let (list_at, connect_at, check_at) = (
        ollama_endpoint.clone(),
        ollama_endpoint.clone(),
        ollama_endpoint,
    );
    let ollama = ProviderRegistration::listed(
        "ollama",
        "Ollama",
        KeyRequirement::None,
        move |_| {
            let adapter = Ollama::with_endpoint(&current(&list_at), Vec::new())?;
            Ok(Box::pin(async move { adapter.list_models().await }))
        },
        move |_, model| {
            let adapter = Ollama::with_endpoint(&current(&connect_at), vec![model.clone()])?;
            Ok(Box::new(adapter))
        },
    )
    .with_connection_check(move |_, model| {
        let adapter = Ollama::with_endpoint(&current(&check_at), Vec::new())?;
        let model = model.to_owned();
        Ok(Box::pin(
            async move { adapter.check_connection(&model).await },
        ))
    });
    let mut registry = Registry::new();
    for provider in [openai, gemini, ollama] {
        registry
            .register(provider)
            .expect("provider identifiers are unique");
    }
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
    /// Whether the provider needs an API key. A provider without one, such
    /// as Ollama, runs its models on this computer.
    pub needs_key: bool,
    /// Whether an API key for this provider is in the Keychain. Always
    /// false for a provider that needs none.
    pub key_stored: bool,
    /// Whether the models are listed when the user asks
    /// ([`refresh_provider_models`]) instead of being fixed.
    pub lists_models: bool,
    pub models: Vec<ModelView>,
    /// The provider's address, if the user can change it (Ollama).
    pub endpoint: Option<String>,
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
            structured_output: structured_output_name(model.structured_output),
            tool_calling: model.tool_calling,
            streaming: model.streaming,
        }
    }
}

fn structured_output_name(structured_output: StructuredOutput) -> &'static str {
    match structured_output {
        StructuredOutput::None => "none",
        StructuredOutput::JsonObject => "json_object",
        StructuredOutput::JsonSchema => "json_schema",
    }
}

/// The description of a chosen model whose provider lists its models, as
/// saved in [`SETTINGS_FILE`]. It is not a secret.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SavedModel {
    id: String,
    context_tokens: u32,
    max_output_tokens: u32,
    /// `none`, `json_object`, or `json_schema`.
    structured_output: String,
    tool_calling: bool,
    streaming: bool,
}

impl From<&ModelDescriptor> for SavedModel {
    fn from(model: &ModelDescriptor) -> Self {
        Self {
            id: model.id.clone(),
            context_tokens: model.context_tokens,
            max_output_tokens: model.max_output_tokens,
            structured_output: structured_output_name(model.structured_output).to_owned(),
            tool_calling: model.tool_calling,
            streaming: model.streaming,
        }
    }
}

impl SavedModel {
    fn descriptor(self) -> Option<ModelDescriptor> {
        let structured_output = match self.structured_output.as_str() {
            "none" => StructuredOutput::None,
            "json_object" => StructuredOutput::JsonObject,
            "json_schema" => StructuredOutput::JsonSchema,
            _ => return None,
        };
        Some(ModelDescriptor {
            id: self.id,
            context_tokens: self.context_tokens,
            max_output_tokens: self.max_output_tokens,
            structured_output,
            tool_calling: self.tool_calling,
            streaming: self.streaming,
        })
    }
}

/// A chosen model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    pub provider: String,
    pub model: String,
}

/// A successful connection test.
#[derive(Debug, Serialize, PartialEq)]
pub struct ConnectionTest {
    /// The model that the provider offers to the stored key.
    pub model: String,
}

/// The content of [`SETTINGS_FILE`].
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingsFile {
    version: u32,
    selected: Option<ModelChoice>,
    /// The description of the chosen model, if its provider lists its
    /// models.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<SavedModel>,
    /// Ollama's address, if it is not the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ollama_endpoint: Option<String>,
}

/// Provider keys and the model choice.
pub struct AiSettingsService {
    store: Box<dyn SecretStore>,
    directory: PathBuf,
    providers: Registry,
    /// Ollama's address, if the providers use one that can change.
    ollama: Option<OllamaEndpoint>,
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
    ///
    /// If the chosen model belongs to a provider that lists its models, its
    /// saved description becomes that provider's only model until the
    /// models are listed again.
    pub fn new(store: Box<dyn SecretStore>, directory: PathBuf, providers: Registry) -> Self {
        let mut service = Self {
            store,
            directory,
            providers,
            ollama: None,
        };
        if let Some(SettingsFile {
            selected: Some(choice),
            model: Some(saved),
            ..
        }) = service.read_settings()
            && saved.id == choice.model
            && let Some(descriptor) = saved.descriptor()
        {
            service
                .providers
                .set_models(&choice.provider, vec![descriptor]);
        }
        service
    }

    /// The service, with Ollama's address in `endpoint`: the saved address,
    /// if there is a valid one, is set there, and
    /// [`AiSettingsService::set_ollama_endpoint`] changes it.
    pub fn with_ollama_endpoint(mut self, endpoint: OllamaEndpoint) -> Self {
        if let Some(saved) = self
            .read_settings()
            .and_then(|f| f.ollama_endpoint)
            .and_then(|e| ollama::check_endpoint(&e).ok())
        {
            *endpoint
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = saved;
        }
        self.ollama = Some(endpoint);
        self
    }

    /// Changes Ollama's address and saves it; an empty address means the
    /// default, this computer. Plain HTTP is accepted only on this computer
    /// and in the user's Tailscale network; any other address must use
    /// HTTPS (ADR-0026). The models listed at the old address are dropped,
    /// because another computer has other models: they are listed again
    /// when the user asks.
    pub fn set_ollama_endpoint(&mut self, endpoint: &str) -> Result<AiSettingsView, String> {
        let shared = self
            .ollama
            .clone()
            .ok_or("The address of Ollama cannot be changed.")?;
        let endpoint = match endpoint.trim() {
            "" => ollama::ENDPOINT.to_owned(),
            address => ollama::check_endpoint(address)
                .map_err(|e| format!("This address cannot be used: {e}."))?,
        };
        if endpoint == current(&shared) {
            return self.view();
        }
        let mut file = self.read_settings().unwrap_or(SettingsFile {
            version: SETTINGS_VERSION,
            selected: None,
            model: None,
            ollama_endpoint: None,
        });
        file.ollama_endpoint = (endpoint != ollama::ENDPOINT).then(|| endpoint.clone());
        self.write_settings(&file)
            .map_err(|e| format!("The address could not be saved ({e})."))?;
        *shared
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = endpoint;
        self.providers.set_models("ollama", Vec::new());
        self.view()
    }

    /// The saved address of Ollama, kept when the model choice is saved.
    fn saved_ollama_endpoint(&self) -> Option<String> {
        self.read_settings()?.ollama_endpoint
    }

    /// The providers, whether a key is stored for each, and the chosen
    /// model.
    pub fn view(&self) -> Result<AiSettingsView, String> {
        let mut providers = Vec::with_capacity(self.providers.providers().len());
        for provider in self.providers.providers() {
            let needs_key = provider.key() == KeyRequirement::ApiKey;
            let key_stored = needs_key
                && self.store.contains(provider.id()).map_err(|failure| {
                    format!("The Keychain could not be checked for API keys ({failure}).")
                })?;
            providers.push(ProviderView {
                id: provider.id(),
                name: provider.name(),
                needs_key,
                key_stored,
                lists_models: provider.lists_models(),
                models: provider.models().iter().map(ModelView::from).collect(),
                endpoint: self
                    .ollama
                    .as_ref()
                    .filter(|_| provider.id() == "ollama")
                    .map(current),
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
        if provider.key() == KeyRequirement::None {
            return Err(format!("{} needs no API key.", provider.name()));
        }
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
            model: provider.lists_models().then(|| SavedModel::from(model)),
            ollama_endpoint: self.saved_ollama_endpoint(),
        };
        self.write_settings(&file)
            .map_err(|e| format!("The model choice could not be saved ({e})."))?;
        self.view()
    }

    /// Prepares a connection test of a provider: reads its key from the
    /// Keychain, which is asked every time, and chooses the model to check,
    /// the chosen one if it belongs to the provider and its first model
    /// otherwise. Afterwards the key is only in the adapter's request
    /// header. Nothing is sent until the returned check is awaited.
    pub fn connection_test(&self, provider: &str) -> Result<(ConnectionCheck, String), String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        if !provider.can_check_connection() {
            return Err("The connection to this provider cannot be tested.".to_owned());
        }
        let model = self
            .read_choice()
            .filter(|c| c.provider == provider.id() && provider.model(&c.model).is_some())
            .map(|c| c.model)
            .or_else(|| provider.models().first().map(|m| m.id.clone()))
            .ok_or_else(|| {
                if provider.lists_models() {
                    format!(
                        "No models of {} are listed yet. Refresh the list of models first.",
                        provider.name()
                    )
                } else {
                    "No models are available for this provider.".to_owned()
                }
            })?;
        let key = self.load_key(provider)?;
        let check = provider
            .check_connection(&model, key.as_ref().map(ApiKey::expose))
            .expect("the provider has a connection check");
        drop(key);
        let check = check.map_err(|e| match e {
            AiError::Provider(e) => connection_failed(&e),
            other => format!("The connection test failed: {other}."),
        })?;
        Ok((check, model))
    }

    /// Prepares a list of the models that a provider offers now. Nothing is
    /// sent until it is awaited; the result is stored with
    /// [`AiSettingsService::update_models`].
    ///
    /// A provider that needs a key, such as Gemini, lists the models with
    /// the key from the Keychain, which is read as for the connection test.
    pub fn model_listing(&self, provider: &str) -> Result<ModelListing, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        if !provider.lists_models() {
            return Err(format!(
                "The models of {} cannot be listed.",
                provider.name()
            ));
        }
        let key = self.load_key(provider)?;
        let listing = provider
            .list_models(key.as_ref().map(ApiKey::expose))
            .expect("the provider lists its models");
        drop(key);
        listing.map_err(|e| match e {
            AiError::Provider(e) => models_not_listed(&e),
            other => format!("The models could not be listed: {other}."),
        })
    }

    /// The key of a provider from the Keychain, which is asked every time,
    /// or `None` for a provider that needs no key.
    fn load_key(&self, provider: &ProviderRegistration) -> Result<Option<ApiKey>, String> {
        match provider.key() {
            KeyRequirement::ApiKey => Ok(Some(
                self.store
                    .load(provider.id())
                    .map_err(|failure| {
                        format!("The API key could not be read from the Keychain ({failure}).")
                    })?
                    .ok_or_else(|| format!("No API key is stored for {}.", provider.name()))?,
            )),
            KeyRequirement::None => Ok(None),
        }
    }

    /// Replaces the models of a provider that lists its models with the
    /// result of [`AiSettingsService::model_listing`]. If the chosen model
    /// is among them, its saved description is updated; if it is not, it
    /// is no longer chosen in the view, and requests fail until the user
    /// chooses another model.
    pub fn update_models(
        &mut self,
        provider: &str,
        models: Vec<ModelDescriptor>,
    ) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?.id();
        let choice = self.read_choice().filter(|c| c.provider == provider);
        let kept = self
            .providers
            .set_models(provider, models)
            .ok_or("The models of this provider cannot be listed.")?;
        let chosen = choice
            .as_ref()
            .and_then(|c| kept.iter().find(|m| m.id == c.model))
            .map(SavedModel::from);
        if let (Some(choice), Some(saved)) = (choice, chosen) {
            let file = SettingsFile {
                version: SETTINGS_VERSION,
                selected: Some(choice),
                model: Some(saved),
                ollama_endpoint: self.saved_ollama_endpoint(),
            };
            self.write_settings(&file)
                .map_err(|e| format!("The model choice could not be saved ({e})."))?;
        }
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

    /// The chosen model, if it is still available.
    pub fn chosen_model(&self) -> Option<ModelDescriptor> {
        let choice = self.view_choice()?;
        self.model(&choice.provider, &choice.model).cloned()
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
        self.read_settings()?.selected
    }

    /// The settings file, if it can be read and has this version.
    fn read_settings(&self) -> Option<SettingsFile> {
        let text = fs::read(self.directory.join(SETTINGS_FILE)).ok()?;
        let file: SettingsFile = serde_json::from_slice(&text).ok()?;
        (file.version == SETTINGS_VERSION).then_some(file)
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

fn models_not_listed(error: &ProviderError) -> String {
    format!("The models could not be listed: {error}.")
}

fn connection_failed(error: &ProviderError) -> String {
    format!("The connection test failed: {error}.")
}

/// Runs a prepared connection check of a model.
async fn check_connection(check: ConnectionCheck, model: String) -> Result<ConnectionTest, String> {
    check.await.map_err(|e| connection_failed(&e))?;
    Ok(ConnectionTest { model })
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

/// Changes the address of Ollama; an empty address means this computer.
/// Plain HTTP is accepted only on this computer and in the user's Tailscale
/// network.
#[tauri::command]
pub fn set_ollama_endpoint(
    state: tauri::State<'_, AiSettingsState>,
    endpoint: String,
) -> Result<AiSettingsView, String> {
    lock(&state)?.set_ollama_endpoint(&endpoint)
}

/// Lists the models that a provider offers now, such as the models installed
/// in Ollama, and returns the settings with them. The settings are not
/// locked while the provider answers.
#[tauri::command]
pub async fn refresh_provider_models(
    state: tauri::State<'_, AiSettingsState>,
    provider: String,
) -> Result<AiSettingsView, String> {
    let listing = lock(&state)?.model_listing(&provider)?;
    let models = listing.await.map_err(|e| models_not_listed(&e))?;
    lock(&state)?.update_models(&provider, models)
}

/// Tests that the provider accepts the stored key and offers the model.
/// The key is read in the core and is never returned. The settings are not
/// locked while the provider answers.
#[tauri::command]
pub async fn test_provider_connection(
    state: tauri::State<'_, AiSettingsState>,
    provider: String,
) -> Result<ConnectionTest, String> {
    let (check, model) = lock(&state)?.connection_test(&provider)?;
    check_connection(check, model).await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secrets::memory::MemoryStore;
    use text2create_providers::test_server::{Reply, TestServer};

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

    /// A shared Ollama address.
    fn shared(endpoint: &str) -> OllamaEndpoint {
        OllamaEndpoint::new(RwLock::new(endpoint.to_owned()))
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
    fn the_application_lists_openai_gemini_and_ollama() {
        let (registry, _) = providers();
        let providers = registry.providers();
        assert_eq!(providers.len(), 3);
        assert_eq!(
            (providers[0].id(), providers[0].name()),
            ("openai", "OpenAI")
        );
        assert_eq!(providers[0].key(), KeyRequirement::ApiKey);
        assert_eq!(providers[0].models(), openai::models());
        assert!(!providers[0].models().is_empty());
        assert!(providers[0].can_check_connection());
        assert!(!providers[0].lists_models());

        assert_eq!(
            (providers[1].id(), providers[1].name()),
            ("gemini", "Gemini")
        );
        assert_eq!(providers[1].key(), KeyRequirement::ApiKey);
        assert!(providers[1].models().is_empty());
        assert!(providers[1].lists_models());
        assert!(providers[1].can_check_connection());

        assert_eq!(
            (providers[2].id(), providers[2].name()),
            ("ollama", "Ollama")
        );
        assert_eq!(providers[2].key(), KeyRequirement::None);
        assert!(providers[2].models().is_empty());
        assert!(providers[2].lists_models());
        assert!(providers[2].can_check_connection());
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// The application's providers, with OpenAI at a local test server, and
    /// another provider without a connection check.
    fn openai_at(server: &TestServer) -> Registry {
        let (gemini, ollama) = (closed_port(), closed_port());
        let mut providers = providers_at(Endpoints {
            openai: server.url(),
            gemini: &gemini,
            ollama: shared(&ollama),
        });
        providers
            .register(ProviderRegistration::new(
                "other",
                "Other",
                vec![model("model-c")],
                KeyRequirement::ApiKey,
                |_| Err(ProviderError::Authentication),
            ))
            .unwrap();
        providers
    }

    /// An address on this computer where nothing listens.
    fn closed_port() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port())
    }

    fn test_connection(
        service: &AiSettingsService,
        provider: &str,
    ) -> Result<ConnectionTest, String> {
        let (check, model) = service.connection_test(provider)?;
        block_on(check_connection(check, model))
    }

    #[test]
    fn the_connection_test_uses_the_stored_key_and_the_chosen_model() {
        let dir = TempDir::new("connection");
        let model_reply =
            |id: &str| Reply::json(200, &format!(r#"{{"id":"{id}","object":"model"}}"#));
        let server = TestServer::start(vec![
            model_reply("gpt-6.3-astra"),
            model_reply("gpt-6.1-terra"),
            Reply::json(
                401,
                &format!(
                    r#"{{"error":{{"message":"Incorrect API key provided: {OTHER_KEY}","code":"invalid_api_key"}}}}"#
                ),
            ),
        ]);
        let (service, _) = service_with(&dir, openai_at(&server));

        assert_eq!(
            test_connection(&service, "openai").unwrap_err(),
            "No API key is stored for OpenAI."
        );
        service.save_key("openai", key(KEY)).unwrap();
        // Without a choice, the provider's first model is checked.
        assert_eq!(
            test_connection(&service, "openai").unwrap(),
            ConnectionTest {
                model: "gpt-6.3-astra".to_owned()
            }
        );
        service.select_model("openai", "gpt-6.1-terra").unwrap();
        let result = test_connection(&service, "openai").unwrap();
        assert_eq!(result.model, "gpt-6.1-terra");
        assert!(
            !serde_json::to_string(&result)
                .unwrap()
                .contains("KNOWN-KEY")
        );

        // A replaced key is used at once, and the provider's message about
        // it is not shown.
        service.save_key("openai", key(OTHER_KEY)).unwrap();
        let error = test_connection(&service, "openai").unwrap_err();
        assert_eq!(
            error,
            "The connection test failed: the provider did not accept the API key."
        );
        assert!(!error.contains("OTHER-KEY"));

        // A removed key is gone at once: nothing is sent.
        service.remove_key("openai").unwrap();
        assert_eq!(
            test_connection(&service, "openai").unwrap_err(),
            "No API key is stored for OpenAI."
        );

        let requests = server.requests();
        let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/v1/models/gpt-6.3-astra",
                "/v1/models/gpt-6.1-terra",
                "/v1/models/gpt-6.1-terra"
            ]
        );
        let keys: Vec<_> = requests.iter().map(|r| r.header("authorization")).collect();
        let first = format!("Bearer {KEY}");
        let second = format!("Bearer {OTHER_KEY}");
        assert_eq!(keys, [Some(&*first), Some(&*first), Some(&*second)]);
    }

    /// An AI request for the chosen OpenAI model goes through the OpenAI
    /// adapter with the stored key, which is read for each request.
    #[test]
    fn ai_requests_use_the_openai_adapter_with_the_stored_key() {
        use text2create_ai::{Cancellation, Limits, Message, OutputFormat};

        let dir = TempDir::new("openai-request");
        let completed = r#"{"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":5,"output_tokens":1}}}"#;
        let server = TestServer::start(vec![Reply::events(&[
            r#"{"type":"response.output_text.delta","delta":"ready"}"#,
            completed,
        ])]);
        let (service, _) = service_with(&dir, openai_at(&server));
        service.select_model("openai", "gpt-6-luna").unwrap();
        let request = || AiRequest {
            system: None,
            messages: vec![Message::user("Reply with the word ready.")],
            output: OutputFormat::Text,
            max_output_tokens: Some(100),
        };

        // Without a key, nothing is sent.
        let error = service.prepare_request(request()).err().unwrap();
        assert!(
            matches!(
                error,
                PrepareError::Ai(AiError::MissingKey { provider: "OpenAI" })
            ),
            "{error:?}"
        );
        service.save_key("openai", key(KEY)).unwrap();
        let connected = service.prepare_request(request()).unwrap();
        let response =
            block_on(connected.run(Limits::default(), &Cancellation::new(), |_| {})).unwrap();
        assert_eq!(
            (
                response.provider,
                response.model.as_str(),
                response.text.as_str()
            ),
            ("openai", "gpt-6-luna", "ready")
        );

        let requests = server.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "/v1/responses");
        assert_eq!(
            requests[0].header("authorization"),
            Some(&*format!("Bearer {KEY}"))
        );
        assert_eq!(requests[0].json()["model"], "gpt-6-luna");
    }

    /// A manual test against the real OpenAI API, never run in CI. It reads
    /// the key that the application saved in the login keychain and sends a
    /// connection test and three small requests, which cost a few tokens.
    /// See DEVELOPMENT.md, "Testing the OpenAI adapter".
    #[test]
    #[ignore = "needs an OpenAI API key saved by the application and network access"]
    fn openai_live_requests() {
        use text2create_ai::{
            Cancellation, ChatRequest, JsonOutput, Limits, Message, OutputFormat,
        };

        let store = crate::secrets::system_store("io.github.ensarsnr.text2create");
        let key = store
            .load("openai")
            .expect("the Keychain can be read")
            .expect("an OpenAI key is saved in the AI settings of the application");
        let adapter = OpenAi::new(key.expose()).unwrap();
        drop(key);
        let model = std::env::var("T2C_OPENAI_MODEL").unwrap_or_else(|_| "gpt-6-luna".to_owned());
        let request = |text: &str, output| ChatRequest {
            model: model.clone(),
            system: Some("Answer as briefly as possible.".to_owned()),
            messages: vec![Message::user(text)],
            output,
            max_output_tokens: 2_000,
        };
        block_on(async {
            adapter.check_connection(&model).await.unwrap();
            println!("connection test: {model} is available");

            let mut pieces = 0;
            let response = text2create_ai::run(
                &adapter,
                &request("Reply with the word ready.", OutputFormat::Text),
                Limits::default(),
                &Cancellation::new(),
                |_| pieces += 1,
            )
            .await
            .unwrap();
            println!(
                "text: {:?} in {pieces} pieces, {:?}, {:?}",
                response.text, response.finish, response.usage
            );
            assert!(!response.text.is_empty());

            #[derive(serde::Deserialize, Debug)]
            #[serde(deny_unknown_fields)]
            #[allow(dead_code)]
            struct Answer {
                capital: String,
            }
            let schema = serde_json::json!({
                "type": "object",
                "properties": { "capital": { "type": "string" } },
                "required": ["capital"],
                "additionalProperties": false,
            });
            let output = OutputFormat::Json(JsonOutput {
                name: "answer".to_owned(),
                schema,
                require_schema: true,
            });
            let response = text2create_ai::run(
                &adapter,
                &request("What is the capital of France?", output),
                Limits::default(),
                &Cancellation::new(),
                |_| {},
            )
            .await
            .unwrap();
            println!("json: {:?}", response.json::<Answer>().unwrap());

            let cancel = Cancellation::new();
            let result = text2create_ai::run(
                &adapter,
                &request(
                    "Count from 1 to 300, one number per line.",
                    OutputFormat::Text,
                ),
                Limits::default(),
                &cancel,
                |_| cancel.cancel(),
            )
            .await;
            assert_eq!(result.unwrap_err(), ProviderError::Cancelled);
            println!("cancelled after the first piece of text");
        });
    }

    #[test]
    fn connection_tests_of_unknown_providers_or_without_the_keychain_fail_clearly() {
        let dir = TempDir::new("connection-errors");
        let server = TestServer::start(Vec::new());
        let (service, store) = service_with(&dir, openai_at(&server));
        service.save_key("other", key(KEY)).unwrap();
        for provider in ["", "OpenAI", KEY] {
            assert_eq!(
                service.connection_test(provider).err().unwrap(),
                UNKNOWN_PROVIDER
            );
        }
        assert_eq!(
            service.connection_test("other").err().unwrap(),
            "The connection to this provider cannot be tested."
        );
        service.save_key("openai", key(KEY)).unwrap();
        store.0.lock().unwrap().fail = Some(-25293);
        assert_eq!(
            service.connection_test("openai").err().unwrap(),
            "The API key could not be read from the Keychain (Keychain error -25293)."
        );
        assert!(server.requests().is_empty());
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

#[cfg(test)]
mod ollama_tests {
    use super::tests::TempDir;
    use super::*;
    use crate::secrets::memory::MemoryStore;
    use serde_json::json;
    use text2create_ai::{Cancellation, Limits, Message, OutputFormat};
    use text2create_providers::test_server::{Reply, TestServer};

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn closed_port() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port())
    }

    /// The application's providers with Ollama at `endpoint`.
    fn service_at(dir: &TempDir, endpoint: &str) -> (AiSettingsService, MemoryStore) {
        let store = MemoryStore::default();
        let (openai, gemini) = (closed_port(), closed_port());
        let ollama = OllamaEndpoint::new(RwLock::new(endpoint.to_owned()));
        let providers = providers_at(Endpoints {
            openai: &openai,
            gemini: &gemini,
            ollama: ollama.clone(),
        });
        let service = AiSettingsService::new(Box::new(store.clone()), dir.0.clone(), providers)
            .with_ollama_endpoint(ollama);
        (service, store)
    }

    fn tags(names: &[&str]) -> Reply {
        let models: Vec<_> = names
            .iter()
            .map(|n| json!({ "name": n, "model": n }))
            .collect();
        Reply::json(200, &json!({ "models": models }).to_string())
    }

    fn show(context: u64) -> Reply {
        let body = json!({
            "model_info": {
                "general.architecture": "llama",
                "llama.context_length": context,
            },
            "capabilities": ["completion"],
        });
        Reply::json(200, &body.to_string())
    }

    fn refresh(service: &mut AiSettingsService) -> Result<AiSettingsView, String> {
        let listing = service.model_listing("ollama")?;
        let models = block_on(listing).map_err(|e| models_not_listed(&e))?;
        service.update_models("ollama", models)
    }

    fn ollama(view: &AiSettingsView) -> &ProviderView {
        view.providers.iter().find(|p| p.id == "ollama").unwrap()
    }

    fn model_ids(view: &AiSettingsView) -> Vec<&str> {
        ollama(view).models.iter().map(|m| m.id.as_str()).collect()
    }

    #[test]
    fn ollama_can_be_moved_to_a_computer_in_the_tailscale_network() {
        let dir = TempDir::new("ollama-address");
        let first = TestServer::start(vec![tags(&["llama3.2:latest"]), show(4_096)]);
        let home = TestServer::start(vec![tags(&["gemma3:12b"]), show(8_192)]);
        let (mut service, _) = service_at(&dir, first.url());
        assert_eq!(
            ollama(&service.view().unwrap()).endpoint.as_deref(),
            Some(first.url())
        );
        refresh(&mut service).unwrap();
        service.select_model("ollama", "llama3.2:latest").unwrap();

        // Addresses that would send prompts unencrypted are refused, and
        // nothing changes.
        for address in [
            "http://192.168.1.20:11434",
            "http://example.com",
            "ftp://100.64.0.1",
        ] {
            let error = service.set_ollama_endpoint(address).unwrap_err();
            assert!(error.starts_with("This address cannot be used:"), "{error}");
        }
        assert_eq!(model_ids(&service.view().unwrap()), ["llama3.2:latest"]);

        // A Tailscale address is saved; the models of the old address are
        // dropped until they are listed again.
        let view = service
            .set_ollama_endpoint(" http://100.101.102.103:11434/ ")
            .unwrap();
        assert_eq!(
            ollama(&view).endpoint.as_deref(),
            Some("http://100.101.102.103:11434")
        );
        assert!(model_ids(&view).is_empty());
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.0.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(file["ollama_endpoint"], "http://100.101.102.103:11434");
        // The model choice is kept in the file.
        assert_eq!(file["selected"]["model"], "llama3.2:latest");

        // Requests go to the new address (here a local test server).
        service.set_ollama_endpoint(home.url()).unwrap();
        let view = refresh(&mut service).unwrap();
        assert_eq!(model_ids(&view), ["gemma3:12b"]);
        let view = service.select_model("ollama", "gemma3:12b").unwrap();
        assert_eq!(view.selected.unwrap().model, "gemma3:12b");
        assert_eq!(home.requests().len(), 2);
        assert_eq!(first.requests().len(), 2);

        // The address is kept after a restart, also when the choice is saved.
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.0.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(file["ollama_endpoint"], home.url());
        let (mut restarted, _) = service_at(&dir, ollama::ENDPOINT);
        let view = restarted.view().unwrap();
        assert_eq!(ollama(&view).endpoint.as_deref(), Some(home.url()));
        assert_eq!(model_ids(&view), ["gemma3:12b"]);

        // An empty address goes back to this computer and is not saved.
        let view = restarted.set_ollama_endpoint("  ").unwrap();
        assert_eq!(ollama(&view).endpoint.as_deref(), Some(ollama::ENDPOINT));
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.0.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert!(file.get("ollama_endpoint").is_none(), "{file}");
    }

    #[test]
    fn other_providers_have_no_address_to_change() {
        let dir = TempDir::new("ollama-address-view");
        let (service, _) = service_at(&dir, ollama::ENDPOINT);
        let view = service.view().unwrap();
        for provider in &view.providers {
            assert_eq!(
                provider.endpoint.is_some(),
                provider.id == "ollama",
                "{}",
                provider.id
            );
        }
    }

    #[test]
    fn installed_models_are_listed_chosen_and_kept_after_a_restart() {
        let dir = TempDir::new("ollama-models");
        let server = TestServer::start(vec![
            tags(&["llama3.2:latest", "qwen3:8b"]),
            show(131_072),
            show(8_192),
            // The request after the restart.
            Reply::lines(&[
                r#"{"message":{"role":"assistant","content":"ready"},"done":false}"#,
                r#"{"done":true,"done_reason":"stop","prompt_eval_count":5,"eval_count":1}"#,
            ]),
        ]);
        let (mut service, store) = service_at(&dir, server.url());

        let view = service.view().unwrap();
        let provider = ollama(&view);
        assert!(!provider.needs_key && !provider.key_stored && provider.lists_models);
        assert!(provider.models.is_empty());

        let view = refresh(&mut service).unwrap();
        assert_eq!(model_ids(&view), ["llama3.2:latest", "qwen3:8b"]);
        assert_eq!(ollama(&view).models[0].context_tokens, 16_384);
        assert_eq!(ollama(&view).models[1].max_output_tokens, 4_096);

        let view = service.select_model("ollama", "qwen3:8b").unwrap();
        assert_eq!(view.selected.unwrap().model, "qwen3:8b");
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.0.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(file["model"]["id"], "qwen3:8b");
        assert_eq!(file["model"]["context_tokens"], 8_192);
        assert_eq!(file["model"]["structured_output"], "json_schema");

        // After a restart, the chosen model can be used without listing the
        // models again, and without a key.
        let (restarted, _) = service_at(&dir, server.url());
        let view = restarted.view().unwrap();
        assert_eq!(view.selected.as_ref().unwrap().model, "qwen3:8b");
        assert_eq!(model_ids(&view), ["qwen3:8b"]);
        let connected = restarted
            .prepare_request(AiRequest {
                system: None,
                messages: vec![Message::user("Reply with the word ready.")],
                output: OutputFormat::Text,
                max_output_tokens: Some(100),
            })
            .unwrap();
        let response =
            block_on(connected.run(Limits::default(), &Cancellation::new(), |_| {})).unwrap();
        assert_eq!(
            (response.provider, response.text.as_str()),
            ("ollama", "ready")
        );
        let requests = server.requests();
        assert_eq!(requests.len(), 4);
        assert_eq!(requests[3].path, "/v1/api/chat");
        assert_eq!(requests[3].json()["options"]["num_ctx"], 8_192);
        assert_eq!(requests[3].header("authorization"), None);
        // The Keychain was never asked.
        assert!(store.0.lock().unwrap().keys.is_empty());
    }

    #[test]
    fn listing_again_replaces_the_models_and_updates_the_choice() {
        let dir = TempDir::new("ollama-refresh");
        let server = TestServer::start(vec![
            tags(&["llama3.2:latest", "qwen3:8b"]),
            show(4_096),
            show(8_192),
            // The chosen model now has a larger context.
            tags(&["qwen3:8b"]),
            show(32_768),
            // The chosen model was removed.
            tags(&["llama3.2:latest"]),
            show(4_096),
        ]);
        let (mut service, _) = service_at(&dir, server.url());
        refresh(&mut service).unwrap();
        service.select_model("ollama", "qwen3:8b").unwrap();

        let view = refresh(&mut service).unwrap();
        assert_eq!(model_ids(&view), ["qwen3:8b"]);
        assert_eq!(view.selected.unwrap().model, "qwen3:8b");
        let file: serde_json::Value =
            serde_json::from_slice(&fs::read(dir.0.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(file["model"]["context_tokens"], 16_384);

        let view = refresh(&mut service).unwrap();
        assert_eq!(model_ids(&view), ["llama3.2:latest"]);
        assert_eq!(view.selected, None);
        assert!(matches!(
            service.prepare_request(AiRequest {
                system: None,
                messages: vec![Message::user("Hi")],
                output: OutputFormat::Text,
                max_output_tokens: None,
            }),
            Err(PrepareError::NoModelChosen)
        ));
    }

    #[test]
    fn a_stopped_ollama_is_reported_with_what_to_do() {
        let dir = TempDir::new("ollama-stopped");
        let endpoint = closed_port();
        let (mut service, _) = service_at(&dir, &endpoint);
        assert_eq!(
            refresh(&mut service).unwrap_err(),
            format!(
                "The models could not be listed: the provider is not available: Ollama is not \
                 running at {endpoint}; start the Ollama app or run `ollama serve`, then try \
                 again."
            )
        );
        // Nothing was changed.
        assert!(ollama(&service.view().unwrap()).models.is_empty());
        assert_eq!(
            service.connection_test("ollama").err().unwrap(),
            "No models of Ollama are listed yet. Refresh the list of models first."
        );
    }

    #[test]
    fn the_connection_test_checks_the_chosen_model_without_a_key() {
        let dir = TempDir::new("ollama-connection");
        let server = TestServer::start(vec![
            tags(&["llama3.2:latest", "qwen3:8b"]),
            show(4_096),
            show(8_192),
            show(8_192),
            Reply::json(404, r#"{"error":"model 'qwen3:8b' not found"}"#),
        ]);
        let (mut service, _) = service_at(&dir, server.url());
        refresh(&mut service).unwrap();
        service.select_model("ollama", "qwen3:8b").unwrap();
        let (check, model) = service.connection_test("ollama").unwrap();
        assert_eq!(model, "qwen3:8b");
        block_on(check).unwrap();
        let (check, _) = service.connection_test("ollama").unwrap();
        assert_eq!(
            connection_failed(&block_on(check).unwrap_err()),
            "The connection test failed: the model `qwen3:8b` is not available from this \
             provider."
        );
        let requests = server.requests();
        assert_eq!(requests[3].path, "/v1/api/show");
        assert_eq!(requests[3].json(), json!({ "model": "qwen3:8b" }));
    }

    #[test]
    fn keys_and_fixed_models_are_refused_where_they_do_not_apply() {
        let dir = TempDir::new("ollama-refusals");
        let (mut service, store) = service_at(&dir, &closed_port());
        let key = crate::secrets::ApiKey::parse("sk-test-KNOWN-KEY-4f9c2a7e1b".to_owned()).unwrap();
        assert_eq!(
            service.save_key("ollama", key).unwrap_err(),
            "Ollama needs no API key."
        );
        assert!(store.0.lock().unwrap().keys.is_empty());
        assert_eq!(
            service.model_listing("openai").err().unwrap(),
            "The models of OpenAI cannot be listed."
        );
        assert_eq!(
            service.model_listing("other").err().unwrap(),
            UNKNOWN_PROVIDER
        );
        assert_eq!(
            service
                .update_models(
                    "openai",
                    vec![ModelDescriptor {
                        id: "x".to_owned(),
                        context_tokens: 10,
                        max_output_tokens: 5,
                        structured_output: StructuredOutput::JsonSchema,
                        tool_calling: false,
                        streaming: true,
                    }]
                )
                .unwrap_err(),
            "The models of this provider cannot be listed."
        );
        // A model that was never listed cannot be chosen.
        assert!(service.select_model("ollama", "llama3.2:latest").is_err());
    }

    #[test]
    fn a_saved_description_that_does_not_match_the_choice_is_ignored() {
        let dir = TempDir::new("ollama-saved");
        fs::create_dir_all(&dir.0).unwrap();
        for (model, structured_output) in [("other:latest", "json_schema"), ("qwen3:8b", "xml")] {
            let file = json!({
                "version": 1,
                "selected": { "provider": "ollama", "model": "qwen3:8b" },
                "model": {
                    "id": model, "context_tokens": 8192, "max_output_tokens": 4096,
                    "structured_output": structured_output, "tool_calling": false,
                    "streaming": true,
                },
            });
            fs::write(dir.0.join(SETTINGS_FILE), file.to_string()).unwrap();
            let (service, _) = service_at(&dir, &closed_port());
            let view = service.view().unwrap();
            assert_eq!(view.selected, None, "{model}");
            assert!(ollama(&view).models.is_empty());
        }
        // A file of an earlier version, without a description, still works
        // for OpenAI.
        fs::write(
            dir.0.join(SETTINGS_FILE),
            r#"{"version":1,"selected":{"provider":"openai","model":"gpt-6-luna"}}"#,
        )
        .unwrap();
        let (service, _) = service_at(&dir, &closed_port());
        assert_eq!(
            service.view().unwrap().selected.unwrap().model,
            "gpt-6-luna"
        );
    }
}

#[cfg(test)]
mod gemini_tests {
    use super::tests::TempDir;
    use super::*;
    use crate::secrets::memory::MemoryStore;
    use serde_json::json;
    use text2create_ai::{Cancellation, Limits, Message, OutputFormat};
    use text2create_providers::test_server::{Reply, TestServer};

    const KEY: &str = "AIza-test-KNOWN-KEY-4f9c2a7e1b";

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn closed_port() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port())
    }

    /// The application's providers with Gemini at `endpoint`.
    fn service_at(dir: &TempDir, endpoint: &str) -> (AiSettingsService, MemoryStore) {
        let store = MemoryStore::default();
        (service_with(dir, endpoint, &store), store)
    }

    fn service_with(dir: &TempDir, endpoint: &str, store: &MemoryStore) -> AiSettingsService {
        let (openai, ollama) = (closed_port(), closed_port());
        let providers = providers_at(Endpoints {
            openai: &openai,
            gemini: endpoint,
            ollama: OllamaEndpoint::new(RwLock::new(ollama.clone())),
        });
        AiSettingsService::new(Box::new(store.clone()), dir.0.clone(), providers)
    }

    fn key() -> ApiKey {
        ApiKey::parse(KEY.to_owned()).unwrap()
    }

    fn model_list(names: &[&str]) -> Reply {
        let models: Vec<_> = names
            .iter()
            .map(|n| {
                json!({
                    "name": format!("models/{n}"),
                    "inputTokenLimit": 1_048_576,
                    "outputTokenLimit": 65_536,
                    "supportedGenerationMethods": ["generateContent", "countTokens"],
                })
            })
            .collect();
        Reply::json(200, &json!({ "models": models }).to_string())
    }

    fn refresh(service: &mut AiSettingsService) -> Result<AiSettingsView, String> {
        let listing = service.model_listing("gemini")?;
        let models = block_on(listing).map_err(|e| models_not_listed(&e))?;
        service.update_models("gemini", models)
    }

    fn gemini(view: &AiSettingsView) -> &ProviderView {
        view.providers.iter().find(|p| p.id == "gemini").unwrap()
    }

    #[test]
    fn gemini_models_are_listed_with_the_stored_key_and_used() {
        let dir = TempDir::new("gemini-models");
        let server = TestServer::start(vec![
            model_list(&[
                "gemini-test-flash",
                "gemini-test-embedding",
                "gemini-test-pro",
            ]),
            Reply::json(
                200,
                &json!({ "name": "models/gemini-test-pro" }).to_string(),
            ),
            Reply::events(&[
                r#"{"candidates":[{"content":{"parts":[{"text":"ready"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":5,"candidatesTokenCount":1}}"#,
            ]),
        ]);
        let (mut service, store) = service_at(&dir, server.url());

        let view = service.view().unwrap();
        let provider = gemini(&view);
        assert!(provider.needs_key && !provider.key_stored && provider.lists_models);
        assert!(provider.models.is_empty());

        // Without a key, nothing is sent.
        assert_eq!(
            refresh(&mut service).unwrap_err(),
            "No API key is stored for Gemini."
        );
        assert!(server.requests().is_empty());

        service.save_key("gemini", key()).unwrap();
        let view = refresh(&mut service).unwrap();
        let ids: Vec<&str> = gemini(&view).models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["gemini-test-flash", "gemini-test-pro"]);
        assert_eq!(gemini(&view).models[0].max_output_tokens, 65_536);

        service.select_model("gemini", "gemini-test-pro").unwrap();
        let (check, model) = service.connection_test("gemini").unwrap();
        assert_eq!(model, "gemini-test-pro");
        block_on(check_connection(check, model)).unwrap();

        // After a restart, the chosen model is used without listing again.
        let restarted = service_with(&dir, server.url(), &store);
        let connected = restarted
            .prepare_request(AiRequest {
                system: None,
                messages: vec![Message::user("Reply with the word ready.")],
                output: OutputFormat::Text,
                max_output_tokens: Some(100),
            })
            .unwrap();
        let response =
            block_on(connected.run(Limits::default(), &Cancellation::new(), |_| {})).unwrap();
        assert_eq!(
            (response.provider, response.text.as_str()),
            ("gemini", "ready")
        );

        let requests = server.requests();
        let paths: Vec<&str> = requests.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "/v1/models?pageSize=1000",
                "/v1/models/gemini-test-pro",
                "/v1/models/gemini-test-pro:streamGenerateContent?alt=sse",
            ]
        );
        for request in &requests {
            assert_eq!(request.header("x-goog-api-key"), Some(KEY));
            assert!(!request.path.contains(KEY));
        }
    }

    #[test]
    fn a_rejected_gemini_key_is_reported_without_the_key() {
        let dir = TempDir::new("gemini-rejected");
        let body = json!({
            "error": {
                "code": 400,
                "message": format!("API key not valid: {KEY}"),
                "status": "INVALID_ARGUMENT",
                "details": [{ "reason": "API_KEY_INVALID" }],
            }
        });
        let server = TestServer::start(vec![Reply::json(400, &body.to_string())]);
        let (mut service, _) = service_at(&dir, server.url());
        service.save_key("gemini", key()).unwrap();
        let error = refresh(&mut service).unwrap_err();
        assert!(
            error.starts_with("The models could not be listed: "),
            "{error}"
        );
        assert!(
            !error.contains(KEY) && !error.contains("not valid"),
            "{error}"
        );
        assert!(gemini(&service.view().unwrap()).models.is_empty());
    }

    /// A manual test against the real Gemini API, never run in CI. It reads
    /// the key that the application saved in the login keychain, lists the
    /// models, and sends a connection test and three small requests, which
    /// cost a few tokens. See DEVELOPMENT.md, "Testing the Gemini adapter".
    #[test]
    #[ignore = "needs a Gemini API key saved by the application and network access"]
    fn gemini_live_requests() {
        use text2create_ai::{ChatRequest, JsonOutput};
        use text2create_providers::gemini::Gemini;

        let store = crate::secrets::system_store("io.github.ensarsnr.text2create");
        let key = store
            .load("gemini")
            .expect("the Keychain can be read")
            .expect("a Gemini key is saved in the AI settings of the application");
        block_on(async {
            let lister = Gemini::new(key.expose(), Vec::new()).unwrap();
            let models = lister.list_models().await.unwrap();
            let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
            println!("models: {ids:?}");
            let model = match std::env::var("T2C_GEMINI_MODEL") {
                Ok(id) => models
                    .iter()
                    .find(|m| m.id == id)
                    .expect("T2C_GEMINI_MODEL is one of the listed models")
                    .clone(),
                Err(_) => models
                    .iter()
                    .find(|m| m.id.contains("flash"))
                    .or(models.first())
                    .expect("the key can use a Gemini model")
                    .clone(),
            };
            lister.check_connection(&model.id).await.unwrap();
            println!("connection test: {} is available ({model:?})", model.id);

            let adapter = Gemini::new(key.expose(), vec![model.clone()]).unwrap();
            let request = |text: &str, output| ChatRequest {
                model: model.id.clone(),
                system: Some("Answer as briefly as possible.".to_owned()),
                messages: vec![Message::user(text)],
                output,
                max_output_tokens: 2_000,
            };
            let mut pieces = 0;
            let response = text2create_ai::run(
                &adapter,
                &request("Reply with the word ready.", OutputFormat::Text),
                Limits::default(),
                &Cancellation::new(),
                |_| pieces += 1,
            )
            .await
            .unwrap();
            println!(
                "text: {:?} in {pieces} pieces, {:?}, {:?}",
                response.text, response.finish, response.usage
            );
            assert!(!response.text.is_empty());

            #[derive(serde::Deserialize, Debug)]
            #[serde(deny_unknown_fields)]
            #[allow(dead_code)]
            struct Answer {
                capital: String,
            }
            let output = OutputFormat::Json(JsonOutput {
                name: "answer".to_owned(),
                schema: json!({
                    "type": "object",
                    "properties": { "capital": { "type": "string" } },
                    "required": ["capital"],
                    "additionalProperties": false,
                }),
                require_schema: true,
            });
            let response = text2create_ai::run(
                &adapter,
                &request("What is the capital of France?", output),
                Limits::default(),
                &Cancellation::new(),
                |_| {},
            )
            .await
            .unwrap();
            println!("json: {:?}", response.json::<Answer>().unwrap());

            let cancel = Cancellation::new();
            let result = text2create_ai::run(
                &adapter,
                &request(
                    "Count from 1 to 300, one number per line.",
                    OutputFormat::Text,
                ),
                Limits::default(),
                &cancel,
                |_| cancel.cancel(),
            )
            .await;
            assert_eq!(result.unwrap_err(), ProviderError::Cancelled);
            println!("cancelled after the first piece of text");
        });
        drop(key);
    }
}
