// @vitest-environment jsdom
import { cleanup, fireEvent, render, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import Unlock from "./lib/components/Unlock.svelte";
import type { Settings } from "./lib/api";
import { appState } from "./lib/state.svelte";
import { callsOf, mockBackend, resetUiState, settingsFixture, vaultStatus } from "./test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

async function submitUnlock(password: string) {
  await fireEvent.input(document.querySelector("#master") as HTMLInputElement, {
    target: { value: password },
  });
  // Bouton identifié par type : son libellé change avec la langue de l'écran.
  await fireEvent.click(document.querySelector('button[type="submit"]') as HTMLButtonElement);
}

describe("Unlock", () => {
  it("langue inchangée sur l'écran : aucun enregistrement de réglages", async () => {
    const calls = mockBackend({
      vault_integrity: () => true,
      vault_unlock: () => vaultStatus("unlocked"),
    });

    render(Unlock);
    await submitUnlock("mot-de-passe");

    await waitFor(() => expect(appState.status?.state).toBe("unlocked"));
    expect(callsOf(calls, "settings_set")).toHaveLength(0);
    expect(callsOf(calls, "settings_get")).toHaveLength(0);
  });

  it("langue changée via le sélecteur : un seul enregistrement, avec la nouvelle langue", async () => {
    let stateWhenSaved: string | null = "jamais-écrit";
    const calls = mockBackend({
      vault_integrity: () => true,
      vault_unlock: () => vaultStatus("unlocked"),
      settings_get: () => settingsFixture("fr"),
      settings_set: (args) => {
        stateWhenSaved = appState.status?.state ?? null;
        return (args as { patch: Settings }).patch;
      },
    });

    render(Unlock);
    // L'utilisateur passe l'écran en anglais via le sélecteur.
    const picker = document.querySelector("select") as HTMLSelectElement;
    await fireEvent.change(picker, { target: { value: "en" } });
    await submitUnlock("mot-de-passe");

    await waitFor(() => expect(appState.status?.state).toBe("unlocked"));
    const saved = callsOf(calls, "settings_set");
    expect(saved.length).toBe(1);
    expect((saved[0].args?.patch as Settings).locale).toBe("en");
    // Même règle de séquencement que la création (régression 0025).
    expect(stateWhenSaved).toBeNull();
  });

  it("échec d'écriture des réglages : le déverrouillage réussit quand même", async () => {
    mockBackend({
      vault_integrity: () => true,
      vault_unlock: () => vaultStatus("unlocked"),
      settings_get: () => settingsFixture("fr"),
      settings_set: () => {
        throw new Error("boom");
      },
    });

    render(Unlock);
    const picker = document.querySelector("select") as HTMLSelectElement;
    await fireEvent.change(picker, { target: { value: "en" } });
    await submitUnlock("mot-de-passe");

    await waitFor(() => expect(appState.status?.state).toBe("unlocked"));
    expect(appState.error).toBeNull();
  });
});
