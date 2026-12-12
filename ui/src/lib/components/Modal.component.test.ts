// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import Modal from "./Modal.svelte";
import { resetUiState } from "../../test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

describe("Modal — accessibilité", () => {
  it("est un dialogue modal nommé par son titre", () => {
    render(Modal, { props: { title: "Réglages", onclose: () => {} } });
    const dialog = screen.getByRole("dialog", { name: "Réglages" });
    expect(dialog.getAttribute("aria-modal")).toBe("true");
  });

  it("expose un bouton de fermeture accessible", () => {
    render(Modal, { props: { title: "Réglages", onclose: () => {} } });
    expect(screen.getByRole("button", { name: "Fermer" })).toBeTruthy();
  });

  it("ferme à la touche Échap", async () => {
    const onclose = vi.fn();
    render(Modal, { props: { title: "Réglages", onclose } });
    await fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
    expect(onclose).toHaveBeenCalledOnce();
  });

  it("déplace le focus dans le dialogue à l'ouverture", async () => {
    const trigger = document.createElement("button");
    document.body.appendChild(trigger);
    trigger.focus();

    render(Modal, { props: { title: "Réglages", onclose: () => {} } });
    const dialog = screen.getByRole("dialog");
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));

    trigger.remove();
  });

  it("restitue le focus à l'élément déclencheur à la fermeture", async () => {
    const trigger = document.createElement("button");
    document.body.appendChild(trigger);
    trigger.focus();

    const { unmount } = render(Modal, { props: { title: "Réglages", onclose: () => {} } });
    unmount();
    await waitFor(() => expect(document.activeElement).toBe(trigger));

    trigger.remove();
  });
});