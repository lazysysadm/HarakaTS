import { beforeEach, describe, expect, it, vi } from "vitest";

let list: { id: string; connection_id: string; title: string; state: string }[] = [];

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string) => {
    if (cmd === "session_list") return [...list];
    return null;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));

import { activateSession, connectedSessions, refreshSessions, sessions, stopSessions } from "./sessions.svelte";

function session(id: string, title: string, state = "connected") {
  return { id, connection_id: "conn", title, state };
}

beforeEach(() => {
  stopSessions();
  sessions.list = [];
  sessions.active = null;
  sessions.openedSeq = 0;
  sessions.cwd = {};
  list = [];
});

describe("sessions store", () => {
  it("refreshSessions trie par titre, corrige active et purge cwd", async () => {
    list = [session("b", "z"), session("a", "a"), session("c", "m")];
    sessions.active = "disparue";
    sessions.cwd = { disparue: "/vieux", a: "/home", b: "/tmp" };

    await refreshSessions();

    expect(sessions.list.map((s) => s.id)).toEqual(["a", "c", "b"]); // trié par titre
    expect(sessions.active).toBe("a"); // la disparue est remplacée par la 1re connectée
    expect(sessions.cwd).toEqual({ a: "/home", b: "/tmp" }); // la disparue est purgée
    expect(connectedSessions().map((s) => s.id)).toEqual(["a", "c", "b"]);
  });

  it("activateSession choisit la session active", async () => {
    await activateSession("s1");
    expect(sessions.active).toBe("s1");
  });
});