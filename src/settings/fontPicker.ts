import { stepSelection } from "./search";

export function quoteFontFamily(name: string): string {
  return `"${name.replace(/[\\"]/g, "\\$&")}"`;
}

type FontPickerOptions = {
  getValue: () => string;
  save: (family: string) => Promise<void>;
  families: () => Promise<string[]>;
  label: (key: string) => string;
  chevron: string;
  position: (menu: HTMLElement, anchor: HTMLElement) => void;
};

export function bindFontPicker(input: HTMLInputElement, options: FontPickerOptions) {
  const field = document.createElement("div");
  field.className = "font-field";
  const menuId = `${input.id}-options`;
  const arrow = document.createElement("button");
  arrow.type = "button";
  arrow.tabIndex = -1;
  arrow.className = "font-field-arrow";
  arrow.dataset.i18nAria = "settings.fontOptions";
  arrow.setAttribute("aria-label", options.label("settings.fontOptions"));
  arrow.innerHTML = options.chevron;
  input.before(field);
  field.append(input, arrow);
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("aria-expanded", "false");
  input.setAttribute("aria-controls", menuId);

  let menu: HTMLDivElement | null = null;
  let names: string[] = [];
  let filter = "";
  let active = -1;

  function display(family: string): void {
    input.value = family;
    input.style.fontFamily = family ? quoteFontFamily(family) : "";
  }

  function sync(): void {
    if (document.activeElement !== input) display(options.getValue());
  }

  function close(): void {
    menu?.remove();
    menu = null;
    input.setAttribute("aria-expanded", "false");
    input.removeAttribute("aria-activedescendant");
    document.removeEventListener("pointerdown", outside);
    document.removeEventListener("scroll", scrolled, true);
    window.removeEventListener("resize", close);
  }

  function outside(event: PointerEvent): void {
    const target = event.target as Node;
    if (!field.contains(target) && !menu?.contains(target)) close();
  }

  function scrolled(event: Event): void {
    if (event.target !== menu) close();
  }

  function move(index: number): void {
    const previous = menu?.children[active];
    previous?.classList.remove("focused");
    active = index;
    const row = menu?.children[active];
    if (row) {
      row.classList.add("focused");
      input.setAttribute("aria-activedescendant", row.id);
      row.scrollIntoView({ block: "nearest" });
    } else {
      input.removeAttribute("aria-activedescendant");
    }
  }

  function render(): void {
    if (!menu) return;
    const query = filter.trim().toLowerCase();
    const matches = query ? names.filter((name) => name.toLowerCase().includes(query)) : ["", ...names];
    const selected = options.getValue().toLowerCase();
    menu.replaceChildren();
    active = -1;
    input.removeAttribute("aria-activedescendant");
    for (const [index, family] of matches.entries()) {
      const row = document.createElement("div");
      const current = family.toLowerCase() === selected;
      row.id = `${menuId}-${index}`;
      row.className = current ? "font-option selected" : "font-option";
      row.dataset.family = family;
      row.setAttribute("role", "option");
      row.setAttribute("aria-selected", String(current));
      row.textContent = family || input.placeholder;
      row.style.fontFamily = family ? `${quoteFontFamily(family)}, system-ui, sans-serif` : "system-ui, sans-serif";
      menu.append(row);
    }
    if (!matches.length) {
      const empty = document.createElement("div");
      empty.className = "font-empty";
      empty.textContent = options.label("settings.fontNone");
      menu.append(empty);
    }
    options.position(menu, field);
  }

  async function refresh(): Promise<void> {
    const openMenu = menu;
    if (!openMenu) return;
    names = await options.families();
    if (menu === openMenu) render();
  }

  function select(family: string): void {
    display(family);
    close();
    if (family !== options.getValue()) {
      void options.save(family).then(() => {
        if (input.value === family) display(options.getValue());
      });
    }
  }

  function open(query = ""): void {
    if (!menu) {
      menu = document.createElement("div");
      menu.id = menuId;
      menu.className = "font-menu";
      menu.setAttribute("role", "listbox");
      menu.setAttribute("aria-label", input.getAttribute("aria-label") || options.label("settings.fontOptions"));
      menu.addEventListener("mousedown", (event) => event.preventDefault());
      menu.addEventListener("click", (event) => {
        const row = (event.target as Element).closest<HTMLElement>("[data-family]");
        if (row) select(row.dataset.family!);
      });
      document.body.append(menu);
      input.setAttribute("aria-expanded", "true");
      document.addEventListener("pointerdown", outside);
      document.addEventListener("scroll", scrolled, true);
      window.addEventListener("resize", close);
      void refresh();
    }
    filter = query;
    render();
  }

  arrow.addEventListener("mousedown", (event) => event.preventDefault());
  arrow.addEventListener("click", () => {
    input.focus({ preventScroll: true });
    if (menu) close();
    else open();
  });
  input.addEventListener("click", () => { if (!menu) open(); });
  input.addEventListener("input", () => open(input.value));
  input.addEventListener("blur", close);
  input.addEventListener("change", () => select(input.value.trim()));
  input.addEventListener("keydown", (event) => {
    if (event.isComposing) return;
    if (event.key === "Escape" && menu) {
      event.preventDefault();
      event.stopPropagation();
      display(options.getValue());
      close();
    } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!menu) open();
      const count = menu?.querySelectorAll("[role=option]").length ?? 0;
      const delta = event.key === "ArrowDown" ? 1 : -1;
      move(stepSelection(active === -1 && delta < 0 ? 0 : active, count, delta));
    } else if (event.key === "Enter" && menu) {
      event.preventDefault();
      const row = menu.children[active] as HTMLElement | undefined;
      select(row?.dataset.family ?? input.value.trim());
    }
  });
  sync();
  return { sync, refresh };
}
