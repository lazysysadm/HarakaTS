// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import Dashboard from "./Dashboard.svelte";
import { emptyTree, mockBackend, resetUiState, settingsFixture } from "../../test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

function renderDashboard(tree_get: () => unknown = () => emptyTree()) {
  mockBackend({
    tree_get,
    settings_get: () => settingsFixture(),
  });
  render(Dashboard);
}

describe("Dashboard", () => {
  it("affiche l'écran d'accueil quand l'arbre est vide et aucune session", async () => {
    renderDashboard();
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "HarakaTS" })).toBeTruthy(),
    );
  });

  it("affiche une alerte quand le chargement de l'arbre échoue", async () => {
    renderDashboard(() => {
      throw new Error("boom");
    });
    await waitFor(() => expect(screen.getByRole("alert")).toBeTruthy());
  });

  it("ouvre le menu principal", async () => {
    renderDashboard();
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "HarakaTS" })).toBeTruthy(),
    );
    await fireEvent.click(screen.getByRole("button", { name: /Menu/ }));
    expect(screen.getByRole("menu")).toBeTruthy();
  });

  it("menu principal : Échap le ferme et rend le focus au bouton ; Tab reste dans le menu", async () => {
    renderDashboard();
    await waitFor(() =>
      expect(screen.getByRole("heading", { name: "HarakaTS" })).toBeTruthy(),
    );
    const button = screen.getByRole("button", { name: /Menu/ });
    await fireEvent.click(button);
    const items = screen.getAllByRole("menuitem");
    expect(document.activeElement).toBe(items[0]);

    items[items.length - 1].focus();
    await fireEvent.keyDown(items[items.length - 1], { key: "Tab" });
    expect(document.activeElement).toBe(items[0]);

    await fireEvent.keyDown(items[0], { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    expect(document.activeElement).toBe(button);
  });
});
