<script lang="ts">
    import { onDestroy, onMount } from "svelte"
    import type { AiKeyId, EngineStatus } from "../../../../types/ai/Ai"
    import type { AiPanelFlushSettings, DenoiserMode, SttInputProfile, SttModelVariant, SttTranscriptStyle, WorshipDetectorMode } from "../../../../types/ai/AiSettings"
    import { Main } from "../../../../types/IPC/Main"
    import { AudioMicrophone } from "../../../audio/audioMicrophone"
    import Title from "../../../components/input/Title.svelte"
    import MaterialButton from "../../../components/inputs/MaterialButton.svelte"
    import MaterialDropdown from "../../../components/inputs/MaterialDropdown.svelte"
    import MaterialTextInput from "../../../components/inputs/MaterialTextInput.svelte"
    import MaterialToggleSwitch from "../../../components/inputs/MaterialToggleSwitch.svelte"
    import Tip from "../../../components/main/Tip.svelte"
    import { requestMain } from "../../../IPC/main"
    import { activePopup, ai, aiSttStatus, popupData, smartModuleState, sttTempDisabled } from "../../../stores"
    import { newToast } from "../../../utils/common"
    import { translateText } from "../../../utils/language"
    import { audioLevelStore, resolveAudioCaptureSources, resolveSttVariant, SpeechToText } from "../../stt/stt"
    import { PastorVoiceLock } from "../../stt/voiceLock"
    import { resetLocalBrainAvailability } from "../../llm/llmManager"
    import { llmSession } from "../../llm/llmSession"
    import Slider from "../../../components/inputs/Slider.svelte"
    import LlmOptions from "../popups/LlmOptions.svelte"
    import AutoScriptureOptions from "./AutoScriptureOptions.svelte"
    import { highlightedSmartModel, refreshSmartModuleState, smartSettingsTab } from "./smartSettingsState"
    import type { SmartModuleUpdateCheck } from "../../../../electron/ai/setup/SmartModuleManager"

    const CLOUD_VARIANTS = new Set<string>(["speechmatics-realtime", "assemblyai-v3", "elevenlabs-scribe-live", "deepgram-nova-3", "groq-whisper-turbo", "openai-transcribe"])

    function engineForVariant(variant: string): string {
        if (variant === "peel-listen-1" || variant.startsWith("sherpa-")) return "sherpa"
        if (variant === "tinyasr-en") return "tinyasr"
        if (variant === "miskal-en") return "miskal"
        if (variant === "kirinki-110m") return "kirinki"
        if (variant === "speechmatics-realtime") return "speechmatics"
        if (variant === "assemblyai-v3") return "assemblyai"
        if (variant === "elevenlabs-scribe-live") return "elevenlabs"
        if (variant === "deepgram-nova-3") return "deepgram"
        if (variant === "groq-whisper-turbo") return "groq"
        if (variant === "openai-transcribe") return "openai"
        return variant.startsWith("earshot-") ? "earshot" : "tstt"
    }

    function cloudKeyForVariant(variant: string): { id: AiKeyId; label: string } | null {
        if (variant === "speechmatics-realtime") return { id: "speechmatics", label: "Speechmatics API Key" }
        if (variant === "assemblyai-v3") return { id: "assemblyai", label: "AssemblyAI API Key" }
        if (variant === "elevenlabs-scribe-live") return { id: "elevenlabs", label: "ElevenLabs API Key" }
        if (variant === "deepgram-nova-3") return { id: "deepgram", label: "Deepgram API Key" }
        if (variant === "groq-whisper-turbo") return { id: "groq", label: "Groq API Key (Free Tier — console.groq.com)" }
        if (variant === "openai-transcribe") return { id: "openai", label: "OpenAI API Key" }
        return null
    }

    $: isEnabled = Boolean($ai.enabled)
    $: stt = $ai.stt || {}
    $: selectedVariant = ($ai.stt ? resolveSttVariant() : "peel-listen-1") as SttModelVariant
    $: selectedStyle = (stt.transcriptStyle || "clean") as SttTranscriptStyle
    $: selectedLanguage = stt.language || "en"
    $: strictEnglishGuard = stt.strictEnglishGuard !== false
    $: selectedProfile = (stt.inputProfile || "mic") as SttInputProfile
    $: captureSources = resolveAudioCaptureSources(stt)
    $: recordMicrophone = captureSources.recordMic
    $: recordSystemAudio = captureSources.recordSystemAudio
    $: ignoreInternalAudio = captureSources.ignoreInternalAudio
    $: autoStartOnLaunch = Boolean(stt.autoStartOnLaunch)
    $: transcriptDisplayMode = (stt.transcriptDisplayMode || "word_streaming") as "word_streaming" | "complete_sentences"
    $: denoiserMode = (stt.denoiserMode || "off") as DenoiserMode
    $: audioHealth = $aiSttStatus.audioHealth
    $: worshipMode = (stt.worshipMode || (stt.worshipGate === false ? "off" : "yamnet")) as WorshipDetectorMode
    $: crowdReactionFilter = stt.crowdReactionFilter !== false
    $: prayerModeDetection = stt.prayerModeDetection !== false
    $: allowScriptureDuringPrayer = Boolean($ai.allowScriptureDuringPrayer ?? stt.allowScriptureDuringPrayer)
    $: voiceLockEnabled = Boolean(stt.voiceLockEnabled)
    $: hasVoiceEnrollment = PastorVoiceLock.hasEnrollment()
    $: isCloudSelected = CLOUD_VARIANTS.has(selectedVariant)
    $: isCohere = selectedVariant.startsWith("earshot-") || selectedVariant.startsWith("cohere-")
    $: cloudKeyMeta = cloudKeyForVariant(selectedVariant)
    $: autoFlush = ($ai.autoFlush || {}) as AiPanelFlushSettings
    $: transcriptMaxWords = typeof autoFlush.transcriptMaxWords === "number" ? autoFlush.transcriptMaxWords : 200
    $: queueMaxAgeSec = typeof autoFlush.queueMaxAgeSec === "number" ? autoFlush.queueMaxAgeSec : 300
    $: activityMaxItems = typeof autoFlush.activityMaxItems === "number" ? autoFlush.activityMaxItems : 80
    $: notesMaxSections = typeof autoFlush.notesMaxSections === "number" ? autoFlush.notesMaxSections : 0

    const transcriptFlushOptions = [
        { value: 40, label: "Keep last 40 words (Zero-Lag — Disk Backed to Notes .txt)" },
        { value: 120, label: "Keep last 120 words (Ultra-Fast)" },
        { value: 200, label: "Keep last 200 words (Recommended)" },
        { value: 350, label: "Keep last 350 words" },
        { value: 500, label: "Keep last 500 words" },
        { value: 0, label: "Full session buffer (Manual clear only)" }
    ]
    const queueFlushOptions = [
        { value: 120, label: "After 2 minutes" },
        { value: 300, label: "After 5 minutes (Recommended)" },
        { value: 900, label: "After 15 minutes" },
        { value: 0, label: "Never (Manual clear only)" }
    ]
    const activityFlushOptions = [
        { value: 40, label: "Keep last 40 entries" },
        { value: 80, label: "Keep last 80 entries (Recommended)" },
        { value: 150, label: "Keep last 150 entries" },
        { value: 0, label: "Up to 250 entries (Manual clear)" }
    ]
    const notesFlushOptions = [
        { value: 0, label: "Keep full sermon outline (Default)" },
        { value: 6, label: "Keep last 6 sections" },
        { value: 12, label: "Keep last 12 sections" },
        { value: 20, label: "Keep last 20 sections" }
    ]

    const modelOptions: { value: SttModelVariant; label: string }[] = [
        { value: "peel-listen-1", label: "Peel Listen 1 (71 MB INT8 — Recommended Fastest 31.1× RT CPU)" },
        { value: "tinyasr-en", label: "Telegram TinyASR INT4 (38 MB — Ultra-Light ~80 MB RAM, Native Rust)" },
        { value: "miskal-en", label: "Freya Miskal Nano EN (7.7 MB — Ultra-Light <40 MB RAM, Native Rust)" },
        { value: "kirinki-110m", label: "Kirinki-110M (193 MB INT8 — 19.1× RT Native Rust ORT)" },
        { value: "sherpa-parakeet-v2-en", label: "Sherpa Parakeet TDT 0.6B v2 EN (460 MB — 3.7× RT High Accuracy)" },
        { value: "cohere-nano-q4", label: "Cohere Transcribe 2 Nano CPU Q4 (257 MB — 2.4× RT Accents)" },
        { value: "earshot-nano-q4", label: "Cohere Transcribe 2 Nano WebGPU (272 MB — GPU Accelerated)" },
        { value: "speechmatics-realtime", label: "Speechmatics Real-Time (Cloud WebSocket — Accents + Vocabulary)" },
        { value: "assemblyai-v3", label: "AssemblyAI Streaming v3 (Cloud WebSocket Live)" },
        { value: "elevenlabs-scribe-live", label: "ElevenLabs Scribe Live (Cloud WebSocket Live)" },
        { value: "deepgram-nova-3", label: "Deepgram Nova-3 Live (Cloud WebSocket Live)" },
        { value: "groq-whisper-turbo", label: "Groq Whisper Large-v3-Turbo (Online — Free Tier + Bible Prompt)" },
        { value: "openai-transcribe", label: "OpenAI GPT-4o-Mini Transcribe (Online — Uses OpenAI Key)" }
    ]

    const styleOptions = [
        { value: "clean", label: "Clean (Removes fillers)" },
        { value: "verbatim", label: "Verbatim (Word-for-word)" }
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

    const profileOptions = [
        { value: "room", label: "Sanctuary Room Mic (Far-Field)" },
        { value: "mic", label: "Pulpit / Headset Mic" },
        { value: "soundboard", label: "Direct Soundboard / Mixer" }
    ]

    $: brainEnabled = ($ai.llm?.provider || "none") !== "none"

    function toggleBrainEnabled(enabled: boolean) {
        if (!enabled) {
            ai.update((a) => ({ ...a, llm: { ...(a.llm || {}), provider: "none" } }))
            void llmSession.refreshConfig()
            void requestMain(Main.AI_SETUP, { action: "stop_brain", engineId: "local_llama" }).catch(() => {})
            newToast("AI Brain disabled (0 MB RAM — using fast local notes)")
        } else {
            resetLocalBrainAvailability()
            ai.update((a) => ({
                ...a,
                llm: { ...(a.llm || {}), provider: "local_llama", model: a.llm?.model || "brain-lfm25-350m" }
            }))
            void llmSession.refreshConfig()
        }
    }

    const superSmartModeOptions = [
        { value: "guide", label: "Guide Only (Read-Only Highlights)" },
        { value: "assist", label: "Approval Mode (1-Click Confirmation)" },
        { value: "autonomous", label: "Autonomous Live (Immediate Action)" }
    ]

    const displayModeOptions = [
        { value: "word_streaming", label: "Word-by-Word Streaming (Stable Prefix)" },
        { value: "complete_sentences", label: "Complete Sentences Only" }
    ]

    const worshipOptions: { value: WorshipDetectorMode; label: string }[] = [
        { value: "yamnet", label: "YAMNet + DSP Gate (Recommended)" },
        { value: "dsp", label: "Fast DSP Gate Only" },
        { value: "off", label: "Off" }
    ]

    const denoiserOptions: { value: DenoiserMode; label: string }[] = [
        { value: "off", label: "Off (Default — Cleanest Speech Accuracy)" },
        { value: "gtcrn", label: "GTCRN 16 kHz AI Denoiser (Noisy Room — 536 KB)" },
        { value: "dpdfnet", label: "DPDFNet Heavy Room AI Denoiser (Heavy Echo/Noise — 8.8 MB)" }
    ]

    let loopbackBusy = false
    let loopbackUrlRaw = ""
    let loopbackUrlClean = ""
    let activeAudioPlayer: HTMLAudioElement | null = null
    let playingTrack: "raw" | "clean" | "" = ""

    function pcm16ToWavBlobUrl(pcmBytes: Uint8Array, sampleRate: number): string {
        const wav = new ArrayBuffer(44 + pcmBytes.byteLength)
        const v = new DataView(wav)
        const writeAscii = (offset: number, s: string) => {
            for (let i = 0; i < s.length; i++) v.setUint8(offset + i, s.charCodeAt(i))
        }
        writeAscii(0, "RIFF")
        v.setUint32(4, 36 + pcmBytes.byteLength, true)
        writeAscii(8, "WAVE")
        writeAscii(12, "fmt ")
        v.setUint32(16, 16, true)
        v.setUint16(20, 1, true)
        v.setUint16(22, 1, true)
        v.setUint32(24, sampleRate, true)
        v.setUint32(28, sampleRate * 2, true)
        v.setUint16(32, 2, true)
        v.setUint16(34, 16, true)
        writeAscii(36, "data")
        v.setUint32(40, pcmBytes.byteLength, true)
        new Uint8Array(wav, 44).set(pcmBytes)
        return URL.createObjectURL(new Blob([wav], { type: "audio/wav" }))
    }

    function stopLoopbackAudio() {
        activeAudioPlayer?.pause()
        activeAudioPlayer = null
        playingTrack = ""
    }

    async function playLoopback(which: "raw" | "clean") {
        if (playingTrack === which) {
            stopLoopbackAudio()
            return
        }
        stopLoopbackAudio()
        loopbackBusy = true
        try {
            const sample = await SpeechToText.getAudioLoopback()
            const pcm = which === "raw" ? sample?.rawPcm16 : sample?.cleanPcm16
            if (!pcm?.byteLength) {
                newToast("Start listening and speak a few words to capture 5s audio check.")
                return
            }
            if (loopbackUrlRaw) URL.revokeObjectURL(loopbackUrlRaw)
            if (loopbackUrlClean) URL.revokeObjectURL(loopbackUrlClean)
            loopbackUrlRaw = sample.rawPcm16?.byteLength ? pcm16ToWavBlobUrl(sample.rawPcm16, sample.sampleRate || 16000) : ""
            loopbackUrlClean = sample.cleanPcm16?.byteLength ? pcm16ToWavBlobUrl(sample.cleanPcm16, sample.sampleRate || 16000) : ""
            const targetUrl = which === "raw" ? loopbackUrlRaw : loopbackUrlClean
            if (!targetUrl) return
            const player = new Audio(targetUrl)
            activeAudioPlayer = player
            playingTrack = which
            player.onended = () => {
                if (activeAudioPlayer === player) playingTrack = ""
            }
            await player.play()
        } catch (err: any) {
            newToast(err?.message || "Could not play audio check.")
        } finally {
            loopbackBusy = false
        }
    }

    const speechmaticsRegions = [
        { value: "global", label: "Global (Auto)" },
        { value: "us", label: "United States" },
        { value: "eu", label: "Europe" },
        { value: "au", label: "Australia" }
    ]

    const assemblyRegions = [
        { value: "global", label: "Global (US Default)" },
        { value: "us", label: "United States" },
        { value: "eu", label: "Europe" }
    ]

    let microphones: { value: string; label: string }[] = []
    let modelStatuses: Record<string, EngineStatus> = {}
    let apiKeyInput = ""
    let enrollingSeconds = 0
    let enrollInterval: ReturnType<typeof setInterval> | null = null

    $: modelReady = Boolean(modelStatuses[selectedVariant]?.ready)
    $: pastorNamesText = (stt.pastorNames || []).join(", ")
    $: customTermsText = (stt.customChurchTerms || []).join(", ")
    $: micGainDb = typeof stt.micGainDb === "number" ? stt.micGainDb : 0
    let sliderGainDb = 0
    $: sliderGainDb = micGainDb

    // PewBeam-style 20s Microphone Test, Live Input Level Meter, and Windows Audio Enhancements state
    let micTestActive = false
    let micTestSecondsLeft = 0
    let micTestLevel = 0
    let micTestPeakDb = -60
    let micTestCutoutWarning = ""
    let micTestAc: AudioContext | null = null
    let micTestStream: MediaStream | null = null
    let micTestTimer: ReturnType<typeof setInterval> | null = null
    let micTestRaf: number | null = null
    let micTestHadSignal = false
    let micTestSilentMs = 0
    let micTestLastFrameMs = 0

    let winAudioStatus: { supported: boolean; enhancementsLikely: boolean; detail: string } | null = null
    let winAudioChecking = false

    $: displayLevel = micTestActive ? micTestLevel : ($aiSttStatus.state === "listening" ? $audioLevelStore : 0)

    function handleMicGainInput(nextDb: number) {
        const clamped = Math.max(-12, Math.min(18, Math.round(Number(nextDb) || 0)))
        updateStt("micGainDb", clamped)
        SpeechToText.setMicGainDb(clamped)
    }

    async function checkWinAudioEnhancements() {
        winAudioChecking = true
        try {
            winAudioStatus = await requestMain(Main.AI_WIN_AUDIO_CHECK, undefined)
        } catch {
            winAudioStatus = null
        } finally {
            winAudioChecking = false
        }
    }

    async function openWinAudioSettings() {
        const opened = await requestMain(Main.AI_WIN_AUDIO_OPEN, undefined)
        if (!opened) newToast("Open Windows Settings -> System -> Sound -> Input -> Audio Enhancements -> Off")
    }

    function stopMicTest() {
        micTestActive = false
        micTestSecondsLeft = 0
        micTestLevel = 0
        if (micTestTimer) {
            clearInterval(micTestTimer)
            micTestTimer = null
        }
        if (micTestRaf !== null) {
            cancelAnimationFrame(micTestRaf)
            micTestRaf = null
        }
        if (micTestStream) {
            micTestStream.getTracks().forEach((t) => t.stop())
            micTestStream = null
        }
        if (micTestAc) {
            const ac = micTestAc
            micTestAc = null
            if (ac.state !== "closed") void ac.close().catch(() => {})
        }
    }

    async function startMicTest() {
        if (micTestActive) {
            stopMicTest()
            return
        }
        stopMicTest()
        micTestCutoutWarning = ""
        micTestPeakDb = -60
        micTestHadSignal = false
        micTestSilentMs = 0
        micTestSecondsLeft = 20
        micTestActive = true

        try {
            const devId = stt.micDeviceId || ""
            if ($aiSttStatus.state === "listening") {
                // Sample live engine level directly without creating a duplicate mic capture lock
                micTestLastFrameMs = performance.now()
                const tickLive = () => {
                    if (!micTestActive) return
                    const now = performance.now()
                    const dt = Math.max(0, now - micTestLastFrameMs)
                    micTestLastFrameMs = now
                    micTestLevel = Math.min(1, Math.max(0, $audioLevelStore))
                    if (micTestLevel > 0.04) {
                        micTestHadSignal = true
                        micTestSilentMs = 0
                    } else if (micTestHadSignal) {
                        micTestSilentMs += dt
                        if (micTestSilentMs >= 3000) {
                            micTestCutoutWarning = "Mic signal dropped out mid-test — turn off Windows Audio Enhancements below."
                        }
                    }
                    const estDb = micTestLevel > 0.001 ? Math.round(20 * Math.log10(micTestLevel)) : -60
                    if (estDb > micTestPeakDb) micTestPeakDb = estDb
                    micTestRaf = requestAnimationFrame(tickLive)
                }
                micTestRaf = requestAnimationFrame(tickLive)
            } else {
                const stream = await SpeechToText.getMicStream(devId)
                if (!stream || !micTestActive) {
                    stopMicTest()
                    newToast("Could not access microphone for 20s test.")
                    return
                }
                micTestStream = stream
                const ac = new AudioContext()
                micTestAc = ac
                const src = ac.createMediaStreamSource(stream)
                const gainNode = ac.createGain()
                gainNode.gain.value = Math.pow(10, micGainDb / 20)
                const analyser = ac.createAnalyser()
                analyser.fftSize = 1024
                src.connect(gainNode)
                gainNode.connect(analyser)
                const buf = new Float32Array(analyser.fftSize)
                micTestLastFrameMs = performance.now()

                const sample = () => {
                    if (!micTestActive) return
                    const now = performance.now()
                    const dt = Math.max(0, now - micTestLastFrameMs)
                    micTestLastFrameMs = now
                    analyser.getFloatTimeDomainData(buf)
                    let sumSq = 0
                    let peak = 0
                    for (let i = 0; i < buf.length; i++) {
                        const v = Math.abs(buf[i])
                        sumSq += v * v
                        if (v > peak) peak = v
                    }
                    const rms = Math.sqrt(sumSq / buf.length)
                    const gainFactor = Math.pow(10, (micGainDb - (stt.micGainDb ?? 0)) / 20)
                    gainNode.gain.value = Math.pow(10, micGainDb / 20)
                    const scaled = Math.min(1, rms * 5.2 * gainFactor)
                    micTestLevel = scaled
                    const db = peak > 0.0005 ? Math.round(20 * Math.log10(peak)) : -60
                    if (db > micTestPeakDb) micTestPeakDb = db

                    if (rms > 0.003) {
                        micTestHadSignal = true
                        micTestSilentMs = 0
                    } else if (micTestHadSignal) {
                        micTestSilentMs += dt
                        if (micTestSilentMs >= 3000) {
                            micTestCutoutWarning = "Mic signal dropped out mid-test — turn off Windows Audio Enhancements below."
                        }
                    }
                    micTestRaf = requestAnimationFrame(sample)
                }
                micTestRaf = requestAnimationFrame(sample)
            }

            micTestTimer = setInterval(() => {
                micTestSecondsLeft = Math.max(0, micTestSecondsLeft - 1)
                if (micTestSecondsLeft <= 0) {
                    const msg = micTestCutoutWarning
                        ? micTestCutoutWarning
                        : micTestHadSignal
                          ? `20s mic test passed (Peak ${micTestPeakDb} dBFS)`
                          : "No speech signal detected during 20s test — check mic cable or mute switch."
                    stopMicTest()
                    newToast(msg)
                }
            }, 1000)
        } catch (err: any) {
            stopMicTest()
            newToast(err?.message || "Microphone test failed.")
        }
    }

    function updateRoot(key: string, value: any) {
        ai.update((a) => ({ ...a, [key]: value }))
        if (key === "enabled" && value) sttTempDisabled.set(false)
    }

    function updateAutoFlush(key: keyof AiPanelFlushSettings, value: number) {
        ai.update((a) => ({
            ...a,
            autoFlush: { ...(a.autoFlush || {}), [key]: Number.isFinite(value) ? value : 0 }
        }))
    }

    function updateStt(key: string, value: any) {
        ai.update((a) => {
            const nextStt = { ...(a.stt || {}), [key]: value }
            const variant = (nextStt.modelVariant || selectedVariant) as string
            nextStt.engine = engineForVariant(variant)
            if (key === "worshipMode") nextStt.worshipGate = value !== "off"
            if (key === "denoiserMode") nextStt.noiseSuppression = value !== "off"
            if (key === "inputProfile") {
                nextStt.ignoreInternalAudio = value !== "soundboard"
                if (value === "room") nextStt.denoiserMode = "gtcrn"
                else nextStt.denoiserMode = "off"
            }
            return { ...a, stt: nextStt }
        })
        if ((key === "ignoreInternalAudio" || key === "inputProfile" || key === "recordMicrophone" || key === "recordSystemAudio") && ($aiSttStatus.state === "paused" || $aiSttStatus.state === "error")) {
            SpeechToText.disable()
        }
    }

    async function handleModelChange(nextVariant: string) {
        apiKeyInput = ""
        updateStt("modelVariant", nextVariant)
        if ($aiSttStatus.state === "paused" || $aiSttStatus.state === "error") {
            SpeechToText.disable()
        }

        const isCloud = CLOUD_VARIANTS.has(nextVariant)
        if (!isCloud && !modelStatuses[nextVariant]?.ready) {
            const label = modelOptions.find((m) => m.value === nextVariant)?.label || nextVariant
            newToast(`${label} is not installed — install it in the Models tab`)
            openModelsTab(nextVariant)
        }
    }

    function openModelsTab(highlightId = "") {
        highlightedSmartModel.set(highlightId)
        smartSettingsTab.set("models")
    }

    async function saveCloudKey(providerId: AiKeyId, rawKey: string) {
        apiKeyInput = rawKey
        if (!rawKey?.trim()) return
        const ok = await requestMain(Main.AI_SET_KEY, { providerId, key: rawKey.trim() })
        if (!ok) {
            apiKeyInput = ""
            newToast("Invalid API key")
            return
        }
        newToast("API key saved")
        await refreshStatuses()
    }

    async function loadMicrophones() {
        const devices = await AudioMicrophone.getList()
        microphones = devices.map((d) => ({ value: d.deviceId, label: d.label }))
        if (!stt.micDeviceId && devices.length) {
            const resolved = await SpeechToText.resolveMicDeviceId("")
            if (resolved) updateStt("micDeviceId", resolved)
        }
    }

    async function refreshStatuses() {
        const result = await requestMain(Main.AI_GET_STATUS, undefined)
        if (result) modelStatuses = result
    }

    async function startVoiceEnroll() {
        if (enrollingSeconds > 0) return
        if (!modelStatuses["wespeaker-voice-lock"]?.ready) {
            newToast("Install Pastor Voice Lock (27.9 MB) in the Models tab first")
            openModelsTab("wespeaker-voice-lock")
            return
        }

        enrollingSeconds = 10
        enrollInterval = setInterval(() => {
            enrollingSeconds = Math.max(0, enrollingSeconds - 1)
            if (enrollingSeconds === 0 && enrollInterval) {
                clearInterval(enrollInterval)
                enrollInterval = null
            }
        }, 1000)

        const res = await SpeechToText.enrollPastorVoice(10000)
        if (enrollInterval) {
            clearInterval(enrollInterval)
            enrollInterval = null
        }
        enrollingSeconds = 0

        if (res.ok) {
            updateStt("voiceLockEnabled", true)
            hasVoiceEnrollment = PastorVoiceLock.hasEnrollment()
            newToast("Pastor voice profile enrolled")
        } else {
            newToast(res.error || "Voice enrollment failed")
        }
    }

    function clearVoiceEnroll() {
        PastorVoiceLock.clearEnrollment()
        hasVoiceEnrollment = false
        updateStt("voiceLockEnabled", false)
        newToast("Pastor voice enrollment cleared")
    }

    function updateCommaList(key: "pastorNames" | "customChurchTerms", raw: string) {
        const parsed = raw
            .split(/[,\n]+/)
            .map((s) => s.trim())
            .filter(Boolean)
        updateStt(key, parsed)
    }

    onMount(() => {
        highlightedSmartModel.set("")
        loadMicrophones()
        refreshStatuses()
        void checkWinAudioEnhancements()
    })

    onDestroy(() => {
        stopMicTest()
        if (enrollInterval) clearInterval(enrollInterval)
        stopLoopbackAudio()
        if (loopbackUrlRaw) URL.revokeObjectURL(loopbackUrlRaw)
        if (loopbackUrlClean) URL.revokeObjectURL(loopbackUrlClean)
    })
    let moduleBusy = ""
    let moduleUpdate: SmartModuleUpdateCheck | null = null

    async function checkModuleUpdates() {
        if (moduleBusy) return
        moduleBusy = "check"
        try {
            const res = await requestMain(Main.AI_MODULE_CHECK_UPDATE, undefined)
            moduleUpdate = res || null
            if (!res?.ok) newToast(res?.error || "Could not check updates")
            else if (res.updateAvailable) newToast(`Update available: v${res.latestVersion}`)
            else newToast(`FreeShow Smart v${res.installedVersion || res.latestVersion} is up to date`)
        } finally {
            moduleBusy = ""
        }
    }

    async function updateModuleNow() {
        if (moduleBusy) return
        moduleBusy = "update"
        try {
            const res = await requestMain(Main.AI_MODULE_INSTALL, undefined, undefined, 10 * 60 * 1000)
            if (res?.ok && res.status) {
                moduleUpdate = null
                smartModuleState.set({ checked: true, installed: res.status.installed, running: res.status.running, version: res.status.version || "" })
                newToast(`Updated FreeShow Smart to v${res.status.version}`)
            } else {
                newToast(res?.error || "Update failed")
            }
        } finally {
            moduleBusy = ""
        }
    }

    async function uninstallModuleNow() {
        if (moduleBusy) return
        moduleBusy = "uninstall"
        try {
            const res = await requestMain(Main.AI_MODULE_UNINSTALL, { deleteModels: false })
            if (res?.ok) {
                moduleUpdate = null
                await refreshSmartModuleState()
                newToast("FreeShow Smart uninstalled (models kept)")
            } else {
                newToast(res?.error || "Could not uninstall module")
            }
        } finally {
            moduleBusy = ""
        }
    }
</script>

<MaterialToggleSwitch label={translateText("actions.enable_specific", null, ["settings.ai"])} checked={isEnabled} on:change={(e) => updateRoot("enabled", e.detail)} />

{#if isEnabled}
    <Title label="Speech Setup" icon="microphone" />

    {#if microphones.length > 0}
        <MaterialDropdown label="midi.input" options={microphones} value={stt.micDeviceId || ""} on:change={(e) => updateStt("micDeviceId", e.detail)} />
    {/if}

    <MaterialDropdown label="Speech Model" options={modelOptions} value={selectedVariant} on:change={(e) => handleModelChange(e.detail)} />

    {#if isCloudSelected && cloudKeyMeta}
        <MaterialTextInput label={cloudKeyMeta.label} value={apiKeyInput} type="password" pasteBtn on:change={(e) => saveCloudKey(cloudKeyMeta?.id || "deepgram", e.detail)} />
        {#if selectedVariant === "speechmatics-realtime"}
            <MaterialDropdown label="Region" options={speechmaticsRegions} value={stt.speechmaticsRegion || "global"} on:change={(e) => updateStt("speechmaticsRegion", e.detail)} />
        {:else if selectedVariant === "assemblyai-v3"}
            <MaterialDropdown label="Region" options={assemblyRegions} value={stt.assemblyRegion || "global"} on:change={(e) => updateStt("assemblyRegion", e.detail)} />
        {/if}
        <div class="status-row">
            <div class="ready-banner" class:pending={!modelReady}>
                {modelReady ? `Cloud Ready — ${selectedVariant}` : "Paste your API key above to connect."}
            </div>
        </div>
    {:else if !modelReady}
        <div class="status-row">
            <MaterialButton variant="outlined" icon="download" style="width: 100%;" on:click={() => openModelsTab(selectedVariant)}>
                Model Not Installed — Go to Models Tab
            </MaterialButton>
        </div>
    {/if}

    <MaterialDropdown label="settings.language" options={languageOptions} value={selectedLanguage} on:change={(e) => updateStt("language", e.detail)} />

    <AutoScriptureOptions />

    <Title label="Summary Notes & Local Brain" icon="notes" />
    <MaterialToggleSwitch label="Enable AI Brain (Local / Cloud LLM)" checked={brainEnabled} on:change={(e) => toggleBrainEnabled(e.detail)} />
    {#if brainEnabled}
        <LlmOptions />
    {/if}
    <MaterialToggleSwitch label="Auto-Update Summary Notes Live" checked={$ai.autoNotes !== false} on:change={(e) => updateRoot("autoNotes", e.detail)} />

    <Title label="Super Smart Operator" icon="ai" />
    <MaterialToggleSwitch
        label="Enable Super Smart Operator"
        checked={Boolean($ai.superSmart)}
        on:change={(e) => updateRoot("superSmart", e.detail)}
    />
    {#if $ai.superSmart}
        <MaterialDropdown
            label="Control Mode"
            options={superSmartModeOptions}
            value={$ai.superSmartMode === "guide" || $ai.superSmartMode === "assist" ? $ai.superSmartMode : "autonomous"}
            on:change={(e) => updateRoot("superSmartMode", e.detail)}
        />
    {/if}

    <details class="advanced-box">
        <summary>Advanced Audio, Memory & Sanctuary Settings</summary>
        <div class="advanced-inner">
            <div class="hw-row">
                <div class="hw-info">
                    <span class="hw-label">Test Microphone (20s Cutout Check)</span>
                    <span class="hw-sub">
                        {#if micTestActive}
                            Listening ({micTestSecondsLeft}s left){micTestPeakDb > -60 ? ` · Peak ${micTestPeakDb} dBFS` : ""}
                        {:else}
                            Listens for 20 seconds to catch mics that cut out mid-service.
                        {/if}
                    </span>
                </div>
                <MaterialButton variant="outlined" icon={micTestActive ? "stop" : "microphone"} on:click={startMicTest}>
                    {micTestActive ? `Stop (${micTestSecondsLeft}s)` : "Start test"}
                </MaterialButton>
            </div>

            {#if winAudioStatus?.supported}
                <div class="hw-row">
                    <div class="hw-info">
                        <span class="hw-label">
                            Windows Audio Enhancements
                            {#if winAudioStatus.enhancementsLikely}
                                <span class="hw-badge warn">Detected On</span>
                            {/if}
                        </span>
                        <span class="hw-sub">{winAudioStatus.detail}</span>
                    </div>
                    <MaterialButton variant="outlined" disabled={winAudioChecking} on:click={openWinAudioSettings}>
                        {winAudioStatus.enhancementsLikely ? "Turn off" : "Sound settings"}
                    </MaterialButton>
                </div>
            {/if}

            <div class="hw-row">
                <div class="hw-info">
                    <span class="hw-label">Input Volume (Sensitivity)</span>
                    <span class="hw-sub">Adjust gain cleanly without restarting the mic stream.</span>
                </div>
                <div class="gain-control">
                    <Slider min={-12} max={18} step={1} bind:value={sliderGainDb} on:input={() => handleMicGainInput(sliderGainDb)} on:change={() => handleMicGainInput(sliderGainDb)} />
                    <button class="db-pill" type="button" title="Click to snap back to 0 dB" on:click={() => handleMicGainInput(0)}>
                        {micGainDb > 0 ? `+${micGainDb}` : micGainDb} dB
                    </button>
                </div>
            </div>

            <div class="hw-row">
                <div class="hw-info">
                    <span class="hw-label">Input Level</span>
                    {#if micTestCutoutWarning}
                        <span class="hw-sub warn-text">{micTestCutoutWarning}</span>
                    {:else}
                        <span class="hw-sub">Live signal meter (keep peaks green/amber, below red).</span>
                    {/if}
                </div>
                <div class="led-meter" aria-label="Microphone input level">
                    {#each Array(16) as _, i}
                        {@const threshold = (i + 1) / 16}
                        {@const lit = displayLevel >= threshold * 0.85}
                        <span class="led-bar" class:lit class:amber={i >= 11 && i < 14} class:red={i >= 14}></span>
                    {/each}
                </div>
            </div>

            <MaterialToggleSwitch
                label="Noise Cancellation (Reduce Fan & Room Noise)"
                checked={denoiserMode !== "off"}
                on:change={(e) => updateStt("denoiserMode", e.detail ? (stt.denoiserMode && stt.denoiserMode !== "off" ? stt.denoiserMode : "gtcrn") : "off")}
            />
            <MaterialDropdown label="Audio Environment" options={profileOptions} value={selectedProfile} on:change={(e) => updateStt("inputProfile", e.detail)} />
            <MaterialToggleSwitch label="Record Microphone Sound" checked={recordMicrophone} on:change={(e) => updateStt("recordMicrophone", e.detail)} />
            <MaterialToggleSwitch label="Record Device / System Sound" checked={recordSystemAudio} on:change={(e) => updateStt("recordSystemAudio", e.detail)} />
            <MaterialToggleSwitch label="Auto-Start Listening on App Launch" checked={autoStartOnLaunch} on:change={(e) => updateStt("autoStartOnLaunch", e.detail)} />
            <MaterialDropdown label="Transcript Display Mode" options={displayModeOptions} value={transcriptDisplayMode} on:change={(e) => updateStt("transcriptDisplayMode", e.detail)} />
            <MaterialToggleSwitch label="Real-Time Brain Detection During Speech (Off Saves RAM)" checked={Boolean($ai.realtimeLlmDetection)} on:change={(e) => updateRoot("realtimeLlmDetection", e.detail)} />
            <MaterialToggleSwitch label="Real-Time Companion Broadcast (WebSocket Sync)" checked={Boolean($ai.realtimeBroadcast)} on:change={(e) => updateRoot("realtimeBroadcast", e.detail)} />

            <MaterialDropdown label="Live Transcript Auto-Flush (Notes keep full archive)" options={transcriptFlushOptions} value={transcriptMaxWords} on:change={(e) => updateAutoFlush("transcriptMaxWords", Number(e.detail))} />
            <MaterialDropdown label="Detection Queue Auto-Flush" options={queueFlushOptions} value={queueMaxAgeSec} on:change={(e) => updateAutoFlush("queueMaxAgeSec", Number(e.detail))} />
            <MaterialDropdown label="Activity Timeline Cap" options={activityFlushOptions} value={activityMaxItems} on:change={(e) => updateAutoFlush("activityMaxItems", Number(e.detail))} />
            <MaterialDropdown label="Summary Notes Section Cap" options={notesFlushOptions} value={notesMaxSections} on:change={(e) => updateAutoFlush("notesMaxSections", Number(e.detail))} />
            {#if recordMicrophone}
                <MaterialToggleSwitch label="Ignore Laptop Speaker Bleed on Mic (Echo Cancellation)" checked={ignoreInternalAudio} on:change={(e) => updateStt("ignoreInternalAudio", e.detail)} />
            {/if}
            {#if isCohere}
                <MaterialDropdown label="Transcript Style" options={styleOptions} value={selectedStyle} on:change={(e) => updateStt("transcriptStyle", e.detail)} />
            {/if}
            {#if selectedLanguage === "en"}
                <MaterialToggleSwitch label="Strict English Guard (Block Foreign Hallucinations)" checked={strictEnglishGuard} on:change={(e) => updateStt("strictEnglishGuard", e.detail)} />
            {/if}
            <MaterialDropdown label="AI Noise & Reverb Filter (16 kHz)" options={denoiserOptions} value={denoiserMode} on:change={(e) => updateStt("denoiserMode", e.detail)} />
            {#if denoiserMode !== "off" && !modelStatuses[denoiserMode === "dpdfnet" ? "dpdfnet-denoiser" : "gtcrn-denoiser"]?.ready}
                <div class="status-row">
                    <div class="ready-banner pending">
                        Install {denoiserMode === "dpdfnet" ? "DPDFNet (8.8 MB)" : "GTCRN (536 KB)"} in Models to enable native 16 kHz filtering.
                    </div>
                    <MaterialButton variant="outlined" style="white-space: nowrap;" on:click={() => openModelsTab(denoiserMode === "dpdfnet" ? "dpdfnet-denoiser" : "gtcrn-denoiser")}>
                        Install Denoiser
                    </MaterialButton>
                </div>
            {/if}

            <div class="health-box">
                <div class="health-head">
                    <span class="health-title">Audio Filter Check (5s Window)</span>
                    {#if audioHealth}
                        <span class="health-pill {audioHealth.status}">{audioHealth.label}</span>
                    {:else}
                        <span class="health-pill idle">Idle</span>
                    {/if}
                </div>
                {#if audioHealth}
                    <div class="health-metrics">
                        <span>SNR: <strong>{audioHealth.snrOutDb} dB</strong> (raw {audioHealth.snrInDb} dB)</span>
                        <span>Noise Drop: <strong>{audioHealth.noiseAttenDb >= 0 ? `-${audioHealth.noiseAttenDb}` : `+${Math.abs(audioHealth.noiseAttenDb)}`} dB</strong></span>
                        <span>Speech Δ: <strong>{audioHealth.speechDeltaDb >= 0 ? `+${audioHealth.speechDeltaDb}` : audioHealth.speechDeltaDb} dB</strong></span>
                    </div>
                {/if}
                <div class="inline-actions">
                    <MaterialButton variant="outlined" icon={playingTrack === "raw" ? "stop" : "play"} disabled={loopbackBusy} on:click={() => playLoopback("raw")}>
                        {playingTrack === "raw" ? "Stop Raw" : "Play Raw (5s)"}
                    </MaterialButton>
                    <MaterialButton variant="outlined" icon={playingTrack === "clean" ? "stop" : "play"} disabled={loopbackBusy} on:click={() => playLoopback("clean")}>
                        {playingTrack === "clean" ? "Stop AI Input" : "Play AI Input (5s)"}
                    </MaterialButton>
                </div>
            </div>
            <MaterialDropdown label="Worship Singing Filter" options={worshipOptions} value={worshipMode} on:change={(e) => updateStt("worshipMode", e.detail)} />
            <MaterialToggleSwitch label="Filter Congregation Reactions ('Amen!' & Applause)" checked={crowdReactionFilter} on:change={(e) => updateStt("crowdReactionFilter", e.detail)} />
            <MaterialToggleSwitch label="Detect Prayer Mode" checked={prayerModeDetection} on:change={(e) => updateStt("prayerModeDetection", e.detail)} />
            {#if prayerModeDetection}
                <MaterialToggleSwitch label="Allow Scripture Citations During Prayer" checked={allowScriptureDuringPrayer} on:change={(e) => updateRoot("allowScriptureDuringPrayer", e.detail)} />
            {/if}

            <MaterialToggleSwitch label="Pastor Voice Lock (Reject Crowd Chatter)" checked={voiceLockEnabled} on:change={(e) => updateStt("voiceLockEnabled", e.detail)} />
            <div class="inline-actions">
                <MaterialButton variant="outlined" icon="microphone" disabled={enrollingSeconds > 0} on:click={startVoiceEnroll}>
                    {enrollingSeconds > 0 ? `Speak (${enrollingSeconds}s)...` : hasVoiceEnrollment ? "Re-Enroll Voice (10s)" : "Enroll Pastor Voice (10s)"}
                </MaterialButton>
                {#if hasVoiceEnrollment}
                    <MaterialButton icon="delete" title="Clear voice profile" on:click={clearVoiceEnroll}>Clear</MaterialButton>
                {/if}
            </div>

            <MaterialTextInput label="Pastor / Speaker Names (comma-separated)" value={pastorNamesText} on:change={(e) => updateCommaList("pastorNames", e.detail)} />
            <MaterialTextInput label="Custom Theological / Ministry Terms (comma-separated)" value={customTermsText} on:change={(e) => updateCommaList("customChurchTerms", e.detail)} />

            <div class="inline-actions">
                <MaterialButton
                    variant="outlined"
                    icon="options"
                    style="width: 100%;"
                    on:click={() => {
                        popupData.set({ mode: "llm" })
                        activePopup.set("ai_model_manager")
                    }}
                >
                    Manage Local LLM Models & API Keys
                </MaterialButton>
            </div>

            <textarea
                class="notes-prompt"
                placeholder="Optional note-taking instructions..."
                value={$ai.instructions || ""}
                on:input={(e) => updateRoot("instructions", e.currentTarget.value)}
            ></textarea>
        </div>
    </details>
{:else}
    <Tip type="info" value="ai.hint" top={20} />
    <Tip type="warning" value="ai.privacy_details" top={10} />
{/if}

<div class="module-footer">
    <div class="module-footer-meta">
        <span class="hw-label">FreeShow Smart Module</span>
        <span class="hw-sub">Native Rust backend{($smartModuleState.version ? ` · v${$smartModuleState.version}` : "")}</span>
    </div>
    <div class="module-footer-actions">
        {#if moduleUpdate?.updateAvailable}
            <MaterialButton variant="contained" icon="download" style="min-height: 44px;" disabled={Boolean(moduleBusy)} on:click={updateModuleNow}>
                {moduleBusy === "update" ? "Updating…" : `Update to v${moduleUpdate.latestVersion}`}
            </MaterialButton>
        {:else}
            <MaterialButton variant="outlined" icon="refresh" style="min-height: 44px;" disabled={Boolean(moduleBusy)} on:click={checkModuleUpdates}>
                {moduleBusy === "check" ? "Checking…" : "Check Updates"}
            </MaterialButton>
        {/if}
        <MaterialButton variant="outlined" icon="delete" style="min-height: 44px;" disabled={Boolean(moduleBusy)} on:click={uninstallModuleNow}>
            {moduleBusy === "uninstall" ? "Uninstalling…" : "Uninstall"}
        </MaterialButton>
    </div>
</div>

<style>
    .status-row {
        margin: 8px 0 12px;
    }

    .ready-banner {
        font-size: 0.85em;
        color: #7ee787;
        background: rgba(52, 199, 89, 0.12);
        border: 1px solid rgba(52, 199, 89, 0.3);
        border-radius: 6px;
        padding: 8px 12px;
        text-align: center;
    }
    .ready-banner.pending {
        color: var(--text);
        opacity: 0.78;
        background: rgba(255, 255, 255, 0.04);
        border-color: var(--primary-lighter);
    }

    .advanced-box {
        margin-top: 16px;
        border: 1px solid var(--primary-lighter);
        border-radius: 8px;
        background: rgba(0, 0, 0, 0.15);
    }

    .advanced-box summary {
        padding: 10px 14px;
        font-size: 0.9em;
        font-weight: 600;
        cursor: pointer;
        user-select: none;
        opacity: 0.85;
    }

    .advanced-inner {
        padding: 4px 14px 14px;
        display: flex;
        flex-direction: column;
        gap: 6px;
        border-top: 1px solid rgba(255, 255, 255, 0.06);
    }

    .inline-actions {
        display: flex;
        align-items: center;
        gap: 8px;
        margin: 6px 0;
    }

    .notes-prompt {
        width: 100%;
        min-height: 68px;
        background: var(--primary-darkest);
        color: var(--text);
        border: 1px solid var(--primary-lighter);
        border-radius: 6px;
        padding: 8px 12px;
        font-family: inherit;
        font-size: 0.88em;
        resize: vertical;
        outline: none;
        box-sizing: border-box;
    }
    .notes-prompt:focus {
        border-color: var(--secondary);
    }

    .module-footer {
        margin-top: 20px;
        padding-top: 14px;
        border-top: 1px solid var(--primary-lighter);
        display: flex;
        flex-wrap: wrap;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
    }

    .module-footer-meta {
        display: flex;
        flex-direction: column;
        gap: 2px;
    }

    .module-footer-actions {
        display: flex;
        flex-wrap: wrap;
        gap: 8px;
        align-items: center;
    }

    .module-footer-actions :global(button:active) {
        transform: scale(0.96);
    }

    .health-box {
        margin: 6px 0 8px;
        padding: 10px 12px;
        border: 1px solid var(--primary-lighter);
        border-radius: 6px;
        background: rgba(0, 0, 0, 0.16);
        display: flex;
        flex-direction: column;
        gap: 6px;
    }

    .health-head {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 8px;
    }

    .health-title {
        font-size: 0.85em;
        font-weight: 600;
        opacity: 0.9;
    }

    .health-pill {
        font-size: 0.76em;
        font-weight: 700;
        padding: 2px 8px;
        border-radius: 4px;
        border: 1px solid transparent;
    }
    .health-pill.green {
        color: #7ee787;
        background: rgba(52, 199, 89, 0.14);
        border-color: rgba(52, 199, 89, 0.35);
    }
    .health-pill.amber {
        color: #ffd166;
        background: rgba(255, 209, 102, 0.14);
        border-color: rgba(255, 209, 102, 0.35);
    }
    .health-pill.red {
        color: #ff7b72;
        background: rgba(255, 123, 114, 0.14);
        border-color: rgba(255, 123, 114, 0.35);
    }
    .health-pill.idle {
        color: var(--text);
        opacity: 0.65;
        background: rgba(255, 255, 255, 0.05);
    }

    .health-metrics {
        display: flex;
        flex-wrap: wrap;
        gap: 12px;
        font-size: 0.8em;
        opacity: 0.85;
        font-variant-numeric: tabular-nums;
    }

    .hw-row {
        display: flex;
        align-items: center;
        justify-content: space-between;
        gap: 12px;
        min-height: 50px;
        padding: 8px 12px;
        border-bottom: 1.2px solid var(--primary-lighter);
    }

    .hw-info {
        display: flex;
        flex-direction: column;
        gap: 2px;
        min-width: 0;
        flex: 1;
    }

    .hw-label {
        font-size: 0.92em;
        font-weight: 500;
        display: flex;
        align-items: center;
        gap: 8px;
    }

    .hw-sub {
        font-size: 0.78em;
        opacity: 0.68;
        line-height: 1.3;
    }

    .hw-sub.warn-text {
        color: #ff7b72;
        opacity: 0.95;
    }

    .hw-badge {
        font-size: 0.72em;
        font-weight: 700;
        padding: 1px 6px;
        border: 1px solid rgba(255, 209, 102, 0.45);
        color: #ffd166;
        background: rgba(255, 209, 102, 0.12);
    }

    .gain-control {
        display: flex;
        align-items: center;
        gap: 10px;
        min-width: 210px;
        max-width: 260px;
    }

    .db-pill {
        background: var(--primary-darkest);
        color: var(--text);
        border: 1px solid var(--primary-lighter);
        padding: 4px 8px;
        font-size: 0.8em;
        font-variant-numeric: tabular-nums;
        cursor: pointer;
        min-width: 58px;
        text-align: center;
    }
    .db-pill:active {
        transform: scale(0.96);
    }

    .led-meter {
        display: flex;
        align-items: center;
        gap: 3px;
        height: 22px;
    }

    .led-bar {
        width: 5px;
        height: 14px;
        background: rgba(255, 255, 255, 0.12);
        transition: background-color 80ms ease;
    }
    .led-bar.lit {
        background: #2bd464;
    }
    .led-bar.lit.amber {
        background: #f5b942;
    }
    .led-bar.lit.red {
        background: #ff5757;
    }
</style>
