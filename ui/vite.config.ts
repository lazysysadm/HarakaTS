import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: { port: 1420, strictPort: true },
  envPrefix: ["VITE_", "TAURI_"],
  build: { target: "es2022", sourcemap: false },
  // Sous vitest uniquement : résoudre `svelte` côté client, sinon l'entrée
  // serveur fait échouer `mount()` des tests de composants.
  resolve: process.env.VITEST ? { conditions: ["browser"] } : undefined,
  // Deux projets de tests : les tests de fonctions pures restent en node ;
  // les tests de composants (`*.component.test.ts`) montent des composants
  // Svelte et exigent l'environnement jsdom — c'est aussi ce qui bascule la
  // transformation en mode client (sinon Svelte se résout en entrée serveur
  // et `mount()` échoue). Le docblock `// @vitest-environment jsdom` dans ces
  // fichiers documente l'environnement en plus du projet.
  test: {
    projects: [
      {
        test: {
          name: "node",
          environment: "node",
          include: ["src/**/*.test.ts"],
          exclude: ["src/**/*.component.test.ts"],
        },
      },
      {
        test: {
          name: "components",
          environment: "jsdom",
          include: ["src/**/*.component.test.ts"],
        },
      },
    ],
  },
});
