// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import LanguagePicker from "./lib/components/LanguagePicker.svelte";
import { i18n } from "./lib/i18n.svelte";
import { resetUiState } from "./test/backend";

beforeEach(resetUiState);
afterEach(() => {
  cleanup();
  resetUiState();
});

describe("LanguagePicker", () => {
  it("propose les six langues et traduit l'écran en direct", async () => {
    render(LanguagePicker);
    const select = screen.getByLabelText("Langue") as HTMLSelectElement;
    expect(select.options.length).toBe(6);
    expect(select.value).toBe("fr");

    await fireEvent.change(select, { target: { value: "en" } });

    expect(i18n.locale).toBe("en");
    // Le libellé suit la langue choisie sans rechargement.
    expect(screen.getByLabelText("Language")).toBeTruthy();
  });
});
