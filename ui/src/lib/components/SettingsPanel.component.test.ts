// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import SettingsPanel from "./SettingsPanel.svelte";
import type { Settings } from "../api";
import { mockBackend, resetUiState, settingsFixture } from "../../test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

/** Fixture avec la sauvegarde automatique activée sur un dossier. */
function autoBackupSettings(overrides: Partial<Settings> = {}): Settings {
  return {
    ...settingsFixture(),
    auto_backup_enabled: true,
    auto_backup_dir: "/mnt/backups-externes",
    auto_backup_keep: 10,
    auto_backup_interval_min: 10,
    ...overrides,
  };
}

async function renderPanel(settings: Settings, extra: Record<string, unknown> = {}) {
  const calls = mockBackend({
    settings_get: () => settings,
    settings_set: () => settings,
    known_hosts_list: () => [],
    session_logs_list: () => [],
    ssh_agent_status: () => ({ available: false, keys: [] }),
    status_refresh: () => null,
    ...extra,
  });
  const errors: string[] = [];
  render(SettingsPanel, { props: { onerror: (m: string) => errors.push(m) } });
  // Signal de prêt : la case de la section reflète les réglages chargés (le
  // rendu initial précède le settings_get asynchrone).
  await waitFor(() => {
    const checkbox = screen.getByRole("checkbox", {
      name: /Copier automatiquement/i,
    }) as HTMLInputElement;
    expect(checkbox.checked).toBe(settings.auto_backup_enabled);
  });
  return { calls, errors };
}

/** Patch reçu par settings_set lors d'un clic sur Enregistrer. */
async function saveAndGetPatch(calls: ReturnType<typeof mockBackend>): Promise<Settings> {
  const before = calls.filter((c) => c.cmd === "settings_set").length;
  await fireEvent.click(screen.getByRole("button", { name: /Enregistrer/ }));
  await waitFor(() =>
    expect(calls.filter((c) => c.cmd === "settings_set").length).toBe(before + 1),
  );
  const call = calls.filter((c) => c.cmd === "settings_set").at(-1);
  return call?.args?.patch as Settings;
}

// Le panneau contient d'autres champs numériques : les deux champs de la
// section sont identifiés par leurs bornes (uniques dans le panneau).
const keepInput = () => document.querySelector('input[type="number"][min="1"][max="100"]');
const intervalInput = () => document.querySelector('input[type="number"][min="1"][max="1440"]');

/** Bascule une case à cocher en déclenchant la liaison Svelte (input + change). */
async function setChecked(el: HTMLInputElement, value: boolean) {
  el.checked = value;
  await fireEvent(el, new Event("input", { bubbles: true }));
  await fireEvent(el, new Event("change", { bubbles: true }));
}

describe("SettingsPanel — section Sauvegarde automatique", () => {
  it("case décochée : dossier, nombre de copies et intervalle sont masqués", async () => {
    // Comportement constaté : la case décochée retire la section du DOM
    // (champs masqués, pas désactivés) — rien n'est modifiable ni visible.
    await renderPanel(autoBackupSettings({ auto_backup_enabled: false }));

    const checkbox = screen.getByRole("checkbox", {
      name: /Copier automatiquement/i,
    }) as HTMLInputElement;
    expect(checkbox.checked).toBe(false);
    expect(keepInput()).toBeNull();
    expect(intervalInput()).toBeNull();
    expect(screen.queryByRole("button", { name: /Choisir le dossier/ })).toBeNull();
  });

  it("cocher la case envoie le bon patch à settings_set", async () => {
    const { calls, errors } = await renderPanel(
      autoBackupSettings({ auto_backup_enabled: false, auto_backup_dir: null }),
    );

    const checkbox = screen.getByRole("checkbox", {
      name: /Copier automatiquement/i,
    }) as HTMLInputElement;
    await setChecked(checkbox, true);
    await waitFor(() => expect(keepInput()).toBeTruthy());

    const patch = await saveAndGetPatch(calls);
    expect(patch.auto_backup_enabled).toBe(true);
    expect(patch.auto_backup_dir).toBeNull();
    expect(patch.auto_backup_keep).toBe(10);
    expect(patch.auto_backup_interval_min).toBe(10);
    expect(errors).toEqual([]);
  });

  it("valeurs hors bornes ramenées dans les bornes avant envoi", async () => {
    const { calls } = await renderPanel(autoBackupSettings());

    await fireEvent.input(keepInput() as HTMLInputElement, { target: { value: "500" } });
    await fireEvent.input(intervalInput() as HTMLInputElement, { target: { value: "0" } });

    const patch = await saveAndGetPatch(calls);
    expect(patch.auto_backup_keep).toBe(100);
    expect(patch.auto_backup_interval_min).toBe(1);
  });

  it("le sélecteur de dossier renseigne le dossier ; l'annulation ne change rien", async () => {
    let picked: string | null = "/srv/nas/harakats";
    const { calls } = await renderPanel(autoBackupSettings({ auto_backup_dir: null }), {
      pick_folder: () => picked,
    });

    // Sélection effective : le chemin s'affiche puis part dans le patch.
    await fireEvent.click(screen.getByRole("button", { name: /Choisir le dossier/ }));
    await waitFor(() => expect(screen.getByText("/srv/nas/harakats")).toBeTruthy());

    // Annulation (pick_folder → null) : le dossier affiché ne change pas.
    picked = null;
    await fireEvent.click(screen.getByRole("button", { name: /Choisir le dossier/ }));
    expect(screen.getByText("/srv/nas/harakats")).toBeTruthy();

    const patch = await saveAndGetPatch(calls);
    expect(patch.auto_backup_dir).toBe("/srv/nas/harakats");
  });
});
