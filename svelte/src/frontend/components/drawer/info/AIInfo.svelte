<script lang="ts">
    import { onMount } from "svelte"
    import { fade } from "svelte/transition"
    import { AiManager } from "../../../ai/manager/AiManager"
    import { SuperSmartOperator, superSmartState } from "../../../ai/operator/SuperSmartOperator"
    import { audioLevelStore, resolveSttVariant, SpeechToText } from "../../../ai/stt/stt"
    import { resolveAudioCaptureSources, SttTelemetry } from "../../../ai/stt/sttTelemetry"
    import { PastorVoiceLock } from "../../../ai/stt/voiceLock"
    import { activePage, ai, aiCanRevertAutoPlay, aiLastProjectedRef, aiScene, aiSceneMeta, aiSttStatus, drawerTabsData, scriptures, settingsTab, sttTempDisabled, vadState } from "../../../stores"
    import { newToast } from "../../../utils/common"
    import { translateText } from "../../../utils/language"
    import { keysToID, sortByName } from "../../helpers/array"
    import Icon from "../../helpers/Icon.svelte"
    import MaterialButton from "../../inputs/MaterialButton.svelte"
    import MaterialDropdown from "../../inputs/MaterialDropdown.svelte"
    import MaterialToggleSwitch from "../../inputs/MaterialToggleSwitch.svelte"

    $: isEnabled = Boolean($ai.enabled)
    $: sttState = $aiSttStatus.state
    $: isListening = sttState === "listening"
    $: isPaused = sttState === "paused"
    $: isStarting = sttState === "starting"
    $: scene = $aiScene
    $: sceneMeta = $aiSceneMeta
    $: vad = $vadState
    $: activeModel = resolveSttVariant()
    $: meterPct = Math.min(100, Math.round($audioLevelStore * 160))
    $: stayOnPage = !$ai.navigateOnScripture
    $: hasVoiceLock = Boolean($ai.stt?.voiceLockEnabled) && PastorVoiceLock.hasEnrollment()
    $: captureSources = resolveAudioCaptureSources($ai.stt)
    $: ignoreInternalAudio = captureSources.ignoreInternalAudio
    $: aecWarning = isListening && captureSources.recordMic && !captureSources.recordSystemAudio && ignoreInternalAudio && $aiSttStatus.aecMode && $aiSttStatus.aecMode !== "all"

    onMount(() => {
        if ($ai.enabled) AiManager.triggerBackgroundPreload()
    })

    // Live Quick Controls synced directly with Smart Settings & AiManager
    $: bibleOptions = sortByName(keysToID($scriptures)).map((b) => ({
        value: b.id,
        label: b.name || b.id
    }))
    $: selectedBible = ($ai.bibleId && $scriptures[$ai.bibleId] ? $ai.bibleId : $drawerTabsData?.scripture?.activeSubTab) || bibleOptions[0]?.value || ""
    $: autoPresent = $ai.scripture?.confidence || "ask"
    $: detectPoints = $ai.detectPoints !== false
    $: language = $ai.stt?.language || "en"

    const confidenceOptions = [
        { value: "ask", label: translateText("ai.confidence_ask") },
        { value: "highest", label: translateText("ai.confidence_highest"), data: "> 95%" },
        { value: "high", label: translateText("ai.confidence_high"), data: "> 75%" },
        { value: "medium", label: translateText("ai.confidence_medium"), data: "> 50%" }
    ]

    const languageOptions = [
        { value: "en", label: "English" },
        { value: "auto", label: "Auto-Detect" },
        { value: "es", label: "Spanish" },
        { value: "fr", label: "French" },
        { value: "de", label: "German" },
        { value: "pt", label: "Portuguese" },
        { value: "it", label: "Italian" },
        { value: "nl", label: "Dutch" },
        { value: "pl", label: "Polish" },
        { value: "el", label: "Greek" },
        { value: "zh", label: "Chinese" },
        { value: "ja", label: "Japanese" },
        { value: "ko", label: "Korean" },
        { value: "vi", label: "Vietnamese" },
        { value: "ar", label: "Arabic" }
    ]

    function selectBible(bibleId: string) {
        ai.update((a) => ({ ...a, bibleId }))
        drawerTabsData.update((d) => {
            if (!d.scripture) d.scripture = { enabled: true, activeSubTab: bibleId }
            else d.scripture.activeSubTab = bibleId
            return d
        })
    }

    function updateAutoPresent(value: string) {
        ai.update((a) => ({
            ...a,
            scripture: { ...(a.scripture || {}), confidence: value as any }
        }))
    }

    function updateDetectPoints(value: boolean) {
        ai.update((a) => ({ ...a, detectPoints: value }))
    }

    function updateLanguage(value: string) {
        ai.update((a) => ({
            ...a,
            stt: { ...(a.stt || {}), language: value }
        }))
    }

    function updateStayOnPage(value: boolean) {
        ai.update((a) => ({ ...a, navigateOnScripture: !value }))
    }

    const superSmartModeOptions = [
        { value: "guide", label: "Guide Only (Read-Only)" },
        { value: "assist", label: "Approval Mode (1-Click)" },
        { value: "autonomous", label: "Autonomous Live" }
    ]

    function updateSuperSmart(enabled: boolean) {
        SuperSmartOperator.toggle(enabled)
    }

    function updateSuperSmartMode(value: string) {
        const next = value === "guide" || value === "assist" ? value : "autonomous"
        ai.update((a) => ({ ...a, superSmartMode: next }))
    }

    function openSmartSettings() {
        settingsTab.set("ai")
        activePage.set("settings")
    }

    async function toggleListening() {
        if (!isEnabled || isStarting) return
        if (isListening) {
            SpeechToText.pause()
        } else if (isPaused) {
            await SpeechToText.resume()
        } else {
            sttTempDisabled.set(false)
            await SpeechToText.enable()
        }
    }

    function stopListening() {
        sttTempDisabled.set(true)
        SpeechToText.disable()
    }

    async function copyLatencyReport() {
        const report = {
            capturedAt: new Date().toISOString(),
            activeModel,
            inputProfile: $ai.stt?.inputProfile || "mic",
            recordMicrophone: captureSources.recordMic,
            recordSystemAudio: captureSources.recordSystemAudio,
            ignoreInternalAudio,
            aecMode: $aiSttStatus.aecMode || "unknown",
            summary: SttTelemetry.getSummary()
        }
        try {
            await navigator.clipboard.writeText(JSON.stringify(report, null, 2))
            newToast("Copied STT latency report to clipboard")
        } catch {
            newToast("Clipboard write failed")
        }
    }
