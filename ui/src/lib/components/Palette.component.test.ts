// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import Palette from "./Palette.svelte";
import { emptyTree, resetUiState } from "../../test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

function renderPalette() {
  const onclose = vi.fn();
  const onselect = vi.fn();
  const onaction = vi.fn();
  render(Palette, {
    props: { tree: emptyTree(), onclose, onselect, onaction },
  });
  return { onclose, onselect, onaction };
}

describe("Palette — accessibilité", () => {
  it("est un dialogue modal nommé", () => {
    renderPalette();
    const dialog = screen.getByRole("dialog");
    expect(dialog.getAttribute("aria-modal")).toBe("true");
    expect(dialog.getAttribute("aria-label")).toBeTruthy();
  });

  it("ferme à la touche Échap", async () => {
    const { onclose } = renderPalette();
    await fireEvent.keyDown(screen.getByRole("textbox"), { key: "Escape" });
    expect(onclose).toHaveBeenCalledOnce();
  });

  it("TAB depuis le dernier élément ramène le focus à la saisie", async () => {
    renderPalette();
    const input = screen.getByRole("textbox") as HTMLInputElement;
    const buttons = screen.getAllByRole("button");
    const last = buttons[buttons.length - 1];
    last.focus();
    fireEvent.keyDown(document.body, { key: "Tab" });
    await waitFor(() => expect(document.activeElement).toBe(input));
  });

  it("Maj+TAB depuis la saisie ramène le focus au dernier élément", async () => {
    renderPalette();
    const input = screen.getByRole("textbox") as HTMLInputElement;
    const buttons = screen.getAllByRole("button");
    const last = buttons[buttons.length - 1];
    input.focus();
    fireEvent.keyDown(document.body, { key: "Tab", shiftKey: true });
    await waitFor(() => expect(document.activeElement).toBe(last));
  });
});