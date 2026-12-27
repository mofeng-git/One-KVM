<script setup lang="ts">
import { ref, computed, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import { Progress } from '@/components/ui/progress'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Switch } from '@/components/ui/switch'
import { CornerDownLeft, Square, AlertCircle } from 'lucide-vue-next'
import { charToKey, analyzeText } from '@/lib/charToHid'
import { keys } from '@/lib/keyboardMappings'
import { useOneClipSync } from '@/composables/useOneClipSync'
import { hidApi, clipboardApi, type ClipboardStatus } from '@/api'

const emit = defineEmits<{
  (e: 'close'): void
}>()

const { t } = useI18n()

const text = ref('')
const textareaRef = ref<{ focus: (options?: FocusOptions) => void } | null>(null)
const isPasting = ref(false)
const progress = ref(0)
const currentChar = ref(0)
const totalChars = ref(0)
const abortController = ref<AbortController | null>(null)
const sendingOneclip = ref(false)
const oneclipStatus = ref<ClipboardStatus | null>(null)
const oneclipError = ref('')
let oneclipTimer: number | null = null

const typingDelay = ref(10)

const useOneClipDirect = computed(() => oneclipStatus.value?.connected === true)

const {
  enabled: oneclipSyncEnabled,
  state: oneclipSyncState,
  error: oneclipSyncError,
  toggle: toggleOneclipSync,
} = useOneClipSync()

const textAnalysis = computed(() => {
  if (!text.value) return null
  return analyzeText(text.value)
})

const hasUntypableChars = computed(() => {
  if (useOneClipDirect.value) return false
  return textAnalysis.value && textAnalysis.value.untypable > 0
})

async function refreshOneClipStatus() {
  try {
    oneclipStatus.value = await clipboardApi.status()
  } catch {
  }
}

async function loadTargetClipboard() {
  oneclipError.value = ''
  try {
    const response = await clipboardApi.latest()
    if (response.text === null || response.text === undefined) {
      oneclipError.value = t('paste.oneclipEmpty')
      return
    }
    text.value = response.text
  } catch (error) {
    oneclipError.value = error instanceof Error ? error.message : t('paste.oneclipReadFailed')
  }
}

onMounted(() => {
  textareaRef.value?.focus()
  void refreshOneClipStatus()
  oneclipTimer = window.setInterval(() => {
    if (!isPasting.value) void refreshOneClipStatus()
  }, 3000)
})

onUnmounted(() => {
  if (oneclipTimer !== null) {
    window.clearInterval(oneclipTimer)
    oneclipTimer = null
  }
  cancelPaste()
})

/**
 * Sleep utility function
 */
function sleep(ms: number): Promise<void> {
  return new Promise(resolve => setTimeout(resolve, ms))
}

/**
 * Type a single character via HID
 * Sends keydown then keyup events with appropriate modifiers
 */
async function typeChar(char: string, signal: AbortSignal): Promise<boolean> {
  if (signal.aborted) return false

  const mapping = charToKey(char)
  if (!mapping) {
    return true
  }

  const { key, shift } = mapping
  const modifier = shift ? 0x02 : 0

  try {
    await hidApi.keyboard('down', key, modifier)

    await sleep(5)

    if (signal.aborted) {
      await hidApi.keyboard('up', key, modifier)
      return false
    }

    await hidApi.keyboard('up', key, modifier)

    await sleep(2)

    return true
  } catch (error) {
    console.error('[Paste] Failed to type character:', char, error)
    try {
      await hidApi.keyboard('up', key, modifier)
    } catch {
    }
    return false
  }
}

/**
 * Main paste function - types all characters sequentially
 */
async function handlePaste() {
  const textToType = text.value
  if (!textToType.trim()) return

  if (useOneClipDirect.value) {
    oneclipError.value = ''
    isPasting.value = true
    sendingOneclip.value = true
    try {
      await clipboardApi.send(textToType)
      await sleep(150)
      try {
        // OneClip writes the target clipboard; send Ctrl+V so the text is
        // actually pasted into the focused application on the target.
        await hidApi.keyboard('down', keys.ControlLeft, 0x01)
        await hidApi.keyboard('down', keys.KeyV, 0x01)
        await hidApi.keyboard('up', keys.KeyV, 0x01)
        await hidApi.keyboard('up', keys.ControlLeft, 0)
      } catch (error) {
        console.error('[Paste] Failed to send Ctrl+V after OneClip write:', error)
      }
      text.value = ''
      emit('close')
    } catch (error) {
      oneclipError.value = error instanceof Error ? error.message : t('paste.oneclipSendFailed')
      void refreshOneClipStatus()
    } finally {
      isPasting.value = false
      sendingOneclip.value = false
    }
    return
  }

  isPasting.value = true
  progress.value = 0
  currentChar.value = 0
  totalChars.value = textToType.length

  // Create abort controller for cancellation
  abortController.value = new AbortController()
  const signal = abortController.value.signal

  try {
    const chars = [...textToType] // Convert to array for proper iteration
    const totalLength = chars.length
    let charIndex = 0
    for (const char of chars) {
      if (signal.aborted) {
        break
      }

      charIndex++
      currentChar.value = charIndex
      progress.value = Math.round((charIndex / totalLength) * 100)

      if (char === '\r' && charIndex < totalLength && chars[charIndex] === '\n') {
        continue
      }

      await typeChar(char, signal)

      if (typingDelay.value > 0 && charIndex < totalLength) {
        await sleep(typingDelay.value)
      }
    }

    if (!signal.aborted) {
      await sleep(200)
      text.value = ''
      emit('close')
    }
  } catch (error) {
    console.error('[Paste] Error during paste operation:', error)
  } finally {
    try {
      await hidApi.reset()
    } catch {
    }
    isPasting.value = false
    progress.value = 0
    currentChar.value = 0
    totalChars.value = 0
    abortController.value = null
  }
}

