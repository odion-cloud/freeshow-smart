<script lang="ts">
    import { uid } from "uid"
    import type { CustomVoiceAction, CustomVoiceCommand } from "../../../../types/ai/AiSettings"
    import Title from "../../../components/input/Title.svelte"
    import MaterialButton from "../../../components/inputs/MaterialButton.svelte"
    import MaterialDropdown from "../../../components/inputs/MaterialDropdown.svelte"
    import MaterialTextInput from "../../../components/inputs/MaterialTextInput.svelte"
    import MaterialToggleSwitch from "../../../components/inputs/MaterialToggleSwitch.svelte"
    import { keysToID, sortByName } from "../../../components/helpers/array"
    import { ai, drawerTabsData, scriptures } from "../../../stores"
    import { newToast } from "../../../utils/common"
    import { translateText } from "../../../utils/language"

    $: settings = $ai.scripture || {}
    $: bibleOptions = sortByName(keysToID($scriptures)).map((b) => ({
        value: b.id,
        label: b.name || b.id
    }))
    $: selectedBible = ($ai.bibleId && $scriptures[$ai.bibleId] ? $ai.bibleId : $drawerTabsData?.scripture?.activeSubTab) || bibleOptions[0]?.value || ""
    $: customCommands = ($ai.customVoiceCommands || []) as CustomVoiceCommand[]

    let newPhrase = ""
    let newAction: CustomVoiceAction = "next_verse"
    let newTargetBibleId = ""

    const customActionOptions: Array<{ value: CustomVoiceAction; label: string }> = [
        { value: "next_verse", label: "Next verse" },
        { value: "prev_verse", label: "Previous verse" },
        { value: "next_chapter", label: "Next chapter" },
        { value: "prev_chapter", label: "Previous chapter" },
        { value: "back_to_previous", label: "Previous scripture" },
        { value: "next_slide", label: "Next slide" },
        { value: "prev_slide", label: "Previous slide" },
        { value: "clear_scripture", label: "Clear scripture" },
        { value: "switch_translation", label: "Switch translation" }
    ]

    function actionLabel(action: CustomVoiceAction): string {
        return customActionOptions.find((o) => o.value === action)?.label || action
    }

    function addCustomCommand() {
        const clean = newPhrase.trim()
        if (clean.length < 2) {
            newToast("Enter a spoken trigger phrase (at least 2 characters).")
            return
        }
        const entry: CustomVoiceCommand = {
            id: uid(5),
            phrase: clean,
            action: newAction,
            ...(newAction === "switch_translation" && newTargetBibleId ? { targetBibleId: newTargetBibleId } : {})
        }
        ai.update((a) => ({
            ...a,
            customVoiceCommands: [...(a.customVoiceCommands || []), entry]
        }))
        newPhrase = ""
    }

    function removeCustomCommand(id: string) {
        ai.update((a) => ({
            ...a,
            customVoiceCommands: (a.customVoiceCommands || []).filter((c) => c.id !== id)
        }))
    }

    function updateScripture(key: string, value: any) {
        ai.update((a) => {
            if (!a.scripture) a.scripture = {}
            a.scripture[key] = value
            return a
        })
    }

    function updateRoot(key: string, value: any) {
        ai.update((a) => ({ ...a, [key]: value }))
    }

    function selectBible(bibleId: string) {
        updateRoot("bibleId", bibleId)
        drawerTabsData.update((d) => {
            if (!d.scripture) d.scripture = { enabled: true, activeSubTab: bibleId }
            else d.scripture.activeSubTab = bibleId
            return d
        })
    }

    const confidenceOptions = [
        { value: "ask", label: translateText("ai.confidence_ask") },
        { value: "highest", label: translateText("ai.confidence_highest"), data: "> 95%" },
        { value: "high", label: translateText("ai.confidence_high"), data: "> 75%" },
        { value: "medium", label: translateText("ai.confidence_medium"), data: "> 50%" }
    ]
</script>

<Title label="Scripture & Point Detection" icon="scripture" />

