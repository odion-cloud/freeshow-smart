<script lang="ts">
    import { onDestroy, onMount } from "svelte"
    import { fade, fly } from "svelte/transition"
    import { ai, aiCanRevertAutoPlay } from "../../stores"
    import { AiManager } from "../manager/AiManager"
    import { SuperSmartOperator, superSmartState, type SuperSmartTargetZone } from "../operator/SuperSmartOperator"

    $: isEnabled = Boolean($ai.enabled && $ai.superSmart)
    $: mode = $ai.superSmartMode === "assist" ? "assist" : "autonomous"
    $: state = $superSmartState
    $: active = state.activeAction
    $: pending = state.pendingAction

    let showTrail = false
    let pointerX = 50
    let pointerY = 50
    let pointerVisible = false
    let lastEscAt = 0

    function resolveZoneCoords(zone: SuperSmartTargetZone): { x: number; y: number } {
        if (typeof document !== "undefined") {
            const selectors: Record<SuperSmartTargetZone, string[]> = {
                scripture: ['[data-testid="drawer-tab-scripture"]', ".drawer .tabs", ".drawer"],
                shows: ['[data-testid="drawer-tab-shows"]', ".drawer .tabs", ".drawer"],
                lyrics: [".show .slides", ".center", ".drawer"],
                preview: [".preview", ".right", ".center"],
                notes: [".ai-layout", ".editor-sheet", ".center"],
                drawer: [".drawer .tabs", ".drawer"]
            }
            for (const sel of selectors[zone] || []) {
                const el = document.querySelector(sel)
                if (el) {
                    const rect = el.getBoundingClientRect()
                    if (rect.width > 10 && rect.height > 10) {
                        return {
                            x: Math.round(((rect.left + rect.width * 0.5) / Math.max(1, window.innerWidth)) * 100),
                            y: Math.round(((rect.top + Math.min(rect.height * 0.4, 80)) / Math.max(1, window.innerHeight)) * 100)
                        }
                    }
                }
            }
        }
        if (zone === "scripture" || zone === "shows" || zone === "drawer") return { x: 42, y: 78 }
        if (zone === "preview") return { x: 84, y: 32 }
        if (zone === "notes") return { x: 52, y: 40 }
        return { x: 48, y: 42 }
    }

    $: if (active) {
        const pos = resolveZoneCoords(active.targetZone)
        pointerX = pos.x
        pointerY = pos.y
        pointerVisible = true
    } else {
        pointerVisible = false
    }

    function toggleMode() {
        const next = mode === "autonomous" ? "assist" : "autonomous"
        ai.update((a) => ({ ...a, superSmartMode: next }))
    }

    function handleKeydown(e: KeyboardEvent) {
        if (!isEnabled || e.key !== "Escape") return
        const now = Date.now()
        if (now - lastEscAt <= 650) {
            lastEscAt = 0
            SuperSmartOperator.toggle(false)
        } else {
            lastEscAt = now
        }
    }

    onMount(() => {
        window.addEventListener("keydown", handleKeydown)
    })

    onDestroy(() => {
        window.removeEventListener("keydown", handleKeydown)
    })
</script>

