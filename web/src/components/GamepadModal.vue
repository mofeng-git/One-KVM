<script setup lang="ts">
import { ref, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { Gamepad2, Play, Square, AlertCircle } from 'lucide-vue-next'
import { Button } from '@/components/ui/button'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { hidApi } from '@/api'

const emit = defineEmits<{
  (e: 'close'): void
}>()

const { t } = useI18n()

const supported = typeof navigator !== 'undefined' && typeof navigator.getGamepads === 'function'
const secure = typeof window !== 'undefined' && window.isSecureContext
const gamepadName = ref('')
const connected = ref(false)
const forwarding = ref(false)
const sending = ref(false)
const error = ref('')
let rafId = 0
let lastReport: Uint8Array | null = null

function neutralReport(): Uint8Array {
  return new Uint8Array([0, 0, 0, 128, 128, 128, 128, 0, 0, 8])
}

function activeGamepad(): Gamepad | null {
  if (!supported) return null
  try {
    const pads = navigator.getGamepads()
    for (const pad of pads) {
      if (pad && pad.connected) return pad
    }
  } catch {
  }
  return null
}

function axisByte(value: number | undefined): number {
  if (typeof value !== 'number' || !Number.isFinite(value)) return 128
  const deadzoned = Math.abs(value) < 0.05 ? 0 : value
  return Math.max(0, Math.min(255, Math.round((deadzoned + 1) * 127.5)))
}

function buttonPressed(pad: Gamepad, index: number): boolean {
  const button = pad.buttons[index]
  return !!button && (button.pressed || button.value > 0.5)
}

function buildReport(pad: Gamepad): Uint8Array {
  const report = new Uint8Array(10)
  let buttons = 0
  for (let i = 0; i < 24; i++) {
    if (buttonPressed(pad, i)) buttons |= 1 << i
  }
  report[0] = buttons & 0xff
  report[1] = (buttons >>> 8) & 0xff
  report[2] = (buttons >>> 16) & 0xff
  report[3] = axisByte(pad.axes[0])
  report[4] = axisByte(pad.axes[1])
  report[5] = axisByte(pad.axes[2])
  report[6] = axisByte(pad.axes[3])
  const leftTrigger = pad.buttons[6]?.value ?? (buttonPressed(pad, 6) ? 1 : 0)
  const rightTrigger = pad.buttons[7]?.value ?? (buttonPressed(pad, 7) ? 1 : 0)
  report[7] = Math.max(0, Math.min(255, Math.round(leftTrigger * 255)))
  report[8] = Math.max(0, Math.min(255, Math.round(rightTrigger * 255)))

  const up = buttonPressed(pad, 12)
  const down = buttonPressed(pad, 13)
  const left = buttonPressed(pad, 14)
  const right = buttonPressed(pad, 15)
  let hat = 8
  if (up) hat = left ? 7 : right ? 1 : 0
  else if (down) hat = left ? 5 : right ? 3 : 4
  else if (left) hat = 6
  else if (right) hat = 2
  report[9] = hat
  return report
}

function sameReport(a: Uint8Array, b: Uint8Array): boolean {
  for (let i = 0; i < 10; i++) {
    if (a[i] !== b[i]) return false
  }
  return true
}

async function sendNeutral() {
  lastReport = null
  try {
    await hidApi.gamepad(neutralReport())
  } catch {
  }
}

async function sendReport(report: Uint8Array) {
  if (sending.value) return
  sending.value = true
  try {
    await hidApi.gamepad(report)
    lastReport = report
    error.value = ''
  } catch (cause) {
    error.value = cause instanceof Error ? cause.message : t('gamepad.sendFailed')
    forwarding.value = false
    lastReport = null
  } finally {
    sending.value = false
  }
}

function tick() {
  const pad = activeGamepad()
  if (pad) {
    const name = pad.id || t('gamepad.unknownDevice')
    if (!connected.value || gamepadName.value !== name) {
      connected.value = true
      gamepadName.value = name
      error.value = ''
    }
    if (forwarding.value) {
      const report = buildReport(pad)
      if (!lastReport || !sameReport(lastReport, report)) {
        void sendReport(report)
      }
    }
  } else if (connected.value) {
    connected.value = false
    gamepadName.value = ''
    if (forwarding.value) {
      forwarding.value = false
      void sendNeutral()
    }
  }
  rafId = window.requestAnimationFrame(tick)
}

function startForwarding() {
  error.value = ''
  if (!activeGamepad()) {
    connected.value = false
    gamepadName.value = ''
    return
  }
  lastReport = null
  forwarding.value = true
}

function stopForwarding() {
  forwarding.value = false
  void sendNeutral()
}

onMounted(() => {
  rafId = window.requestAnimationFrame(tick)
})

onUnmounted(() => {
  window.cancelAnimationFrame(rafId)
  if (forwarding.value || lastReport) {
    void sendNeutral()
  }
  forwarding.value = false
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
        {{ !supported ? t('gamepad.unsupported') : t('gamepad.requiresHttps') }}
      </AlertDescription>
    </Alert>

    <template v-else>
      <div class="rounded-md border border-border/60 px-3 py-3 text-xs space-y-1">
        <div class="flex items-center gap-2">
          <span
            class="inline-block size-2 rounded-full shrink-0"
            :class="connected ? 'bg-emerald-500' : 'bg-muted-foreground/40'"
          ></span>
          <span class="font-medium">
            {{ connected ? t('gamepad.detected', { name: gamepadName }) : t('gamepad.notDetected') }}
          </span>
        </div>
        <p class="text-muted-foreground">
          {{ forwarding ? t('gamepad.forwarding') : t('gamepad.hint') }}
        </p>
      </div>

      <p v-if="error" role="alert" class="text-xs text-destructive">{{ error }}</p>

      <div class="flex items-center justify-between gap-2">
        <p class="text-xs text-muted-foreground">
          {{ forwarding ? t('gamepad.escToStop') : t('gamepad.idle') }}
        </p>
        <div class="flex gap-2">
          <Button v-if="!forwarding" size="sm" :disabled="!connected" @click="startForwarding">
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
      </div>
    </template>
  </div>
</template>
