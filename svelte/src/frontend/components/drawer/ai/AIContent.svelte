<script lang="ts">
    import { onMount } from "svelte"
    import { fade } from "svelte/transition"
    import type { AiSuggestion } from "../../../../types/ai/Ai"
    import { AiManager } from "../../../ai/manager/AiManager"
    import { aiRealtimeClient } from "../../../ai/realtimeSocket"
    import { startScripture } from "../../actions/apiHelper"
    import { addAiActivityLog, ai, aiSuggestions } from "../../../stores"
    import { newToast } from "../../../utils/common"
    import Icon from "../../helpers/Icon.svelte"
    import MaterialButton from "../../inputs/MaterialButton.svelte"

    type QueueItem = {
        id: string
        kind: "scripture" | "point" | "translation"
        kindLabel: string
        title: string
        icon: string
        timestamp: string
        confidence: number
        scriptures: string[]
        alternatives: Array<{ content: string; label?: string; confidence?: number }>
        isAutoPresented: boolean
        suggestion: AiSuggestion
    }

    let filterMode: "all" | "scripture" | "point" = "all"
    let presentedIds = new Set<string>()

    $: queueItems = $aiSuggestions.map(suggestionToItem)
    $: filteredItems = filterMode === "all" ? queueItems : queueItems.filter((i) => i.kind === filterMode)

    function cleanTranslationSuffix(val?: string): string {
        if (!val) return ""
        return val.replace(/\s*\([a-f0-9]{6,}\)\s*$/i, "").trim()
    }

    function suggestionToItem(s: AiSuggestion): QueueItem {
        const timestamp = new Date(s.timestamp || Date.now()).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
        const isPoint = s.action === "present_point"
        const isTranslation = s.action === "open_scripture"
        const cleanTitle = cleanTranslationSuffix(s.content) || s.content

        return {
            id: s.id,
            kind: isPoint ? "point" : isTranslation ? "translation" : "scripture",
            kindLabel: isPoint ? "Sermon point" : isTranslation ? "Translation" : "Scripture",
            title: isPoint || isTranslation ? cleanTitle : s.scriptureTranslation ? `${cleanTitle} (${cleanTranslationSuffix(s.scriptureTranslation)})` : cleanTitle,
            icon: isPoint ? "notes" : "scripture",
            timestamp,
            confidence: s.confidence,
            scriptures: Array.isArray(s.scriptures) ? s.scriptures : [],
            alternatives: Array.isArray(s.alternatives) ? s.alternatives : [],
            isAutoPresented: s.action === "presented",
            suggestion: s
        }
    }

    function openAttachedVerse(reference: string) {
        const bibleId = $ai.bibleId
        startScripture(bibleId ? { reference, id: bibleId } : { reference })
    }

    function clearQueue() {
        AiManager.clearQueue()
        presentedIds = new Set()
    }

    async function copyQueue() {
        if (!filteredItems.length) return
        const lines = filteredItems.map((item) => {
            const extra = item.scriptures.length ? ` (${item.scriptures.join(", ")})` : ""
            return `[${item.kindLabel}] ${item.title}${extra}`
        })
        await navigator.clipboard.writeText(lines.join("\n"))
        newToast("Detection Queue copied to clipboard")
    }

    function removeItem(id: string) {
        aiSuggestions.update((items) => items.filter((item) => item.id !== id))
    }

    onMount(() => {
        void aiRealtimeClient.connect()
        const pruneTimer = setInterval(() => AiManager.pruneExpiredSuggestions(), 15000)
        return () => clearInterval(pruneTimer)
    })

    function displayItem(item: QueueItem) {
        if (item.suggestion.trigger) {
            item.suggestion.trigger()
        } else if (item.kind === "point") {
            AiManager.presentSermonPoint(item.suggestion.content)
        } else {
            const bibleId = $ai.bibleId
            startScripture(bibleId ? { reference: item.suggestion.content, id: bibleId } : { reference: item.suggestion.content })
        }

        addAiActivityLog("info", item.kind === "point" ? "brain" : "scripture", `Displayed: ${item.title}`)
        presentedIds.add(item.id)
        presentedIds = presentedIds
    }