{#if bibleOptions.length > 0}
    <MaterialDropdown label="Bible Version" options={bibleOptions} value={selectedBible} on:change={(e) => selectBible(e.detail)} />
{/if}
<MaterialDropdown label="ai.auto_present" options={confidenceOptions} value={settings.confidence || "ask"} on:change={(e) => updateScripture("confidence", e.detail)} />
{#if settings.confidence && settings.confidence !== "ask"}
    <MaterialToggleSwitch label="Auto-Present Contextual Commands (Verse 2, Next, Back)" checked={(settings.autoPresentContextual ?? settings.autoPlayContextual) !== false} on:change={(e) => updateScripture("autoPresentContextual", e.detail)} />
{/if}
<MaterialToggleSwitch label="Detect Sermon Points for Queue" checked={$ai.detectPoints !== false} on:change={(e) => updateRoot("detectPoints", e.detail)} />
{#if $ai.detectPoints !== false}
    <MaterialToggleSwitch label="Auto-Save Sermon Points to Show Tab" checked={$ai.autoSavePointsToShow !== false} on:change={(e) => updateRoot("autoSavePointsToShow", e.detail)} />
{/if}
<MaterialToggleSwitch label="Navigate to Scripture Tab on Display" checked={Boolean($ai.navigateOnScripture)} on:change={(e) => updateRoot("navigateOnScripture", e.detail)} />
<MaterialToggleSwitch label="Navigate to Show Tab on AI Create" checked={Boolean($ai.navigateOnShowCreate)} on:change={(e) => updateRoot("navigateOnShowCreate", e.detail)} />

<Title label="Voice Commands" icon="microphone" />

<div class="cmd-block">
    <div class="cmd-heading">Switch Translation</div>
    <div class="cmd-chips">
        <span class="cmd-chip">give me NIV</span>
        <span class="cmd-chip">switch to ESV</span>
        <span class="cmd-chip">use King James</span>
    </div>

    <div class="cmd-heading">Custom Commands</div>
    <div class="cmd-builder">
        <div class="cmd-phrase">
            <MaterialTextInput label="Phrase, e.g. next slide" value={newPhrase} on:input={(e) => (newPhrase = String(e.detail || ""))} />
        </div>
        <div class="cmd-action">
            <MaterialDropdown label="Action" options={customActionOptions} value={newAction} on:change={(e) => (newAction = e.detail)} />
        </div>
        {#if newAction === "switch_translation" && bibleOptions.length > 0}
            <div class="cmd-target">
                <MaterialDropdown label="Version" options={bibleOptions} value={newTargetBibleId || selectedBible} on:change={(e) => (newTargetBibleId = e.detail)} />
            </div>
        {/if}
        <MaterialButton variant="outlined" icon="add" on:click={addCustomCommand}>Add</MaterialButton>
    </div>

    {#if customCommands.length > 0}
        <div class="cmd-list">
            {#each customCommands as cmd (cmd.id)}
                <div class="cmd-item">
                    <span class="cmd-item-phrase">"{cmd.phrase}"</span>
                    <span class="cmd-item-action">
                        {actionLabel(cmd.action)}{cmd.action === "switch_translation" && cmd.targetBibleId ? ` (${$scriptures[cmd.targetBibleId]?.name || cmd.targetBibleId})` : ""}
                    </span>
                    <MaterialButton icon="delete" title="Remove command" on:click={() => removeCustomCommand(cmd.id)} />
                </div>
            {/each}
        </div>
    {/if}
</div>

<style>
    .cmd-block {
        display: flex;
        flex-direction: column;
        gap: 8px;
        padding: 10px 12px;
        border-bottom: 1.2px solid var(--primary-lighter);
    }

    .cmd-heading {
        font-size: 0.8em;
        font-weight: 600;
        opacity: 0.82;
        text-transform: uppercase;
        letter-spacing: 0.04em;
    }

    .cmd-chips {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
        margin-bottom: 4px;
    }

    .cmd-chip {
        padding: 4px 10px;
        background: var(--primary-darkest);
        border: 1px solid var(--primary-lighter);
        font-family: monospace;
        font-size: 0.82em;
        opacity: 0.9;
    }

    .cmd-builder {
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        gap: 8px;
    }

    .cmd-phrase {
        flex: 2;
        min-width: 170px;
    }

    .cmd-action,
    .cmd-target {
        flex: 1;
        min-width: 150px;
    }

    .cmd-list {
        display: flex;
        flex-direction: column;
        gap: 4px;
        margin-top: 4px;
    }

    .cmd-item {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding: 4px 8px;
        background: var(--primary-darkest);
        border: 1px solid var(--primary-lighter);
        font-size: 0.85em;
    }

    .cmd-item-phrase {
        font-family: monospace;
        font-weight: 600;
    }

    .cmd-item-action {
        opacity: 0.78;
        margin-left: auto;
    }
</style>
