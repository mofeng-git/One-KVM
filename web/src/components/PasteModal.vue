<script setup lang="ts">
import { ref, computed, watch, onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { Button } from '@/components/ui/button'
import { Textarea } from '@/components/ui/textarea'
import { Progress } from '@/components/ui/progress'
import { useMediaQuery } from '@vueuse/core'
import { Kbd } from '@/components/ui/kbd'
import { HoverCard, HoverCardContent, HoverCardTrigger } from '@/components/ui/hover-card'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Alert } from '@/components/ui/alert'
import { Select, SelectTrigger, SelectValue, SelectContent, SelectItem } from '@/components/ui/select'
import { CornerDownLeft, Square, AlertCircle, CircleHelp } from 'lucide-vue-next'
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

const prefersPopover = useMediaQuery('(any-pointer: coarse), (hover: none)')
const textAnalysis = computed(() => analyzeText(text.value, remoteOs.value))
const canSend = computed(() => !isPasting.value && !!text.value.trim() && textAnalysis.value.typable > 0)
const showAll = ref(false)
const previewLimit = 5
const skippedChars = computed(() => {
  const chars = textAnalysis.value.untypableChars
  const visible = showAll.value ? chars : chars.slice(0, previewLimit)
  return visible.map(c => JSON.stringify(c).slice(1, -1)).join(t('paste.separator'))
})

watch([text, remoteOs], () => { showAll.value = false })

const remoteOsHint = computed(() => {
  switch (remoteOs.value) {
    case 'windows':
      return t('paste.remoteOsHintWindows')
    case 'macos':
      return t('paste.remoteOsHintMacos')
    case 'linux':
      return t('paste.remoteOsHintLinux')
    default:
      return t('paste.remoteOsHintNone')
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
  if (!canSend.value) return
  const textToType = text.value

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
  <div class="p-4 space-y-3">
    <h3 class="text-sm font-medium">{{ t('paste.title') }}</h3>

    <Textarea
      id="paste-text"
      ref="textareaRef"
      v-model="text"
      :aria-label="t('paste.title')"
      :placeholder="t('paste.placeholder')"
      class="min-h-[120px] resize-none text-sm focus-visible:border-ring/70 focus-visible:ring-2 focus-visible:ring-ring/15"
      :disabled="isPasting"
      @keydown="handleKeydown"
      @keyup.stop
    />

    <div class="flex items-center gap-2">
      <label for="paste-remote-os" class="text-xs text-muted-foreground shrink-0">{{ t('paste.remoteOs') }}</label>
      <Select
        :model-value="remoteOs"
        :disabled="isPasting"
        @update:model-value="value => remoteOs = value as PasteRemoteOs"
      >
        <SelectTrigger id="paste-remote-os" size="sm" class="min-w-0 flex-1 text-xs [&>span]:truncate focus-visible:border-ring/70 focus-visible:ring-2 focus-visible:ring-ring/15">
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          <SelectItem value="none">{{ t('paste.remoteOsNone') }}</SelectItem>
          <SelectItem value="windows">{{ t('paste.remoteOsWindows') }}</SelectItem>
          <SelectItem value="macos">{{ t('paste.remoteOsMacos') }}</SelectItem>
          <SelectItem value="linux">{{ t('paste.remoteOsLinux') }}</SelectItem>
        </SelectContent>
      </Select>
      <component :is="prefersPopover ? Popover : HoverCard">
        <component :is="prefersPopover ? PopoverTrigger : HoverCardTrigger" as-child>
          <Button variant="ghost" size="icon" class="size-8 text-muted-foreground" :aria-label="t('paste.help')">
            <CircleHelp class="size-4" />
          </Button>
        </component>
        <component
          :is="prefersPopover ? PopoverContent : HoverCardContent"
          align="end"
          side="top"
          class="w-72 max-w-[90vw] p-3 text-xs leading-5"
        >
          <p class="mb-1 font-medium">{{ t('paste.help') }}</p>
          <p class="whitespace-pre-line text-muted-foreground">{{ remoteOsHint }}</p>
        </component>
      </component>
    </div>

    <Alert v-if="textAnalysis.untypable && !isPasting" variant="warning" class="border-warning/15 p-3 text-xs leading-5">
      <AlertCircle />
      <div class="min-w-0">
        <p class="max-h-24 overflow-auto wrap-anywhere">
          {{ textAnalysis.typable ? t('paste.skipping', textAnalysis.untypable) : t('paste.noneTypable') }}
          <bdi v-if="textAnalysis.typable || showAll">{{ skippedChars }}</bdi>
          <button
            v-if="textAnalysis.untypableChars.length > previewLimit || !textAnalysis.typable"
            type="button"
            class="ms-2 underline underline-offset-2"
            :aria-expanded="showAll"
            @click="showAll = !showAll"
          >{{ t(showAll ? 'paste.collapse' : 'paste.showAll') }}</button>
        </p>
        <p v-if="remoteOs === 'none'">{{ t('paste.untypableSelectOs') }}</p>
      </div>
    </Alert>

    <!-- Progress indicator during paste -->
    <div v-if="isPasting" class="space-y-2">
      <div class="flex items-center justify-between text-xs text-muted-foreground">
        <span>{{ t('paste.typing') }}</span>
        <span>{{ currentChar }} / {{ totalChars }}</span>
      </div>
      <Progress :model-value="progress" class="h-2" />
    </div>

    <div class="flex items-center justify-between gap-2 flex-wrap">
      <p v-if="!isPasting" class="text-xs text-muted-foreground">
        <Kbd>Ctrl+Enter</Kbd> {{ t('paste.confirm') }}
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
          :disabled="!canSend"
          @click="handlePaste"
        >
          <CornerDownLeft class="size-4 mr-1.5" />
          {{ t('paste.confirm') }}
        </Button>
      </div>
    </div>
  </div>
</template>
