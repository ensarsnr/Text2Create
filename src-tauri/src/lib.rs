//! Text2Create application core.

mod ai_requests;
mod ai_settings;
mod app_steps;
mod execution;
mod projects;
mod secrets;
mod understand;

use std::sync::Mutex;
use tauri::Manager;

/// Maximum accepted length, in characters, for the demo `greet` input.
const MAX_NAME_LENGTH: usize = 100;

/// Demo command that verifies frontend-to-Rust communication.
///
/// Input from the frontend is treated as untrusted and validated.
#[tauri::command]
fn greet(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Name must not be empty.".into());
    }
    if name.chars().count() > MAX_NAME_LENGTH {
        return Err(format!(
            "Name must be at most {MAX_NAME_LENGTH} characters."
        ));
    }
    Ok(format!(
        "Hello, {name}! This reply was produced by the Rust core."
    ))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            // ~/Library/Application Support/<bundle identifier>/projects on macOS.
            let root = app
                .path()
                .app_data_dir()?
                .join(projects::PROJECTS_DIRECTORY);
            app.manage::<projects::ProjectState>(Mutex::new(projects::ProjectService::new(root)));
            // Provider API keys go to the Keychain under the bundle
            // identifier; only the model choice is written to the data
            // directory (ADR-0021).
            let store = secrets::system_store(&app.config().identifier);
            let (providers, ollama) = ai_settings::providers();
            app.manage::<ai_settings::AiSettingsState>(Mutex::new(
                ai_settings::AiSettingsService::new(store, app.path().app_data_dir()?, providers)
                    .with_ollama_endpoint(ollama),
            ));
            app.manage(ai_requests::RunningRequests::default());
            app.manage(understand::ClarificationState::default());
            app.manage(execution::ExecutionRunner::default());
            app.manage::<execution::ToolsState>(execution::Tools::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            greet,
            projects::create_project,
            projects::list_projects,
            projects::open_project,
            projects::apply_project_changes,
            projects::close_project,
            projects::decide_requirement,
            projects::decide_plan,
            projects::project_history,
            projects::plan_project_rollback,
            projects::roll_back_project,
            projects::cancel_project_rollback,
            projects::recover_project_rollback,
            ai_settings::ai_settings,
            ai_settings::save_provider_key,
            ai_settings::remove_provider_key,
            ai_settings::select_model,
            ai_settings::test_provider_connection,
            ai_settings::refresh_provider_models,
            ai_settings::set_ollama_endpoint,
            ai_requests::run_ai_request,
            ai_requests::cancel_ai_request,
            understand::extract_requirements,
            understand::answer_questions,
            understand::generate_plan,
            execution::start_execution,
            execution::current_execution,
            execution::run_execution,
            execution::decide_run,
            execution::pause_execution,
            execution::resume_execution,
            execution::cancel_execution,
            execution::stop_running_task,
            execution::cancel_task,
            execution::retry_task,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Text2Create");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greet_returns_reply_for_valid_name() {
        assert_eq!(
            greet("  Ada ").unwrap(),
            "Hello, Ada! This reply was produced by the Rust core."
        );
    }

    #[test]
    fn greet_rejects_empty_name() {
        assert!(greet("   ").is_err());
    }

    #[test]
    fn greet_rejects_too_long_name() {
        assert!(greet(&"a".repeat(MAX_NAME_LENGTH + 1)).is_err());
    }
}
