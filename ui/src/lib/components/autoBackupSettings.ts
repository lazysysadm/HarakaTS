/** Patch « sauvegarde automatique » construit depuis l'état du panneau Réglages. */
export interface AutoBackupPatch {
  auto_backup_enabled: boolean;
  auto_backup_dir: string | null;
  auto_backup_keep: number;
  auto_backup_interval_min: number;
}

/** Nombre de copies borné 1..100 ; valeur invalide → 10 (défaut). */
export function clampKeep(keep: number): number {
  if (!Number.isFinite(keep)) return 10;
  return Math.min(100, Math.max(1, Math.round(keep)));
}

/** Intervalle minimal entre deux copies, en minutes : borné 1..1440 ; valeur invalide → 10 (défaut). */
export function clampInterval(minutes: number): number {
  if (!Number.isFinite(minutes)) return 10;
  return Math.min(1440, Math.max(1, Math.round(minutes)));
}

/** Dossier trimmé (chaîne vide ou blancs → null = aucun dossier défini). */
export function cleanDir(dir: string | null): string | null {
  const trimmed = (dir ?? "").trim();
  return trimmed === "" ? null : trimmed;
}

export function autoBackupPatch(
  enabled: boolean,
  dir: string | null,
  keep: number,
  intervalMin = 10,
): AutoBackupPatch {
  return {
    auto_backup_enabled: enabled,
    auto_backup_dir: cleanDir(dir),
    auto_backup_keep: clampKeep(keep),
    auto_backup_interval_min: clampInterval(intervalMin),
  };
}
