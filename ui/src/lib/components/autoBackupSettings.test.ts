import { describe, expect, it } from "vitest";
import { autoBackupPatch, clampInterval, clampKeep, cleanDir } from "./autoBackupSettings";

describe("clampKeep", () => {
  it("borne le nombre de copies entre 1 et 100", () => {
    expect(clampKeep(0)).toBe(1);
    expect(clampKeep(10)).toBe(10);
    expect(clampKeep(150)).toBe(100);
    expect(clampKeep(2.7)).toBe(3);
  });

  it("retombe sur le défaut pour une valeur non numérique", () => {
    expect(clampKeep(Number.NaN)).toBe(10);
  });
});

describe("clampInterval", () => {
  it("borne l'intervalle entre 1 et 1440 minutes", () => {
    expect(clampInterval(0)).toBe(1);
    expect(clampInterval(10)).toBe(10);
    expect(clampInterval(60)).toBe(60);
    expect(clampInterval(5000)).toBe(1440);
    expect(clampInterval(2.6)).toBe(3);
  });

  it("retombe sur le défaut (10) pour une valeur non numérique", () => {
    expect(clampInterval(Number.NaN)).toBe(10);
  });
});

describe("cleanDir", () => {
  it("trimme et normalise les valeurs vides en null", () => {
    expect(cleanDir("  /mnt/backup  ")).toBe("/mnt/backup");
    expect(cleanDir("   ")).toBeNull();
    expect(cleanDir("")).toBeNull();
    expect(cleanDir(null)).toBeNull();
  });
});

describe("autoBackupPatch", () => {
  it("construit le patch avec dossier trimmé et copies bornées", () => {
    expect(autoBackupPatch(true, " /srv/backups ", 0)).toEqual({
      auto_backup_enabled: true,
      auto_backup_dir: "/srv/backups",
      auto_backup_keep: 1,
      auto_backup_interval_min: 10,
    });
    expect(autoBackupPatch(true, "/srv", 5, 60).auto_backup_interval_min).toBe(60);
  });

  it("désactivé : aucune suppression, dossier conservé tel quel", () => {
    expect(autoBackupPatch(false, "/srv/backups", 10)).toEqual({
      auto_backup_enabled: false,
      auto_backup_dir: "/srv/backups",
      auto_backup_keep: 10,
      auto_backup_interval_min: 10,
    });
  });
});
