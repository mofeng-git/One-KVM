<script setup lang="ts">
import type { VideoDevice } from '@/api'
import CaptureDeviceSettings from '@/components/CaptureDeviceSettings.vue'
import { computed, nextTick, onMounted, reactive, ref, watch } from 'vue'
import { useConfirmDialog, useTimeoutFn } from '@vueuse/core'
import { onBeforeRouteLeave, onBeforeRouteUpdate } from 'vue-router'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import {
  ArrowLeft, ArrowRightLeft, AudioLines, Check, ChevronRight, Keyboard, Loader2, Monitor,
  Pencil, Power, RadioTower, Save, Settings, X,
} from 'lucide-vue-next'
import { atxConfigApi, configApi, type DeviceList } from '@/api'
import type {
  ActiveLevel, AtxDevices, AtxDriverType, HidBackend, TargetAtxConfig, TargetRequest,
} from '@/types/generated'
import { supportsOtgFunctions, type HidSelection } from '@/lib/hidGuide'
import HidDriverForm from '@/components/HidDriverForm.vue'
import HidDeviceSettings from '@/components/HidDeviceSettings.vue'
import { targetVideoDevice, useTargetsStore } from '@/stores/targets'
import { useSystemStore } from '@/stores/system'
import { useConfigStore } from '@/stores/config'
import { useVideoDeviceConfiguration } from '@/composables/useVideoDeviceConfiguration'
import CardTitle from '@/components/SettingsCardTitle.vue'
import VideoInputFields from '@/components/VideoInputFields.vue'
import AtxBindingsForm, { type AtxFormValue } from '@/components/AtxBindingsForm.vue'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'
import { Badge } from '@/components/ui/badge'
import { Button } from '@/components/ui/button'
import { Card, CardContent, CardHeader } from '@/components/ui/card'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Separator } from '@/components/ui/separator'
import { Switch } from '@/components/ui/switch'
import { Tabs, TabsContent, TabsList, TabsTrigger } from '@/components/ui/tabs'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'

/** Settings of one target computer in multi-computer mode. */
const props = defineProps<{ targetId: string }>()
defineEmits<{ back: [] }>()
const { t } = useI18n()
const settingsFor = ref<VideoDevice | null>(null)
const targets = useTargetsStore()
const systemStore = useSystemStore()
const configStore = useConfigStore()

// reka-ui Select does not accept empty values.
const AUTO = '__auto__'
const AUDIO_QUALITIES = ['voice', 'balanced', 'high'] as const

const item = computed(() => targets.get(props.targetId))
const isActive = computed(() => targets.activeId === props.targetId)
const devices = ref<DeviceList | null>(null)
const atxDevices = ref<AtxDevices>({ gpio_chips: [], usb_relays: [], serial_ports: [] })
const tabs = [
  { id: 'video', icon: Monitor, label: 'targets.tabVideo', save: saveVideo },
  { id: 'audio', icon: AudioLines, label: 'targets.tabAudio', save: saveAudio },
  { id: 'hid', icon: Keyboard, label: 'targets.tabHid', save: saveHid },
  { id: 'power', icon: Power, label: 'targets.tabPower', save: savePower },
] as const
type Tab = typeof tabs[number]['id']
type Section = Tab | 'name'
const tab = ref<Tab>('video')
const currentTab = computed(() => tabs.find(entry => entry.id === tab.value)!)
const saving = ref<Section | null>(null)
const saved = ref<Section | null>(null)
const { start: clearSavedLater } = useTimeoutFn(() => { saved.value = null }, 2000, { immediate: false })
const editingName = ref(false)
const name = ref('')
const video = {
  device: ref(''),
  format: ref(''),
  resolution: ref(''),
  fps: ref<number | null>(null),
}
const missingVideo = ref<string | null>(null)
// Same driver form as System > HID, bound to this computer's settings.
const hidSelection = ref<HidSelection>({
  backend: 'none', otg_udc: '', ch9329_port: '', ch9329_baudrate: 9600,
  bluetooth: { adapter: '', name: 'One-KVM HID' },
})
const hidValid = ref(true)
/** Other computer already using the USB OTG port, if any. */
const otgOwner = computed(() => targets.items.find(other =>
  other.target.id !== props.targetId && supportsOtgFunctions(other.target.hid.backend))?.target.name)
