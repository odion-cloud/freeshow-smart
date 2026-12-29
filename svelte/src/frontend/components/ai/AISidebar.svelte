<script lang="ts">
    import { onMount, tick } from "svelte"
    import { fade } from "svelte/transition"
    import { SpeechToText } from "../../ai/stt/stt"
    import { Transcript } from "../../ai/stt/transcript"
    import { resetLiveSummaryNotesState } from "../../ai/notes/summaryNotes"
    import { SuperSmartOperator } from "../../ai/operator/SuperSmartOperator"
    import { addAiActivityLog, ai, aiScene, aiSceneMeta, aiSttStatus, sttTempDisabled, sttTranscript } from "../../stores"
    import Icon from "../helpers/Icon.svelte"

    $: isEnabled = $ai.enabled
    $: superSmartActive = Boolean($ai.enabled && $ai.superSmart)
    $: sttState = $aiSttStatus.state
    $: isListening = sttState === "listening"
    $: isPaused = sttState === "paused"
    $: isStarting = sttState === "starting"
    $: scene = $aiScene
    $: sceneSubLabel = $aiSceneMeta.subLabel || $aiSttStatus.sceneSubLabel || ""
    $: transcripts = $sttTranscript

    $: rawFinalText = transcripts.finalized || ""
    $: partialText = transcripts.unprocessed || ""
    $: displayMode = $ai.stt?.transcriptDisplayMode || "word_streaming"

    $: allLines = normalizeData(rawFinalText)
    $: lineOffset = allLines.length > 90 ? allLines.length - 90 : 0
    $: visibleLines = lineOffset > 0 ? allLines.slice(-90) : allLines
    $: partialWords = displayMode === "complete_sentences" ? [] : partialText.trim() ? partialText.trim().split(/\s+/) : []
    $: activeIndex = visibleLines.length > 0 ? visibleLines.length - 1 : -1

    // Stable prefix locking for smooth word-by-word streaming (Local Agreement + LCP prevents already-rendered words from re-fading)
    let prevPartialWords: string[] = []
    let lockedPrefixCount = 0
    $: {
        if (!partialWords.length) {
            prevPartialWords = []
            lockedPrefixCount = 0
        } else {
            let shared = 0
            const maxShared = Math.min(prevPartialWords.length, partialWords.length)
            while (shared < maxShared && prevPartialWords[shared].toLowerCase() === partialWords[shared].toLowerCase()) {
                shared++
            }
            const explicitLockCount = transcripts.lockedPrefix ? transcripts.lockedPrefix.trim().split(/\s+/).filter(Boolean).length : 0
            lockedPrefixCount = Math.min(partialWords.length, Math.max(shared, explicitLockCount))
            prevPartialWords = partialWords
        }
    }
    $: lockedPartialWords = partialWords.slice(0, lockedPrefixCount)
    $: freshPartialWords = partialWords.slice(lockedPrefixCount)
    $: hasTranscriptContent = allLines.length > 0 || partialWords.length > 0

    let scrollContainer: HTMLElement
    let autoScrollEnabled = true
    let scrollRaf = 0

    function normalizeData(fullTextRaw: string): string[] {
        const sliced = fullTextRaw && fullTextRaw.length > 3600 ? fullTextRaw.slice(-3600) : fullTextRaw
        const fullText = (sliced || "").replace(/\s+/g, " ").trim()
        if (!fullText) return []

        if (/[.!?]/.test(fullText)) {
            const sentences = fullText.match(/[^.!?]+[.!?]*\s*/g)
            return sentences ? sentences.map((s) => s.trim()).filter(Boolean) : [fullText]
        }

        const words = fullText.split(" ")
        const chunks: string[] = []
        for (let i = 0; i < words.length; i += 10) {
            chunks.push(words.slice(i, i + 10).join(" "))
        }
        return chunks
    }

    function handleScroll() {
        if (!scrollContainer) return
        const { scrollTop, scrollHeight, clientHeight } = scrollContainer
        autoScrollEnabled = scrollHeight - (scrollTop + clientHeight) <= 50
    }

    async function scrollToBottom() {
        await tick()
        if (!autoScrollEnabled || !scrollContainer) return
        cancelAnimationFrame(scrollRaf)
        scrollRaf = requestAnimationFrame(() => {
            if (scrollContainer) {
                scrollContainer.scrollTop = scrollContainer.scrollHeight
            }
        })
    }

    $: visibleLines.length, partialWords.length, scrollToBottom()

    onMount(() => {
        scrollToBottom()
    })

    function lineClass(i: number): string {
        if (activeIndex === -1) return ""
        const d = activeIndex - i
        if (d === 0) return "active"
        if (d === 1 || d === -1) return "close"
        if (d === 2 || d === -2) return "near"
        return ""
    }

    async function toggleAssistant() {
        if (!isEnabled || isStarting) return

        if (isListening) {
            SpeechToText.pause()
        } else if (isPaused) {
            await SpeechToText.resume()
        } else {
            sttTempDisabled.set(false)
            const res = await SpeechToText.enable()
            if (res.ok) addAiActivityLog("info", "stt", "Listening started from sidebar.")
        }
    }

    function copyTranscript() {
        Transcript.copy()
    }

    function clearTranscript() {
        Transcript.resetAll()
        resetLiveSummaryNotesState()
    }
