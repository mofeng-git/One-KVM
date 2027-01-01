<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { Loader2 } from 'lucide-vue-next'
import { useConfigStore } from '@/stores/config'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'

const props = defineProps<{ active: boolean }>()
const { t } = useI18n()
const configStore = useConfigStore()
const loaded = ref(false)
type CaptureOption = 'keep_capture_alive' | 'usb_low_latency'
const saving = ref<CaptureOption | null>(null)
const enabled = computed(() => configStore.stream?.keep_capture_alive ?? false)
watch(() => props.active, async (active) => {
  if (!active || loaded.value) return
  try {
    await configStore.ensureStream()
    loaded.value = true
  } catch { /* The request layer displays loading failures. */ }
}, { immediate: true })
async function update(option: CaptureOption, enabled: boolean) {
  if (saving.value || !loaded.value) return
  saving.value = option
  try {
    await configStore.updateStream({ [option]: enabled })
  } catch (error) {
    toast.error(t('settingsUi.saveFailed'), {
      description: error instanceof Error ? error.message : undefined,
    })
  } finally {
    saving.value = null
  }
}
</script>

<template>
  <div class="settings-quick-control" data-quick-control="capture">
    <Label for="keep-capture-alive">{{ t('settings.captureActivity') }}</Label>
    <div class="flex items-center gap-2">
      <Loader2 v-if="saving === 'keep_capture_alive'" class="size-3.5 animate-spin" />
      <Switch id="keep-capture-alive" :model-value="enabled"
        :aria-label="t('settings.keepCaptureAlive')" :disabled="!!saving || !loaded"
        @update:model-value="update('keep_capture_alive', $event)" />
    </div>
  </div>
  <div class="settings-quick-control" data-quick-control="usb-low-latency">
    <div class="space-y-1">
      <Label for="usb-low-latency">{{ t('settings.usbLowLatency') }}</Label>
      <p id="usb-low-latency-hint" class="text-xs text-muted-foreground">{{ t('settings.usbLowLatencyHint') }}</p>
    </div>
    <div class="flex shrink-0 items-center gap-2">
      <Loader2 v-if="saving === 'usb_low_latency'" class="size-3.5 animate-spin" />
      <Switch id="usb-low-latency" :model-value="configStore.stream?.usb_low_latency ?? false"
        aria-describedby="usb-low-latency-hint" :disabled="!!saving || !loaded"
        @update:model-value="update('usb_low_latency', $event)" />
    </div>
  </div>
</template>
