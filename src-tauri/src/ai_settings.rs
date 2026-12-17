//! Provider API keys and the choice of provider and model (#17, ADR-0021).
//!
//! Keys are written to the [`SecretStore`] (the macOS Keychain) and never
//! leave the core: no command returns one, and the settings view only says
//! whether a key is stored. The chosen model is not a secret and is kept in
//! a small JSON file in the application data directory.
//!
//! The connection test (#18) reads the key from the Keychain each time,
//! gives it to the provider's adapter in the core, and returns only the
//! model it checked.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use text2create_ai::{ModelDescriptor, ProviderError, StructuredOutput};
use text2create_providers::openai::{self, OpenAi};

use crate::secrets::{ApiKey, SecretStore};

/// The file with the chosen model, in the application data directory.
pub const SETTINGS_FILE: &str = "ai-settings.json";

/// The version of [`SETTINGS_FILE`].
const SETTINGS_VERSION: u32 = 1;

/// A provider the application supports.
pub struct ProviderEntry {
    /// The identifier used in commands and as the Keychain account.
    pub id: &'static str,
    /// The name shown to the user.
    pub name: &'static str,
    /// The base URL of the provider's API.
    pub endpoint: String,
    /// The models that can be chosen, as described by the provider's
    /// adapter.
    pub models: Vec<ModelDescriptor>,
}

/// The providers whose keys can be stored, with the models that their
/// adapters describe (ADR-0020, ADR-0022).
pub fn providers() -> Vec<ProviderEntry> {
    vec![ProviderEntry {
        id: "openai",
        name: "OpenAI",
        endpoint: openai::ENDPOINT.to_owned(),
        models: openai::models(),
    }]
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
}

/// Provider keys and the model choice.
pub struct AiSettingsService {
    store: Box<dyn SecretStore>,
    directory: PathBuf,
    providers: Vec<ProviderEntry>,
}

const UNKNOWN_PROVIDER: &str = "This provider is not supported.";

impl AiSettingsService {
    /// A service that stores keys in `store` and the model choice in
    /// `directory`.
    pub fn new(
        store: Box<dyn SecretStore>,
        directory: PathBuf,
        providers: Vec<ProviderEntry>,
    ) -> Self {
        Self {
            store,
            directory,
            providers,
        }
    }

    /// The providers, whether a key is stored for each, and the chosen
    /// model.
    pub fn view(&self) -> Result<AiSettingsView, String> {
        let mut providers = Vec::with_capacity(self.providers.len());
        for provider in &self.providers {
            let key_stored = self.store.contains(provider.id).map_err(|failure| {
                format!("The Keychain could not be checked for API keys ({failure}).")
            })?;
            providers.push(ProviderView {
                id: provider.id,
                name: provider.name,
                key_stored,
                models: provider.models.iter().map(ModelView::from).collect(),
            });
        }
        let selected = self
            .read_choice()
            .filter(|choice| self.model(&choice.provider, &choice.model).is_some());
        Ok(AiSettingsView {
            providers,
            selected,
        })
    }

