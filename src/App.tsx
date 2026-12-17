import { useState } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { AiSettingsScreen } from "./AiSettingsScreen";
import type { ProjectView } from "./api";
import { ProjectWorkspace } from "./ProjectWorkspace";
import { StartScreen } from "./StartScreen";

export default function App() {
  const [project, setProject] = useState<ProjectView | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);

  if (!isTauri()) {
    return (
      <main className="page">
        <h1>Text2Create</h1>
        <p role="alert" className="message error">
          Projects can only be opened in the Text2Create desktop app, not in a web
          browser.
        </p>
      </main>
    );
  }
  if (project) {
    return (
      <ProjectWorkspace
        project={project}
        onChanged={setProject}
        onClosed={() => setProject(null)}
      />
    );
  }
  if (settingsOpen) {
    return <AiSettingsScreen onBack={() => setSettingsOpen(false)} />;
  }
  return <StartScreen onOpen={setProject} onSettings={() => setSettingsOpen(true)} />;
}
