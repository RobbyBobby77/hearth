type MenuOptions = {
  trigger: HTMLElement | null;
  close: () => void;
};

// Menu items are reached with arrows. Tab resumes from the opener in the
// surrounding tab order, including when the popup is rendered elsewhere.
export function menuKeyboard(node: HTMLElement, options: MenuOptions) {
  const items = () => [...node.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:enabled')];
  items()[0]?.focus();

  function onkeydown(event: KeyboardEvent) {
    const onItem = event.target instanceof HTMLButtonElement && event.target.getAttribute("role") === "menuitem";
    if (event.key === "Escape" || (event.key === "Tab" && onItem)) {
      if (event.key === "Escape") event.preventDefault();
      event.stopPropagation();
      options.trigger?.focus();
      options.close();
      return;
    }

    const buttons = items();
    if (!(event.target instanceof HTMLButtonElement)) return;
    const index = buttons.indexOf(event.target);
    if (index < 0) return;
    let next: number;
    switch (event.key) {
      case "ArrowDown": next = (index + 1) % buttons.length; break;
      case "ArrowUp": next = (index + buttons.length - 1) % buttons.length; break;
      case "Home": next = 0; break;
      case "End": next = buttons.length - 1; break;
      default: return;
    }
    event.preventDefault();
    buttons[next].focus();
  }

  node.addEventListener("keydown", onkeydown);
  return {
    update(next: MenuOptions) { options = next; },
    destroy() { node.removeEventListener("keydown", onkeydown); },
  };
}
