<script lang="ts">
    import { onMount } from "svelte"
    import { domToBlob } from "modern-screenshot"
    import { fade } from "svelte/transition"
    import { Main } from "../../../types/IPC/Main"
    import { requestMain } from "../../IPC/main"
    import { AiManager } from "../../ai/manager/AiManager"
    import { ChatAction } from "../../ai/manager/ChatAction"
    import RichNoteEditor from "../../ai/notes/RichNoteEditor.svelte"
    import {
        copyNoteCardAsImage,
        copyTextToClipboard,
        generateSummaryNote,
        noteDocumentToHtml,
        noteDocumentToPlainText,
        resetLiveSummaryNotesState,
        scheduleLiveSummaryNotes,
        setSummaryNotesLockedByUser
    } from "../../ai/notes/summaryNotes"
    import { aiRealtimeClient } from "../../ai/realtimeSocket"
    import { Transcript } from "../../ai/stt/transcript"
    import { ai, sttTranscript, summaryNote } from "../../stores"
    import { newToast } from "../../utils/common"
    import Icon from "../helpers/Icon.svelte"
    import MaterialButton from "../inputs/MaterialButton.svelte"

    $: isEnabled = Boolean($ai.enabled)
    $: autoNotes = $ai.autoNotes !== false
    $: finalizedText = ($sttTranscript.finalized || "").trim()
    $: noteSourceText = ($sttTranscript.finalized, (Transcript.getNoteSourceText() || finalizedText).trim())
    $: wordCount = ($sttTranscript.finalized, Transcript.getNoteWordCount())

    let isGenerating = false
    let editorRef: RichNoteEditor | undefined
    let userEditedLocally = false
    let noteHtml = $summaryNote ? noteDocumentToHtml($summaryNote) : ""
    let lastSyncedDocAt = $summaryNote?.updatedAt || 0

    $: if ($summaryNote && $summaryNote.updatedAt !== lastSyncedDocAt && !userEditedLocally) {
        lastSyncedDocAt = $summaryNote.updatedAt
        noteHtml = noteDocumentToHtml($summaryNote)
        editorRef?.setExternalHtml(noteHtml, false)
    }

    onMount(() => {
        void aiRealtimeClient.connect()
        if (autoNotes && isEnabled && noteSourceText && !$summaryNote) {
            scheduleLiveSummaryNotes(noteSourceText, $ai.instructions)
        }
    })

    function toggleAutoNotes() {
        const next = !autoNotes
        ai.update((a) => ({ ...a, autoNotes: next }))
        if (next && noteSourceText) {
            userEditedLocally = false
            setSummaryNotesLockedByUser(false)
            scheduleLiveSummaryNotes(noteSourceText, $ai.instructions)
        }
    }

    async function refreshNotes(forceOverwrite = true) {
        if (isGenerating) return
        let fullText = (Transcript.getNoteSourceText() || finalizedText).trim()
        if (!fullText || $ai.autoNotes === false) {
            const disk = await requestMain(Main.AI_READ_TRANSCRIPT).catch(() => ({ text: "" }))
            if (disk?.text?.trim()) fullText = disk.text.trim()
        }
        if (!fullText) return
        isGenerating = true
        try {
            const doc = await generateSummaryNote(fullText, {
                instructions: $ai.instructions,
                existingNote: $summaryNote
            })
            summaryNote.set(doc)
            aiRealtimeClient.publish("ai_notes", doc)
            lastSyncedDocAt = doc.updatedAt
            noteHtml = noteDocumentToHtml(doc)
            userEditedLocally = false
            setSummaryNotesLockedByUser(false)
            editorRef?.setExternalHtml(noteHtml, forceOverwrite)
            newToast(doc.mode === "llm" ? "Summary notes formatted with AI Brain" : "Summary notes formatted (Local Fast)")
        } finally {
            isGenerating = false
        }
    }

    function clearNotes() {
        summaryNote.set(null)
        noteHtml = ""
        lastSyncedDocAt = 0
        userEditedLocally = false
        Transcript.clearNoteSource()
        resetLiveSummaryNotesState()
        AiManager.resetSessionPoints()
        editorRef?.setExternalHtml("<p></p>", true)
    }

    async function copyWholeNoteText() {
        const editorText = editorRef?.getPlainText() || ""
        const text = editorText || ($summaryNote ? noteDocumentToPlainText($summaryNote) : "")
        if (!text) return
        await copyTextToClipboard(text, "Full summary note")
    }

    async function copyWholeNoteImage() {
        const sheet = editorRef?.getSheetElement()
        if (sheet) {
            try {
                const blob = await domToBlob(sheet, { scale: 2, backgroundColor: "#141418" })
                if (blob) {
                    await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })])
                    newToast("Note image copied to clipboard")
                    return
                }
            } catch (err) {
                console.warn("[SummaryNotes] Sheet capture failed, using card fallback:", err)
            }
        }

        if (!$summaryNote) return
        const paragraphs = $summaryNote.sections.flatMap((s) => [s.heading, ...s.paragraphs])
        const scriptures = Array.from(new Set($summaryNote.sections.flatMap((s) => s.scriptures || [])))
        await copyNoteCardAsImage({
            heading: $summaryNote.title,
            subheading: $summaryNote.subtitle,
            paragraphs: paragraphs.slice(0, 10),
            scriptures
        })
    }

    async function saveNoteToDocuments() {
        const editorText = editorRef?.getPlainText() || ""
        const content = editorText || ($summaryNote ? noteDocumentToPlainText($summaryNote) : noteSourceText)
        if (!content?.trim()) return
        const title = $summaryNote?.title || "Sermon Study Notes"
        const res = await requestMain(Main.AI_SAVE_NOTE, { title, content })
        if (res?.ok && res.filePath) {
            newToast(`Saved to ${res.filePath}`)
        } else {
            newToast(res?.error || "Could not save summary notes")
        }
    }

    async function handlePromoteSelection(selectedText: string) {
        const added = await AiManager.promoteSelectionToQueue(selectedText)
        if (added > 0) {
            newToast(`Added ${added} polished point${added > 1 ? "s" : ""} to Detection Queue`)
        }
    }

    function createShowFromSummary() {
        const doc = $summaryNote
        if (!doc || !doc.sections?.length) return
        const points = doc.sections.flatMap((sec) => {
            const out: Array<{ text: string; scriptures?: string[] }> = []
            if (sec.bullets?.length) {
                for (const b of sec.bullets) out.push({ text: b, scriptures: sec.scriptures })
            } else if (sec.paragraphs?.length) {
                out.push({ text: sec.paragraphs[0], scriptures: sec.scriptures })
            }
            return out
        }).filter((p) => p.text?.trim())
        if (!points.length) {
            newToast("No sermon points to create a show from yet")
            return
        }
        const title = doc.title || "Sermon Study Notes"
        ChatAction.upsertLiveSermonPointsShow(title, points.slice(0, 12))
        newToast(`Created/updated Show: ${title}`)
    }
