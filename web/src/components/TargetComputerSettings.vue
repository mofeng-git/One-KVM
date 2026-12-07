<script setup lang="ts">
import { computed, reactive, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import {
  ArrowRightLeft, AudioLines, Check, Keyboard, Loader2, Monitor, Power, Save,
} from 'lucide-vue-next'
import { atxConfigApi, configApi, type DeviceList } from '@/api'
import type {
  ActiveLevel, AtxDevices, AtxDriverType, HidBackend, TargetAtxConfig, TargetRequest,
} from '@/types/generated'
import { supportsOtgFunctions, type HidSelection } from '@/lib/hidGuide'
import HidDriverForm from '@/components/HidDriverForm.vue'
import HidDeviceSettings from '@/components/HidDeviceSettings.vue'
import { useTargetsStore } from '@/stores/targets'
import { useSystemStore } from '@/stores/system'
import { useConfigStore } from '@/stores/config'
import { useVideoDeviceConfiguration } from '@/composables/useVideoDeviceConfiguration'
import CardTitle from '@/components/SettingsCardTitle.vue'
import VideoInputFields from '@/components/VideoInputFields.vue'
import AtxBindingsForm, { type AtxFormValue } from '@/components/AtxBindingsForm.vue'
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
const props = defineProps<{ targetId: string; active: boolean }>()
const { t } = useI18n()
const targets = useTargetsStore()
const systemStore = useSystemStore()
const configStore = useConfigStore()

// reka-ui Select does not accept empty values.
const NONE = '__none__'
const AUTO = '__auto__'
const AUDIO_QUALITIES = ['voice', 'balanced', 'high'] as const

const item = computed(() => targets.get(props.targetId))
const isActive = computed(() => targets.activeId === props.targetId)
const devices = ref<DeviceList | null>(null)
const atxDevices = ref<AtxDevices>({ gpio_chips: [], usb_relays: [], serial_ports: [] })
const tab = ref('video')
const saving = ref<string | null>(null)
const saved = ref<string | null>(null)

const name = ref('')
const video = {
  device: ref(NONE),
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
  active: computed(() => props.active && tab.value === 'video'),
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

/** Copy the stored target into the form. */
function resetForm() {
  const view = item.value
  if (!view) return
  const target = view.target
  name.value = target.name
  missingVideo.value = target.video.device && !view.video_node ? target.video.device : null
  video.device.value = view.video_node ?? missingVideo.value ?? NONE
  video.format.value = target.video.format ?? ''
  video.resolution.value = `${target.video.width}x${target.video.height}`
  video.fps.value = target.video.fps
  hidSelection.value = {
    backend: target.hid.backend,
    otg_udc: target.hid.otg_udc ?? '',
    // The form lists kernel names; keep an unplugged cable's stored path.
    ch9329_port: view.serial_node ?? target.hid.ch9329_port,
    ch9329_baudrate: target.hid.ch9329_baudrate,
    bluetooth: { adapter: target.hid.bluetooth.adapter, name: target.hid.bluetooth.name },
  }
  audio.enabled = target.audio.enabled
  audio.device = target.audio.device || AUTO
  audio.quality = target.audio.quality || 'balanced'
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
}

async function loadDevices() {
  try {
    const [list, atxList] = await Promise.all([
      configApi.listDevices(),
      atxConfigApi.listDevices().catch(() => atxDevices.value),
    ])
    devices.value = list
    atxDevices.value = atxList
  } catch {
    // request() already reported the error.
  }
}

watch(() => [props.active, props.targetId] as const, ([active]) => {
  if (!active) return
  resetForm()
  void loadDevices()
}, { immediate: true })

// The pairing card shows the live HID connection of the active computer.
watch([() => props.active, isActive, () => item.value?.target.hid.backend], ([active, live]) => {
  if (active && live) void configStore.refreshHid().catch(() => {})
}, { immediate: true })

// Refresh the form when the stored target changes elsewhere, unless saving.
watch(item, () => { if (props.active && !saving.value) resetForm() })

async function save(section: string, request: TargetRequest) {
  saving.value = section
  saved.value = null
  try {
    const response = await targets.update(props.targetId, request)
    for (const warning of response.warnings) toast.warning(warning)
    saved.value = section
    setTimeout(() => { if (saved.value === section) saved.value = null }, 2000)
  } catch {
    // request() already reported the error.
  } finally {
    saving.value = null
  }
}

function saveName() {
  if (!name.value.trim()) {
    toast.error(t('targets.nameRequired'))
    return
  }
  void save('name', { name: name.value.trim() })
}

function saveVideo() {
  const stored = item.value?.target.video
  const [width, height] = video.resolution.value.split('x').map(Number)
  void save('video', {
    video: {
      device: video.device.value === NONE ? undefined : video.device.value,
      format: video.format.value || undefined,
      width: width || stored?.width || 1920,
      height: height || stored?.height || 1080,
      fps: video.fps.value ?? stored?.fps ?? 30,
      quality: stored?.quality ?? 80,
    },
  })
}

function saveHid() {
  const stored = item.value?.target.hid
  if (!stored) return
  const draft = hidSelection.value
  void save('hid', {
    hid: {
      // Input options set from the console stay as they are.
      ...stored,
      backend: draft.backend as HidBackend,
      ch9329_port: draft.ch9329_port,
      ch9329_baudrate: draft.ch9329_baudrate,
      otg_udc: draft.otg_udc || undefined,
      bluetooth: { ...stored.bluetooth, ...draft.bluetooth },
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
  <Card>
    <CardHeader class="settings-card-heading">
      <div class="flex min-w-0 items-center gap-2">
        <CardTitle>{{ item.target.name }}</CardTitle>
        <Badge v-if="isActive" variant="secondary">{{ t('targets.active') }}</Badge>
      </div>
      <div class="settings-card-actions">
        <Button v-if="item.target.wol.mac" variant="outline" size="sm" @click="wake">
          <Power class="size-4 mr-2" />{{ t('targets.wake') }}
        </Button>
        <Button v-if="!isActive" size="sm" :disabled="targets.switchingTo !== null" @click="activate">
          <ArrowRightLeft class="size-4 mr-2" />{{ t('targets.activate') }}
        </Button>
      </div>
    </CardHeader>
    <CardContent>
      <div class="flex items-end gap-2">
        <div class="flex-1 space-y-2">
          <Label :for="`target-${targetId}-name`">{{ t('targets.name') }}</Label>
          <Input :id="`target-${targetId}-name`" v-model="name" @keyup.enter="saveName" />
        </div>
        <Button variant="outline" :disabled="saving !== null || name.trim() === item.target.name"
          @click="saveName">
          <Save class="size-4 mr-2" />{{ t('common.save') }}
        </Button>
      </div>
      <p v-if="isActive" class="mt-3 text-xs text-muted-foreground">{{ t('targets.activeHint') }}</p>
    </CardContent>
  </Card>

  <Tabs v-model="tab" class="space-y-4">
    <TabsList class="grid h-auto w-full grid-cols-2 gap-1 rounded-md border border-border bg-muted p-0.5 sm:grid-cols-4">
      <TabsTrigger value="video" :class="tabTriggerClass">
        <Monitor class="size-4" />{{ t('targets.tabVideo') }}
      </TabsTrigger>
      <TabsTrigger value="audio" :class="tabTriggerClass">
        <AudioLines class="size-4" />{{ t('targets.tabAudio') }}
      </TabsTrigger>
      <TabsTrigger value="hid" :class="tabTriggerClass">
        <Keyboard class="size-4" />{{ t('targets.tabHid') }}
      </TabsTrigger>
      <TabsTrigger value="power" :class="tabTriggerClass">
        <Power class="size-4" />{{ t('targets.tabPower') }}
      </TabsTrigger>
    </TabsList>

    <TabsContent value="video">
      <Card>
        <CardHeader class="settings-card-heading">
          <CardTitle>{{ t('targets.tabVideo') }}</CardTitle>
          <div class="settings-card-actions">
            <Button :disabled="saving !== null" @click="saveVideo">
              <Loader2 v-if="saving === 'video'" class="size-4 mr-2 animate-spin" />
              <Check v-else-if="saved === 'video'" class="size-4 mr-2" />
              <Save v-else class="size-4 mr-2" />{{ t('common.save') }}
            </Button>
          </div>
        </CardHeader>
        <CardContent class="space-y-4">
          <div class="space-y-2">
            <Label :for="`target-${targetId}-video`">{{ t('targets.videoDevice') }}</Label>
            <Select v-model="video.device.value">
              <SelectTrigger :id="`target-${targetId}-video`" class="w-full"><SelectValue /></SelectTrigger>
              <SelectContent>
                <SelectItem :value="NONE">{{ t('targets.auto') }}</SelectItem>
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
        </CardContent>
      </Card>
    </TabsContent>

    <TabsContent value="audio">
      <Card>
        <CardHeader class="settings-card-heading">
          <CardTitle>{{ t('targets.tabAudio') }}</CardTitle>
          <div class="settings-card-actions">
            <Button :disabled="saving !== null" @click="saveAudio">
              <Loader2 v-if="saving === 'audio'" class="size-4 mr-2 animate-spin" />
              <Check v-else-if="saved === 'audio'" class="size-4 mr-2" />
              <Save v-else class="size-4 mr-2" />{{ t('common.save') }}
            </Button>
          </div>
        </CardHeader>
        <CardContent class="space-y-4">
          <div class="flex items-center justify-between">
            <Label :for="`target-${targetId}-audio`">{{ t('targets.audio') }}</Label>
            <Switch :id="`target-${targetId}-audio`" v-model="audio.enabled" />
          </div>
          <template v-if="audio.enabled">
            <div class="space-y-2">
              <Label>{{ t('targets.audioDevice') }}</Label>
              <Select v-model="audio.device">
                <SelectTrigger class="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem :value="AUTO">{{ t('targets.audioAuto') }}</SelectItem>
                  <SelectItem v-for="device in devices?.audio ?? []" :key="device.name" :value="device.name">
                    {{ device.description }} ({{ device.name }})
                  </SelectItem>
                </SelectContent>
              </Select>
            </div>
            <div class="space-y-2">
              <Label>{{ t('targets.audioQuality') }}</Label>
              <Select v-model="audio.quality">
                <SelectTrigger class="w-full"><SelectValue /></SelectTrigger>
                <SelectContent>
                  <SelectItem v-for="quality in AUDIO_QUALITIES" :key="quality" :value="quality">
                    {{ t(`actionbar.quality${quality[0]!.toUpperCase()}${quality.slice(1)}`) }}
                  </SelectItem>
                </SelectContent>
              </Select>
            </div>
          </template>
        </CardContent>
      </Card>
    </TabsContent>

    <TabsContent value="hid">
      <Card>
        <CardHeader class="settings-card-heading">
          <CardTitle :help="t('settingsUi.driverHelp')">{{ t('hidGuide.deviceTitle') }}</CardTitle>
          <div class="settings-card-actions">
            <Button :disabled="saving !== null || !hidValid" @click="saveHid">
              <Loader2 v-if="saving === 'hid'" class="size-4 mr-2 animate-spin" />
              <Check v-else-if="saved === 'hid'" class="size-4 mr-2" />
              <Save v-else class="size-4 mr-2" />{{ t('common.save') }}
            </Button>
          </div>
        </CardHeader>
        <CardContent class="space-y-4">
          <HidDriverForm
            v-model="hidSelection"
            :platform="systemStore.platform"
            :id-prefix="`target-${targetId}-hid`"
            @valid="value => hidValid = value"
          />
          <p v-if="otgOwner && supportsOtgFunctions(hidSelection.backend)" class="text-sm text-destructive">
            {{ t('targets.otgUsedBy', { name: otgOwner }) }}
          </p>
          <p class="text-xs text-muted-foreground">{{ t('targets.hidMoreHint') }}</p>
        </CardContent>
      </Card>

      <!-- Bluetooth pairing works on the live connection of the active computer. -->
      <template v-if="item.target.hid.backend === 'bluetooth'">
        <div v-if="isActive" class="mt-4 space-y-4">
          <HidDeviceSettings :active="props.active && tab === 'hid'" :show-driver="false" />
        </div>
        <Card v-else class="mt-4">
          <CardContent class="flex items-center justify-between gap-4 pt-6">
            <p class="text-sm text-muted-foreground">
              {{ t('targets.pairNeedsActive', { name: item.target.hid.bluetooth.name }) }}
            </p>
            <Button size="sm" :disabled="targets.switchingTo !== null" @click="activate">
              <ArrowRightLeft class="size-4 mr-2" />{{ t('targets.activate') }}
            </Button>
          </CardContent>
        </Card>
      </template>
    </TabsContent>

    <TabsContent value="power">
      <Card>
        <CardHeader class="settings-card-heading">
          <CardTitle :help="t('settingsUi.featuresHelp')">{{ t('targets.tabPower') }}</CardTitle>
          <div class="settings-card-actions">
            <Button :disabled="saving !== null" @click="savePower">
              <Loader2 v-if="saving === 'power'" class="size-4 mr-2 animate-spin" />
              <Check v-else-if="saved === 'power'" class="size-4 mr-2" />
              <Save v-else class="size-4 mr-2" />{{ t('common.save') }}
            </Button>
          </div>
        </CardHeader>
        <CardContent class="space-y-4">
          <AtxBindingsForm
            v-model="atx"
            :devices="atxDevices"
            :reserved-serial="item.serial_node ?? ''"
            :windows="systemStore.platform?.mode === 'windows'"
            :id-prefix="`target-${targetId}-`"
          />
          <Separator />
          <div class="grid grid-cols-1 gap-4 sm:grid-cols-2">
            <div class="space-y-2">
              <Label :for="`target-${targetId}-wol-mac`">{{ t('targets.wolMac') }}</Label>
              <Input :id="`target-${targetId}-wol-mac`" v-model="wol.mac" placeholder="aa:bb:cc:dd:ee:ff" />
            </div>
            <div class="space-y-2">
              <Label :for="`target-${targetId}-wol-iface`">{{ t('targets.wolInterface') }}</Label>
              <Input :id="`target-${targetId}-wol-iface`" v-model="wol.iface"
                :placeholder="t('targets.wolInterfacePlaceholder')" />
            </div>
          </div>
        </CardContent>
      </Card>
    </TabsContent>
  </Tabs>
</template>
</template>
