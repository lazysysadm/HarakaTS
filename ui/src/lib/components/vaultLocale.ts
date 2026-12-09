import type { Settings } from "../api";

/** Réglages avec seule la langue changée, ou null si la langue est déjà celle du coffre. */
export function withVaultLocale(settings: Settings, chosen: string): Settings | null {
  if (!chosen || chosen === settings.locale) return null;
  return { ...settings, locale: chosen };
}

/**
 * Enregistre la langue choisie sur un écran de démarrage (création ou déverrouillage)
 * dans les réglages du coffre, sans rien modifier d'autre. Ne doit jamais bloquer
 * l'écran : une erreur est journalisée discrètement et avalée.
 */
export async function persistVaultLocale(
  get: () => Promise<Settings>,
  set: (settings: Settings) => Promise<unknown>,
  chosen: string,
): Promise<boolean> {
  try {
    const next = withVaultLocale(await get(), chosen);
    if (!next) return false;
    await set(next);
    return true;
  } catch (e) {
    console.warn("language not saved to the vault", e);
    return false;
  }
}
