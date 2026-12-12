import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { dismiss, notify, toasts } from "./toast.svelte";

beforeEach(() => {
  toasts.list = [];
  vi.useFakeTimers();
});
afterEach(() => {
  vi.useRealTimers();
});

describe("toast store", () => {
  it("notifie un message puis le retire", () => {
    notify("Enregistré");
    expect(toasts.list).toHaveLength(1);
    expect(toasts.list[0].text).toBe("Enregistré");
    dismiss(toasts.list[0].id);
    expect(toasts.list).toHaveLength(0);
  });

  it("garde au plus 4 toasts visibles", () => {
    for (let i = 0; i < 6; i++) notify(`m${i}`);
    expect(toasts.list.map((t) => t.text)).toEqual(["m2", "m3", "m4", "m5"]);
  });

  it("retire automatiquement un toast après la durée", () => {
    notify("auto");
    expect(toasts.list).toHaveLength(1);
    vi.advanceTimersByTime(2500);
    expect(toasts.list).toHaveLength(0);
  });
});