const tabTriggerClass = 'h-8 gap-1.5 rounded-md border-0 bg-transparent text-muted-foreground shadow-none hover:text-foreground data-[state=active]:border-0 data-[state=active]:bg-background data-[state=active]:text-foreground data-[state=active]:shadow-sm'
const audio = reactive({ enabled: false, device: AUTO, quality: 'balanced' })
const wol = reactive({ mac: '', iface: '' })
const atx = ref<AtxFormValue>(emptyAtx())

function emptyBinding(pin: number) {
  return { enabled: false, device: '', pin, active_level: 'high' as ActiveLevel }
}

function emptyAtx(): AtxFormValue {
  return {
    driver: 'none' as AtxDriverType, device: '', baud_rate: 9600,
    power: emptyBinding(1), reset: emptyBinding(1), led: emptyBinding(0), hdd: emptyBinding(0),
  }
}

const videoDevices = computed(() => devices.value?.video ?? [])
const {
  selectedDevice, availableFormats, availableResolutions, availableFps,
  refreshInputStatus, refreshingInputStatus,
} = useVideoDeviceConfiguration({
  devices: videoDevices,
  selection: video,
  active: computed(() => tab.value === 'video'),
  preferredFormat: device =>
    device.formats.find(format => format.format.toUpperCase().includes('MJPEG'))?.format,
})

// The device list loads after the form: pick a supported format once it is
// known (the composable then picks resolution and frame rate).
watch(selectedDevice, (device) => {
  if (!device || device.control_mode === 'source_following') return
  const formats = device.formats.map(format => format.format)
  if (formats.includes(video.format.value)) return
  video.format.value = formats.find(format => format.toUpperCase().includes('MJPEG'))
    ?? formats[0]
    ?? ''
})

// Compare the values shown by the form, including resolved device paths.
// A refresh after saving one tab must leave pending changes on other tabs intact.
const draft = computed(() => ({
  name: name.value.trim(),
  video: JSON.stringify([video.device.value, video.format.value, video.resolution.value, video.fps.value]),
  audio: JSON.stringify(audio),
  hid: JSON.stringify(hidSelection.value),
  power: JSON.stringify([atx.value, wol.mac.trim(), wol.iface.trim()]),
}))
const baseline = reactive<Partial<Record<Section, string>>>({})
function changed(section: Section) {
  return baseline[section] !== undefined && draft.value[section] !== baseline[section]
}
const hasChanges = computed(() => changed('name') || tabs.some(entry => changed(entry.id)))
const otgConflict = computed(() => !!otgOwner.value && supportsOtgFunctions(hidSelection.value.backend))
const canActivate = computed(() => !!item.value && !!targetVideoDevice(item.value)
  && !saving.value && targets.switchingTo === null)
const canSave = computed(() => !saving.value && changed(tab.value)
  && (tab.value !== 'video' || !!video.device.value)
  && (tab.value !== 'hid' || (hidValid.value && !otgConflict.value)))
const justSaved = computed(() => saved.value === tab.value && !changed(tab.value))
const saveLabel = computed(() => {
  if (saving.value === tab.value) return t('targets.saving')
  return justSaved.value ? t('targets.saved') : t('common.save')
})

