import { readonly, ref } from 'vue'
import { clipboardApi } from '@/api'

export type OneClipSyncState = 'idle' | 'starting' | 'active' | 'error'

const POLL_INTERVAL_MS = 1000

const enabled = ref(false)
const state = ref<OneClipSyncState>('idle')
const error = ref('')

let timer: number | null = null
let polling = false
let wasConnected = false
let lastRevision = -1
let lastHostText: string | null = null
let lastTargetText: string | null = null
let pendingTargetWrite: string | null = null

function clipboardSupported(): boolean {
  return (
    typeof navigator !== 'undefined' &&
    typeof navigator.clipboard?.readText === 'function' &&
    typeof navigator.clipboard?.writeText === 'function' &&
    window.isSecureContext
  )
}

function describeError(err: unknown): string {
  if (err instanceof Error && err.message) return err.message
  return String(err)
}

async function pollOnce() {
  if (!enabled.value || polling) return
  polling = true
  try {
    const status = await clipboardApi.status()
    if (status.connected !== wasConnected) {
      wasConnected = status.connected
      // A new OneClip session resets the target revision counter.
      lastRevision = -1
    }

    if (status.connected) {
      if (status.revision !== lastRevision) {
        lastRevision = status.revision
        const latest = await clipboardApi.latest()
        const targetText = latest.text ?? null
        if (targetText !== null && targetText !== '' && targetText !== lastTargetText) {
          lastTargetText = targetText
          if (targetText !== lastHostText) {
            pendingTargetWrite = targetText
          }
        }
      }

      if (document.hasFocus()) {
        if (pendingTargetWrite !== null) {
          const textToWrite = pendingTargetWrite
          await navigator.clipboard.writeText(textToWrite)
          lastHostText = textToWrite
          if (pendingTargetWrite === textToWrite) {
            pendingTargetWrite = null
          }
        }

        const hostText = await navigator.clipboard.readText()
        if (hostText && hostText !== lastHostText) {
          if (hostText !== lastTargetText) {
            await clipboardApi.send(hostText)
            lastTargetText = hostText
          }
          lastHostText = hostText
        }
      }
    }

    error.value = ''
    state.value = 'active'
  } catch (err) {
    error.value = describeError(err)
    state.value = 'error'
  } finally {
    polling = false
  }
}

function startTimer() {
  if (timer !== null) return
  timer = window.setInterval(() => {
    void pollOnce()
  }, POLL_INTERVAL_MS)
}

function stopTimer() {
  if (timer !== null) {
    window.clearInterval(timer)
    timer = null
  }
}

async function enable(): Promise<boolean> {
  if (enabled.value) return true
  if (!clipboardSupported()) {
    state.value = 'error'
    error.value = 'Clipboard API requires HTTPS and a supported browser'
    return false
  }
  state.value = 'starting'
  error.value = ''
  try {
    const status = await clipboardApi.status()
    const latest = status.connected ? await clipboardApi.latest() : { text: null }
    const hostText = await navigator.clipboard.readText()

    lastRevision = status.revision
    wasConnected = status.connected
    lastTargetText = latest.text ?? null
    lastHostText = hostText
    pendingTargetWrite = null

    enabled.value = true
    state.value = 'active'
    startTimer()
    return true
  } catch (err) {
    enabled.value = false
    state.value = 'error'
    error.value = describeError(err)
    return false
  }
}

function disable() {
  enabled.value = false
  state.value = 'idle'
  error.value = ''
  stopTimer()
}

async function toggle() {
  if (enabled.value) {
    disable()
    return
  }
  await enable()
}

export function useOneClipSync() {
  return {
    enabled: readonly(enabled),
    state: readonly(state),
    error: readonly(error),
    enable,
    disable,
    toggle,
  }
}