</script>

<div class="queue-panel" in:fade={{ duration: 150 }}>
    <header class="queue-header">
        <div class="header-left">
            <Icon id="queue_play_next" size={1.05} />
            <span class="view-title">Detection Queue</span>
            {#if queueItems.length > 0}
                <span class="queue-count">{queueItems.length}</span>
            {/if}
        </div>

        <div class="header-actions-row">
            <div class="filter-pills">
                <button class="filter-pill" class:active={filterMode === "all"} on:click={() => (filterMode = "all")}>All</button>
                <button class="filter-pill" class:active={filterMode === "scripture"} on:click={() => (filterMode = "scripture")}>Scriptures</button>
                <button class="filter-pill" class:active={filterMode === "point"} on:click={() => (filterMode = "point")}>Points</button>
            </div>

            <MaterialButton icon="copy" style="border-radius: 0;" title="Copy queued items" disabled={filteredItems.length === 0} on:click={copyQueue} />
            <MaterialButton icon="delete" style="border-radius: 0;" title="Clear all queued items" disabled={queueItems.length === 0} on:click={clearQueue} />
        </div>
    </header>

    <div class="queue-scroll">
        {#if filteredItems.length === 0}
            <div class="empty-state" in:fade={{ duration: 150 }}>
                <p class="empty-title">No detections yet</p>
                <p class="empty-sub">Spoken scriptures and key sermon points will appear here ready for one-click display.</p>
            </div>
        {:else}
            <div class="queue-list">
                {#each filteredItems as item (item.id)}
                    <div class="queue-row">
                        <div class="row-content">
                            <button class="row-main" on:click={() => displayItem(item)} title="Click to display on output">
                                <div class="row-meta">
                                    <span class="kind-label" class:point={item.kind === "point"}>
                                        <Icon id={item.icon} size={0.8} />
                                        {item.kindLabel}
                                    </span>
                                    <span class="row-time">{item.timestamp}</span>
                                </div>
                                <span class="row-title">{item.title}</span>
                            </button>

                            {#if item.scriptures.length > 0 || item.alternatives.length > 0}
                                <div class="attached-verses">
                                    {#each item.scriptures as ref}
                                        <button class="verse-chip" on:click={() => openAttachedVerse(ref)} title="Display {ref} on output">
                                            <Icon id="scripture" size={0.75} />
                                            <span>{ref}</span>
                                        </button>
                                    {/each}
                                    {#each item.alternatives as alt}
                                        <button class="verse-chip" on:click={() => openAttachedVerse(alt.content)} title="Switch to {alt.label || alt.content}">
                                            <Icon id="scripture" size={0.75} />
                                            <span>{alt.label || alt.content}?</span>
                                        </button>
                                    {/each}
                                </div>
                            {/if}
                        </div>

                        <div class="header-actions-row row-actions">
                            <button class="row-icon-btn" on:click={() => removeItem(item.id)} title="Dismiss">
                                <Icon id="close" size={0.85} />
                            </button>
                            <MaterialButton variant="contained" icon={item.isAutoPresented || presentedIds.has(item.id) ? "check" : "play_arrow"} style="border-radius: 0;" on:click={() => displayItem(item)}>
                                {item.kind === "point" ? "Present Point" : item.kind === "translation" ? "Switch" : item.isAutoPresented || presentedIds.has(item.id) ? "Redisplay" : "Display"}
                            </MaterialButton>
                        </div>
                    </div>
                {/each}
            </div>
        {/if}
    </div>
</div>

<style>
    .queue-panel {
        display: flex;
        flex-direction: column;
        height: 100%;
        background-color: var(--primary-darker);
        color: var(--text);
    }

    .queue-header {
        padding: 0 12px;
        background: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        display: flex;
        align-items: center;
        justify-content: space-between;
        flex-shrink: 0;
        height: 40px;
    }

    .header-left {
        display: flex;
        align-items: center;
        gap: 8px;
    }

    .view-title {
        font-size: 0.92em;
        font-weight: 700;
        color: var(--text);
        white-space: nowrap;
    }

    .queue-count {
        font-size: 0.78em;
        font-weight: 700;
        opacity: 0.6;
        font-variant-numeric: tabular-nums;
    }

    .queue-scroll {
        flex: 1;
        overflow-y: auto;
        overscroll-behavior: contain;
    }

    .empty-state {
        height: 100%;
        display: flex;
        flex-direction: column;
        align-items: center;
        justify-content: center;
        text-align: center;
        padding: 24px;
        gap: 6px;
    }

    .empty-title {
        margin: 0;
        font-size: 0.96em;
        font-weight: 700;
    }

    .empty-sub {
        margin: 0;
        font-size: 0.84em;
        opacity: 0.58;
        max-width: 30ch;
        line-height: 1.45;
    }

    .queue-list {
        display: flex;
        flex-direction: column;
    }

    .queue-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        padding: 10px 14px;
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
        transition: background-color 0.14s ease;
    }
    @media (hover: hover) {
        .queue-row:hover {
            background: var(--hover);
        }
    }

    .row-content {
        flex: 1;
        min-width: 0;
        display: flex;
        flex-direction: column;
        gap: 6px;
    }

    .row-main {
        flex: 1;
        min-width: 0;
        background: transparent;
        border: none;
        padding: 0;
        margin: 0;
        color: inherit;
        text-align: start;
        cursor: pointer;
        display: flex;
        flex-direction: column;
        gap: 4px;
    }

    .row-meta {
        display: flex;
        align-items: center;
        gap: 8px;
        font-size: 0.76em;
    }

    .kind-label {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        font-weight: 600;
        color: #7dd3fc;
    }
    .kind-label.point {
        color: #7ee787;
    }

    .row-time {
        opacity: 0.48;
        font-variant-numeric: tabular-nums;
    }

    .row-title {
        font-size: 0.9em;
        font-weight: 600;
        line-height: 1.38;
        overflow-wrap: break-word;
    }

    .header-actions-row {
        display: flex;
        flex-direction: row;
        flex-wrap: nowrap;
        flex-shrink: 0;
        align-items: center;
        gap: 6px;
    }

    .filter-pills {
        display: flex;
        align-items: center;
        gap: 0;
        border-right: 1px solid rgba(255, 255, 255, 0.08);
        margin-right: 2px;
    }

    .filter-pill {
        border: none;
        border-bottom: 2px solid transparent;
        border-radius: 0;
        background: transparent;
        color: var(--text);
        opacity: 0.65;
        font-size: 0.78em;
        font-weight: 600;
        padding: 6px 8px;
        cursor: pointer;
    }
    .filter-pill:hover {
        opacity: 0.95;
        background: var(--hover);
    }
    .filter-pill.active {
        opacity: 1;
        border-bottom-color: var(--secondary);
    }

    .attached-verses {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
    }

    .verse-chip {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        padding: 2px 7px;
        border-radius: 4px;
        border: 1px solid rgba(125, 211, 252, 0.28);
        background: rgba(125, 211, 252, 0.08);
        color: #7dd3fc;
        font-size: 0.76em;
        font-weight: 600;
        cursor: pointer;
    }
    .verse-chip:hover {
        background: rgba(125, 211, 252, 0.18);
    }

    .row-icon-btn {
        min-width: 34px;
        min-height: 34px;
        border-radius: 6px;
        border: none;
        background: transparent;
        color: var(--text);
        opacity: 0.55;
        cursor: pointer;
        display: flex;
        align-items: center;
        justify-content: center;
        -webkit-tap-highlight-color: transparent;
        transition: opacity 0.14s ease, background-color 0.14s ease, transform 0.1s ease;
    }
    @media (hover: hover) {
        .row-icon-btn:hover {
            opacity: 1;
            background: rgba(255, 255, 255, 0.08);
        }
    }
    .row-icon-btn:active {
        transform: scale(0.96);
    }
</style>
