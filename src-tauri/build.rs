fn main() {
    // Every application command must be listed here to get `allow-<command>` and
    // `deny-<command>` permissions. Because an application manifest exists, Tauri
    // rejects any application command that no capability explicitly allows.
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "greet",
            "create_project",
            "list_projects",
            "open_project",
            "apply_project_changes",
            "close_project",
            "project_history",
            "plan_project_rollback",
            "roll_back_project",
            "cancel_project_rollback",
            "recover_project_rollback",
            "ai_settings",
            "save_provider_key",
            "remove_provider_key",
            "select_model",
            "test_provider_connection",
            "refresh_provider_models",
            "set_ollama_endpoint",
            "run_ai_request",
            "cancel_ai_request",
            "extract_requirements",
            "answer_questions",
            "decide_requirement",
            "decide_plan",
            "generate_plan",
            "start_execution",
            "current_execution",
            "run_execution",
            "decide_run",
            "pause_execution",
            "resume_execution",
            "cancel_execution",
            "cancel_task",
            "retry_task",
            "stop_running_task",
        ]),
    ))
    .expect("failed to run tauri-build");
}
