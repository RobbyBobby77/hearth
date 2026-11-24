<script lang="ts">
  let {
    checked,
    disabled = false,
    label,
    onchange,
  }: {
    checked: boolean;
    disabled?: boolean;
    label: string;
    onchange: (v: boolean) => void;
  } = $props();
</script>

<button
  type="button"
  role="switch"
  aria-checked={checked}
  aria-label={label}
  {disabled}
  onclick={(e) => {
    e.stopPropagation();
    onchange(!checked);
  }}
  class="relative inline-flex h-[18px] w-[32px] shrink-0 items-center rounded-full transition-colors duration-150 disabled:opacity-40
    {checked ? 'bg-ember text-on-accent' : 'bg-mute text-surface'}"
>
  <span
    class="absolute left-[2px] h-[14px] w-[14px] rounded-full bg-current shadow-sm transition-transform duration-150
      {checked ? 'translate-x-[14px]' : ''}"
  ></span>
</button>
