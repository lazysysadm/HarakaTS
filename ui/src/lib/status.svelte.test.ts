import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => ({}) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

import { serverStatus, statusOf } from "./status.svelte";

describe("status store", () => {
  it("interprète l'état de joignabilité d'un serveur", () => {
    serverStatus.map = { joignable: true, injoignable: false };
    expect(statusOf("joignable")).toBe("up");
    expect(statusOf("injoignable")).toBe("down");
    expect(statusOf("inconnu")).toBe("unknown");
  });
});