export const cdpPort = process.env.HEARTH_E2E_CDP_PORT || "9333";
export const mockPort = process.env.HEARTH_E2E_MOCK_PORT || "9444";
export const vitePort = process.env.HEARTH_E2E_VITE_PORT || "5199";
export const anthropicPort = process.env.HEARTH_E2E_ANTHROPIC_PORT || "9555";

export const mockNexusUrl = `http://127.0.0.1:${mockPort}`;
export const mockAnthropicUrl = `http://127.0.0.1:${anthropicPort}`;
export const viteUrl = `http://localhost:${vitePort}`;