function syncForm() {
  const view = item.value
  if (!view) return
  const target = view.target
  if (!changed('name')) {
    name.value = target.name
    baseline.name = draft.value.name
  }
  if (!changed('video')) {
    const device = targetVideoDevice(view)
    missingVideo.value = view.video_node ? null : device
    video.device.value = device ? view.video_node ?? device : ''
    video.format.value = target.video.format ?? ''
    video.resolution.value = `${target.video.width}x${target.video.height}`
    video.fps.value = target.video.fps
    baseline.video = draft.value.video
    // Let the device watchers normalize available formats before marking edits.
    void nextTick(() => { baseline.video = draft.value.video })
  }
  if (!changed('hid')) {
    hidSelection.value = {
      backend: target.hid.backend,
      otg_udc: target.hid.otg_udc ?? '',
      // The form lists kernel names; keep an unplugged cable's stored path.
      ch9329_port: view.serial_node ?? target.hid.ch9329_port,
      ch9329_baudrate: target.hid.ch9329_baudrate,
      bluetooth: { adapter: target.hid.bluetooth.adapter, name: target.hid.bluetooth.name },
    }
    baseline.hid = draft.value.hid
  }
  if (!changed('audio')) {
    audio.enabled = target.audio.enabled
    audio.device = target.audio.device || AUTO
    audio.quality = target.audio.quality || 'balanced'
    baseline.audio = draft.value.audio
  }
  if (!changed('power')) {
    wol.mac = target.wol.mac ?? ''
    wol.iface = target.wol.interface ?? ''
    const relay = target.atx.driver === 'serial' && view.atx_node ? view.atx_node : target.atx.device
    atx.value = {
      driver: target.atx.enabled ? target.atx.driver : ('none' as AtxDriverType),
      device: relay,
      baud_rate: target.atx.baud_rate || 9600,
      power: { ...target.atx.power }, reset: { ...target.atx.reset },
      led: { ...target.atx.led }, hdd: { ...target.atx.hdd },
    }
    baseline.power = draft.value.power
  }
}

const { isRevealed, reveal, confirm, cancel } = useConfirmDialog()
async function confirmLeave() {
  if (!hasChanges.value) return true
  if (isRevealed.value) return false
  return !(await reveal()).isCanceled
}
onBeforeRouteLeave(confirmLeave)
onBeforeRouteUpdate((to, from) => to.query.tab === from.query.tab || confirmLeave())
watch(hasChanges, (dirty, _, onCleanup) => {
  if (!dirty) return
  function warn(event: BeforeUnloadEvent) {
    event.preventDefault()
    event.returnValue = true
  }
  window.addEventListener('beforeunload', warn)
  onCleanup(() => window.removeEventListener('beforeunload', warn))
})

async function loadDevices() {
  try {
    const [list, atxList] = await Promise.all([
      configApi.listDevices(),
      atxConfigApi.listDevices().catch(() => atxDevices.value),
    ])
    const initialVideo = !changed('video')
    devices.value = list
    atxDevices.value = atxList
    // Default format and resolution are selected by the video watchers.
    await nextTick()
    if (initialVideo) baseline.video = draft.value.video
  } catch {
    // request() already reported the error.
  }
}

onMounted(loadDevices)
watch(item, syncForm, { immediate: true })

// The pairing card shows the live HID connection of the active computer.
watch([isActive, () => item.value?.target.hid.backend], ([live]) => {
  if (live) void configStore.refreshHid().catch(() => {})
}, { immediate: true })

async function save(section: Section, request: TargetRequest) {
  if (saving.value || !changed(section)) return
  const submitted = draft.value[section]
  saving.value = section
  saved.value = null
  try {
    const response = await targets.update(props.targetId, request)
    for (const warning of response.warnings) toast.warning(warning)
    baseline[section] = submitted
    syncForm()
    if (section === 'name') editingName.value = false
    saved.value = section
    clearSavedLater()
  } catch {
    // Keep the draft available for retry. request() already reported the error.
  } finally {
    saving.value = null
  }
}

async function editName() {
  editingName.value = true
  await nextTick()
  const input = document.getElementById(`target-${props.targetId}-name`) as HTMLInputElement | null
  input?.select()
}

function cancelRename() {
  if (saving.value === 'name') return
  editingName.value = false
  name.value = item.value?.target.name ?? ''
  baseline.name = draft.value.name
}

function saveName() {
  if (!name.value.trim()) {
    toast.error(t('targets.nameRequired'))
    return
  }
  void save('name', { name: name.value.trim() })
}

function saveVideo() {
  if (!video.device.value) return
  const stored = item.value?.target.video
  const [width, height] = video.resolution.value.split('x').map(Number)
  void save('video', {
    video: {
      device: video.device.value,
      format: video.format.value || undefined,
      width: width || stored?.width || 1920,
      height: height || stored?.height || 1080,
      fps: video.fps.value ?? stored?.fps ?? 30,
      quality: stored?.quality ?? 80,
      edid: stored?.edid ?? '',
    },
  })
}

