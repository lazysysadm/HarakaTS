// @vitest-environment jsdom
import { fireEvent } from "@testing-library/svelte";
import { afterEach, describe, expect, it } from "vitest";
import { menuNav, trapFocus } from "./a11y";

function makeDialog(html: string): HTMLElement {
  const el = document.createElement("div");
  el.tabIndex = -1;
  el.innerHTML = html;
  document.body.appendChild(el);
  return el;
}

describe("trapFocus — dialogues superposés", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("seul le dialogue au sommet piège Tab ; le précédent redevient actif à la fermeture", () => {
    const modal = makeDialog('<button id="m1">m1</button><button id="m2">m2</button>');
    const palette = makeDialog(
      '<input id="p-input" /><button id="p1">p1</button><button id="p2">p2</button>',
    );

    const trapModal = trapFocus(modal); // monté en premier
    const trapPalette = trapFocus(palette); // par-dessus (sommet)

    const input = palette.querySelector<HTMLInputElement>("#p-input")!;
    const p2 = palette.querySelector<HTMLButtonElement>("#p2")!;
    const m1 = modal.querySelector<HTMLButtonElement>("#m1")!;
    const m2 = modal.querySelector<HTMLButtonElement>("#m2")!;

    // Tab depuis le dernier élément de la palette → retour au premier, sans
    // s'échapper dans la modale sous-jacente.
    p2.focus();
    fireEvent.keyDown(document.body, { key: "Tab" });
    expect(document.activeElement).toBe(input);

    // Maj+Tab depuis le premier → dernier.
    input.focus();
    fireEvent.keyDown(document.body, { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(p2);

    // Fermeture de la palette : la modale (sommet) redevient le piège actif.
    trapPalette.destroy();
    m2.focus();
    fireEvent.keyDown(document.body, { key: "Tab" });
    expect(document.activeElement).toBe(m1);

    trapModal.destroy();
  });
  it("ramène le focus dans le dialogue s'il en sort sans que le bord ait été détecté", () => {
    const outside = document.createElement("button");
    outside.id = "outside";
    document.body.appendChild(outside);
    const dlg = makeDialog('<button id="d1">d1</button><button id="d2">d2</button>');
    const trap = trapFocus(dlg);
    const d1 = dlg.querySelector<HTMLButtonElement>("#d1")!;
    const d2 = dlg.querySelector<HTMLButtonElement>("#d2")!;

    // Tab : le navigateur sort du dialogue (élément final invisible, par ex.).
    fireEvent.keyDown(document.body, { key: "Tab" });
    outside.focus();
    expect(document.activeElement).toBe(d1);

    // Maj+Tab : retour par le dernier élément.
    fireEvent.keyDown(document.body, { key: "Tab", shiftKey: true });
    outside.focus();
    expect(document.activeElement).toBe(d2);

    trap.destroy();
    outside.focus();
    expect(document.activeElement).toBe(outside);
  });
});

describe("menuNav — menu déroulant", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  function makeMenu() {
    const menu = document.createElement("div");
    menu.setAttribute("role", "menu");
    menu.innerHTML =
      '<button role="menuitem" id="a">a</button><button role="menuitem" id="b">b</button><button role="menuitem" id="c">c</button>';
    document.body.appendChild(menu);
    let closed = 0;
    const act = menuNav(menu, () => closed++);
    const id = (x: string) => menu.querySelector<HTMLElement>("#" + x)!;
    return { menu, act, id, closed: () => closed };
  }

  it("focus sur le premier élément ; Tab et Maj+Tab bouclent dans le menu", () => {
    const { id, act } = makeMenu();
    expect(document.activeElement).toBe(id("a"));
    fireEvent.keyDown(id("a"), { key: "Tab" });
    expect(document.activeElement).toBe(id("b"));
    id("c").focus();
    fireEvent.keyDown(id("c"), { key: "Tab" });
    expect(document.activeElement).toBe(id("a"));
    fireEvent.keyDown(id("a"), { key: "Tab", shiftKey: true });
    expect(document.activeElement).toBe(id("c"));
    act.destroy();
  });

  it("flèches, Début, Fin naviguent ; Échap ferme", () => {
    const { id, act, closed } = makeMenu();
    fireEvent.keyDown(id("a"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(id("b"));
    fireEvent.keyDown(id("b"), { key: "End" });
    expect(document.activeElement).toBe(id("c"));
    fireEvent.keyDown(id("c"), { key: "Home" });
    expect(document.activeElement).toBe(id("a"));
    fireEvent.keyDown(id("a"), { key: "ArrowUp" });
    expect(document.activeElement).toBe(id("c"));
    expect(closed()).toBe(0);
    fireEvent.keyDown(id("c"), { key: "Escape" });
    expect(closed()).toBe(1);
    act.destroy();
  });
});