/**
 * Cancel ongoing paste operation
 */
function cancelPaste() {
  if (abortController.value) {
    abortController.value.abort()
    abortController.value = null
  }
}

function handleKeydown(e: KeyboardEvent) {
  if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
    e.preventDefault()
    if (!isPasting.value) {
      handlePaste()
    }
  }
  if (e.key === 'Escape') {
    e.preventDefault()
    if (isPasting.value) {
      cancelPaste()
    } else {
      emit('close')
    }
  }
  e.stopPropagation()
}
</script>

<template>
  <div class="p-4 space-y-4">
    <h3 class="text-sm font-medium">{{ t('paste.title') }}</h3>

    <Textarea
      id="paste-text"
      ref="textareaRef"
      v-model="text"
      :aria-label="t('paste.title')"
      :placeholder="t('paste.placeholder')"
      class="min-h-[120px] resize-none text-sm"
      :disabled="isPasting"
      @keydown="handleKeydown"
      @keyup.stop
    />

    <!-- OneClip clipboard bridge status -->
    <div v-if="oneclipStatus" class="flex items-center gap-2 text-xs">
      <span
        class="inline-block size-2 rounded-full shrink-0"
        :class="oneclipStatus.connected ? 'bg-emerald-500' : 'bg-muted-foreground/40'"
      ></span>
      <span class="text-muted-foreground">
        {{ oneclipStatus.connected ? t('paste.oneclipConnected') : t('paste.oneclipDisconnected') }}
      </span>
      <Button
        v-if="oneclipStatus.connected"
        variant="outline"
        size="sm"
        class="ml-auto h-7 text-xs"
        :disabled="isPasting"
        @click="loadTargetClipboard"
      >
        {{ t('paste.oneclipRead') }}
      </Button>
    </div>
    <div v-if="oneclipStatus?.connected" class="flex items-start justify-between gap-3 rounded-md border px-3 py-2 text-xs">
      <div class="min-w-0 space-y-1">
        <div class="font-medium">
          {{ oneclipSyncEnabled ? t('paste.oneclipSyncActive') : t('paste.oneclipSync') }}
        </div>
        <div class="text-muted-foreground">{{ t('paste.oneclipSyncHint') }}</div>
        <div v-if="oneclipSyncError" role="alert" class="text-destructive">
          {{ t('paste.oneclipSyncError') }}
        </div>
      </div>
      <Switch
        :model-value="oneclipSyncEnabled"
        :disabled="oneclipSyncState === 'starting'"
        :aria-label="t('paste.oneclipSync')"
        @update:model-value="() => void toggleOneclipSync()"
      />
    </div>
    <p v-if="oneclipError" role="alert" class="text-xs text-destructive">{{ oneclipError }}</p>

    <!-- Warning for untypable characters -->
    <Alert v-if="hasUntypableChars && !isPasting" variant="warning">
      <AlertCircle class="size-4 shrink-0 mt-0.5" />
      <AlertTitle>{{ t('paste.untypableWarning') }}</AlertTitle>
      <AlertDescription>
          {{ t('paste.untypableChars', { chars: textAnalysis?.untypableChars.slice(0, 5).map(c => c === '\n' ? '\\n' : c === '\r' ? '\\r' : c === '\t' ? '\\t' : c).join(', ') }) }}
          <span v-if="textAnalysis && textAnalysis.untypableChars.length > 5">...</span>
      </AlertDescription>
    </Alert>

    <!-- Progress indicator during paste -->
    <div v-if="isPasting" class="space-y-2">
      <div class="flex items-center justify-between text-xs text-muted-foreground">
        <span>{{ sendingOneclip ? t('paste.oneclipSending') : t('paste.typing') }}</span>
        <span v-if="!sendingOneclip">{{ currentChar }} / {{ totalChars }}</span>
      </div>
      <Progress v-if="!sendingOneclip" :model-value="progress" class="h-2" />
    </div>

    <div class="flex items-center justify-between">
      <p v-if="!isPasting" class="text-xs text-muted-foreground">
        {{ t('paste.hint') }}
      </p>
      <p v-else class="text-xs text-muted-foreground">
        {{ t('paste.escToCancel') }}
      </p>
      <div class="flex gap-2">
        <Button v-if="!isPasting" variant="ghost" size="sm" @click="emit('close')">
          {{ t('common.cancel') }}
        </Button>
        <Button v-else variant="ghost" size="sm" @click="cancelPaste">
          <Square class="size-3 mr-1.5 fill-current" />
          {{ t('paste.stop') }}
        </Button>
        <Button
          size="sm"
          :disabled="!text.trim() || isPasting"
          @click="handlePaste"
        >
          <CornerDownLeft class="size-4 mr-1.5" />
          {{ t('paste.confirm') }}
        </Button>
      </div>
    </div>
  </div>
</template>
