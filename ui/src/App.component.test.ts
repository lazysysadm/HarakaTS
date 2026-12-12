// @vitest-environment jsdom
// Fumée du routeur d'écrans : uninitialized → CreateVault, locked → Unlock,
// unlocked → Dashboard (réponses backend simulées minimales).
import { cleanup, render, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import App from "./App.svelte";
import {
  emptyTree,
  mockBackend,
  resetUiState,
  settingsFixture,
  vaultStatus,
} from "./test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

describe("App", () => {
  it("coffre absent → écran de création", async () => {
    mockBackend({
      vault_status: () => vaultStatus("uninitialized"),
    });
    render(App);
    await waitFor(() => {
      // CreateVault est le seul écran à demander la confirmation du mot de passe.
      expect(document.querySelector("#confirm")).toBeTruthy();
    });
  });

  it("coffre verrouillé → écran de déverrouillage", async () => {
    mockBackend({
      vault_status: () => vaultStatus("locked"),
    });
    render(App);
    await waitFor(() => {
      expect(document.querySelector("#master")).toBeTruthy();
      // Pas d'écran de création (champ de confirmation absent).
      expect(document.querySelector("#confirm")).toBeNull();
    });
  });

  it("coffre déverrouillé → tableau de bord", async () => {
    mockBackend({
      vault_status: () => vaultStatus("unlocked"),
      tree_get: () => emptyTree(),
      settings_get: () => settingsFixture("fr"),
    });
    render(App);
    await waitFor(() => {
      // La classe app-main n'est appliquée que sur l'état déverrouillé.
      expect(document.querySelector("main.app-main")).toBeTruthy();
    });
  });
});
