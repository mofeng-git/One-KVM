<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { AlertTriangle, Gauge, Loader2, Usb } from 'lucide-vue-next'
import { Button } from '@/components/ui/button'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { request } from '@/api/request'
import type { VideoDevice } from '@/api'
import { useConfigStore } from '@/stores/config'
import EdidSettings from '@/components/EdidSettings.vue'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import SettingsHelp from '@/components/SettingsHelp.vue'
import { Switch } from '@/components/ui/switch'

const device = defineModel<VideoDevice | null>({ required: true })
const bridgeName = computed(() => device.value?.bridge_kind === 'rkhdmirx' ? 'RK3588 HDMI RX' : device.value?.bridge_kind?.toUpperCase())
const modes = ['standard', 'enhanced', 'extreme'] as const
type Profile = { performance: typeof modes[number], quality: number }
type Details = { key: string, model: string, usb_version: 2 | 3, performance_supported: boolean, usb_low_latency_supported: boolean, profile: Profile, running: boolean, applied: boolean, error: string | null }
const { t } = useI18n()
const data = ref<Details>()
const mode = ref<Profile['performance']>('standard')
const quality = ref(75)
const config = useConfigStore()
const lowLatency = ref(false)
const originalLatency = ref(false)
const saving = ref(false)
const failure = ref('')
const canTune = computed(() => data.value?.performance_supported && data.value.usb_version === 2)
const retryProfile = computed(() => canTune.value && !!data.value?.error)
const profileChanged = computed(() => canTune.value && data.value && (mode.value !== data.value.profile.performance ||
  quality.value !== data.value.profile.quality))
const latencyChanged = computed(() => data.value?.usb_low_latency_supported && lowLatency.value !== originalLatency.value)
const endpoint = '/video/device-settings'
watch(device, async (selected, _, onCleanup) => {
  data.value = undefined
  failure.value = ''
  if (!selected?.tuning_model) return
  let expired = false
  onCleanup(() => { expired = true })
  try {
    const result = await request<Details>(endpoint + '?device=' + encodeURIComponent(selected.path), {}, { toastOnError: false })
    const enabled = result.usb_low_latency_supported && (await config.refreshStream()).usb_low_latency
    if (expired) return
    originalLatency.value = lowLatency.value = !!enabled
    data.value = result
    mode.value = result.profile.performance
    quality.value = result.profile.quality
  } catch (err) {
    if (!expired) failure.value = String(err)
  }
})
async function save() {
  if (!device.value || !data.value || saving.value) return
  saving.value = true
  try {
    if (profileChanged.value || retryProfile.value) {
      const profile = { performance: mode.value, quality: quality.value }
      await request(endpoint, { method: 'PUT', body: JSON.stringify({
        device: device.value.path, key: data.value.key, profile,
      }) })
      data.value.profile = profile
      data.value.error = null
      data.value.applied = false
    }
    if (latencyChanged.value) {
      await config.updateStream({ usb_low_latency: lowLatency.value })
    }
    toast.success(t('captureCard.saved'))
    device.value = null
  } catch { /* Request layer displays the error. */ }
  finally { saving.value = false }
}
</script>

