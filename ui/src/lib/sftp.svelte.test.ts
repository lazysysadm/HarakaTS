import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => [] }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

import type { TransferInfo } from "./api";
import { activeTransferCount, dropFinished, transferList, transfers } from "./sftp.svelte";

function transfer(id: number, state: TransferInfo["state"]): TransferInfo {
  return {
    id,
    session: "s1",
    direction: "upload",
    source: "/a",
    dest_dir: "/b",
    name: `fichier-${id}`,
    state,
    error: null,
    done: 0,
    total: 100,
    files_done: 0,
    files_total: 1,
    bps: 0,
    eta_s: null,
    current: null,
  };
}

beforeEach(() => {
  transfers.items = {};
});

describe("sftp transfers store", () => {
  it("liste triée par id et compte les transferts actifs", () => {
    transfers.items = {
      2: transfer(2, "queued"),
      1: transfer(1, "running"),
      3: transfer(3, "done"),
    };
    expect(transferList().map((t) => t.id)).toEqual([1, 2, 3]);
    expect(activeTransferCount()).toBe(2); // running + queued
  });

  it("dropFinished retire les transferts terminés/annulés/en erreur", () => {
    transfers.items = {
      1: transfer(1, "done"),
      2: transfer(2, "cancelled"),
      3: transfer(3, "error"),
      4: transfer(4, "running"),
    };
    dropFinished();
    expect(Object.keys(transfers.items)).toEqual(["4"]);
  });
});