    /// Saves the key of a provider in the Keychain, replacing a stored one.
    pub fn save_key(&self, provider: &str, key: ApiKey) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        self.store.save(provider.id, &key).map_err(|failure| {
            format!("The API key could not be saved in the Keychain ({failure}).")
        })?;
        drop(key);
        self.view()
    }

    /// Removes the key of a provider from the Keychain. Removing a key that
    /// is not stored is not an error.
    pub fn remove_key(&self, provider: &str) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        self.store.delete(provider.id).map_err(|failure| {
            format!("The API key could not be removed from the Keychain ({failure}).")
        })?;
        self.view()
    }

    /// Chooses a model of a provider.
    pub fn select_model(&self, provider: &str, model: &str) -> Result<AiSettingsView, String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        let model = self
            .model(provider.id, model)
            .ok_or("This model is not available from the provider.")?;
        let file = SettingsFile {
            version: SETTINGS_VERSION,
            selected: Some(ModelChoice {
                provider: provider.id.to_owned(),
                model: model.id.clone(),
            }),
        };
        self.write_settings(&file)
            .map_err(|e| format!("The model choice could not be saved ({e})."))?;
        self.view()
    }

    /// Prepares a connection test of a provider: reads its key from the
    /// Keychain, which is asked every time, and chooses the model to check,
    /// the chosen one if it belongs to the provider and its first model
    /// otherwise. Afterwards the key is only in the adapter's request
    /// header.
    pub fn connection_test(&self, provider: &str) -> Result<(OpenAi, String), String> {
        let provider = self.provider(provider).ok_or(UNKNOWN_PROVIDER)?;
        let model = self
            .read_choice()
            .filter(|c| c.provider == provider.id && self.model(provider.id, &c.model).is_some())
            .map(|c| c.model)
            .or_else(|| provider.models.first().map(|m| m.id.clone()))
            .ok_or("No models are available for this provider.")?;
        let key = self
            .store
            .load(provider.id)
            .map_err(|failure| {
                format!("The API key could not be read from the Keychain ({failure}).")
            })?
            .ok_or_else(|| format!("No API key is stored for {}.", provider.name))?;
        let adapter = match provider.id {
            "openai" => OpenAi::with_endpoint(&provider.endpoint, key.expose()),
            _ => return Err("The connection to this provider cannot be tested.".to_owned()),
        };
        drop(key);
        Ok((adapter.map_err(|e| connection_failed(&e))?, model))
    }

    fn provider(&self, id: &str) -> Option<&ProviderEntry> {
        self.providers.iter().find(|p| p.id == id)
    }

    fn model(&self, provider: &str, model: &str) -> Option<&ModelDescriptor> {
        self.provider(provider)?
            .models
            .iter()
            .find(|m| m.id == model)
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

fn connection_failed(error: &ProviderError) -> String {
    format!("The connection test failed: {error}.")
}

/// Checks a model with a prepared adapter.
async fn check_connection(adapter: OpenAi, model: String) -> Result<ConnectionTest, String> {
    adapter
        .check_connection(&model)
        .await
        .map_err(|e| connection_failed(&e))?;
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

/// Tests that the provider accepts the stored key and offers the model.
/// The key is read in the core and is never returned. The settings are not
/// locked while the provider answers.
#[tauri::command]
pub async fn test_provider_connection(
    state: tauri::State<'_, AiSettingsState>,
    provider: String,
) -> Result<ConnectionTest, String> {
    let (adapter, model) = lock(&state)?.connection_test(&provider)?;
    check_connection(adapter, model).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::memory::MemoryStore;
    use text2create_providers::test_server::{Reply, TestServer};

    const KEY: &str = "sk-test-KNOWN-KEY-4f9c2a7e1b";
    const OTHER_KEY: &str = "sk-test-OTHER-KEY-8d3e6f0a5c";

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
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

    fn test_providers() -> Vec<ProviderEntry> {
        vec![
            ProviderEntry {
                id: "openai",
                name: "OpenAI",
                endpoint: openai::ENDPOINT.to_owned(),
                models: vec![model("model-a"), model("model-b")],
            },
            ProviderEntry {
                id: "other",
                name: "Other",
                endpoint: "https://other.example/v1".to_owned(),
                models: vec![model("model-c")],
            },
        ]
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

    fn service_with(
        dir: &TempDir,
        providers: Vec<ProviderEntry>,
    ) -> (AiSettingsService, MemoryStore) {
        let store = MemoryStore::default();
        let service = AiSettingsService::new(Box::new(store.clone()), dir.0.clone(), providers);
        (service, store)
    }

    #[test]
    fn a_choice_that_is_no_longer_available_or_unreadable_is_ignored() {
        let dir = TempDir::new("stale");
        let (service, _) = service(&dir);
        service.select_model("other", "model-c").unwrap();
        let (without_other, _) = service_with(&dir, test_providers().into_iter().take(1).collect());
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
    fn the_application_lists_openai_with_the_models_of_its_adapter() {
        let providers = providers();
        assert_eq!(providers.len(), 1);
        assert_eq!((providers[0].id, providers[0].name), ("openai", "OpenAI"));
        assert_eq!(providers[0].endpoint, "https://api.openai.com/v1");
        assert_eq!(providers[0].models, openai::models());
        assert!(!providers[0].models.is_empty());
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    /// The application's providers, with OpenAI at a local test server.
    fn openai_at(server: &TestServer) -> Vec<ProviderEntry> {
        let mut providers = providers();
        providers[0].endpoint = server.url().to_owned();
        providers.extend(test_providers().into_iter().skip(1));
        providers
    }

    fn test_connection(
        service: &AiSettingsService,
        provider: &str,
    ) -> Result<ConnectionTest, String> {
        let (adapter, model) = service.connection_test(provider)?;
        block_on(check_connection(adapter, model))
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
                service.connection_test(provider).unwrap_err(),
                UNKNOWN_PROVIDER
            );
        }
        assert_eq!(
            service.connection_test("other").unwrap_err(),
            "The connection to this provider cannot be tested."
        );
        service.save_key("openai", key(KEY)).unwrap();
        store.0.lock().unwrap().fail = Some(-25293);
        assert_eq!(
            service.connection_test("openai").unwrap_err(),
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