</script>

<main class="notes-workspace" in:fade={{ duration: 150 }}>
    <header class="notes-header">
        <div class="header-left">
            <Icon id="notes" size={1.05} />
            <span class="view-title">Summary Notes</span>
            {#if wordCount > 0}
                <span class="word-meta">{wordCount}w</span>
            {/if}
            {#if $summaryNote}
                <span class="note-mode-tag" class:llm={$summaryNote.mode === "llm"}>
                    {$summaryNote.mode === "llm" ? "AI Brain" : "Local Fast"}
                </span>
            {/if}
        </div>

        <div class="header-actions-row">
            <MaterialButton showHighlight isActive={autoNotes} style="border-radius: 0;" title="Auto-update notes from speech" on:click={toggleAutoNotes}>
                Auto
            </MaterialButton>
            <MaterialButton icon="refresh" style="border-radius: 0;" title="Format entire sermon transcript into structured notes (works offline too)" disabled={!noteSourceText || isGenerating} on:click={() => refreshNotes(true)}>
                {isGenerating ? "Formatting..." : "Format"}
            </MaterialButton>
            <MaterialButton icon="shows" style="border-radius: 0;" title="Create a FreeShow Show from these summary notes" disabled={!$summaryNote || !$summaryNote.sections?.length} on:click={createShowFromSummary}>
                Create Show
            </MaterialButton>
            <MaterialButton icon="save" style="border-radius: 0;" title="Save notes to Documents/FreeShow/Notes" disabled={!noteHtml && !$summaryNote && !noteSourceText} on:click={saveNoteToDocuments} />
            <MaterialButton icon="copy" style="border-radius: 0;" title="Copy entire note as text" disabled={!noteHtml && !$summaryNote} on:click={copyWholeNoteText} />
            <MaterialButton icon="image" style="border-radius: 0;" title="Copy entire note as PNG image" disabled={!noteHtml && !$summaryNote} on:click={copyWholeNoteImage} />
            <MaterialButton icon="delete" style="border-radius: 0;" title="Clear notes" disabled={!$summaryNote && !noteHtml} on:click={clearNotes} />
        </div>
    </header>

    {#if !noteHtml && !$summaryNote}
        <div class="empty-scroll">
            <div class="empty-notes" in:fade={{ duration: 150 }}>
                <p class="empty-title">No summary notes yet</p>
                <p class="empty-desc">
                    Spoken sermons format automatically into headings, points, and scripture references.
                </p>
                {#if finalizedText}
                    <MaterialButton variant="contained" icon="refresh" disabled={isGenerating} on:click={() => refreshNotes(true)}>
                        {isGenerating ? "Generating..." : "Generate Notes"}
                    </MaterialButton>
                {/if}
            </div>
        </div>
    {:else}
        <RichNoteEditor
            bind:this={editorRef}
            html={noteHtml}
            onHtmlChange={(next) => (noteHtml = next)}
            onEditorDirty={() => {
                userEditedLocally = true
                setSummaryNotesLockedByUser(true)
            }}
            onPromoteSelection={handlePromoteSelection}
        />
    {/if}
</main>

<style>
    .notes-workspace {
        display: flex;
        flex-direction: column;
        height: 100%;
        background-color: var(--primary-darker);
        color: var(--text);
        overflow: hidden;
    }

    .notes-header {
        padding: 0 12px;
        height: 40px;
        background-color: var(--primary-darkest);
        border-bottom: 1px solid var(--primary-lighter);
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        flex-shrink: 0;
    }

    .header-left {
        display: flex;
        align-items: center;
        gap: 8px;
        min-width: 0;
        overflow: hidden;
    }

    .view-title {
        font-size: 0.92em;
        font-weight: 700;
        white-space: nowrap;
        overflow: hidden;
        text-overflow: ellipsis;
    }

    .word-meta {
        font-size: 0.76em;
        opacity: 0.5;
        font-variant-numeric: tabular-nums;
    }

    .note-mode-tag {
        font-size: 0.7em;
        font-weight: 600;
        padding: 2px 6px;
        border: 1px solid var(--primary-lighter);
        color: var(--text);
        opacity: 0.72;
        white-space: nowrap;
    }

    .note-mode-tag.llm {
        color: #7ee787;
        border-color: rgba(126, 231, 135, 0.35);
        opacity: 1;
    }

    .header-actions-row {
        display: flex;
        flex-direction: row;
        flex-wrap: nowrap;
        flex-shrink: 0;
        align-items: center;
        gap: 2px;
    }

    .empty-scroll {
        flex: 1;
        overflow-y: auto;
        padding: 28px;
    }

    .empty-notes {
        max-width: 40ch;
        margin: 64px auto;
        text-align: center;
        display: flex;
        flex-direction: column;
        align-items: center;
        gap: 10px;
    }

    .empty-title {
        margin: 0;
        font-size: 1.05em;
        font-weight: 700;
    }

    .empty-desc {
        margin: 0 0 6px;
        font-size: 0.86em;
        opacity: 0.6;
        line-height: 1.5;
    }
</style>
