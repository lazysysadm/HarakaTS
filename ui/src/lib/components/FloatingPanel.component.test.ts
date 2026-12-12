// @vitest-environment jsdom
import { cleanup, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import FloatingPanel from "./FloatingPanel.svelte";
import { resetUiState } from "../../test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

describe("FloatingPanel — accessibilité", () => {
  it("nomme les boutons de fermeture et de repli (non modal)", () => {
    render(FloatingPanel, { props: { title: "Journal de session", onclose: () => {} } });
    expect(screen.getByRole("button", { name: "Fermer" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Replier" })).toBeTruthy();
  });
});