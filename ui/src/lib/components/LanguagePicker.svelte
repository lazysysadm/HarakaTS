<script lang="ts">
  import { availableLocales, i18n, setLocale, t } from "../i18n.svelte";

  type Props = { id?: string };

  let { id = "language-picker" }: Props = $props();
</script>

<!-- Sélecteur compact des écrans de démarrage : change la langue immédiatement
     (tout l'écran se traduit en direct) sans toucher aux réglages du coffre. -->
<div class="lang">
  <label for={id}>{t("common.language")}</label>
  <select {id} value={i18n.locale} onchange={(ev) => setLocale(ev.currentTarget.value)}>
    {#each availableLocales() as l (l.code)}
      <option value={l.code}>{l.name}</option>
    {/each}
  </select>
</div>

<style>
  .lang { display: flex; justify-content: flex-end; align-items: center; gap: 8px; }
  .lang label { margin: 0; }
  .lang select { width: auto; padding: 3px 6px; font-size: var(--fs-sm); }
</style>
