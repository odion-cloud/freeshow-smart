<script lang="ts">
    import { onMount } from "svelte"
    import { fade } from "svelte/transition"
    import type { AiLogEntry } from "../../../stores"
    import { aiActivityLog } from "../../../stores"
    import { aiRealtimeClient } from "../../../ai/realtimeSocket"
    import { newToast } from "../../../utils/common"
    import Icon from "../../helpers/Icon.svelte"
    import MaterialButton from "../../inputs/MaterialButton.svelte"

    onMount(() => {
        void aiRealtimeClient.connect()
    })

    const COLOR_MAP: Record<AiLogEntry["source"] | AiLogEntry["level"], string> = {
        error: "#ff453a",
        warn: "#ff9500",
        scripture: "#3aa9ff",
        brain: "#34c759",
        stt: "var(--secondary)",
        system: "var(--text)",
        info: "var(--secondary)"
    }

    function entryColor(entry: AiLogEntry): string {
        if (entry.level === "error") return COLOR_MAP.error
        if (entry.level === "warn") return COLOR_MAP.warn
        return COLOR_MAP[entry.source] || COLOR_MAP.system
    }
    function clearTimeline() {
        aiActivityLog.set([])
    }

    async function copyTimeline() {
        if (!$aiActivityLog.length) return
        const text = $aiActivityLog.map((act) => `[${act.timestamp}] [${act.source.toUpperCase()}] ${act.message}`).join("\n")
        await navigator.clipboard.writeText(text)
        newToast("Activity Timeline copied to clipboard")
    }
</script>

<div class="ai-tabs-view" in:fade={{ duration: 200 }}>
    <header class="info-header">
        <div class="header-content">
            <Icon id="list_alt" size={1.05} />
            <span class="view-title">Activity Timeline</span>
        </div>

        <div class="header-actions-row">
            <MaterialButton icon="copy" style="border-radius: 0;" title="Copy activity timeline" disabled={$aiActivityLog.length === 0} on:click={copyTimeline} />
            <MaterialButton icon="delete" style="border-radius: 0;" title="Clear activity timeline" disabled={$aiActivityLog.length === 0} on:click={clearTimeline} />
        </div>
    </header>

    <div class="log-scroll">
        {#if $aiActivityLog.length === 0}
            <div class="log-desc" style="padding: 12px 4px; opacity: 0.6;">
                Live voice recognition, scripture detection, and summary note events will appear here.
            </div>
        {:else}
            <div class="timeline-container">
                {#each $aiActivityLog as act (act.id)}
                    <div class="log-item" style="--base-color: {entryColor(act)};">
                        <div class="timeline-track">
                            <div class="timeline-dot"></div>
                            <div class="timeline-line"></div>
                        </div>

                        <div class="log-content">
                            <div class="log-header">
                                <span class="log-title">{act.source.toUpperCase()}</span>
                                <div class="log-meta">
                                    <span class="log-type">{act.level}</span>
                                    <span class="log-time">{act.timestamp}</span>
                                </div>
                            </div>
                            <span class="log-desc">{act.message}</span>
                        </div>
                    </div>
                {/each}
            </div>
        {/if}
    </div>
</div>

<style>
    .ai-tabs-view {
        display: flex;
        flex-direction: column;
        height: 100%;
        background-color: var(--primary-darker);
    }

    .info-header {
        padding: 0 12px;
        background-color: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        z-index: 10;
        height: 40px;
        display: flex;
        align-items: center;
        justify-content: space-between;
        flex-shrink: 0;
    }

    .header-content {
        display: flex;
        align-items: center;
        gap: 8px;
        height: 100%;
    }

    .header-actions-row {
        display: flex;
        flex-direction: row;
        flex-wrap: nowrap;
        flex-shrink: 0;
        align-items: center;
        gap: 4px;
    }

    .view-title {
        font-size: 0.92em;
        font-weight: 700;
        color: var(--text);
        line-height: normal;
        white-space: nowrap;
    }

    /* ---- PREMIUM TIMELINE DESIGN ---- */
    .log-scroll {
        flex: 1;
        overflow-y: auto;
        padding: 20px 16px;
        scrollbar-width: none;
    }
    .log-scroll::-webkit-scrollbar { display: none; }

    .timeline-container {
        display: flex;
        flex-direction: column;
    }

    .log-item {
        display: flex;
        align-items: stretch;
        gap: 16px;
        position: relative;
        /* Negative margin pulls the next item up slightly so the timeline connects seamlessly */
        margin-bottom: -4px; 
    }

    /* --- THE TRACK & DOT --- */
    .timeline-track {
        display: flex;
        flex-direction: column;
        align-items: center;
        width: 12px;
        flex-shrink: 0;
        margin-top: 4px; /* Aligns the dot with the first line of text */
    }

    .timeline-dot {
        width: 9px;
        height: 9px;
        border-radius: 50%;
        background-color: var(--base-color);
        /* A trick to make the dot look like it's punching through the line */
        border: 2px solid var(--primary-darker); 
        box-shadow: 0 0 12px color-mix(in srgb, var(--base-color) 70%, transparent);
        z-index: 2;
        transition: transform 0.3s cubic-bezier(0.175, 0.885, 0.32, 1.275);
    }

    .timeline-line {
        flex: 1;
        width: 1px;
        background: linear-gradient(to bottom, rgba(255, 255, 255, 0.15), rgba(255, 255, 255, 0.03));
        margin-top: 4px;
        min-height: 24px; /* Ensures the line exists even if content is short */
    }

    /* Hide the line on the very last item so it doesn't trail off into nowhere */
    .log-item:last-child .timeline-line {
        display: none;
    }

    /* --- THE CONTENT --- */
    .log-content {
        flex: 1;
        display: flex;
        flex-direction: column;
        gap: 4px;
        padding-bottom: 24px; /* Space between entries */
        transition: transform 0.25s ease;
    }

    /* The Micro-Interaction Hover */
    .log-item:hover .log-content {
        transform: translateX(4px);
    }

    .log-item:hover .timeline-dot {
        transform: scale(1.3);
    }

    .log-header {
        display: flex;
        justify-content: space-between;
        align-items: center;
        gap: 12px;
    }

    .log-title {
        font-size: 0.95em;
        font-weight: 600;
        color: #ffffff;
        letter-spacing: 0.3px;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }

    /* Grouping time and type together looks incredibly clean */
    .log-meta {
        display: flex;
        align-items: center;
        gap: 8px;
        flex-shrink: 0;
    }

    .log-type {
        font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
        font-size: 0.6em;
        font-weight: 700;
        text-transform: uppercase;
        letter-spacing: 0.5px;
        color: color-mix(in srgb, var(--base-color) 80%, white);
        background: color-mix(in srgb, var(--base-color) 12%, transparent);
        padding: 2px 6px;
        border-radius: 4px;
        border: 1px solid color-mix(in srgb, var(--base-color) 20%, transparent);
    }

    .log-time {
        font-family: ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, monospace;
        font-size: 0.7em;
        font-weight: 500;
        color: rgba(255, 255, 255, 0.4);
    }

    .log-desc {
        font-size: 0.85em;
        line-height: 1.5;
        color: rgba(255, 255, 255, 0.6);
        max-width: 95%;
    }
</style>