<script lang="ts">
    import Icon from "../../../components/helpers/Icon.svelte"
    import { smartSettingsTab } from "./smartSettingsState"
</script>

<div class="smart-top-tabs">
    <button type="button" class="tab-btn" class:active={$smartSettingsTab === "config"} on:click={() => smartSettingsTab.set("config")}>
        <Icon id="options" size={0.9} white={$smartSettingsTab === "config"} />
        <span>Configuration</span>
    </button>

    <button type="button" class="tab-btn" class:active={$smartSettingsTab === "models"} on:click={() => smartSettingsTab.set("models")}>
        <Icon id="download" size={0.9} white={$smartSettingsTab === "models"} />
        <span>Models</span>
    </button>
</div>

<style>
    .smart-top-tabs {
        display: flex;
        width: 100%;
        background-color: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        margin-bottom: 16px;
    }

    .tab-btn {
        flex: 1;
        width: 50%;
        display: flex;
        align-items: center;
        justify-content: center;
        gap: 8px;
        min-height: 40px;
        padding: 0 14px;
        border: none;
        border-bottom: 2px solid transparent;
        border-radius: 0;
        background: var(--primary-darkest);
        color: var(--text);
        font-family: inherit;
        font-size: 0.92em;
        font-weight: 600;
        cursor: pointer;
        opacity: 0.72;
        transition: background-color 0.14s ease, opacity 0.14s ease, border-color 0.14s ease;
    }

    .tab-btn:hover {
        opacity: 1;
        background: var(--hover);
    }

    .tab-btn.active {
        opacity: 1;
        background: var(--primary-darker);
        border-bottom: 2px solid var(--secondary);
    }
</style>