function saveHid() {
  const stored = item.value?.target.hid
  if (!stored) return
  const selection = hidSelection.value
  void save('hid', {
    hid: {
      // Input options set from the console stay as they are.
      ...stored,
      backend: selection.backend as HidBackend,
      ch9329_port: selection.ch9329_port,
      ch9329_baudrate: selection.ch9329_baudrate,
      otg_udc: selection.otg_udc || undefined,
      bluetooth: { ...stored.bluetooth, ...selection.bluetooth },
    },
  })
}

function saveAudio() {
  void save('audio', {
    audio: {
      enabled: audio.enabled,
      device: audio.device === AUTO ? '' : audio.device,
      quality: audio.quality,
    },
  })
}

function toTargetAtx(form: AtxFormValue): TargetAtxConfig {
  const isGpio = form.driver === 'gpio'
  const isRelay = form.driver === 'usbrelay' || form.driver === 'serial'
  const output = (binding: AtxFormValue['power']) => ({
    ...binding,
    enabled: isGpio ? !!binding.device : isRelay,
    pin: isRelay && binding.pin < 1 ? 1 : binding.pin,
  })
  const input = (binding: AtxFormValue['led']) => ({
    ...binding,
    enabled: isGpio && !!binding.device,
  })
  return {
    enabled: form.driver !== 'none',
    driver: form.driver,
    device: form.device,
    baud_rate: form.baud_rate,
    power: output(form.power),
    reset: output(form.reset),
    led: input(form.led),
    hdd: input(form.hdd),
  }
}

function savePower() {
  void save('power', {
    atx: toTargetAtx(atx.value),
    wol: { mac: wol.mac.trim() || undefined, interface: wol.iface.trim() || undefined },
  })
}

async function activate() {
  try {
    const response = await targets.activate(props.targetId)
    for (const warning of response?.warnings ?? []) toast.warning(warning)
  } catch {
    // request() already reported the error.
  }
}

async function wake() {
  try {
    const response = await targets.wake(props.targetId)
    toast.success(t('targets.wakeSent', { mac: response.mac_address }))
  } catch {
    // request() already reported the error.
  }
}
</script>