<template>
  <Dialog :open="!!device" @update:open="v => { if (!v && !saving) device = null }">
    <DialogContent class="max-h-[90dvh] p-4 sm:p-6 grid-cols-[minmax(0,1fr)] overflow-y-auto sm:max-w-[490px]" :show-close-button="!saving">
      <DialogHeader class="text-left">
        <DialogTitle>{{ t('captureCard.title') }}</DialogTitle>
        <DialogDescription class="wrap-anywhere">{{ data?.model ?? device?.edid_model ?? device?.tuning_model ?? bridgeName }}<template v-if="data"> · USB {{ data.usb_version }}.0</template> · {{ device?.path }}</DialogDescription>
      </DialogHeader>
      <Tabs v-if="device" :key="device.path" :default-value="device.tuning_model ? 'performance' : 'edid'">
        <TabsList v-if="device.tuning_model && device.edid_supported" class="w-full">
          <TabsTrigger value="performance" :disabled="saving">{{ t('edid.capture') }}</TabsTrigger>
          <TabsTrigger value="edid" :disabled="saving">EDID</TabsTrigger>
        </TabsList>
        <TabsContent v-if="device.edid_supported" value="edid">
          <EdidSettings :device="device" v-model:saving="saving" />
        </TabsContent>
        <TabsContent v-if="device.tuning_model" value="performance" class="space-y-4">
          <p class="flex w-full items-center gap-2 rounded-md bg-amber-400/15 px-3 py-2 text-xs text-warning" role="note">
            <AlertTriangle class="size-3.5 shrink-0" />{{ t('captureCard.warning') }}
          </p>
          <p v-if="failure" role="alert" class="text-sm text-destructive">{{ failure }}</p>
          <Loader2 v-else-if="!data" class="mx-auto my-8 size-5 animate-spin" />
          <template v-else>
            <fieldset v-if="canTune" class="space-y-3" :disabled="saving">
              <legend class="mb-2 flex w-full items-center gap-2 text-sm font-medium">
                <Gauge class="size-4" />{{ t('captureCard.boost') }}
                <SettingsHelp :content="t('captureCard.boostHint')" />
                <span v-if="!data.error" role="status" class="ml-auto inline-flex items-center gap-1.5 text-xs font-normal"
                  :class="data.applied && !profileChanged ? 'text-success' : 'text-muted-foreground'">
                  <span class="size-1.5 rounded-full bg-current" />
                  {{ t(profileChanged ? 'captureCard.unsaved' : data.applied ? 'captureCard.applied' : data.running ? 'captureCard.pending' : 'captureCard.idle') }}
                </span>
              </legend>
              <div class="grid grid-cols-3 gap-1 rounded-lg bg-muted p-1">
                <button v-for="m in modes" :key="m" type="button" :aria-pressed="mode === m"
                  class="rounded-md py-2 text-sm text-muted-foreground aria-pressed:bg-background aria-pressed:font-medium aria-pressed:text-foreground aria-pressed:shadow-sm"
                  @click="mode = m">{{ t('captureCard.' + m) }}</button>
              </div>
              <template v-if="data.model === 'MS2109'">
                <div class="flex justify-between text-sm">
                  <label for="card-quality">{{ t('captureCard.quality') }}</label>
                  <span class="text-xs text-muted-foreground">{{ t('captureCard.factory') }} 75</span>
                </div>
                <div class="flex items-center gap-3">
                  <input id="card-quality" v-model.number="quality" type="range" min="35" max="85" step="5" class="min-w-0 flex-1 accent-primary" />
                  <output class="w-8 text-right text-sm tabular-nums">{{ quality }}</output>
                </div>
              </template>
              <div class="space-y-1 text-xs leading-5 text-muted-foreground">
                <p>{{ t(data.model === 'MS2109' ? 'captureCard.scope' : 'captureCard.usb2') }}</p>
                <p>{{ t('captureCard.supported') }}</p>
              </div>
              <p v-if="data.error" class="text-xs text-destructive" role="alert">{{ data.error }}</p>
            </fieldset>
            <div v-if="data.usb_low_latency_supported" class="flex items-center gap-2" :class="{ 'border-t pt-4': canTune }">
              <label for="usb-low-latency" class="flex cursor-pointer items-center gap-2 text-sm font-medium">
                <Usb class="size-4" />{{ t('settings.usbLowLatency') }}
              </label>
              <SettingsHelp :content="t('settings.usbLowLatencyHint')" />
              <Switch id="usb-low-latency" v-model="lowLatency" class="ml-auto" :disabled="saving" />
            </div>
            <DialogFooter>
              <Button variant="outline" :disabled="saving" @click="device = null">{{ t('common.cancel') }}</Button>
              <Button :disabled="(!profileChanged && !latencyChanged && !retryProfile) || saving" @click="save"><Loader2 v-if="saving" class="animate-spin" />{{ t('common.apply') }}</Button>
            </DialogFooter>
          </template>
        </TabsContent>
      </Tabs>
    </DialogContent>
  </Dialog>
</template>
