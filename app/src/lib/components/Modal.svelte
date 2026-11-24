<script lang="ts">
  import type { Snippet } from "svelte";

  let {
    open,
    onclose,
    width = "520px",
    label,
    children,
  }: {
    open: boolean;
    onclose: () => void;
    width?: string;
    label: string;
    children: Snippet;
  } = $props();

  let dialog = $state<HTMLDialogElement>();

  $effect(() => {
    if (!dialog) return;
    if (open && !dialog.open) dialog.showModal();
    if (!open && dialog.open) dialog.close();
  });
</script>

<dialog
  bind:this={dialog}
  aria-label={label}
  oncancel={(e) => {
    e.preventDefault();
    onclose();
  }}
  onclick={(e) => e.target === dialog && onclose()}
  class="m-auto max-h-[86vh] max-w-[94vw] overflow-hidden rounded-[14px] border border-line bg-panel p-0 text-fg shadow-[var(--shadow-pop)] backdrop:bg-black/55 backdrop:backdrop-blur-[2px]"
  style="width: {width}"
>
  {#if open}
    <div class="flex max-h-[86vh] flex-col" style="animation: rise 160ms ease-out">
      {@render children()}
    </div>
  {/if}
</dialog>