</script>

<div class="ai-sidebar" in:fade={{ duration: 200 }}>
    <header class="sidebar-header">
        <div class="header-content">
            <Icon id="ai" size={1.05} />
            <span class="view-title">Live Transcript</span>
            <button
                type="button"
                class="super-smart-toggle"
                class:active={superSmartActive}
                disabled={!isEnabled}
                on:click={() => SuperSmartOperator.toggle()}
                title="Super Smart Operator: visibly operates Scripture, Shows, Lyrics & Notes in real time (100% local, Esc twice to take over)"
            >
                <span class="ss-dot"></span>
                <span>Super Smart</span>
            </button>
        </div>
    </header>

    {#if isStarting || isPaused || (isListening && scene !== "speech")}
        <div class="scene-strip">
            {#if isStarting}
                <span>{$aiSttStatus.message || "Starting speech engine..."}</span>
            {:else if isPaused}
                <span>Paused — click microphone to resume</span>
            {:else if scene === "worship"}
                <span>Worship Gate Active</span>
            {:else if scene === "prayer"}
                <span>Prayer Mode</span>
            {:else if scene === "crowd_reaction"}
                <span>{sceneSubLabel || "Congregation"}</span>
            {:else if scene === "music_mixed"}
                <span>Music + Speech</span>
            {/if}
        </div>
    {/if}

    <main class="lyrics-wrap">
        <div class="lyrics-scroll" bind:this={scrollContainer} on:scroll={handleScroll}>
            <div class="lyrics-inner">
                {#if sttState === "error" && $aiSttStatus.message}
                    <div class="empty-placeholder error-note">
                        {$aiSttStatus.message}
                    </div>
                {:else if !hasTranscriptContent && isPaused}
                    <div class="empty-placeholder">
                        Listening paused — click microphone to resume
                    </div>
                {:else if !hasTranscriptContent && !isListening && !isStarting}
                    <div class="empty-placeholder">
                        Your transcription will appear here...
                    </div>
                {:else if !hasTranscriptContent && isStarting}
                    <p class="lyric-line active">
                        Starting... <span class="recording-dot"></span>
                    </p>
                {:else if !hasTranscriptContent && isListening}
                    <p class="lyric-line active">
                        {displayMode === "complete_sentences" ? "Waiting for completed sentence..." : "Listening..."} <span class="recording-dot"></span>
                    </p>
                {/if}

                {#each visibleLines as line, i (`line-${lineOffset + i}`)}
                    <p class="lyric-line {lineClass(i)}">
                        {line}
                        {#if i === activeIndex && isListening && !partialWords.length}
                            <span class="recording-dot"></span>
                        {/if}
                    </p>
                {/each}

                {#if (isListening || isStarting) && partialWords.length > 0}
                    <p class="lyric-line partial">
                        {#each lockedPartialWords as word, wIdx (`lock-${wIdx}`)}
                            <span class="word-locked">{word}</span>{" "}
                        {/each}{#each freshPartialWords as word, sIdx (`fresh-${lockedPrefixCount + sIdx}`)}
                            <span class="word-reveal">{word}</span>{" "}
                        {/each}
                        <span class="recording-dot"></span>
                    </p>
                {/if}
            </div>
        </div>
    </main>

    <footer class="app-footer">
        <div class="toolbar-actions" class:disabled={!isEnabled}>
            <button class="action-btn" on:click={clearTranscript} disabled={allLines.length === 0 && !partialText} title="Clear">
                <svg viewBox="0 0 24 24" class="action-icon" fill="none" stroke="currentColor" stroke-width="2">
                    <path d="M3 6h18M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2"></path>
                </svg>
            </button>

            <button class="main-mic-btn" class:listening={isListening} class:paused={isPaused} class:starting={isStarting} on:click={toggleAssistant} disabled={!isEnabled || isStarting} title={isListening ? "Pause" : isPaused ? "Resume" : "Start"}>
                <div class="mic-inner">
                    <svg class="mic-icon" viewBox="0 0 16 18" xmlns="http://www.w3.org/2000/svg">
                        <path d="M8 0C6.1 0 4.5 1.6 4.5 3.5V8.5C4.5 10.4 6.1 12 8 12C9.9 12 11.5 10.4 11.5 8.5V3.5C11.5 1.6 9.9 0 8 0Z" />
                        <path d="M14 8.5C14 11.8 11.3 14.5 8 14.5C4.7 14.5 2 11.8 2 8.5H0C0 12.6 3.1 16 7 16.4V18H9V16.4C12.9 16 16 12.6 16 8.5H14Z" />
                        {#if !isListening && !isStarting}
                            <rect x="-2" y="8" width="20" height="2" transform="rotate(-45 8 9)" fill="currentColor" />
                        {/if}
                    </svg>
                </div>
            </button>

            <button class="action-btn" on:click={copyTranscript} disabled={allLines.length === 0} title="Copy">
                <svg viewBox="0 0 24 24" class="action-icon" fill="none" stroke="currentColor" stroke-width="2">
                    <rect x="9" y="9" width="13" height="13" rx="2" ry="2"></rect>
                    <path d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"></path>
                </svg>
            </button>
        </div>
    </footer>
</div>

<style>
    :root {
        --surface-color: #0c0c0d;
        --surface-border: #1a1a1b;
        --text-primary: #ffffff;
        --accent-green: #34c759;
        --accent-red: #ff3b30;
        --accent-orange: #f39c12;
        --highlight-border: #ff453a;
    }

    .ai-sidebar {
        display: flex;
        flex-direction: column;
        height: 100%;
        background-color: #000;
        color: var(--text-primary);
        border-inline-end: 1px solid var(--surface-border);
        overflow: hidden;
        position: relative;
    }

    /* HEADER */
    .sidebar-header {
        padding: 0 12px;
        height: 40px;
        display: flex;
        align-items: center;
        background-color: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        z-index: 10;
        flex-shrink: 0;
    }

    .header-content {
        display: flex;
        align-items: center;
        gap: 8px;
        width: 100%;
    }

    .view-title {
        font-size: 0.92em;
        font-weight: 700;
        color: var(--text);
        line-height: normal;
        white-space: nowrap;
        flex: 1;
        min-width: 0;
        overflow: hidden;
        text-overflow: ellipsis;
    }

    .super-smart-toggle {
        display: inline-flex;
        align-items: center;
        gap: 5px;
        flex-shrink: 0;
        padding: 4px 8px;
        border-radius: 999px;
        border: 1px solid var(--primary-lighter);
        background: var(--primary-darker);
        color: var(--text);
        font-size: 0.72rem;
        font-weight: 700;
        cursor: pointer;
        white-space: nowrap;
        transition: transform 0.1s ease, border-color 0.15s ease, background 0.15s ease;
    }
    .super-smart-toggle:active:not(:disabled) {
        transform: scale(0.96);
    }
    .super-smart-toggle:disabled {
        opacity: 0.4;
        cursor: not-allowed;
    }
    .super-smart-toggle.active {
        border-color: var(--secondary);
        background: rgba(240, 0, 140, 0.16);
    }
    .super-smart-toggle .ss-dot {
        width: 7px;
        height: 7px;
        border-radius: 50%;
        background: rgba(255, 255, 255, 0.35);
    }
    .super-smart-toggle.active .ss-dot {
        background: #34c759;
        box-shadow: 0 0 8px rgba(52, 199, 89, 0.8);
    }

    .scene-strip {
        padding: 4px 12px;
        font-size: 0.78em;
        font-weight: 600;
        text-align: center;
        color: var(--secondary);
        background: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        flex-shrink: 0;
    }
    .error-note {
        color: #ff6b6b !important;
    }

    /* LYRICS AREA */
    .lyrics-wrap {
        flex: 1;
        overflow: hidden;
        position: relative;
        background: linear-gradient(145deg, #1c1008 0%, #0d0905 40%, #000 100%);
    }

    .lyrics-scroll {
        position: absolute;
        inset: 0;
        overflow-y: auto;
        overscroll-behavior: contain;
        scrollbar-width: none;
        -webkit-mask-image: linear-gradient(to bottom, transparent 0%, black 8%, black 92%, transparent 100%);
        mask-image: linear-gradient(to bottom, transparent 0%, black 8%, black 92%, transparent 100%);
    }
    .lyrics-scroll::-webkit-scrollbar {
        display: none;
    }

    .lyrics-inner {
        display: flex;
        flex-direction: column;
        align-items: center;
        padding: 10px 20px;
        width: 100%;
        box-sizing: border-box;
        min-height: 100%;
    }

    /* EMPTY STATE */
    .empty-placeholder {
        display: flex;
        flex: 1;
        align-items: center;
        justify-content: center;
        color: rgba(255, 255, 255, 0.3);
        font-size: 0.95rem;
        font-weight: 600;
        text-align: center;
        min-height: 200px;
    }

    .lyric-line {
        color: rgba(255, 255, 255, 0.2);
        font-size: 1rem;
        font-weight: 700;
        text-align: center;
        margin: 10px 0;
        line-height: 1.38;
        letter-spacing: -0.3px;
        transition: color 0.25s ease, font-size 0.2s ease;
        width: 100%;
        display: block;
        position: relative;
        flex-shrink: 0;
        white-space: normal;
        overflow-wrap: break-word;
        word-break: break-word;
    }

    .lyric-line.near {
        color: rgba(255, 255, 255, 0.42);
    }
    .lyric-line.close {
        color: rgba(255, 255, 255, 0.65);
    }

    .lyric-line.active {
        color: #ffffff;
        font-size: 1.12rem;
    }

    /* SMOOTH PARTIAL TEXT STREAMING */
    .lyric-line.partial {
        color: rgba(255, 255, 255, 0.72);
        font-style: italic;
        font-size: 1.08rem;
    }

    .word-locked {
        display: inline;
        color: rgba(255, 255, 255, 0.96);
        font-style: normal;
    }

    .word-reveal {
        display: inline;
        color: rgba(255, 255, 255, 0.72);
    }

    .recording-dot {
        display: inline-block;
        width: 10px;
        height: 10px;
        background-color: var(--accent-orange);
        border-radius: 50%;
        margin-left: 0.6rem;
        box-shadow: 0 0 10px rgba(243, 156, 18, 0.6);
        animation: pulse 1.5s infinite;
        vertical-align: middle;
    }

    /* TOOLBAR FOOTER */
    .app-footer {
        position: sticky;
        bottom: 0;
        background: #000;
        display: flex;
        align-items: center;
        justify-content: center;
        padding: 12px 20px;
        border-top: 1px solid var(--surface-border);
        z-index: 20;
        flex-shrink: 0;
    }

    .toolbar-actions {
        display: flex;
        align-items: center;
        gap: 1.5rem;
        width: 100%;
        justify-content: center;
    }

    .action-btn {
        background: transparent;
        border: none;
        color: rgba(255, 255, 255, 0.5);
        cursor: pointer;
        padding: 8px;
        border-radius: 8px;
        transition: all 0.2s ease;
        display: flex;
        align-items: center;
        justify-content: center;
    }

    @media (hover: hover) {
        .action-btn:hover:not(:disabled) {
            color: #ffffff;
            background: rgba(255, 255, 255, 0.1);
        }
    }
    .action-btn:active:not(:disabled) {
        transform: scale(0.96);
    }

    .action-btn:disabled {
        opacity: 0.2;
        cursor: not-allowed;
    }

    .action-icon {
        width: 20px;
        height: 20px;
    }

    /* MAIN MIC TOGGLE */
    .main-mic-btn {
        background: none;
        border: none;
        cursor: pointer;
        padding: 0;
        transition: transform 0.2s cubic-bezier(0.175, 0.885, 0.32, 1.275);
    }

    @media (hover: hover) {
        .main-mic-btn:hover:not(:disabled) {
            transform: scale(1.08);
        }
    }
    .main-mic-btn:active:not(:disabled) {
        transform: scale(0.96);
    }

    .mic-inner {
        width: 44px;
        height: 44px;
        background: rgba(255, 59, 48, 0.15);
        border-radius: 50%;
        display: flex;
        align-items: center;
        justify-content: center;
        border: 1px solid rgba(255, 59, 48, 0.3);
        color: var(--accent-red);
        transition: all 0.3s ease;
    }

    .mic-icon {
        width: 1.1rem;
        height: 1.1rem;
        fill: currentColor;
    }

    /* Green state when listening */
    .main-mic-btn.listening .mic-inner {
        background: rgba(52, 199, 89, 0.15);
        border-color: rgba(52, 199, 89, 0.3);
        color: var(--accent-green);
        box-shadow: 0 0 15px rgba(52, 199, 89, 0.2);
    }

    .main-mic-btn.starting .mic-inner {
        background: rgba(243, 156, 18, 0.18);
        border-color: rgba(243, 156, 18, 0.4);
        color: var(--accent-orange);
    }

    .disabled {
        opacity: 0.3;
        pointer-events: none;
    }

    @keyframes pulse {
        0% {
            transform: scale(0.9);
            opacity: 0.8;
        }
        50% {
            transform: scale(1.1);
            opacity: 1;
            box-shadow: 0 0 12px rgba(243, 156, 18, 0.8);
        }
        100% {
            transform: scale(0.9);
            opacity: 0.8;
        }
    }
</style>
