<script lang="ts">
    import { onDestroy, onMount } from "svelte"
    import { Editor } from "@tiptap/core"
    import Highlight from "@tiptap/extension-highlight"
    import Placeholder from "@tiptap/extension-placeholder"
    import Underline from "@tiptap/extension-underline"
    import StarterKit from "@tiptap/starter-kit"
    import { domToBlob } from "modern-screenshot"
    import Icon from "../../components/helpers/Icon.svelte"
    import { newToast } from "../../utils/common"

    export let html = ""
    export let onHtmlChange: ((nextHtml: string) => void) | undefined = undefined
    export let onPromoteSelection: ((selectedText: string) => Promise<void>) | undefined = undefined
    export let onEditorDirty: (() => void) | undefined = undefined

    let editorEl: HTMLDivElement | undefined
    let sheetEl: HTMLDivElement | undefined
    let editor: Editor | null = null
    let selectedText = ""
    let isPromoting = false
    let lastAppliedExternalHtml = html

    let activeMarks = {
        bold: false,
        italic: false,
        underline: false,
        highlight: false,
        h1: false,
        h2: false,
        bullet: false,
        ordered: false
    }

    function syncToolbarState() {
        if (!editor) return
        activeMarks = {
            bold: editor.isActive("bold"),
            italic: editor.isActive("italic"),
            underline: editor.isActive("underline"),
            highlight: editor.isActive("highlight"),
            h1: editor.isActive("heading", { level: 1 }),
            h2: editor.isActive("heading", { level: 2 }),
            bullet: editor.isActive("bulletList"),
            ordered: editor.isActive("orderedList")
        }

        const { from, to, empty } = editor.state.selection
        selectedText = empty ? "" : editor.state.doc.textBetween(from, to, "\n").trim()
    }

    export function getPlainText(): string {
        return editor?.getText({ blockSeparator: "\n\n" })?.trim() || ""
    }

    export function getHtml(): string {
        return editor?.getHTML() || ""
    }

    export function getSheetElement(): HTMLElement | undefined {
        return sheetEl
    }

    export function setExternalHtml(nextHtml: string, force = false) {
        if (!editor) return
        if (!force && editor.isFocused) return
        if (nextHtml === lastAppliedExternalHtml && !force) return
        lastAppliedExternalHtml = nextHtml
        // Do not push automatic live sermon updates into ProseMirror undo history (avoids retaining dozens of full-doc clones)
        editor
            .chain()
            .command(({ tr }) => {
                tr.setMeta("addToHistory", false)
                return true
            })
            .setContent(nextHtml || "<p></p>", false)
            .run()
        syncToolbarState()
    }

    $: if (editor && html !== lastAppliedExternalHtml) {
        setExternalHtml(html, false)
    }

    async function copySelectionText() {
        if (!selectedText) return
        await navigator.clipboard.writeText(selectedText)
        newToast("Selected text copied")
    }

    async function copySelectionImage() {
        if (!selectedText) return
        const card = document.createElement("div")
        card.style.cssText = [
            "position:fixed",
            "left:-9999px",
            "top:0",
            "width:720px",
            "padding:40px 44px",
            "background:#141418",
            "color:#f5f7fb",
            "font-family:'Segoe UI',system-ui,sans-serif",
            "border-radius:12px",
            "line-height:1.65",
            "font-size:20px"
        ].join(";")

        for (const para of selectedText.split(/\n+/)) {
            const p = document.createElement("p")
            p.style.cssText = "margin:0 0 12px 0;"
            p.textContent = para
            card.appendChild(p)
        }

        document.body.appendChild(card)
        try {
            const blob = await domToBlob(card, { scale: 2, backgroundColor: "#141418" })
            if (blob) {
                await navigator.clipboard.write([new ClipboardItem({ "image/png": blob })])
                newToast("Selection image copied")
            }
        } catch {
            newToast("Could not copy selection image")
        } finally {
            card.remove()
        }
    }

    async function promoteSelection() {
        if (!selectedText || !onPromoteSelection || isPromoting) return
        isPromoting = true
        try {
            await onPromoteSelection(selectedText)
        } finally {
            isPromoting = false
        }
    }

    onMount(() => {
        if (!editorEl) return
        lastAppliedExternalHtml = html
        editor = new Editor({
            element: editorEl,
            extensions: [
                StarterKit.configure({ heading: { levels: [1, 2, 3] }, history: { depth: 20 } }),
                Underline,
                Highlight.configure({ multicolor: false }),
                Placeholder.configure({
                    placeholder: "Summary notes appear here..."
                })
            ],
            content: html || "<p></p>",
            onUpdate: ({ editor: instance }) => {
                const updated = instance.getHTML()
                lastAppliedExternalHtml = updated
                onEditorDirty?.()
                onHtmlChange?.(updated)
                syncToolbarState()
            },
            onSelectionUpdate: () => syncToolbarState(),
            onFocus: () => syncToolbarState()
        })
        syncToolbarState()
    })

    onDestroy(() => {
        editor?.destroy()
        editor = null
    })