{#if isEnabled}
    <!-- Click-through visual pointer beacon (DeskDive / OpenSky style — never blocks human clicks) -->
    {#if pointerVisible && active}
        <div class="ss-pointer-layer" aria-hidden="true" transition:fade={{ duration: 160 }}>
            <div class="ss-beacon" style="left: {pointerX}%; top: {pointerY}%;">
                <span class="ss-ring"></span>
                <span class="ss-cursor-dot"></span>
                <span class="ss-beacon-tag">
                    {active.title} · {active.latencyMs}ms
                </span>
            </div>
        </div>
    {/if}

    <!-- Compact floating operator HUD pill -->
    <div class="ss-hud-wrap" transition:fly={{ y: 12, duration: 180 }}>
        {#if showTrail && state.recent.length > 0}
            <div class="ss-trail" transition:fade={{ duration: 120 }}>
                <div class="ss-trail-head">
                    <span>Recent Operator Actions ({state.totalExecuted})</span>
                    <button type="button" class="ss-mini-btn" on:click={() => (showTrail = false)}>Close</button>
                </div>
                {#each state.recent as item (item.id)}
                    <div class="ss-trail-row">
                        <span class="ss-kind">{item.kind}</span>
                        <span class="ss-title">{item.title}</span>
                        <span class="ss-ms">{item.latencyMs}ms</span>
                    </div>
                {/each}
            </div>
        {/if}

        {#if pending}
            <div class="ss-confirm-bar" transition:fade={{ duration: 120 }}>
                <span class="ss-confirm-text">
                    <strong>{pending.title}</strong> — {pending.detail}
                </span>
                <div class="ss-confirm-actions">
                    <button type="button" class="ss-btn primary" on:click={() => SuperSmartOperator.approvePending()}>Approve</button>
                    <button type="button" class="ss-btn" on:click={() => SuperSmartOperator.clearPending()}>Dismiss</button>
                </div>
            </div>
        {/if}

        <div class="ss-pill" role="status" aria-live="polite">
            <button type="button" class="ss-status-btn" on:click={() => (showTrail = !showTrail)} title="View recent Super Smart operator actions">
                <span class="ss-live-dot" class:assist={mode === "assist"}></span>
                <span class="ss-brand">Super Smart</span>
                <span class="ss-sep">·</span>
                <span class="ss-msg">
                    {#if active}
                        {active.title} ({active.latencyMs}ms)
                    {:else}
                        Operating live (100% local)
                    {/if}
                </span>
            </button>

            <div class="ss-actions">
                <button type="button" class="ss-btn" on:click={toggleMode} title="Switch between Autonomous Live and Assist (Confirm) mode">
                    {mode === "autonomous" ? "Auto" : "Assist"}
                </button>
                {#if $aiCanRevertAutoPlay}
                    <button type="button" class="ss-btn" on:click={() => AiManager.revertLastAutoPlay()} title="Revert last AI projection (Alt+Z)">
                        Undo
                    </button>
                {/if}
                <button type="button" class="ss-btn stop" on:click={() => SuperSmartOperator.toggle(false)} title="Pause Super Smart and take manual control (or press Esc twice)">
                    Take Over
                </button>
            </div>
        </div>
    </div>
{/if}

<style>
    .ss-pointer-layer {
        position: fixed;
        inset: 0;
        pointer-events: none;
        z-index: 4500;
        overflow: hidden;
    }

    .ss-beacon {
        position: absolute;
        transform: translate(-50%, -50%);
        transition: left 220ms cubic-bezier(0.22, 1, 0.36, 1), top 220ms cubic-bezier(0.22, 1, 0.36, 1);
        display: flex;
        align-items: center;
        gap: 8px;
    }

    .ss-ring {
        position: absolute;
        left: -14px;
        top: -14px;
        width: 28px;
        height: 28px;
        border-radius: 50%;
        border: 2px solid var(--secondary, #f0008c);
        animation: ss-ripple 1.2s ease-out infinite;
    }

    .ss-cursor-dot {
        width: 10px;
        height: 10px;
        border-radius: 50%;
        background: var(--secondary, #f0008c);
        box-shadow: 0 0 12px var(--secondary, #f0008c);
        flex-shrink: 0;
    }

    .ss-beacon-tag {
        background: var(--primary-darkest, #141418);
        color: var(--text, #ffffff);
        border: 1px solid var(--secondary, #f0008c);
        border-radius: 6px;
        padding: 4px 9px;
        font-size: 0.78rem;
        font-weight: 600;
        white-space: nowrap;
        box-shadow: 0 6px 18px rgba(0, 0, 0, 0.45);
    }

    @keyframes ss-ripple {
        0% {
            transform: scale(0.75);
            opacity: 0.9;
        }
        100% {
            transform: scale(1.9);
            opacity: 0;
        }
    }

    .ss-hud-wrap {
        position: fixed;
        right: 16px;
        bottom: 34px;
        z-index: 4600;
        display: flex;
        flex-direction: column;
        align-items: flex-end;
        gap: 6px;
        pointer-events: none;
    }

    .ss-pill,
    .ss-trail,
    .ss-confirm-bar {
        pointer-events: auto;
        background: var(--primary-darkest, #141418);
        color: var(--text, #ffffff);
        border: 1px solid var(--primary-lighter, #343642);
        border-radius: 10px;
        box-shadow: 0 8px 24px rgba(0, 0, 0, 0.45);
    }

    .ss-pill {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 6px 10px;
        max-width: min(92vw, 560px);
    }

    .ss-status-btn {
        display: flex;
        align-items: center;
        gap: 6px;
        background: transparent;
        border: none;
        color: inherit;
        cursor: pointer;
        padding: 4px 2px;
        font-size: 0.8rem;
        min-width: 0;
    }
    .ss-status-btn:active {
        transform: scale(0.98);
    }

    .ss-live-dot {
        width: 8px;
        height: 8px;
        border-radius: 50%;
        background: #34c759;
        box-shadow: 0 0 8px rgba(52, 199, 89, 0.75);
        flex-shrink: 0;
    }
    .ss-live-dot.assist {
        background: #f59e0b;
        box-shadow: 0 0 8px rgba(245, 158, 11, 0.75);
    }

    .ss-brand {
        font-weight: 700;
        white-space: nowrap;
    }

    .ss-sep {
        opacity: 0.45;
    }

    .ss-msg {
        opacity: 0.9;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
        max-width: 220px;
    }

    .ss-actions {
        display: flex;
        align-items: center;
        flex-direction: row;
        flex-wrap: nowrap;
        flex-shrink: 0;
        gap: 5px;
    }

    .ss-btn,
    .ss-mini-btn {
        background: var(--primary-darker, #1e2028);
        color: var(--text, #ffffff);
        border: 1px solid var(--primary-lighter, #343642);
        border-radius: 6px;
        padding: 5px 9px;
        font-size: 0.75rem;
        font-weight: 600;
        cursor: pointer;
        white-space: nowrap;
        transition: transform 0.1s ease, background 0.15s ease;
    }
    .ss-btn:hover,
    .ss-mini-btn:hover {
        background: var(--primary-lighter, #343642);
    }
    .ss-btn:active,
    .ss-mini-btn:active {
        transform: scale(0.96);
    }
    .ss-btn.primary {
        background: var(--secondary, #f0008c);
        border-color: var(--secondary, #f0008c);
        color: #ffffff;
    }
    .ss-btn.stop {
        border-color: rgba(255, 92, 92, 0.65);
        color: #ff8b8b;
    }

    .ss-confirm-bar {
        display: flex;
        align-items: center;
        gap: 10px;
        padding: 8px 12px;
        border-color: #f59e0b;
        font-size: 0.8rem;
    }
    .ss-confirm-actions {
        display: flex;
        gap: 6px;
        flex-shrink: 0;
    }

    .ss-trail {
        width: min(92vw, 340px);
        padding: 8px 10px;
        display: flex;
        flex-direction: column;
        gap: 5px;
        font-size: 0.78rem;
    }
    .ss-trail-head {
        display: flex;
        justify-content: space-between;
        align-items: center;
        font-weight: 700;
        padding-bottom: 4px;
        border-bottom: 1px solid var(--primary-lighter, #343642);
    }
    .ss-trail-row {
        display: flex;
        align-items: center;
        gap: 8px;
    }
    .ss-kind {
        text-transform: uppercase;
        font-size: 0.68rem;
        font-weight: 700;
        color: var(--secondary, #f0008c);
        min-width: 56px;
    }
    .ss-title {
        flex: 1;
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    .ss-ms {
        opacity: 0.65;
        font-variant-numeric: tabular-nums;
    }
</style>