<template>
<template v-if="item">
  <header class="settings-section-heading flex flex-wrap items-center justify-between gap-3">
    <div class="flex min-w-0 flex-1 basis-80 flex-wrap items-center gap-x-2 gap-y-1">
      <button type="button" class="flex min-h-9 items-center gap-2 text-muted-foreground hover:text-foreground"
        @click="$emit('back')">
        <ArrowLeft class="size-4" />{{ t('settings.targets') }}
      </button>
      <ChevronRight class="size-4 text-muted-foreground" />
      <form v-if="editingName" class="flex min-w-0 flex-1 basis-60 items-center gap-1"
        @submit.prevent="saveName" @keydown.esc.prevent="cancelRename">
        <Input :id="`target-${targetId}-name`" v-model="name" class="max-w-sm"
          :aria-label="t('targets.name')" :disabled="saving === 'name'" />
        <Button type="submit" size="icon-sm" :title="t('common.save')" :aria-label="t('common.save')"
          :disabled="!!saving || !changed('name') || !name.trim()">
          <Loader2 v-if="saving === 'name'" class="size-4 animate-spin" />
          <Check v-else class="size-4" />
        </Button>
        <Button type="button" variant="ghost" size="icon-sm" :title="t('common.cancel')"
          :aria-label="t('common.cancel')" :disabled="saving === 'name'" @click="cancelRename">
          <X class="size-4" />
        </Button>
      </form>
      <div v-else class="flex min-w-0 items-center gap-1">
        <h1 class="truncate" :title="item.target.name">{{ item.target.name }}</h1>
        <Button variant="ghost" size="icon-sm" class="text-muted-foreground"
          :aria-label="t('targets.rename')" :title="t('targets.rename')" @click="editName">
          <Pencil class="size-4" />
        </Button>
        <span v-if="saved === 'name'" role="status" class="shrink-0 text-sm text-success">{{ t('targets.saved') }}</span>
      </div>
      <Badge v-if="isActive" variant="secondary" :title="t('targets.activeHint')">
        <span class="size-1.5 rounded-full bg-success" />{{ t('targets.active') }}
      </Badge>
    </div>
    <div v-if="item.target.wol.mac || !isActive" class="flex flex-wrap items-center gap-2">
      <Button v-if="item.target.wol.mac" variant="outline" size="sm" @click="wake">
        <RadioTower class="size-4" />{{ t('targets.wake') }}
      </Button>
      <Button v-if="!isActive" size="sm" :disabled="!canActivate" @click="activate">
        <ArrowRightLeft class="size-4" />{{ t('targets.activate') }}
      </Button>
    </div>
  </header>

  <Tabs :model-value="tab" class="space-y-4" @update:model-value="value => tab = value as Tab">
    <TabsList class="grid h-auto w-full grid-cols-2 gap-1 rounded-md border border-border bg-muted p-0.5 sm:grid-cols-4">
      <TabsTrigger v-for="entry in tabs" :key="entry.id" :value="entry.id" :class="tabTriggerClass">
        <component :is="entry.icon" class="size-4" />{{ t(entry.label) }}
        <span v-if="changed(entry.id)" class="size-1.5 rounded-full bg-warning" :title="t('targets.unsaved')">
          <span class="sr-only">{{ t('targets.unsaved') }}</span>
        </span>
      </TabsTrigger>
    </TabsList>

    <Card>
      <CardHeader class="settings-card-heading">
        <CardTitle :help="tab === 'hid' ? t('settingsUi.driverHelp') : tab === 'power' ? t('settingsUi.featuresHelp') : undefined">
          {{ tab === 'hid' ? t('hidGuide.deviceTitle') : t(currentTab.label) }}
        </CardTitle>
        <div class="settings-card-actions">
          <Button :disabled="!canSave" :variant="canSave ? 'default' : 'outline'" @click="currentTab.save()">
            <Loader2 v-if="saving === tab" class="size-4 animate-spin" />
            <Check v-else-if="justSaved" class="size-4 text-success" />
            <Save v-else class="size-4" />
            <span aria-live="polite">{{ saveLabel }}</span>
          </Button>
        </div>
      </CardHeader>
      <CardContent>
        <TabsContent value="video" class="space-y-4">
          <div class="settings-field space-y-2">
            <div class="flex items-center justify-between">
              <Label :for="`target-${targetId}-video`">{{ t('targets.videoDevice') }}</Label>
              <Button v-if="selectedDevice?.tuning_model || selectedDevice?.edid_supported" variant="ghost" size="icon-sm"
                :title="t('captureCard.title')" :aria-label="t('captureCard.title')" @click="settingsFor = selectedDevice">
                <Settings />
              </Button>
            </div>
            <Select v-model="video.device.value" :disabled="!videoDevices.length">
              <SelectTrigger :id="`target-${targetId}-video`" class="w-full">
                <SelectValue :placeholder="devices && !videoDevices.length ? t('setup.noVideoDevices') : t('setup.selectVideoDevice')" />
              </SelectTrigger>
              <SelectContent>
                <SelectItem v-if="missingVideo" :value="missingVideo">
                  {{ missingVideo }} ({{ t('targets.missing') }})
                </SelectItem>
                <SelectItem v-for="device in videoDevices" :key="device.path" :value="device.path">
                  {{ device.name }} ({{ device.path }})
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
          <VideoInputFields
            v-if="selectedDevice"
            :device="selectedDevice"
            :formats="availableFormats"
            :resolutions="availableResolutions"
            :fps-options="availableFps"
            :format="video.format.value"
            :resolution="video.resolution.value"
            :fps="video.fps.value"
            :refreshing="refreshingInputStatus"
            @update:format="value => video.format.value = value"
            @update:resolution="value => video.resolution.value = value"
            @update:fps="value => video.fps.value = value"
            @refresh="refreshInputStatus"
          />
        </TabsContent>

        <TabsContent value="audio" class="space-y-4">
          <div class="flex items-center justify-between">
            <Label :for="`target-${targetId}-audio`">{{ t('targets.audio') }}</Label>
            <Switch :id="`target-${targetId}-audio`" v-model="audio.enabled" />
          </div>
          <template v-if="audio.enabled">
            <div class="settings-field space-y-2">
              <Label :for="`target-${targetId}-audio-device`">{{ t('targets.audioDevice') }}</Label>
              <Select v-model="audio.device">
                <SelectTrigger :id="`target-${targetId}-audio-device`" class="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem :value="AUTO">{{ t('targets.audioAuto') }}</SelectItem>
                  <SelectItem v-for="device in devices?.audio ?? []" :key="device.name" :value="device.name">
                    {{ device.description }} ({{ device.name }})
                  </SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div class="settings-field space-y-2">
              <Label :for="`target-${targetId}-audio-quality`">{{ t('targets.audioQuality') }}</Label>
              <Select v-model="audio.quality">
                <SelectTrigger :id="`target-${targetId}-audio-quality`" class="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem v-for="quality in AUDIO_QUALITIES" :key="quality" :value="quality">
                    {{ t(`actionbar.quality${quality[0]!.toUpperCase()}${quality.slice(1)}`) }}
                  </SelectItem>
                </SelectContent>
              </Select>
            </div>
          </template>
        </TabsContent>

        <TabsContent value="hid" class="space-y-4">
          <HidDriverForm
            v-model="hidSelection"
            horizontal
            :auto-select="hidSelection.backend !== item.target.hid.backend"
            :platform="systemStore.platform"
            :id-prefix="`target-${targetId}-hid`"
            @valid="value => hidValid = value"
          />
          <p v-if="otgConflict" class="text-sm text-destructive">
            {{ t('targets.otgUsedBy', { name: otgOwner }) }}
          </p>
          <p class="text-xs text-muted-foreground">{{ t('targets.hidMoreHint') }}</p>
        </TabsContent>

        <TabsContent value="power" class="space-y-4">
          <AtxBindingsForm
            v-model="atx"
            :devices="atxDevices"
            :reserved-serial="item.serial_node ?? ''"
            :windows="systemStore.platform?.mode === 'windows'"
            :id-prefix="`target-${targetId}-`"
          />
          <Separator />
          <div class="space-y-4">
            <div class="settings-field space-y-2">
              <Label :for="`target-${targetId}-wol-mac`">{{ t('targets.wolMac') }}</Label>
              <Input :id="`target-${targetId}-wol-mac`" v-model="wol.mac" placeholder="aa:bb:cc:dd:ee:ff" />
            </div>
            <div class="settings-field space-y-2">
              <Label :for="`target-${targetId}-wol-iface`">{{ t('targets.wolInterface') }}</Label>
              <Input :id="`target-${targetId}-wol-iface`" v-model="wol.iface"
                :placeholder="t('targets.wolInterfacePlaceholder')" />
            </div>
          </div>
        </TabsContent>
      </CardContent>
    </Card>
    <!-- Bluetooth pairing works on the live connection of the active computer. -->
    <template v-if="tab === 'hid' && item.target.hid.backend === 'bluetooth'">
      <div v-if="isActive" class="mt-4 space-y-4">
        <HidDeviceSettings :active="tab === 'hid'" :show-driver="false" />
      </div>
      <Card v-else class="mt-4">
        <CardContent class="flex items-center justify-between gap-4 pt-6">
          <p class="text-sm text-muted-foreground">
            {{ t('targets.pairNeedsActive', { name: item.target.hid.bluetooth.name }) }}
          </p>
          <Button size="sm" :disabled="!canActivate" @click="activate">
            <ArrowRightLeft class="size-4 mr-2" />{{ t('targets.activate') }}
          </Button>
        </CardContent>
      </Card>
    </template>
  </Tabs>

  <AlertDialog :open="isRevealed">
    <AlertDialogContent @escape-key-down="cancel()">
      <AlertDialogHeader>
        <AlertDialogTitle>{{ t('targets.leaveTitle') }}</AlertDialogTitle>
        <AlertDialogDescription class="wrap-anywhere">
          {{ t('targets.leaveDesc', { name: item.target.name }) }}
        </AlertDialogDescription>
      </AlertDialogHeader>
      <AlertDialogFooter>
        <AlertDialogCancel @click="cancel()">{{ t('targets.keepEditing') }}</AlertDialogCancel>
        <AlertDialogAction class="bg-destructive text-destructive-foreground hover:bg-destructive/90"
          @click="confirm()">{{ t('targets.discard') }}</AlertDialogAction>
      </AlertDialogFooter>
    </AlertDialogContent>
  </AlertDialog>
</template>
  <CaptureDeviceSettings v-model="settingsFor" />
</template>
