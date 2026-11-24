<script lang="ts">
  let {
    value,
    total,
    label = "Progress",
    tone = "ember",
    size = "sm",
  }: {
    value: number;
    total: number | null;
    label?: string;
    tone?: "ember" | "ok" | "bad" | "mute";
    size?: "xs" | "sm";
  } = $props();

  const pct = $derived(total && total > 0 ? Math.max(0, Math.min(100, (value / total) * 100)) : null);
  const color = $derived(
    { ember: "bg-ember", ok: "bg-ok", bad: "bg-bad", mute: "bg-mute" }[tone],
  );
</script>

<div
  class="relative w-full overflow-hidden rounded-full bg-line-soft {size === 'xs' ? 'h-1' : 'h-1.5'}"
  role="progressbar"
  aria-label={label}
  aria-valuemin={0}
  aria-valuemax={100}
  aria-valuenow={pct === null ? undefined : Math.round(pct)}
>
  {#if pct === null}
    <div
      class="absolute inset-0 {color} opacity-60"
      style="background-image: linear-gradient(90deg, transparent, rgb(255 255 255 / .5), transparent); background-size: 200% 100%; animation: shimmer 1.2s linear infinite"
    ></div>
  {:else}
    <div class="h-full {color} rounded-full transition-[width] duration-200" style="width: {pct}%"></div>
  {/if}
</div>
