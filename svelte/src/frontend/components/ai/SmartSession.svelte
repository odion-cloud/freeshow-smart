<script lang="ts">
    import { onDestroy, onMount } from "svelte"
    import { Main } from "../../../types/IPC/Main"
    import { requestMain } from "../../IPC/main"
    import { AiManager } from "../../ai/manager/AiManager"
    import { addAiActivityLog, ai, aiSttStatus, sttTempDisabled } from "../../stores"
    import { resolveSttVariant, SpeechToText } from "../../ai/stt/stt"

    let mounted = false
    let lastCaptureKey = ""
    let lastEngineKey = ""

    function getEngineConfigKey(stt: typeof $ai.stt): string {
        return JSON.stringify({
            engine: resolveSttVariant(),
            transcriptStyle: stt?.transcriptStyle || "clean",
            language: stt?.language || "en",
            inputProfile: stt?.inputProfile || "mic",
            worshipGate: stt?.worshipGate !== false
        })
    }

    function getCaptureConfigKey(stt: typeof $ai.stt): string {
        return JSON.stringify({
            mic: stt?.micDeviceId || "",
            rawSoundboard: stt?.inputProfile === "soundboard",
            ignoreInternalAudio: stt?.ignoreInternalAudio !== false,
            recordMicrophone: stt?.recordMicrophone ?? true,
            recordSystemAudio: Boolean(stt?.recordSystemAudio)
        })
    }

    onMount(async () => {
        mounted = true
        lastCaptureKey = getCaptureConfigKey($ai.stt)
        lastEngineKey = getEngineConfigKey($ai.stt)

        if ($ai.enabled) {
            AiManager.triggerBackgroundPreload()
        }

        // Default autoStartOnLaunch is FALSE — never start live transcription unprompted on app open
        if ($ai.enabled && $ai.stt?.autoStartOnLaunch === true && !$sttTempDisabled) {
            const variant = resolveSttVariant()
            const status = await requestMain(Main.AI_GET_STATUS, { engineId: variant })
            if (status?.[variant]?.ready) {
                const res = await SpeechToText.enable()
                if (res.ok) addAiActivityLog("info", "stt", `Voice recognition ready (${variant}).`)
            }
        }
    })

    $: if (mounted && !$ai.enabled && ($aiSttStatus.state === "listening" || $aiSttStatus.state === "starting" || $aiSttStatus.state === "paused")) {
        SpeechToText.disable()
    }

    $: if (mounted) {
        const nextCapture = getCaptureConfigKey($ai.stt)
        const nextEngine = getEngineConfigKey($ai.stt)
        const captureChanged = nextCapture !== lastCaptureKey
        const engineChanged = nextEngine !== lastEngineKey
        lastCaptureKey = nextCapture
        lastEngineKey = nextEngine

        if ($aiSttStatus.state === "listening" || $aiSttStatus.state === "starting") {
            if (captureChanged) void SpeechToText.restartCapture()
            if (engineChanged) void SpeechToText.restartEngine()
        } else if (($aiSttStatus.state === "paused" || $aiSttStatus.state === "error") && (captureChanged || engineChanged)) {
            // Immediately close paused old engine so switching models while paused never hangs or replays stale audio
            SpeechToText.disable()
        }
    }

    onDestroy(() => {
        if (!$ai.enabled) SpeechToText.disable()
    })
</script>

