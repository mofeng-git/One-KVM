<script setup lang="ts">
import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import { Progress } from '@/components/ui/progress'
import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert'
import { Select, SelectTrigger, SelectValue, SelectContent, SelectItem } from '@/components/ui/select'
import { CornerDownLeft, Square, AlertCircle } from 'lucide-vue-next'
import {
  analyzeText,
  buildKeySequence,
  type PasteRemoteOs,
} from '@/lib/charToHid'
import { hidApi } from '@/api'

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
const typingDelay = ref(0)

const REMOTE_OS_STORAGE_KEY = 'one-kvm.paste.remote-os'
const remoteOs = ref<PasteRemoteOs>(loadRemoteOs())

function loadRemoteOs(): PasteRemoteOs {
  try {
    const saved = localStorage.getItem(REMOTE_OS_STORAGE_KEY)
    if (saved === 'windows' || saved === 'macos' || saved === 'linux') return saved
  } catch {
  }
  return 'none'
}

watch(remoteOs, (value) => {
  try {
    localStorage.setItem(REMOTE_OS_STORAGE_KEY, value)
  } catch {
  }
})

const textAnalysis = computed(() => {
  if (!text.value) return null
  return analyzeText(text.value, remoteOs.value)
})

const hasUntypableChars = computed(() => {
  return textAnalysis.value && textAnalysis.value.untypable > 0
})

const remoteOsHint = computed(() => {
  switch (remoteOs.value) {
    case 'windows':
      return t('paste.remoteOsHintWindows')
    case 'macos':
      return t('paste.remoteOsHintMacos')
    case 'linux':
      return t('paste.remoteOsHintLinux')
    default:
      return ''
  }
})

onMounted(() => {
  textareaRef.value?.focus()
})

onUnmounted(() => {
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

  const strokes = buildKeySequence(char, remoteOs.value)
  if (!strokes) {
    return true
  }

  try {
    // Send one character's complete HID sequence as a single queued batch.
    // The device paces reports (8ms down / 4ms up) and sends them atomically,
    // avoiding both HID queue overflow and Windows Alt+hex timing losses.
    await hidApi.keyboardBatch(strokes)
    if (!signal.aborted) {
      const delay = strokes.length > 2 ? 100 : 20
      await sleep(delay)
    }
    return !signal.aborted
  } catch (error) {
    console.error('[Paste] Failed to send keyboard batch', error)
    return false
  }
}

/**
 * Main paste function - types all characters sequentially
 */
async function handlePaste() {
  const textToType = text.value
  if (!textToType.trim()) return

  isPasting.value = true
  progress.value = 0
  currentChar.value = 0

  // Create abort controller for cancellation
  abortController.value = new AbortController()
  const signal = abortController.value.signal

  try {
    const chars = [...textToType] // Convert to array for proper iteration
    const totalLength = chars.length
    totalChars.value = totalLength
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

      if (!(await typeChar(char, signal))) return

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

      <!-- Target OS selection for Unicode input via keyboard sequences -->
      <div class="flex items-center gap-2">
        <span class="text-xs text-muted-foreground shrink-0">{{ t('paste.remoteOs') }}</span>
        <Select
          :model-value="remoteOs"
          :disabled="isPasting"
          @update:model-value="value => remoteOs = value as PasteRemoteOs"
        >
          <SelectTrigger id="paste-remote-os" class="h-8 flex-1 text-xs">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            <SelectItem value="none">{{ t('paste.remoteOsNone') }}</SelectItem>
            <SelectItem value="windows">{{ t('paste.remoteOsWindows') }}</SelectItem>
            <SelectItem value="macos">{{ t('paste.remoteOsMacos') }}</SelectItem>
            <SelectItem value="linux">{{ t('paste.remoteOsLinux') }}</SelectItem>
          </SelectContent>
        </Select>
      </div>
      <p v-if="remoteOsHint" class="text-xs text-muted-foreground">
        {{ remoteOsHint }}
      </p>

      <!-- Warning for untypable characters -->
      <Alert v-if="hasUntypableChars && !isPasting" variant="warning">
        <AlertCircle class="size-4 shrink-0 mt-0.5" />
        <AlertTitle>{{ t('paste.untypableWarning') }}</AlertTitle>
        <AlertDescription>
            {{ t('paste.untypableChars', { chars: textAnalysis?.untypableChars.slice(0, 5).map(c => c === '\n' ? '\\n' : c === '\r' ? '\\r' : c === '\t' ? '\\t' : c).join(', ') }) }}
            <span v-if="textAnalysis && textAnalysis.untypableChars.length > 5">...</span>
            <span v-if="remoteOs === 'none'" class="block">{{ t('paste.untypableSelectOs') }}</span>
        </AlertDescription>
      </Alert>

    <!-- Progress indicator during paste -->
    <div v-if="isPasting" class="space-y-2">
      <div class="flex items-center justify-between text-xs text-muted-foreground">
        <span>{{ t('paste.typing') }}</span>
        <span>{{ currentChar }} / {{ totalChars }}</span>
      </div>
      <Progress :model-value="progress" class="h-2" />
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
