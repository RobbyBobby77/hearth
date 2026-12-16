<script lang="ts">
  import { Check, ChevronLeft, ChevronRight } from "@lucide/svelte";
  import { convertFileSrc } from "@tauri-apps/api/core";
  import { tick } from "svelte";
  import { api, isTauri, type FomodGroup, type FomodOption, type Selections } from "../lib/api";
  import Modal from "../lib/components/Modal.svelte";
  import { app } from "../lib/state.svelte";

  let pos = $state(0); // index into visibleSteps
  let focus = $state<FomodOption | null>(null);
  let busy = $state(false);
  let imageSrc = $state<string | null>(null);
  let stepContents = $state<HTMLElement>();
  // Toggles can answer out of order; only the newest request may apply.
  let toggleSeq = 0;

  const f = $derived(app.fomod);
  const stepIndex = $derived(f ? f.visibleSteps[Math.min(pos, f.visibleSteps.length - 1)] : 0);
  const step = $derived(f?.steps[stepIndex]);
  const last = $derived(f ? pos >= f.visibleSteps.length - 1 : true);

  // Each click replaces app.fomod with the backend's answer, so depend on the
  // session id alone: a new object for the same installer must keep the step.
  const session = $derived(f?.session);
  $effect(() => {
    // Reset when a new installer opens.
    if (session) {
      pos = 0;
      focus = null;
    }
  });

  // Without hover, preview the first chosen option on this step.
  const shown = $derived.by(() => {
    if (focus) return focus;
    if (!f || !step) return null;
    for (const [gi, g] of step.groups.entries()) {
      const first = f.selections[stepIndex]?.[gi]?.[0];
      if (first !== undefined && g.options[first]) return g.options[first];
    }
    return null;
  });

  $effect(() => {
    const path = shown?.image ?? f?.image ?? null;
    if (!path) {
      imageSrc = null;
    } else if (!isTauri || path.startsWith("data:")) {
      imageSrc = path;
    } else {
      imageSrc = convertFileSrc(path);
    }
  });

  // The wizard opens on the first choice, not the step list: the checked
  // option of the first group, or its first option that can be picked.
  const firstChoice = $derived.by(() => {
    const group = step?.groups.findIndex((g) => g.options.some((opt) => !locked(g, opt))) ?? -1;
    if (!step || group < 0) return null;
    const options = step.groups[group].options;
    const option = options.findIndex((_, oi) => chosen(group, oi) && !locked(step.groups[group], options[oi]));
    return { group, option: option >= 0 ? option : options.findIndex((opt) => !locked(step.groups[group], opt)) };
  });

  function chosen(g: number, o: number) {
    return f?.selections[stepIndex]?.[g]?.includes(o) ?? false;
  }

  function inputType(group: FomodGroup) {
    return group.kind === "exactly_one" || group.kind === "at_most_one" ? "radio" : "checkbox";
  }

  function locked(group: FomodGroup, opt: FomodOption) {
    return group.kind === "all" || opt.state === "required" || opt.state === "not_usable";
  }

  async function goToStep(index: number) {
    if (pos === index) return;
    pos = index;
    focus = null;
    await tick();
    stepContents?.focus();
  }

  async function toggle(g: number, o: number | null) {
    if (!f) return;
    const group = f.steps[stepIndex].groups[g];
    const sel: Selections = structuredClone($state.snapshot(f.selections));
    sel[stepIndex] ??= [];
    const cur = new Set(sel[stepIndex][g] ?? []);
    if (o === null) {
      cur.clear();
    } else if (group.kind === "exactly_one" || group.kind === "at_most_one") {
      cur.clear();
      cur.add(o);
    } else if (cur.has(o)) {
      cur.delete(o);
    } else {
      cur.add(o);
    }
    sel[stepIndex][g] = [...cur].sort((a, b) => a - b);
    f.selections = sel;
    const seq = ++toggleSeq;
    const updated = await app.guard("Installer error", () => api.fomodUpdate(f.session, sel));
    if (seq !== toggleSeq) return;
    if (updated && app.fomod?.session === updated.session) app.fomod = updated;
  }

  function stepProblems(si: number): string[] {
    if (!f) return [];
    return f.steps[si].groups.flatMap((g, gi) => {
      const n = f.selections[si]?.[gi]?.length ?? 0;
      if (g.kind === "exactly_one" && n !== 1) return [`Choose one option in “${g.name}”.`];
      if (g.kind === "at_least_one" && n < 1) return [`Choose at least one option in “${g.name}”.`];
      return [];
    });
  }

  const problems = $derived(f ? stepProblems(stepIndex) : []);

  async function finish() {
    if (!f) return;
    const session = f.session;
    const selections = $state.snapshot(f.selections);
    busy = true;
    const mod = await app.guard("Install failed", () => api.fomodFinish(session, selections));
    busy = false;
    if (mod) await app.closeInstallDialog(session, mod);
  }

  async function cancel() {
    if (!f || busy) return;
    const session = f.session;
    await api.cancelInstall(session).catch(() => {});
    await app.closeInstallDialog(session);
  }

  const stateBadge: Record<FomodOption["state"], [string, string] | null> = {
    recommended: ["Recommended", "bg-ok-lo text-ok"],
    required: ["Required", "bg-info-lo text-info"],
    not_usable: ["Not usable", "bg-bad-lo text-bad"],
    could_be_usable: ["May not work", "bg-warn-lo text-warn"],
    optional: null,
  };
</script>

