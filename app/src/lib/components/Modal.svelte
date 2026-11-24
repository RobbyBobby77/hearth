<script module lang="ts">
  let nextLabelId = 0;
</script>

<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    open,
    onclose,
    width = "520px",
    label = "Dialog",
    labelledby,
    children,
  }: {
    open: boolean;
    onclose: () => void;
    width?: string;
    label?: string;
    labelledby?: string;
    children: Snippet;
  } = $props();

  let dialog = $state<HTMLDialogElement>();
  const labelId = `modal-title-${++nextLabelId}`;
  let opener: HTMLElement | null = null;

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) {
      opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;
      dialog.showModal();
    }
    if (!open && dialog.open) {
      dialog.close();
      if (opener?.isConnected && document.activeElement !== opener) opener.focus();
      opener = null;
    }
  });

  function trapTab(event: KeyboardEvent) {
    if (event.key !== "Tab" || !dialog) return;
    const stops = [...dialog.querySelectorAll<HTMLElement>("button, input, select, textarea, a[href], [tabindex]")]
      .filter((element) => element.tabIndex >= 0 && !element.matches(":disabled") && element.getClientRects().length > 0);
    // A named radio group is one tab stop. The checked radio, if any, is
    // its entry point. Otherwise the entry depends on the direction.
    const tabbable = stops.filter((element) => {
      if (!(element instanceof HTMLInputElement) || element.type !== "radio" || !element.name) return true;
      const group = stops.filter((other): other is HTMLInputElement => other instanceof HTMLInputElement
        && other.type === "radio" && other.name === element.name && other.form === element.form);
      return element === (group.find((radio) => radio.checked) ?? (event.shiftKey ? group.at(-1) : group[0]));
    });
    const first = tabbable[0];
    const last = tabbable.at(-1);
    if (!first || (event.shiftKey ? document.activeElement === first : document.activeElement === last)) {
      event.preventDefault();
      (event.shiftKey ? last : first)?.focus();
    }
  }
</script>

<!-- svelte-ignore a11y_no_redundant_roles (The shared modal explicitly exposes the dialog role.) -->
<dialog
  bind:this={dialog}
  role="dialog"
  aria-modal="true"
  aria-labelledby={labelledby ?? labelId}
  oncancel={(e) => {
    e.preventDefault();
    onclose();
  }}
  onclick={(e) => e.target === dialog && onclose()}
  onkeydown={trapTab}
  class="m-auto max-h-[86vh] max-w-[94vw] overflow-hidden rounded-[14px] border border-line bg-panel p-0 text-fg shadow-[var(--shadow-pop)] backdrop:bg-black/55 backdrop:backdrop-blur-[2px]"
  style="width: {width}"
>
  {#if open}
    {#if !labelledby}<span id={labelId} class="sr-only">{label}</span>{/if}
    <div class="flex max-h-[86vh] flex-col" style="animation: rise 160ms ease-out">
      {@render children()}
    </div>
  {/if}
</dialog>
