import { mount } from "svelte";
import App from "./App.svelte";
import "./app.css";
import { applyTheme, loadChoice, watchSystemTheme } from "./lib/theme";

// Before mounting, so the first frame already has the right colors.
applyTheme(loadChoice());
watchSystemTheme();

export default mount(App, { target: document.getElementById("app")! });

// Development builds only: lets automated UI tests drive the real app state.
if (import.meta.env.DEV) {
  Promise.all([import("./lib/state.svelte"), import("./lib/assistant.svelte")]).then(([state, ask]) => {
    const win = window as unknown as { __hearth: unknown; __assistant: unknown };
    win.__hearth = state.app;
    win.__assistant = ask.assistant;
  });
}