<Modal open={f !== null} onclose={cancel} label="Mod installer" labelledby={step ? "fomod-title" : undefined} width="900px">
  {#if f && step}
    <div class="flex shrink-0 items-center gap-3 border-b border-line px-5 py-4">
      <div class="min-w-0 flex-1">
        <div class="text-[11.5px] font-semibold tracking-wider text-ember uppercase">Installer</div>
        <h2 id="fomod-title" class="truncate font-display text-[17px] font-semibold">{f.modName}</h2>
      </div>
      <ol class="flex items-center gap-1.5" aria-label="Steps">
        {#each f.visibleSteps as si, i (si)}
          <li>
            <button
              class="flex h-7 items-center gap-1.5 rounded-full px-2.5 text-[12px] font-medium transition-colors
                {i === pos ? 'bg-ember text-on-accent' : i < pos ? 'bg-raised text-dim' : 'text-mute'}"
              disabled={i > pos}
              aria-current={i === pos ? "step" : undefined}
              onclick={() => goToStep(i)}
            >
              {#if i < pos}<Check size={12} />{:else}<span class="tabular">{i + 1}</span>{/if}
              <span class="max-w-28 truncate">{f.steps[si].name}</span>
            </button>
          </li>
        {/each}
      </ol>
    </div>

    <div class="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_300px]">
      <div bind:this={stepContents} class="focus-inset min-h-[360px] overflow-y-auto p-5" role="group" aria-label={step.name} tabindex="-1">
        {#each step.groups as group, gi (gi)}
          <fieldset class="mb-5 last:mb-0">
            <legend class="mb-2 flex w-full items-baseline gap-2">
              <span class="font-semibold">{group.name}</span>
              <span class="text-[11.5px] text-mute">
                {{ exactly_one: "Choose one", at_most_one: "Choose up to one", at_least_one: "Choose at least one", all: "All included", any: "Choose any" }[group.kind]}
              </span>
            </legend>
            <div class="flex flex-col gap-1.5">
              {#each group.options as opt, oi (oi)}
                {@const on = chosen(gi, oi)}
                {@const lock = locked(group, opt)}
                {@const badge = stateBadge[opt.state]}
                <label
                  class="flex cursor-pointer items-center gap-3 rounded-[9px] border px-3 py-2.5 transition-colors
                    {on ? 'border-ember/60 bg-ember-lo/40' : 'border-line bg-surface hover:border-mute/40'}
                    {lock && !on ? 'cursor-not-allowed opacity-50' : ''}"
                  onpointerenter={() => (focus = opt)}
                  onfocusin={() => (focus = opt)}
                >
                  <!-- svelte-ignore a11y_autofocus (The installer opens on its first choice.) -->
                  <input
                    type={inputType(group)}
                    name="g{stepIndex}-{gi}"
                    autofocus={pos === 0 && firstChoice?.group === gi && firstChoice.option === oi}
                    class="h-4 w-4 shrink-0 accent-[var(--color-ember)]"
                    checked={on}
                    disabled={lock}
                    aria-describedby={opt.description ? `fomod-description-${gi}-${oi}` : undefined}
                    onchange={() => toggle(gi, oi)}
                  />
                  <span class="flex-1 font-medium">{opt.name}</span>
                  {#if badge}<span class="rounded px-1.5 py-px text-[10.5px] font-semibold {badge[1]}">{badge[0]}</span>{/if}
                </label>
                {#if opt.description}<span hidden id="fomod-description-{gi}-{oi}">{opt.description}</span>{/if}
              {/each}
              {#if group.kind === "at_most_one" && !group.options.some((opt) => opt.state === "required")}
                <label class="flex items-center gap-3 rounded-[9px] border border-line bg-surface px-3 py-2.5" onfocusin={() => (focus = null)}>
                  <input type="radio" name="g{stepIndex}-{gi}" class="h-4 w-4 shrink-0 accent-[var(--color-ember)]"
                    checked={!f.selections[stepIndex]?.[gi]?.length} onchange={() => toggle(gi, null)} />
                  <span class="font-medium">None</span>
                </label>
              {/if}
            </div>
          </fieldset>
        {/each}
      </div>

      <aside class="flex min-h-0 flex-col border-l border-line bg-surface/50">
        <div class="grid aspect-[4/3] shrink-0 place-items-center overflow-hidden border-b border-line bg-bg">
          {#if imageSrc}
            <img src={imageSrc} alt={shown?.image ? `Preview of ${shown.name}` : `Preview of ${f.modName}`} class="h-full w-full object-contain"
              onerror={() => (imageSrc = null)} />
          {:else}
            <span class="text-[12px] text-mute">No picture</span>
          {/if}
        </div>
        <div class="min-h-0 flex-1 overflow-y-auto p-4">
          {#if shown}
            <div class="font-semibold">{shown.name}</div>
            <p class="mt-1.5 text-[12.5px] whitespace-pre-line text-dim select-text">{shown.description || "No description."}</p>
          {:else}
            <p class="text-[12.5px] text-mute">Focus or hover over an option to see its description.</p>
          {/if}
        </div>
      </aside>
    </div>

    <div class="flex shrink-0 items-center gap-2 border-t border-line p-4">
      <div class="min-w-0 flex-1 truncate text-[12.5px] text-warn" role="status" aria-live="polite">{problems[0] ?? ""}</div>
      <button class="btn btn-ghost" onclick={cancel}>Cancel</button>
      <button class="btn btn-outline" disabled={pos === 0} onclick={() => goToStep(pos - 1)}><ChevronLeft size={15} /> Back</button>
      {#if last}
        <button class="btn btn-primary" disabled={busy || problems.length > 0} onclick={finish}>{busy ? "Installing…" : "Install"}</button>
      {:else}
        <button class="btn btn-primary" disabled={problems.length > 0} onclick={() => goToStep(pos + 1)}>Next <ChevronRight size={15} /></button>
      {/if}
    </div>
  {/if}
</Modal>
