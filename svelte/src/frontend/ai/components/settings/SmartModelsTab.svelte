<script lang="ts">
    import { onMount, tick } from "svelte"
    import type { EngineStatus } from "../../../../types/ai/Ai"
    import type { SttModelVariant } from "../../../../types/ai/AiSettings"
    import { Main } from "../../../../types/IPC/Main"
    import Title from "../../../components/input/Title.svelte"
    import MaterialButton from "../../../components/inputs/MaterialButton.svelte"
    import Tip from "../../../components/main/Tip.svelte"
    import { requestMain } from "../../../IPC/main"
    import { ai, mediaDownloads } from "../../../stores"
    import { newToast } from "../../../utils/common"
    import { resolveSttVariant } from "../../stt/stt"
    import { resetLocalBrainAvailability } from "../../llm/llmManager"
    import { llmSession } from "../../llm/llmSession"
    import { highlightedSmartModel, smartSettingsTab } from "./smartSettingsState"

    interface ModelCatalogEntry {
        id: string
        title: string
        subtitle: string
        sizeLabel: string
        group: "stt" | "addon" | "brain"
        variant?: SttModelVariant
        engineName?: string
        /** Lower rank = higher accuracy & speed priority */
        tierRank: number
    }

    const catalog: ModelCatalogEntry[] = [
        {
            id: "peel-listen-1",
            title: "Peel Listen 1 (71 MB INT8 — Fastest & Cleanest)",
            subtitle: "31.1× RT on 2 CPU threads · strongest accent accuracy with built-in casing and punctuation.",
            sizeLabel: "71 MB",
            group: "stt",
            variant: "peel-listen-1",
            engineName: "sherpa",
            tierRank: 1
        },
        {
            id: "tinyasr-en",
            title: "Telegram TinyASR INT4 (Ultra-Light ~80 MB RAM)",
            subtitle: "35 MB Rust SIMD streaming engine (6.7× RT idle, ~80 MB RAM) with built-in Silero VAD.",
            sizeLabel: "38 MB",
            group: "stt",
            variant: "tinyasr-en",
            engineName: "tinyasr",
            tierRank: 2
        },
        {
            id: "miskal-en",
            title: "Freya Miskal Nano EN (7.7 MB Pure Rust — Ultra-Light)",
            subtitle: "Apache-2.0 looped Conformer + ternary LM (<40 MB RAM, ultra-fast dual-pass CPU engine, requires FreeShow Smart).",
            sizeLabel: "7.7 MB",
            group: "stt",
            variant: "miskal-en",
            engineName: "miskal",
            tierRank: 3
        },
        {
            id: "kirinki-110m",
            title: "Kirinki-110M (Parakeet TDT INT8 — Native Rust ORT)",
            subtitle: "19.1× RT English dictation ONNX model (~328 MB RAM, requires FreeShow Smart module).",
            sizeLabel: "193 MB",
            group: "stt",
            variant: "kirinki-110m",
            engineName: "kirinki",
            tierRank: 4
        },
        {
            id: "sherpa-parakeet-v2-en",
            title: "Sherpa Parakeet TDT 0.6B v2 EN (INT8)",
            subtitle: "NVIDIA English-only FastConformer TDT (3.7× RT CPU, ~5.9% WER highest local accuracy).",
            sizeLabel: "460 MB",
            group: "stt",
            variant: "sherpa-parakeet-v2-en",
            engineName: "sherpa",
            tierRank: 5
        },
        {
            id: "cohere-nano-q4",
            title: "Cohere Transcribe 2 Nano (CPU 4-bit)",
            subtitle: "2.4× RT CPU with strong accent recovery, clean punctuation, and noisy-room accuracy.",
            sizeLabel: "257 MB",
            group: "stt",
            variant: "cohere-nano-q4",
            engineName: "tstt",
            tierRank: 6
        },
        {
            id: "earshot-nano-q4",
            title: "Cohere Transcribe 2 Nano (WebGPU)",
            subtitle: "GPU-accelerated inference when Hardware Acceleration is active.",
            sizeLabel: "272 MB",
            group: "stt",
            variant: "earshot-nano-q4",
            engineName: "earshot",
            tierRank: 7
        },
        {
            id: "minko-voice-isolation",
            title: "Minko Voice Isolation (PIT INT8 — Optional)",
            subtitle: "8.3 MB speaker-separation ONNX (0.5× RT laptop CPU — OFF by default; experimental).",
            sizeLabel: "8.3 MB",
            group: "addon",
            tierRank: 1
        },
        {
            id: "gtcrn-denoiser",
            title: "GTCRN 16 kHz AI Denoiser",
            subtitle: "536 KB MIT neural speech enhancer paired with Observation Adding (0.20 raw mix).",
            sizeLabel: "536 KB",
            group: "addon",
            tierRank: 2
        },
        {
            id: "dpdfnet-denoiser",
            title: "DPDFNet Heavy Room AI Denoiser",
            subtitle: "8.8 MB Apache-2.0 Dual-Path RNN noise/reverb filter for loud church rooms.",
            sizeLabel: "8.8 MB",
            group: "addon",
            tierRank: 3
        },
        {
            id: "yamnet-scene",
            title: "YAMNet Sanctuary Scene Classifier",
            subtitle: "Detects worship singing, choir music, applause, and prayer pads.",
            sizeLabel: "4.3 MB",
            group: "addon",
            tierRank: 4
        },
        {
            id: "wespeaker-voice-lock",
            title: "Pastor Voice Lock (WeSpeaker ResNet34)",
            subtitle: "Matches enrolled pulpit preacher voice to suppress crowd chatter.",
            sizeLabel: "27.9 MB",
            group: "addon",
            tierRank: 5
        },
        {
            id: "brain-lfm25-350m",
            title: "LiquidAI LFM2.5 350M Instruct (Recommended Fast Brain GGUF)",
            subtitle: "229 MB hybrid CPU/GPU Brain (32K ctx) — best speed & JSON tool-calling for live repair, commands & sermon outlines.",
            sizeLabel: "229 MB",
            group: "brain",
            tierRank: 1
        },
        {
            id: "brain-qwen3-06b",
            title: "Qwen 3 0.6B Instruct (Sharp JSON Brain GGUF)",
            subtitle: "Non-thinking quantized Brain for crisp structured outlines and Bible typo correction.",
            sizeLabel: "397 MB",
            group: "brain",
            tierRank: 2
        },
        {
            id: "brain-qwen25-05b",
            title: "Qwen 2.5 0.5B Instruct (Tiny Brain GGUF)",
            subtitle: "Fast offline Brain for live WSF sermon outline notes, typo cleanup, and point extraction.",
            sizeLabel: "491 MB",
            group: "brain",
            tierRank: 3
        }
    ]

    let statuses: Record<string, EngineStatus> = {}
    let busyId = ""
    let cancelledId = ""
    let gpuCapability: "fp16" | "fp32" | "wasm" = "fp16"
    let sortMode: "recommended" | "alphabetical" = "recommended"

    function sortCatalog(items: ModelCatalogEntry[], mode: "recommended" | "alphabetical"): ModelCatalogEntry[] {
        return [...items].sort((a, b) =>
            mode === "alphabetical" ? a.title.localeCompare(b.title) : a.tierRank - b.tierRank
        )
    }

    $: activeVariant = resolveSttVariant()
    $: sttModels = sortCatalog(
        catalog.filter((m) => m.group === "stt"),
        sortMode
    )
    $: addonModels = sortCatalog(
        catalog.filter((m) => m.group === "addon"),
        sortMode
    )
    $: brainModels = sortCatalog(
        catalog.filter((m) => m.group === "brain"),
        sortMode
    )
    $: activeBrainModel = $ai.llm?.provider === "local_llama" ? $ai.llm?.model || "" : ""

    async function refreshStatuses() {
        const res = await requestMain(Main.AI_GET_STATUS, undefined)
        if (res) statuses = res
    }

    async function detectGpu() {
        try {
            const adapter = await (navigator as any).gpu?.requestAdapter?.()
            gpuCapability = !adapter ? "wasm" : adapter.features?.has?.("shader-f16") ? "fp16" : "fp32"
        } catch {
            gpuCapability = "wasm"
        }
    }

    async function downloadModel(entry: ModelCatalogEntry) {
        if (busyId) return
        busyId = entry.id
        cancelledId = ""
        const hint = gpuCapability
        try {
            const ok = await requestMain(Main.AI_SETUP, { action: "download", engineId: entry.id, customPath: hint }, undefined, 60 * 60 * 1000)
            await refreshStatuses()
            if (ok && !statuses[entry.id]?.ready) {
                statuses = { ...statuses, [entry.id]: { ready: true } }
            }
            if (ok) {
                if (entry.group === "brain") {
                    resetLocalBrainAvailability()
                    if (!$ai.llm?.provider || $ai.llm.provider === "none" || $ai.llm.provider === "local_llama") {
                        selectBrainModel(entry, false)
                    }
                }
                newToast(`${entry.title} downloaded`)
            } else if (cancelledId !== entry.id) {
                newToast(statuses[entry.id]?.error || `Could not download ${entry.title}`)
            }
        } finally {
            busyId = ""
            if (cancelledId === entry.id) cancelledId = ""
        }
    }

    async function cancelDownload(entry: ModelCatalogEntry) {
        cancelledId = entry.id
        await requestMain(Main.AI_SETUP, { action: "cancel", engineId: entry.id })
        busyId = ""
        await refreshStatuses()
    }

    async function deleteModel(entry: ModelCatalogEntry) {
        await requestMain(Main.AI_SETUP, { action: "delete", engineId: entry.id })
        newToast(`${entry.title} removed`)
        await refreshStatuses()
    }

    function selectModel(entry: ModelCatalogEntry) {
        if (!entry.variant || !entry.engineName) return
        ai.update((a) => ({
            ...a,
            stt: { ...(a.stt || {}), modelVariant: entry.variant, engine: entry.engineName }
        }))
        smartSettingsTab.set("config")
        newToast(`Active model: ${entry.title}`)
    }

    function selectBrainModel(entry: ModelCatalogEntry, notify = true) {
        resetLocalBrainAvailability()
        ai.update((a) => ({
            ...a,
            llm: { ...(a.llm || {}), provider: "local_llama", model: entry.id }
        }))
        void llmSession.refreshConfig()
        void requestMain(Main.AI_SETUP, { action: "stop_brain", engineId: entry.id }).catch(() => {})
        if (notify) newToast(`Active Brain model: ${entry.title}`)
    }

    function disableBrainModel() {
        ai.update((a) => ({
            ...a,
            llm: { ...(a.llm || {}), provider: "none" }
        }))
        void llmSession.refreshConfig()
        void requestMain(Main.AI_SETUP, { action: "stop_brain", engineId: "local_llama" }).catch(() => {})
        newToast("Local Brain disabled")
    }

    function computePct(dl?: { progress: number; total: number }): number {
        if (!dl || !dl.total || dl.total <= 0) return 0
        return Math.min(100, Math.max(0, Math.floor((dl.progress / dl.total) * 100)))
    }

    $: if ($highlightedSmartModel) {
        tick().then(() => {
            const el = document.getElementById(`smart-model-${$highlightedSmartModel}`)
            el?.scrollIntoView({ behavior: "smooth", block: "center" })
        })
    }

    onMount(() => {
        detectGpu()
        refreshStatuses()
    })