</script>

<div class="smart-monitor" in:fade={{ duration: 150 }}>
    <header class="monitor-header">
        <div class="header-left">
            <Icon id="ai" size={1.05} />
            <span class="view-title">Smart Monitor</span>
        </div>

        <MaterialButton icon="settings" style="border-radius: 0;" title="Open Settings → Smart" on:click={openSmartSettings} />
    </header>

    <div class="monitor-body">
        <!-- Live Input & Status Strip -->
        <section class="status-strip">
            <div class="status-row">
                <span class="status-dot" class:live={isListening} class:paused={isPaused} class:starting={isStarting} class:error={sttState === "error"}></span>
                <span class="status-text">
                    {#if !isEnabled}
                        Smart Assistant Disabled
                    {:else if isStarting}
                        {$aiSttStatus.message || "Warming up speech model..."}
                    {:else if isPaused}
                        Paused · {activeModel}
                    {:else if sttState === "error"}
                        {$aiSttStatus.message || "Microphone / Model Error"}
                    {:else if isListening && scene === "worship"}
                        Worship / Song ({sceneMeta.subLabel || "Music Active"})
                    {:else if isListening && scene === "prayer"}
                        {sceneMeta.subLabel || "Prayer Mode"}
                    {:else if isListening && scene === "crowd_reaction"}
                        {sceneMeta.subLabel || "Congregation: Amen / Applause"}
                    {:else if isListening && vad === "speaking"}
                        Receiving Speech{#if hasVoiceLock && typeof sceneMeta.speakerMatch === "number"} · Voice {Math.round(sceneMeta.speakerMatch * 100)}%{/if}
                    {:else if isListening && vad === "processing"}
                        Finalizing Segment
                    {:else if isListening}
                        Listening · {activeModel}
                    {:else}
                        Standby · {activeModel}
                    {/if}
                </span>
            </div>

            <div class="meter-track" title="Live microphone level">
                <div class="meter-fill" style="width: {isListening ? meterPct : 0}%;"></div>
            </div>

            {#if aecWarning}
                <div class="hint-banner">System AEC inactive ({$aiSttStatus.aecMode}) — speaker audio may still bleed.</div>
            {/if}

            <div class="status-actions">
                {#if isEnabled}
                    <MaterialButton variant={isListening ? "outlined" : "contained"} icon={isListening ? "pause" : "microphone"} style="flex: 1; border-radius: 0;" disabled={isStarting} on:click={toggleListening}>
                        {isStarting ? "Loading..." : isListening ? "Pause" : isPaused ? "Resume" : "Start Listening"}
                    </MaterialButton>
                    {#if isListening || isPaused}
                        <MaterialButton variant="outlined" icon="stop" style="border-radius: 0;" title="Stop engine completely" on:click={stopListening} />
                    {/if}
                    {#if $aiCanRevertAutoPlay}
                        <MaterialButton variant="outlined" icon="undo" style="border-radius: 0;" title="Revert last auto-played slide ({$aiLastProjectedRef || 'Alt+Z'})" on:click={() => AiManager.revertLastAutoPlay()}>
                            Revert (Alt+Z)
                        </MaterialButton>
                    {/if}
                    <MaterialButton variant="outlined" icon="copy" style="border-radius: 0;" title="Copy live STT latency & AEC diagnostics report" on:click={copyLatencyReport} />
                {:else}
                    <MaterialButton variant="contained" icon="settings" style="flex: 1; border-radius: 0;" on:click={openSmartSettings}>
                        Enable in Settings → Smart
                    </MaterialButton>
                {/if}
            </div>
        </section>

        <!-- Quick Live Controls -->
        <section class="quick-controls" class:locked={!isEnabled}>
            {#if bibleOptions.length > 0}
                <MaterialDropdown label="Bible" options={bibleOptions} value={selectedBible} on:change={(e) => selectBible(e.detail)} />
            {/if}

            <MaterialDropdown label="ai.auto_present" options={confidenceOptions} value={autoPresent} on:change={(e) => updateAutoPresent(e.detail)} />
            <MaterialDropdown label="settings.language" options={languageOptions} value={language} on:change={(e) => updateLanguage(e.detail)} />
            <MaterialToggleSwitch label="Detect Sermon Points" checked={detectPoints} on:change={(e) => updateDetectPoints(e.detail)} />
            <MaterialToggleSwitch label="Stay on Current Page" checked={stayOnPage} on:change={(e) => updateStayOnPage(e.detail)} />
        </section>

        <!-- Super Smart Operator (divemakeup-inspired 3-tier controls) -->
        <section class="operator-strip" class:locked={!isEnabled}>
            <MaterialToggleSwitch label="Super Smart Operator" checked={Boolean($ai.superSmart)} on:change={(e) => updateSuperSmart(e.detail)} />
            {#if $ai.superSmart}
                <MaterialDropdown
                    label="Control Mode"
                    options={superSmartModeOptions}
                    value={$ai.superSmartMode === "guide" || $ai.superSmartMode === "assist" ? $ai.superSmartMode : "autonomous"}
                    on:change={(e) => updateSuperSmartMode(e.detail)}
                />
                {#if $superSmartState.pendingAction}
                    <div class="operator-pending">
                        <span class="pending-text">{$superSmartState.pendingAction.title}</span>
                        <div class="operator-btns">
                            <MaterialButton variant="contained" style="border-radius: 0; min-height: 36px;" on:click={() => SuperSmartOperator.approvePending()}>Approve</MaterialButton>
                            <MaterialButton variant="outlined" style="border-radius: 0; min-height: 36px;" on:click={() => SuperSmartOperator.clearPending()}>Dismiss</MaterialButton>
                        </div>
                    </div>
                {/if}
                {#if $superSmartState.activeAction || $superSmartState.canUndo}
                    <div class="operator-meta">
                        <span class="meta-line">
                            {#if $superSmartState.humanTakeoverActive}
                                Manual takeover active
                            {:else if $superSmartState.activeAction}
                                {$superSmartState.activeAction.title} · {$superSmartState.activeAction.latencyMs} ms
                            {:else}
                                Ready ({$superSmartState.totalExecuted} executed)
                            {/if}
                        </span>
                        {#if $superSmartState.canUndo}
                            <MaterialButton variant="outlined" icon="undo" style="border-radius: 0; min-height: 32px;" on:click={() => SuperSmartOperator.undoLast()}>Undo</MaterialButton>
                        {/if}
                    </div>
                {/if}
            {/if}
        </section>
    </div>
</div>

<style>
    .smart-monitor {
        display: flex;
        flex-direction: column;
        height: 100%;
        background-color: var(--primary-darker);
        color: var(--text);
    }

    .monitor-header {
        padding: 0 12px;
        height: 40px;
        background-color: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        display: flex;
        align-items: center;
        justify-content: space-between;
        flex-shrink: 0;
    }

    .header-left {
        display: flex;
        align-items: center;
        gap: 8px;
    }

    .view-title {
        font-size: 0.92em;
        font-weight: 700;
        white-space: nowrap;
    }

    .operator-strip {
        display: flex;
        flex-direction: column;
        gap: 6px;
        padding-top: 10px;
        border-top: 1px solid rgba(255, 255, 255, 0.08);
    }

    .operator-pending {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding: 6px 8px;
        border: 1px solid var(--primary-lighter);
        background: var(--primary-darkest);
    }

    .pending-text {
        font-size: 0.8em;
        font-weight: 600;
        min-width: 0;
        overflow-wrap: break-word;
    }

    .operator-btns {
        display: flex;
        gap: 4px;
        flex-shrink: 0;
    }

    .operator-meta {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        font-size: 0.78em;
        opacity: 0.85;
    }

    .meta-line {
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }

    .monitor-body {
        flex: 1;
        overflow-y: auto;
        overscroll-behavior: contain;
        padding: 12px 14px;
        display: flex;
        flex-direction: column;
        gap: 14px;
    }

    .status-strip {
        display: flex;
        flex-direction: column;
        gap: 10px;
        padding-bottom: 14px;
        border-bottom: 1px solid rgba(255, 255, 255, 0.08);
    }

    .status-row {
        display: flex;
        align-items: center;
        gap: 8px;
    }

    .status-dot {
        width: 8px;
        height: 8px;
        border-radius: 50%;
        background: rgba(255, 255, 255, 0.28);
        flex-shrink: 0;
    }
    .status-dot.live {
        background: #34c759;
    }
    .status-dot.paused {
        background: #64d2ff;
    }
    .status-dot.starting {
        background: #ffd166;
    }
    .status-dot.error {
        background: #ff453a;
    }

    .status-text {
        font-size: 0.85em;
        font-weight: 600;
        overflow-wrap: break-word;
        min-width: 0;
    }

    .meter-track {
        height: 4px;
        border-radius: 999px;
        background: rgba(255, 255, 255, 0.08);
        overflow: hidden;
    }

    .meter-fill {
        height: 100%;
        border-radius: 999px;
        background: var(--secondary);
        transition: width 70ms linear;
    }

    .hint-banner {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding: 6px 8px;
        font-size: 0.78em;
        background: rgba(255, 209, 102, 0.1);
        border: 1px solid rgba(255, 209, 102, 0.35);
        color: #ffd166;
    }

    .status-actions {
        display: flex;
        gap: 8px;
    }

    .quick-controls {
        display: flex;
        flex-direction: column;
        gap: 2px;
    }

    .locked {
        opacity: 0.45;
        pointer-events: none;
    }
</style>
