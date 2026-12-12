// Backend Tauri simulé pour les tests de composants (environnement jsdom).
// Chaque appel IPC est journalisé dans l'ordre exact : les tests de
// séquencement s'appuient sur ce journal, jamais sur des attentes réelles.
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Settings, TreeDto, VaultStatus } from "../lib/api";
import { setLocale } from "../lib/i18n.svelte";
import { appState } from "../lib/state.svelte";

/** Appel IPC reçu par le simulateur. */
export interface RecordedCall {
  cmd: string;
  args?: Record<string, unknown>;
}

type Handler = (args?: Record<string, unknown>) => unknown;

export function vaultStatus(state: VaultStatus["state"]): VaultStatus {
  return {
    state,
    keyring_available: false,
    keyring_cache_enabled: false,
    autolock_minutes: 15,
    data_dir: "/tmp/harakats-test",
    vault_id: state === "unlocked" ? "vault-test" : null,
    app_version: "1.0.11",
  };
}

export function settingsFixture(locale = "fr"): Settings {
  return {
    autolock_minutes: 15,
    lock_on_suspend: true,
    lock_on_session_lock: true,
    disconnect_on_lock: true,
    keyring_cache: false,
    clipboard_default: "bidirectional",
    osc52_max_bytes: 100_000,
    paste_confirm_multiline: true,
    copy_on_select: false,
    clipboard_clear_seconds: 30,
    locale,
    theme: "system",
    terminal_font_size: 11,
    terminal_scrollback: 10_000,
    terminal_in_tabs: false,
    terminal_highlight: true,
    server_status: false,
    server_status_interval_s: 60,
    external_editor: null,
    transfer_parallelism: 3,
    sftp_follow_terminal: false,
    session_log_encrypt: true,
    session_log_retention_days: 30,
    reconnect: { enabled: true, max_attempts: 8, backoff_max_s: 30 },
    auto_backup_enabled: false,
    auto_backup_dir: null,
    auto_backup_keep: 10,
    auto_backup_interval_min: 10,
  };
}

export function emptyTree(): TreeDto {
  return {
    folders: [],
    connections: [],
    credentials: [],
    macros: [],
    recents: [],
    ui_state: {},
  };
}

/**
 * Installe le backend simulé. `handlers` mappe commande → réponse ; une
 * commande non prévue échoue bruyamment (le test le voit dans `appState.error`).
 * Les commandes d'événements (listen/unlisten) reçoivent une réponse par défaut.
 * Retourne le journal des appels, dans l'ordre.
 */
export function mockBackend(
  handlers: Record<string, Handler>,
  calls: RecordedCall[] = [],
): RecordedCall[] {
  clearMocks();
  let nextEventId = 0;
  mockIPC((cmd: string, args?: unknown) => {
    calls.push({ cmd, args: args as Record<string, unknown> | undefined });
    if (cmd === "plugin:event|listen") {
      return ++nextEventId;
    }
    if (cmd === "plugin:event|unlisten") {
      return null;
    }
    const handler = handlers[cmd];
    if (handler === undefined) {
      throw new Error(`commande non simulée dans le test : ${cmd}`);
    }
    return handler(args as Record<string, unknown> | undefined);
  });
  // mockIPC laisse __TAURI_EVENT_PLUGIN_INTERNALS__ vide ; _unlisten appelle
  // unregisterListener dessus, sinon rejet non géré au démontage des composants.
  (window as unknown as { __TAURI_EVENT_PLUGIN_INTERNALS__: unknown }).__TAURI_EVENT_PLUGIN_INTERNALS__ =
    {
      registerListener: () => undefined,
      unregisterListener: () => undefined,
    };
  return calls;
}

/** Commandes du simulateur (filtre du journal). */
export function callsOf(calls: RecordedCall[], cmd: string): RecordedCall[] {
  return calls.filter((c) => c.cmd === cmd);
}

/** Réinitialise les singletons d'interface entre deux tests d'un même fichier.
 *  Volontairement sans clearMocks : le démontage des composants déclenche des
 *  désinscriptions d'événements asynchrones qui doivent encore trouver le
 *  simulateur (chaque test réinstalle le sien via mockBackend). */
export function resetUiState(): void {
  appState.status = null;
  appState.error = null;
  appState.busy = false;
  localStorage.clear();
  setLocale("fr");
}

export { clearMocks };
