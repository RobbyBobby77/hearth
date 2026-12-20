// Optional live experiment, deliberately outside the default desktop suites.
// Use a dedicated, offline Ollama instance with the pinned stock model.
import assert from "node:assert/strict";
import { connectDesktop } from "./desktop.mjs";

assert.equal(process.env.HEARTH_E2E_ASK_LOCAL, "1", "Follow tools/ask-hearth/README.md to isolate the local model first.");
const { browser, page } = await connectDesktop();
try {
  const dialog = page.getByRole("dialog", { name: "Ask Hearth" });
  const enabled = () => page.evaluate(() => window.__TAURI_INTERNALS__.invoke("assistant_enabled"));
  const askWhileOff = () => page.evaluate(async () => {
    try {
      await window.__TAURI_INTERNALS__.invoke("assistant_chat", { messages: [{ role: "user", content: "Hello" }] });
    } catch (e) { return String(e); }
    return "Unexpected reply";
  });
  assert.equal(await enabled(), false);
  assert.match(await askWhileOff(), /Turn on Ask Hearth/);
  console.log("PASS  A fresh profile rejects direct chat requests before opt-in");

  await page.getByRole("button", { name: "Ask Hearth", exact: true }).click();
  await dialog.getByRole("button", { name: "Turn on Ask Hearth" }).click();
  const question = dialog.getByRole("textbox", { name: "Your question" });
  await question.fill("In one sentence, what does Deploy do?");
  assert.equal(await enabled(), true);
  await question.press("Enter");
  const answer = dialog.getByRole("log").locator("p").nth(1);
  const error = dialog.getByRole("alert");
  await answer.or(error).waitFor({ timeout: 100_000 });
  assert.equal(await error.count(), 0, "Ask Hearth couldn't complete the chat");
  assert.ok((await answer.innerText()).trim().length > 10);
  assert.doesNotMatch(await answer.innerText(), /Preview reply/);
  console.log("PASS  Local chat returns an answer before a game is configured");

  await dialog.getByRole("button", { name: "Check a setup" }).click();
  await dialog.getByRole("button", { name: "Use an example" }).click();
  await dialog.getByRole("button", { name: "Check folders" }).click();
  const decision = dialog.getByRole("heading", { name: /Suggested folder|Check manually/ });
  await decision.or(error).waitFor({ timeout: 100_000 });
  assert.equal(await error.count(), 0, "Ask Hearth couldn't complete the setup check");
  if ((await decision.innerText()) === "Suggested folder") {
    assert.equal(await dialog.getByRole("status").locator("code").innerText(), "Mods");
  }
  console.log("PASS  The local setup check returned a read-only decision");
  await dialog.getByRole("button", { name: "Turn off Ask Hearth" }).click();
  await dialog.getByRole("button", { name: "Turn on Ask Hearth" }).waitFor();
  assert.equal(await enabled(), false);
  assert.match(await askWhileOff(), /Turn on Ask Hearth/);
  assert.equal(await page.evaluate(() => Boolean(window.__hearth.game)), false);
  console.log("PASS  Opt-out blocks subsequent chat and the check hasn't added a game");
} finally {
  await browser.close();
}
