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
  import("./lib/state.svelte").then(({ app }) => {
    (window as unknown as { __hearth: typeof app }).__hearth = app;
  });
}
