import { describe, expect, it, vi } from "vitest";
import type { Settings } from "../api";
import { persistVaultLocale, withVaultLocale } from "./vaultLocale";

function settings(locale: string): Settings {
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

describe("withVaultLocale", () => {
  it("ne modifie que la langue", () => {
    const s = settings("fr");
    expect(withVaultLocale(s, "de")).toEqual({ ...s, locale: "de" });
  });

  it("renvoie null si la langue est inchangée", () => {
    expect(withVaultLocale(settings("fr"), "fr")).toBeNull();
    expect(withVaultLocale(settings("fr"), "")).toBeNull();
  });
});

describe("persistVaultLocale", () => {
  it("enregistre les réglages avec seule la langue changée", async () => {
    const set = vi.fn().mockResolvedValue(undefined);
    const ok = await persistVaultLocale(async () => settings("fr"), set, "de");
    expect(ok).toBe(true);
    expect(set).toHaveBeenCalledTimes(1);
    expect(set.mock.calls[0][0]).toEqual({ ...settings("fr"), locale: "de" });
  });

  it("n'écrit rien si la langue est inchangée", async () => {
    const set = vi.fn();
    const ok = await persistVaultLocale(async () => settings("fr"), set, "fr");
    expect(ok).toBe(false);
    expect(set).not.toHaveBeenCalled();
  });

  it("avale une erreur de lecture sans bloquer", async () => {
    const set = vi.fn();
    const ok = await persistVaultLocale(
      async () => {
        throw new Error("boom");
      },
      set,
      "de",
    );
    expect(ok).toBe(false);
    expect(set).not.toHaveBeenCalled();
  });

  it("avale une erreur d'écriture sans bloquer", async () => {
    const set = vi.fn().mockRejectedValue(new Error("boom"));
    const ok = await persistVaultLocale(async () => settings("fr"), set, "de");
    expect(ok).toBe(false);
  });
});
