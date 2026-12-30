<script setup lang="ts">
import { computed, ref, watch, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { Gamepad2, Play, Square, AlertCircle } from 'lucide-vue-next'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { useHidWebSocket } from '@/composables/useHidWebSocket'
import { buildGamepadReport, neutralGamepadReport } from '@/lib/gamepad'

const emit = defineEmits<{
  (e: 'close'): void
}>()

const { t } = useI18n()

const supported = typeof navigator !== 'undefined' && typeof navigator.getGamepads === 'function'
const secure = typeof window !== 'undefined' && window.isSecureContext
const hid = useHidWebSocket()
const hidReady = computed(() => hid.connected.value && !hid.hidUnavailable.value && !hid.networkError.value)
const gamepadName = ref('')
const forwarding = ref(false)
const error = ref('')
let rafId = 0
let padIndex: number | null = null
let lastReport: Uint8Array | null = null

function activeGamepad(): Gamepad | null {
  try {
    const pads = navigator.getGamepads()
    // Never switch to another controller mid-session.
    if (padIndex !== null) {
      const pad = pads[padIndex]
      return pad?.connected ? pad : null
    }
    return pads.find(pad => pad?.connected) ?? null
  } catch {
    return null
  }
}

function stopForwarding() {
  if (!forwarding.value) return
  forwarding.value = false
  padIndex = null
  lastReport = null
  // The server releases held inputs when the WebSocket closes.
  if (hidReady.value) {
    try {
      hid.sendGamepad(neutralGamepadReport())
    } catch {
      error.value = t('gamepad.sendFailed')
    }
  }
}

function tick() {
  const pad = activeGamepad()
  gamepadName.value = pad ? pad.id || t('gamepad.unknownDevice') : ''
  if (!pad) {
    stopForwarding()
  } else if (forwarding.value) {
    const report = buildGamepadReport(pad)
    if (!lastReport || report.some((value, i) => value !== lastReport?.[i])) {
      try {
        hid.sendGamepad(report)
        lastReport = report
      } catch {
        stopForwarding()
        error.value = t('gamepad.sendFailed')
      }
    }
  }
  rafId = window.requestAnimationFrame(tick)
}

function startForwarding() {
  const pad = activeGamepad()
  if (!pad || !hidReady.value) return
  error.value = ''
  padIndex = pad.index
  forwarding.value = true
}

function onVisibilityChange() {
  if (document.hidden) stopForwarding()
}

watch(hidReady, ready => {
  if (!ready && forwarding.value) {
    stopForwarding()
    error.value = t('gamepad.sendFailed')
  }
})

onMounted(() => {
  if (!supported || !secure) return
  document.addEventListener('visibilitychange', onVisibilityChange)
  rafId = window.requestAnimationFrame(tick)
})

onUnmounted(() => {
  document.removeEventListener('visibilitychange', onVisibilityChange)
  window.cancelAnimationFrame(rafId)
  stopForwarding()
})
</script>

<template>
  <div class="p-4 space-y-4">
    <div class="flex items-center gap-2">
      <Gamepad2 class="size-4 text-muted-foreground" />
      <h3 class="text-sm font-medium">{{ t('gamepad.title') }}</h3>
    </div>

    <Alert v-if="!supported || !secure" variant="warning">
      <AlertCircle class="size-4 shrink-0 mt-0.5" />
      <AlertTitle>{{ t('gamepad.unavailableTitle') }}</AlertTitle>
      <AlertDescription>
        {{ !secure ? t('gamepad.requiresHttps') : t('gamepad.unsupported') }}
      </AlertDescription>
    </Alert>

    <template v-else>
      <div class="rounded-md border border-border/60 px-3 py-3 text-xs space-y-1">
        <div class="flex items-center gap-2">
          <span
            class="inline-block size-2 rounded-full shrink-0"
            :class="gamepadName ? 'bg-emerald-500' : 'bg-muted-foreground/40'"
          ></span>
          <span class="font-medium break-all">
            {{ gamepadName ? t('gamepad.detected', { name: gamepadName }) : t('gamepad.notDetected') }}
          </span>
        </div>
        <p class="text-muted-foreground">
          {{ forwarding ? t('gamepad.forwarding') : t('gamepad.hint') }}
        </p>
      </div>

      <p v-if="error" role="alert" class="text-xs text-destructive">{{ error }}</p>

      <div class="flex flex-wrap justify-end gap-2">
        <Button v-if="!forwarding" size="sm" :disabled="!gamepadName || !hidReady" @click="startForwarding">
          <Play class="size-3.5 mr-1.5" />
          {{ t('gamepad.start') }}
        </Button>
        <Button v-else variant="ghost" size="sm" @click="stopForwarding">
          <Square class="size-3 mr-1.5 fill-current" />
          {{ t('gamepad.stop') }}
        </Button>
        <Button variant="ghost" size="sm" @click="emit('close')">
          {{ t('common.close') }}
        </Button>
      </div>
    </template>
  </div>
</template>
