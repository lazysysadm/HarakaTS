// Accessibilité des dialogues modaux : piège de focus et restitution.
// Utilisé par Modal.svelte et Palette.svelte. Les panneaux non modaux
// (FloatingPanel) n'en ont pas besoin : le reste de l'interface reste actif.

const FOCUSABLE_SELECTOR = [
  'a[href]',
  'button:not([disabled])',
  'input:not([disabled])',
  'select:not([disabled])',
  'textarea:not([disabled])',
  '[tabindex]:not([tabindex="-1"])',
].join(", ");

// Pile des dialogues montés : seul le sommet traite Tab (un dialogue ouvert
// par-dessus un autre — ex. la palette sur une modale — garde la main ; les
// pièges situés dessous ignorent l'événement au lieu de se voler le focus).
const stack: HTMLElement[] = [];

/** Éléments focusables du sous-arbre, hors `aria-hidden` et `inert`. */
export function focusableElements(root: HTMLElement): HTMLElement[] {
  return Array.from(root.querySelectorAll<HTMLElement>(FOCUSABLE_SELECTOR)).filter(
    (el) => !el.closest('[aria-hidden="true"]') && !el.closest("[inert]"),
  );
}

/**
 * Action Svelte : piège la navigation clavier (TAB / Maj+TAB) dans `node` et
 * restitue, à la destruction, le focus à l'élément actif au moment du montage.
 * Sensible à la pile : seul le dialogue le plus récemment monté traite Tab.
 * `focusContainer` (défaut `true`) déplace le focus vers le conteneur au
 * montage — les dialogues cibles portent `tabindex="-1"`. La Palette passe
 * `false` : son champ de saisie `autofocus` doit conserver le focus initial.
 */
export function trapFocus(node: HTMLElement, focusContainer = true) {
  const restore =
    document.activeElement instanceof HTMLElement ? document.activeElement : null;

  stack.push(node);

  if (focusContainer && !node.contains(document.activeElement)) {
    node.focus();
  }

  function onKeydown(ev: KeyboardEvent) {
    if (ev.key !== "Tab") return;
    if (stack[stack.length - 1] !== node) return; // un dialogue plus récent a la main
    const focusable = focusableElements(node);
    if (focusable.length === 0) {
      ev.preventDefault();
      node.focus();
      return;
    }
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    const active = document.activeElement;
    if (!node.contains(active)) {
      ev.preventDefault();
      first.focus();
    } else if (ev.shiftKey && active === first) {
      ev.preventDefault();
      last.focus();
    } else if (!ev.shiftKey && active === last) {
      ev.preventDefault();
      first.focus();
    }
  }

  // Filet de sécurité : la liste « focusables » peut contenir des éléments
  // invisibles (donc jamais atteints par Tab) ou en omettre d'atteignables ; le
  // navigateur peut alors sortir du dialogue sans que `onKeydown` ait détecté le
  // bord. Si le focus atterrit hors du sommet de pile, on le ramène à
  // l'intérieur (au dernier élément réellement focusable après Maj+Tab, au
  // premier sinon).
  let backwards = false;
  function trackDirection(ev: KeyboardEvent) {
    if (ev.key === "Tab") backwards = ev.shiftKey;
  }
  function onFocusIn(ev: FocusEvent) {
    if (stack[stack.length - 1] !== node) return;
    if (!(ev.target instanceof Node) || node.contains(ev.target)) return;
    const list = focusableElements(node);
    if (backwards) list.reverse();
    for (const el of list) {
      el.focus();
      if (node.contains(document.activeElement)) return;
    }
    node.focus();
  }

  document.addEventListener("keydown", trackDirection, true);
  document.addEventListener("keydown", onKeydown, true);
  document.addEventListener("focusin", onFocusIn, true);

  return {
    destroy() {
      document.removeEventListener("keydown", trackDirection, true);
      document.removeEventListener("keydown", onKeydown, true);
      document.removeEventListener("focusin", onFocusIn, true);
      const i = stack.lastIndexOf(node);
      if (i !== -1) stack.splice(i, 1);
      restore?.focus();
    },
  };
}

/**
 * Action Svelte pour un menu déroulant (`role="menu"` contenant des
 * `role="menuitem"`) : le focus va au premier élément à l'ouverture ; Tab et
 * Maj+Tab bouclent dans le menu (le focus n'en sort jamais au clavier) ; les
 * flèches haut/bas, Début et Fin naviguent ; Échap appelle `onclose`.
 */
export function menuNav(node: HTMLElement, onclose: () => void) {
  const items = () =>
    Array.from(node.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])'));

  items()[0]?.focus();

  function onKeydown(ev: KeyboardEvent) {
    if (ev.key === "Escape") {
      ev.preventDefault();
      ev.stopPropagation();
      onclose();
      return;
    }
    const list = items();
    if (list.length === 0) return;
    const i = list.indexOf(document.activeElement as HTMLElement);
    let next: number | null = null;
    if (ev.key === "Tab") next = ev.shiftKey ? (i <= 0 ? list.length - 1 : i - 1) : (i + 1) % list.length;
    else if (ev.key === "ArrowDown") next = (i + 1) % list.length;
    else if (ev.key === "ArrowUp") next = i <= 0 ? list.length - 1 : i - 1;
    else if (ev.key === "Home") next = 0;
    else if (ev.key === "End") next = list.length - 1;
    if (next === null) return;
    ev.preventDefault();
    list[next].focus();
  }

  node.addEventListener("keydown", onKeydown);
  return {
    update(fn: () => void) {
      onclose = fn;
    },
    destroy() {
      node.removeEventListener("keydown", onKeydown);
    },
  };
}