</script>

<Tip type="info" value="Download offline speech models or add-ons here, then click Select to activate one." top={4} bottom={12} />

<div class="models-header">
    <Title label="Speech Recognition Models" icon="microphone" />
    <div class="sort-controls" role="group" aria-label="Sort speech models">
        <MaterialButton
            variant={sortMode === "recommended" ? "contained" : "outlined"}
            style="border-radius: 0;"
            on:click={() => (sortMode = "recommended")}
        >
            Accuracy & Speed
        </MaterialButton>
        <MaterialButton
            variant={sortMode === "alphabetical" ? "contained" : "outlined"}
            style="border-radius: 0;"
            on:click={() => (sortMode = "alphabetical")}
        >
            A–Z
        </MaterialButton>
    </div>
</div>

<div class="models-list">
    {#each sttModels as entry (entry.id)}
        {@const status = statuses[entry.id]}
        {@const ready = Boolean(status?.ready)}
        {@const isActive = activeVariant === entry.variant}
        {@const dl = $mediaDownloads.get(entry.id)}
        {@const downloading = busyId === entry.id || dl?.status === "downloading"}
        {@const pct = computePct(dl)}

        <div id="smart-model-{entry.id}" class="model-row" class:active={isActive} class:highlighted={$highlightedSmartModel === entry.id}>
            <div class="row-info">
                <div class="row-head">
                    <span class="row-title">{entry.title}</span>
                    <span class="row-size">{entry.sizeLabel}</span>
                </div>
                <p class="row-desc">{entry.subtitle}</p>
            </div>

            <div class="row-actions">
                {#if downloading}
                    <div class="dl-btn-wrap">
                        <div class="dl-fill" style="width: {pct}%;"></div>
                        <MaterialButton variant="outlined" style="border-radius: 0; position: relative; z-index: 1; background: transparent; font-variant-numeric: tabular-nums;" disabled>
                            Downloading {pct}%
                        </MaterialButton>
                    </div>
                    <MaterialButton icon="close" style="border-radius: 0;" title="Cancel download" on:click={() => cancelDownload(entry)} />
                {:else if ready}
                    {#if isActive}
                        <MaterialButton variant="contained" style="border-radius: 0;" disabled>
                            Active
                        </MaterialButton>
                    {:else}
                        <MaterialButton variant="outlined" style="border-radius: 0;" on:click={() => selectModel(entry)}>
                            Select
                        </MaterialButton>
                    {/if}

                    {#if !isActive}
                        <MaterialButton icon="delete" style="border-radius: 0;" title="Delete downloaded files" on:click={() => deleteModel(entry)} />
                    {/if}
                {:else}
                    <MaterialButton variant="outlined" icon="download" style="border-radius: 0;" on:click={() => downloadModel(entry)}>
                        Download
                    </MaterialButton>
                {/if}
            </div>
        </div>
    {/each}
</div>

<Title label="Audio Add-ons" icon="ai" />

<div class="models-list">
    {#each addonModels as entry (entry.id)}
        {@const ready = Boolean(statuses[entry.id]?.ready)}
        {@const dl = $mediaDownloads.get(entry.id)}
        {@const downloading = busyId === entry.id || dl?.status === "downloading"}
        {@const pct = computePct(dl)}

        <div id="smart-model-{entry.id}" class="model-row" class:highlighted={$highlightedSmartModel === entry.id}>
            <div class="row-info">
                <div class="row-head">
                    <span class="row-title">{entry.title}</span>
                    <span class="row-size">{entry.sizeLabel}</span>
                </div>
                <p class="row-desc">{entry.subtitle}</p>
            </div>

            <div class="row-actions">
                {#if downloading}
                    <div class="dl-btn-wrap">
                        <div class="dl-fill" style="width: {pct}%;"></div>
                        <MaterialButton variant="outlined" style="border-radius: 0; position: relative; z-index: 1; background: transparent; font-variant-numeric: tabular-nums;" disabled>
                            Downloading {pct}%
                        </MaterialButton>
                    </div>
                    <MaterialButton icon="close" style="border-radius: 0;" title="Cancel download" on:click={() => cancelDownload(entry)} />
                {:else if ready}
                    <MaterialButton variant="contained" style="border-radius: 0;" disabled>
                        Installed
                    </MaterialButton>
                    <MaterialButton icon="delete" style="border-radius: 0;" title="Delete add-on" on:click={() => deleteModel(entry)} />
                {:else}
                    <MaterialButton variant="outlined" icon="download" style="border-radius: 0;" on:click={() => downloadModel(entry)}>
                        Download
                    </MaterialButton>
                {/if}
            </div>
        </div>
    {/each}
</div>

<Title label="Tiny Brain & Notes Models (Offline GGUF)" icon="ai" />

<div class="models-list">
    {#each brainModels as entry (entry.id)}
        {@const ready = Boolean(statuses[entry.id]?.ready)}
        {@const isActive = activeBrainModel === entry.id}
        {@const dl = $mediaDownloads.get(entry.id)}
        {@const downloading = busyId === entry.id || dl?.status === "downloading"}
        {@const pct = computePct(dl)}

        <div id="smart-model-{entry.id}" class="model-row" class:active={isActive} class:highlighted={$highlightedSmartModel === entry.id}>
            <div class="row-info">
                <div class="row-head">
                    <span class="row-title">{entry.title}</span>
                    <span class="row-size">{entry.sizeLabel}</span>
                </div>
                <p class="row-desc">{entry.subtitle}</p>
            </div>

            <div class="row-actions">
                {#if downloading}
                    <div class="dl-btn-wrap">
                        <div class="dl-fill" style="width: {pct}%;"></div>
                        <MaterialButton variant="outlined" style="border-radius: 0; position: relative; z-index: 1; background: transparent; font-variant-numeric: tabular-nums;" disabled>
                            Downloading {pct}%
                        </MaterialButton>
                    </div>
                    <MaterialButton icon="close" style="border-radius: 0;" title="Cancel download" on:click={() => cancelDownload(entry)} />
                {:else if ready}
                    {#if isActive}
                        <MaterialButton variant="outlined" style="border-radius: 0;" title="Unload and disable Local Brain" on:click={disableBrainModel}>
                            Disable
                        </MaterialButton>
                        <MaterialButton variant="contained" style="border-radius: 0;" disabled>
                            Active
                        </MaterialButton>
                    {:else}
                        <MaterialButton variant="outlined" style="border-radius: 0;" on:click={() => selectBrainModel(entry)}>
                            Select
                        </MaterialButton>
                    {/if}

                    {#if !isActive}
                        <MaterialButton icon="delete" style="border-radius: 0;" title="Delete downloaded Brain model" on:click={() => deleteModel(entry)} />
                    {/if}
                {:else}
                    <MaterialButton variant="outlined" icon="download" style="border-radius: 0;" on:click={() => downloadModel(entry)}>
                        Download
                    </MaterialButton>
                {/if}
            </div>
        </div>
    {/each}
</div>

<style>
    .models-header {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        flex-wrap: wrap;
        margin-bottom: 4px;
    }

    .sort-controls {
        display: flex;
        align-items: center;
        gap: 4px;
    }

    .models-list {
        display: flex;
        flex-direction: column;
        border: 1px solid var(--primary-lighter);
        background: var(--primary-darkest);
        margin-bottom: 20px;
    }

    .model-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 16px;
        padding: 12px 14px;
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
        border-left: 3px solid transparent;
    }

    .model-row:last-child {
        border-bottom: none;
    }

    .model-row.active {
        background: rgba(255, 255, 255, 0.03);
        border-left-color: var(--secondary);
    }

    .model-row.highlighted {
        background: rgba(255, 209, 102, 0.06);
        border-left-color: #ffd166;
    }

    .row-info {
        display: flex;
        flex-direction: column;
        gap: 3px;
        min-width: 0;
        flex: 1;
    }

    .row-head {
        display: flex;
        align-items: baseline;
        gap: 10px;
        flex-wrap: wrap;
    }

    .row-title {
        font-weight: 600;
        font-size: 0.94em;
    }

    .row-size {
        font-size: 0.78em;
        opacity: 0.55;
        font-variant-numeric: tabular-nums;
    }

    .row-desc {
        margin: 0;
        font-size: 0.83em;
        opacity: 0.68;
        line-height: 1.4;
    }

    .row-actions {
        display: flex;
        align-items: center;
        gap: 4px;
        flex-shrink: 0;
    }

    .dl-btn-wrap {
        position: relative;
        overflow: hidden;
    }

    .dl-fill {
        position: absolute;
        left: 0;
        top: 0;
        bottom: 0;
        background: var(--secondary);
        opacity: 0.25;
        transition: width 0.15s linear;
        pointer-events: none;
    }
</style>
