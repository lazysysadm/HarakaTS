// @vitest-environment jsdom
// Régression 0025 : la langue choisie doit être ENREGISTRÉE avant la
// publication de `appState.status` (sinon le Dashboard relaît l'ancienne
// langue du coffre en parallèle). Sur l'ancien ordre — publication puis
// écriture — le test doit échouer (voir 0031 pour la preuve).
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import CreateVault from "./lib/components/CreateVault.svelte";
import type { Settings } from "./lib/api";
import { appState } from "./lib/state.svelte";
import { setLocale } from "./lib/i18n.svelte";
import { callsOf, mockBackend, resetUiState, settingsFixture, vaultStatus } from "./test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

async function submitVault(password: string) {
  await fireEvent.input(document.querySelector("#master") as HTMLInputElement, {
    target: { value: password },
  });
  await fireEvent.input(document.querySelector("#confirm") as HTMLInputElement, {
    target: { value: password },
  });
  await fireEvent.click(screen.getByRole("button"));
}

describe("CreateVault", () => {
  it("enregistre la langue choisie avant de publier le statut déverrouillé", async () => {
    let stateWhenSaved: string | null = "jamais-écrit";
    const calls = mockBackend({
      vault_create: () => vaultStatus("unlocked"),
      settings_get: () => settingsFixture("fr"),
      settings_set: (args) => {
        stateWhenSaved = appState.status?.state ?? null;
        return (args as { patch: Settings }).patch;
      },
    });

    setLocale("en");
    render(CreateVault);
    await submitVault("mot-de-passe-tres-long");

    await waitFor(() => expect(appState.status?.state).toBe("unlocked"));
    const saved = callsOf(calls, "settings_set");
    expect(saved.length).toBe(1);
    expect((saved[0].args?.patch as Settings).locale).toBe("en");
    // Cœur du test de régression : au moment de l'écriture, le statut n'est
    // PAS encore publié (null). Avec l'ordre inversé, il vaudrait "unlocked".
    expect(stateWhenSaved).toBeNull();
  });

  it("échec de lecture des réglages : la création réussit quand même", async () => {
    mockBackend({
      vault_create: () => vaultStatus("unlocked"),
      settings_get: () => {
        throw new Error("boom");
      },
    });

    render(CreateVault);
    await submitVault("mot-de-passe-tres-long");

    await waitFor(() => expect(appState.status?.state).toBe("unlocked"));
    expect(appState.error).toBeNull();
  });
});