</script>

<div class="editor-shell">
    <div class="editor-strip">
        <div class="tool-group">
            <button type="button" class="fmt-btn" class:active={activeMarks.bold} title="Bold" on:click={() => editor?.chain().focus().toggleBold().run()}>B</button>
            <button type="button" class="fmt-btn italic" class:active={activeMarks.italic} title="Italic" on:click={() => editor?.chain().focus().toggleItalic().run()}>I</button>
            <button type="button" class="fmt-btn underline" class:active={activeMarks.underline} title="Underline" on:click={() => editor?.chain().focus().toggleUnderline().run()}>U</button>
            <button type="button" class="fmt-btn" class:active={activeMarks.highlight} title="Highlight" on:click={() => editor?.chain().focus().toggleHighlight().run()}>H</button>
            <span class="divider"></span>
            <button type="button" class="fmt-btn" class:active={activeMarks.h1} title="Heading 1" on:click={() => editor?.chain().focus().toggleHeading({ level: 1 }).run()}>H1</button>
            <button type="button" class="fmt-btn" class:active={activeMarks.h2} title="Heading 2" on:click={() => editor?.chain().focus().toggleHeading({ level: 2 }).run()}>H2</button>
            <button type="button" class="fmt-btn" class:active={activeMarks.bullet} title="Bullet list" on:click={() => editor?.chain().focus().toggleBulletList().run()}>•</button>
            <button type="button" class="fmt-btn" class:active={activeMarks.ordered} title="Numbered list" on:click={() => editor?.chain().focus().toggleOrderedList().run()}>1.</button>
        </div>

        {#if selectedText}
            <div class="selection-actions">
                <button type="button" class="sel-btn" title="Copy selected text" on:click={copySelectionText}>
                    <Icon id="copy" size={0.8} />
                    <span>Copy</span>
                </button>
                <button type="button" class="sel-btn" title="Copy selection as PNG" on:click={copySelectionImage}>
                    <Icon id="image" size={0.8} />
                    <span>Image</span>
                </button>
                {#if onPromoteSelection}
                    <button type="button" class="sel-btn accent" disabled={isPromoting} title="Send selection to Detection Queue" on:click={promoteSelection}>
                        <Icon id="send" size={0.8} />
                        <span>{isPromoting ? "..." : "Queue"}</span>
                    </button>
                {/if}
            </div>
        {/if}
    </div>

    <div class="editor-scroll">
        <div class="note-canvas" bind:this={sheetEl}>
            <div class="tiptap-mount" bind:this={editorEl}></div>
        </div>
    </div>
</div>

<style>
    .editor-shell {
        display: flex;
        flex-direction: column;
        flex: 1;
        min-height: 0;
        overflow: hidden;
    }

    .editor-strip {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
        padding: 4px 12px;
        background: rgba(0, 0, 0, 0.16);
        border-bottom: 1px solid rgba(255, 255, 255, 0.06);
        flex-shrink: 0;
        min-height: 32px;
    }

    .tool-group {
        display: flex;
        align-items: center;
        gap: 2px;
    }

    .divider {
        width: 1px;
        height: 14px;
        background: rgba(255, 255, 255, 0.12);
        margin: 0 4px;
    }

    .fmt-btn {
        min-width: 24px;
        height: 24px;
        padding: 0 6px;
        border: none;
        border-radius: 4px;
        background: transparent;
        color: var(--text);
        opacity: 0.6;
        font-size: 0.78em;
        font-weight: 700;
        cursor: pointer;
    }
    .fmt-btn.italic {
        font-style: italic;
    }
    .fmt-btn.underline {
        text-decoration: underline;
    }
    .fmt-btn:hover {
        opacity: 1;
        background: var(--hover);
    }
    .fmt-btn.active {
        opacity: 1;
        background: var(--primary-lighter);
        color: var(--secondary);
    }

    .selection-actions {
        display: flex;
        align-items: center;
        gap: 4px;
    }

    .sel-btn {
        display: inline-flex;
        align-items: center;
        gap: 4px;
        height: 24px;
        padding: 0 8px;
        border-radius: 4px;
        border: 1px solid var(--primary-lighter);
        background: var(--primary-darkest);
        color: var(--text);
        font-size: 0.75em;
        font-weight: 600;
        cursor: pointer;
    }
    .sel-btn:hover {
        background: var(--hover);
    }
    .sel-btn.accent {
        border-color: var(--secondary);
    }

    .editor-scroll {
        flex: 1;
        overflow-y: auto;
        overscroll-behavior: contain;
        padding: 18px 24px 36px;
    }

    .note-canvas {
        max-width: 72ch;
        margin: 0 auto;
    }

    .tiptap-mount :global(.ProseMirror) {
        outline: none;
        color: var(--text);
        font-size: 0.96em;
        line-height: 1.68;
        min-height: 220px;
    }

    .tiptap-mount :global(.ProseMirror h1) {
        margin: 0 0 10px;
        font-size: 1.45em;
        font-weight: 700;
        line-height: 1.25;
        padding-bottom: 10px;
        border-bottom: 1px solid var(--primary-lighter);
    }

    .tiptap-mount :global(.ProseMirror h2) {
        margin: 20px 0 6px;
        font-size: 1.12em;
        font-weight: 700;
    }

    .tiptap-mount :global(.ProseMirror h3) {
        margin: 10px 0 4px;
        font-size: 0.95em;
        font-weight: 600;
        opacity: 0.76;
    }

    .tiptap-mount :global(.ProseMirror p) {
        margin: 0 0 10px;
        opacity: 0.9;
    }

    .tiptap-mount :global(.ProseMirror blockquote) {
        margin: 8px 0 12px;
        padding: 6px 12px;
        border-left: 3px solid var(--secondary);
        background: rgba(255, 255, 255, 0.03);
    }

    .tiptap-mount :global(.ProseMirror blockquote p) {
        margin: 0;
        opacity: 0.94;
    }

    .tiptap-mount :global(.ProseMirror ul),
    .tiptap-mount :global(.ProseMirror ol) {
        margin: 6px 0 12px;
        padding-left: 20px;
    }

    .tiptap-mount :global(.ProseMirror li) {
        margin: 4px 0;
    }

    .tiptap-mount :global(.ProseMirror mark) {
        background: rgba(255, 209, 102, 0.25);
        color: #fff;
        padding: 0 2px;
        border-radius: 3px;
    }

    .tiptap-mount :global(.ProseMirror p.is-editor-empty:first-child::before) {
        content: attr(data-placeholder);
        float: left;
        color: rgba(255, 255, 255, 0.35);
        pointer-events: none;
        height: 0;
    }
</style>
