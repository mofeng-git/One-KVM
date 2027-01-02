<script setup lang="ts">
import CaptureDeviceSettings from '@/components/CaptureDeviceSettings.vue'
import { focusConsolePanel } from "@/composables/useConsoleAppearance"
import { ref, computed, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { Button } from '@/components/ui/button'
import { Label } from '@/components/ui/label'
import { Input } from '@/components/ui/input'
import { Separator } from '@/components/ui/separator'
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '@/components/ui/popover'
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
} from '@/components/ui/select'
import { Monitor, RefreshCw, Loader2, Zap, Scale, Image, Settings } from 'lucide-vue-next'
import HelpTooltip from '@/components/HelpTooltip.vue'
import {
  configApi,
  streamApi,
  type VideoCodecInfo,
  type EncoderBackendInfo,
  type BitratePreset,
  type StreamConstraintsResponse,
  type VideoDevice,
} from '@/api'
import { getVideoFormatState, isVideoFormatSelectable } from '@/lib/video-format-support'
import { toConfigFps } from '@/lib/fps'
import { formatVideoDeviceLabel } from '@/lib/video-device-label'
import { edidPresets } from '@/lib/edidPresets'
import { useConfigStore } from '@/stores/config'
import { useVideoDeviceConfiguration } from '@/composables/useVideoDeviceConfiguration'
import { isWebCodecsAvailable } from '@/composables/useH264Direct'
import type { VideoRotation } from '@/composables/useVideoScaling'
import VideoInputFields from '@/components/VideoInputFields.vue'

export type VideoMode = 'mjpeg' | 'h264' | 'h265' | 'vp8' | 'vp9'
export type ConsoleVideoMode = VideoMode | 'h264-direct'

const props = defineProps<{
  open: boolean
  videoMode: VideoMode
  directH264?: boolean
  videoRotation: VideoRotation
  side?: 'top' | 'right' | 'bottom' | 'left'
}>()

const emit = defineEmits<{
  (e: 'update:open', value: boolean): void
  (e: 'update:videoMode', value: ConsoleVideoMode): void
  (e: 'update:videoRotation', value: VideoRotation): void
}>()

const { t } = useI18n()
const settingsFor = ref<VideoDevice | null>(null)
const configStore = useConfigStore()

// Device list
const devices = ref<VideoDevice[]>([])
const loadingDevices = ref(false)

const codecs = ref<VideoCodecInfo[]>([])
const loadingCodecs = ref(false)

// Backend list
const backends = ref<EncoderBackendInfo[]>([])
const constraints = ref<StreamConstraintsResponse | null>(null)
const currentEncoderBackend = computed(() => configStore.stream?.encoder || 'auto')
const codecLockSources = computed(() => constraints.value?.sources?.join(', ') || '')
const codecLockMessage = computed(() => codecLockSources.value
  ? t('actionbar.multiSourceCodecLocked', { sources: codecLockSources.value })
  : '')
const videoParamWarningMessage = computed(() => codecLockSources.value
  ? t('actionbar.multiSourceVideoParamsWarning', { sources: codecLockSources.value })
  : '')
const isCodecLocked = computed(() => !!codecLockSources.value)

function isCodecOptionDisabled(codecId: string): boolean {
  return (isCodecLocked.value && codecId !== props.videoMode) || !isBrowserSupported(codecId) ||
    (!!constraints.value && !constraints.value.allowed_codecs.includes(codecId))
}

// Browser supported codecs (WebRTC receive capabilities)
const browserSupportedCodecs = ref<Set<string>>(new Set())

// Check browser WebRTC codec support
function detectBrowserCodecSupport() {
  const supported = new Set<string>()

  // MJPEG is always supported (HTTP streaming, no WebRTC)
  supported.add('mjpeg')

  // Check WebRTC receive capabilities
  if (typeof RTCRtpReceiver !== 'undefined' && RTCRtpReceiver.getCapabilities) {
    const capabilities = RTCRtpReceiver.getCapabilities('video')
    if (capabilities?.codecs) {
      for (const codec of capabilities.codecs) {
        const mimeType = codec.mimeType.toLowerCase()
        if (mimeType.includes('h264') || mimeType.includes('avc')) {
          supported.add('h264')
        }
        if (mimeType.includes('h265') || mimeType.includes('hevc')) {
          supported.add('h265')
        }
        if (mimeType.includes('vp8')) {
          supported.add('vp8')
        }
        if (mimeType.includes('vp9')) {
          supported.add('vp9')
        }
        if (mimeType.includes('av1')) {
          supported.add('av1')
        }
      }
    }
  } else {
    supported.add('h264')
    supported.add('vp8')
    supported.add('vp9')
  }

  browserSupportedCodecs.value = supported
  console.info('[VideoConfig] Browser supported codecs:', Array.from(supported))
}

// Check if a codec is supported by browser
const isBrowserSupported = (codecId: string): boolean => {
  if (codecId === 'mjpeg') return true
  return browserSupportedCodecs.value.has(codecId)
}

const getFormatState = (formatName: string) =>
  getVideoFormatState(formatName, props.videoMode, currentEncoderBackend.value)

const isFormatUnsupported = (formatName: string): boolean =>
  getFormatState(formatName) === 'unsupported'

// Translate backend name for display
const translateBackendName = (backend: string | undefined): string => {
  if (!backend) return ''
  // Translate known backend names
  const lowerBackend = backend.toLowerCase()
  if (lowerBackend === 'software') {
    return t('actionbar.backendSoftware')
  }
  if (lowerBackend === 'auto') {
    return t('actionbar.backendAuto')
  }
  // Hardware backends (VAAPI, V4L2 M2M, etc.) keep original names
  return backend
}

const selectedDevice = ref<string>('')
const selectedFormat = ref<string>('')
const selectedResolution = ref<string>('')
const selectedFps = ref<number | null>(30)
const selectedEdid = ref<string>('')
const selectedBitratePreset = ref<'Speed' | 'Balanced' | 'Quality'>('Balanced')
const isDirty = ref(false)

const videoConfiguration = useVideoDeviceConfiguration({
  devices,
  selection: {
    device: selectedDevice,
    format: selectedFormat,
    resolution: selectedResolution,
    fps: selectedFps,
  },
  active: computed(() => props.open),
  listenForStreamEvents: true,
  preferredFormat: device => device.formats.find(format =>
    isVideoFormatSelectable(format.format, props.videoMode, currentEncoderBackend.value),
  )?.format,
})
const {
  selectedDevice: selectedDeviceInfo,
  isSourceFollowing,
  availableFormats,
  availableResolutions,
  availableFps,
  refreshInputStatus,
  refreshingInputStatus,
} = videoConfiguration

const applying = ref(false)
const applyingBitrate = ref(false)

const currentConfig = computed(() => ({
  device: configStore.video?.device || '',
  format: configStore.video?.format || '',
  width: configStore.video?.width || 1920,
  height: configStore.video?.height || 1080,
  fps: configStore.video?.fps || 30,
  edid: configStore.video?.edid || '',
}))

const buttonText = computed(() => t('actionbar.videoConfig'))
const videoRotationOptions: VideoRotation[] = [0, 90, 180, 270]

// Available codecs for selection (filtered by backend support and enriched with backend info)
const availableCodecs = computed(() => {
  const allAvailable = codecs.value.filter(c => c.available)

  // Auto mode: show all available with their best (hardware-preferred) backend
  if (currentEncoderBackend.value === 'auto') {
    return allAvailable
  }

  // Specific backend: filter by supported formats and override backend info
  const backend = backends.value.find(b => b.id === currentEncoderBackend.value)
  if (!backend) return allAvailable

  const backendFiltered = allAvailable
    .filter(codec => {
      // MJPEG is always available (doesn't require encoder)
      if (codec.id === 'mjpeg') return true
      // Check if codec format is supported by the configured backend
      return backend.supported_formats.includes(codec.id)
    })
    .map(codec => {
      // For MJPEG, keep original info
      if (codec.id === 'mjpeg') return codec

      // Override backend info for WebRTC codecs based on selected backend
      return {
        ...codec,
        hardware: backend.is_hardware,
        backend: backend.name,
      }
    })

  const allowed = constraints.value?.allowed_codecs
  if (!allowed || allowed.length === 0) {
    return backendFiltered
  }

  return backendFiltered.filter(codec => allowed.includes(codec.id))
})

const availableFormatOptions = computed(() => {
  return availableFormats.value.map(format => ({
    ...format,
    state: getFormatState(format.format),
    disabled: isFormatUnsupported(format.format),
  }))
})

const selectedCodecInfo = computed(() => {
  const codec = availableCodecs.value.find(c => c.id === props.videoMode)
  return codec || null
})

const directH264UnavailableReason = computed(() => {
  if (!window.isSecureContext) return t('actionbar.directH264RequiresHttps')
  if (!isWebCodecsAvailable()) return t('actionbar.directH264RequiresWebCodecs')
  if (!availableCodecs.value.some(codec => codec.id === 'h264')) return t('actionbar.directH264EncoderUnavailable')
  if ((constraints.value && !constraints.value.allowed_codecs.includes('h264')) ||
      (isCodecLocked.value && props.videoMode !== 'h264')) {
    return t('actionbar.directH264CodecRestricted')
  }
  return ''
})

// Load devices
async function loadDevices() {
  loadingDevices.value = true
  try {
    const result = await configApi.listDevices()
    devices.value = result.video
  } catch (e) {
    console.info('[VideoConfig] Failed to load devices')
    toast.error(t('config.loadDevicesFailed'))
  } finally {
    loadingDevices.value = false
  }
}

// Load available codecs and backends
async function loadCodecs() {
  loadingCodecs.value = true
  try {
    const result = await streamApi.getCodecs()
    codecs.value = result.codecs
    backends.value = result.backends || []
  } catch (e) {
    console.info('[VideoConfig] Failed to load codecs')
    codecs.value = [
      { id: 'mjpeg', name: 'MJPEG / HTTP', protocol: 'http', hardware: false, backend: 'software', available: true },
      { id: 'h264', name: 'H.264 / WebRTC', protocol: 'webrtc', hardware: false, backend: 'software', available: true },
    ]
  } finally {
    loadingCodecs.value = false
  }
}

async function loadConstraints() {
  try {
    constraints.value = await streamApi.getConstraints()
  } catch {
    constraints.value = null
  }
}

function initializeFromCurrent() {
  const config = currentConfig.value
  selectedDevice.value = config.device
  selectedFormat.value = config.format
  selectedResolution.value = `${config.width}x${config.height}`
  selectedFps.value = config.fps
  selectedEdid.value = config.edid || ''
  isDirty.value = false
}

function syncFromCurrentIfChanged() {
  const config = currentConfig.value
  const nextResolution = `${config.width}x${config.height}`

  if (selectedDevice.value === config.device
      && selectedFormat.value === config.format
      && selectedResolution.value === nextResolution
      && selectedFps.value === config.fps
      && selectedEdid.value === (config.edid || '')) {
    return
  }

  selectedDevice.value = config.device
  selectedFormat.value = config.format
  selectedResolution.value = nextResolution
  selectedFps.value = config.fps
  selectedEdid.value = config.edid || ''
  isDirty.value = false
}

function handleVideoModeChange(mode: unknown) {
  if (typeof mode !== 'string') return

  const codec = mode === 'h264-direct' ? 'h264' : mode
  if (constraints.value?.allowed_codecs?.length && !constraints.value.allowed_codecs.includes(codec)) {
    toast.error(constraints.value.reason || t('actionbar.selectMode'))
    return
  }

  emit('update:videoMode', mode as ConsoleVideoMode)
}

function findFirstSelectableFormat(
  formats: VideoDevice['formats'],
): VideoDevice['formats'][number] | undefined {
  return formats.find(format =>
    isVideoFormatSelectable(format.format, props.videoMode, currentEncoderBackend.value),
  )
}

function clearFormatSelection() {
  selectedFormat.value = ''
  selectedResolution.value = ''
  selectedFps.value = 30
}

function selectFormatWithDefaults(format: string) {
  if (isFormatUnsupported(format)) return

  selectedFormat.value = format

  const formatData = availableFormats.value.find(f => f.format === format)
  const resolution = formatData?.resolutions[0]
  if (!resolution) {
    selectedResolution.value = ''
    selectedFps.value = 30
    return
  }

  selectedResolution.value = `${resolution.width}x${resolution.height}`
  selectedFps.value = resolution.fps[0] || 30
}

// Handle device change
function handleDeviceChange(devicePath: unknown) {
  if (typeof devicePath !== 'string') return
  selectedDevice.value = devicePath
  isDirty.value = true

  const device = devices.value.find(d => d.path === devicePath)
  if (device?.control_mode === 'source_following') {
    clearFormatSelection()
    return
  }
  const format = device ? findFirstSelectableFormat(device.formats) : undefined
  if (!format) {
    clearFormatSelection()
    return
  }

  selectFormatWithDefaults(format.format)
}

function handleFormatChange(format: unknown) {
  if (typeof format !== 'string') return
  if (isFormatUnsupported(format)) return

  selectFormatWithDefaults(format)
  isDirty.value = true
}

function handleResolutionChange(resolution: unknown) {
  if (typeof resolution !== 'string') return
  selectedResolution.value = resolution
  isDirty.value = true

  const resolutionData = availableResolutions.value.find(
    r => `${r.width}x${r.height}` === resolution
  )
  if (resolutionData?.fps[0]) {
    selectedFps.value = resolutionData.fps[0]
  }
}

function handleFpsChange(fps: unknown) {
  if (typeof fps !== 'string' && typeof fps !== 'number') return
  selectedFps.value = typeof fps === 'string' ? Number(fps) : fps
  isDirty.value = true
}

async function applyBitratePreset(preset: 'Speed' | 'Balanced' | 'Quality') {
  if (applyingBitrate.value) return
  applyingBitrate.value = true
  try {
    const bitratePreset: BitratePreset = { type: preset }
    await streamApi.setBitratePreset(bitratePreset)
  } catch (e) {
    console.info('[VideoConfig] Failed to apply bitrate preset:', e)
  } finally {
    applyingBitrate.value = false
  }
}

function handleBitratePresetChange(preset: 'Speed' | 'Balanced' | 'Quality') {
  selectedBitratePreset.value = preset
  if (props.videoMode !== 'mjpeg') {
    applyBitratePreset(preset)
  }
}

const edidCapable = computed(() => selectedDeviceInfo.value?.edid_supported === true)
const availableEdidPresets = computed(() => edidPresets.filter(preset =>
  !preset.bridgeKind || preset.bridgeKind === selectedDeviceInfo.value?.bridge_kind))
const selectedEdidPresetId = computed(() => {
  if (!selectedEdid.value) return 'default'
  const preset = availableEdidPresets.value.find(p => p.hex.toLowerCase() === selectedEdid.value.toLowerCase())
  return preset?.id ?? 'custom'
})
function handleEdidPresetChange(value: unknown) {
  if (typeof value !== 'string') return
  if (value === 'default') selectedEdid.value = ''
  else if (value === 'custom') {
    if (!selectedEdid.value) selectedEdid.value = '00'
  } else {
    const preset = availableEdidPresets.value.find(p => p.id === value)
    if (preset) selectedEdid.value = preset.hex
  }
  isDirty.value = true
}

async function applyVideoConfig() {
  const [width, height] = selectedResolution.value.split('x').map(Number)

  applying.value = true
  try {
    await configStore.updateVideo(isSourceFollowing.value
      ? { device: selectedDevice.value, ...(edidCapable.value ? { edid: selectedEdid.value } : {}) }
      : {
          device: selectedDevice.value,
          format: selectedFormat.value,
          width,
          height,
          fps: toConfigFps(selectedFps.value ?? 30),
          ...(edidCapable.value ? { edid: selectedEdid.value } : {}),
        })

    isDirty.value = false
    // Stream state will be updated via WebSocket system.device_info event
  } catch (e) {
    console.info('[VideoConfig] Failed to apply config:', e)
  } finally {
    applying.value = false
  }
}

watch(() => props.open, (isOpen) => {
  if (!isOpen) {
    isDirty.value = false
    return
  }

  // Detect browser codec support on first open
  if (browserSupportedCodecs.value.size === 0) {
    detectBrowserCodecSupport()
  }
  // Load devices on first open
  if (devices.value.length === 0) {
    loadDevices()
  }
  // Load codecs and backends on first open
  if (codecs.value.length === 0) {
    loadCodecs()
  }

  loadConstraints()

  Promise.all([
    configStore.refreshVideo(),
    configStore.refreshStream(),
  ]).then(() => {
    initializeFromCurrent()
  }).catch(() => {
    initializeFromCurrent()
  })
})

// Sync selected values when backend config changes (e.g., auto format switch on mode change)
watch(currentConfig, () => {
  if (applying.value) return
  if (props.open && isDirty.value) return
  syncFromCurrentIfChanged()
}, { deep: true })

watch(
  [availableFormatOptions, () => props.videoMode, currentEncoderBackend],
  () => {
    if (!selectedDevice.value) return

    const currentFormat = availableFormatOptions.value.find(
      format => format.format === selectedFormat.value,
    )
    if (currentFormat && !currentFormat.disabled) {
      return
    }

    const fallback = availableFormatOptions.value.find(format => !format.disabled)
    if (!fallback) {
      clearFormatSelection()
      return
    }

    selectFormatWithDefaults(fallback.format)
  },
  { deep: true },
)
</script>

<template>
  <Popover :open="open" @update:open="emit('update:open', $event)">
    <PopoverTrigger as-child>
      <Button
        variant="ghost"
        size="sm"
        class="size-8 sm:w-auto p-0 sm:px-2 sm:gap-1.5 text-xs"
        :aria-label="buttonText"
        :title="buttonText"
      >
        <Monitor class="size-3.5 sm:size-4" />
        <span class="hidden sm:inline">{{ buttonText }}</span>
      </Button>
    </PopoverTrigger>
    <PopoverContent
      @open-auto-focus="focusConsolePanel"
      class="console-config-panel w-[min(320px,92vw)] p-3"
      align="start"
      :side="props.side ?? 'bottom'"
    >
      <div class="space-y-3">
        <h4 class="text-sm font-medium">{{ t('actionbar.videoConfig') }}</h4>

        <Separator />

        <!-- Stream Settings Section -->
        <div class="space-y-3">
          <h5 class="text-xs font-medium text-muted-foreground">{{ t('actionbar.streamSettings') }}</h5>

          <!-- Mode Selection -->
          <div class="space-y-2">
            <div class="flex items-center gap-1">
              <Label class="text-xs text-muted-foreground">{{ t('actionbar.videoMode') }}</Label>
              <HelpTooltip :content="t('actionbar.videoModeHint')" icon-size="sm" side="right" />
            </div>
            <Select
              :model-value="props.directH264 ? 'h264-direct' : props.videoMode"
              @update:model-value="handleVideoModeChange"
              :disabled="loadingCodecs || availableCodecs.length === 0"
            >
              <SelectTrigger size="sm" class="w-full text-xs">
                <div v-if="selectedCodecInfo" class="flex items-center gap-1.5 truncate">
                  <span class="truncate">{{ props.directH264 ? t('actionbar.directH264') : selectedCodecInfo.name }}</span>
                  <span
                    v-if="selectedCodecInfo.backend && selectedCodecInfo.id !== 'mjpeg'"
                    class="text-[10px] px-1 py-0.5 rounded shrink-0"
                    :class="selectedCodecInfo.hardware
                      ? 'bg-info/10 text-info'
                      : 'bg-warning/10 text-warning'"
                  >
                    {{ translateBackendName(selectedCodecInfo.backend) }}
                  </span>
                </div>
                <span v-else class="text-muted-foreground">{{ loadingCodecs ? t('common.loading') : t('actionbar.selectMode') }}</span>
              </SelectTrigger>
              <SelectContent>
                <SelectItem
                  v-for="codec in availableCodecs"
                  :key="codec.id"
                  :value="codec.id"
                  :disabled="isCodecOptionDisabled(codec.id)"
                  :class="['text-xs', { 'opacity-50': isCodecOptionDisabled(codec.id) }]"
                >
                  <div class="flex items-center gap-2">
                    <span>{{ codec.name }}</span>
                    <!-- Show backend badge for WebRTC codecs -->
                    <span
                      v-if="codec.backend && codec.id !== 'mjpeg'"
                      class="text-[10px] px-1.5 py-0.5 rounded"
                      :class="codec.hardware
                        ? 'bg-info/10 text-info'
                        : 'bg-warning/10 text-warning'"
                    >
                      {{ translateBackendName(codec.backend) }}
                    </span>
                    <span
                      v-if="!isBrowserSupported(codec.id)"
                      class="text-[10px] text-muted-foreground"
                    >
                      ({{ t('actionbar.browserUnsupported') }})
                    </span>
                  </div>
                </SelectItem>
                <SelectItem
                  value="h264-direct"
                  :disabled="!!directH264UnavailableReason"
                  :class="['text-xs', { 'opacity-50': directH264UnavailableReason }]"
                >
                  <div class="flex items-center gap-2">
                    <span>{{ t('actionbar.directH264') }}</span>
                    <span v-if="directH264UnavailableReason" class="text-[10px] text-muted-foreground">
                      {{ t('actionbar.directH264Unavailable', { reason: directH264UnavailableReason }) }}
                    </span>
                  </div>
                </SelectItem>
              </SelectContent>
            </Select>
            <p v-if="isCodecLocked" class="text-xs text-warning">
              {{ codecLockMessage }}
            </p>
          </div>

          <!-- Display Rotation -->
          <div class="space-y-2">
            <Label class="text-xs text-muted-foreground">{{ t('actionbar.videoRotation') }}</Label>
            <div class="grid grid-cols-4 gap-1.5">
              <Button
                v-for="rotation in videoRotationOptions"
                :key="rotation"
                variant="outline"
                size="sm"
                :class="[
                  'h-8 px-1 text-xs tabular-nums',
                  props.videoRotation === rotation && 'border-primary bg-primary/10',
                ]"
                :aria-pressed="props.videoRotation === rotation"
                @click="emit('update:videoRotation', rotation)"
              >
                {{ rotation }}°
              </Button>
            </div>
          </div>

          <!-- Bitrate Preset - Only shown for WebRTC modes -->
          <div v-if="props.videoMode !== 'mjpeg'" class="space-y-2">
            <div class="flex items-center gap-1">
              <Label class="text-xs text-muted-foreground">{{ t('actionbar.bitratePreset') }}</Label>
              <HelpTooltip :content="t('help.videoBitratePreset')" icon-size="sm" />
            </div>
            <div class="grid grid-cols-3 gap-1.5">
              <Button
                variant="outline"
                size="sm"
                :class="[
                  'h-auto py-1.5 px-2 flex flex-col items-center gap-0.5',
                  selectedBitratePreset === 'Speed' && 'border-primary bg-primary/10'
                ]"
                :disabled="applyingBitrate"
                @click="handleBitratePresetChange('Speed')"
              >
                <Zap class="size-3.5" />
                <span class="text-[10px] font-medium">{{ t('actionbar.bitrateSpeed') }}</span>
              </Button>
              <Button
                variant="outline"
                size="sm"
                :class="[
                  'h-auto py-1.5 px-2 flex flex-col items-center gap-0.5',
                  selectedBitratePreset === 'Balanced' && 'border-primary bg-primary/10'
                ]"
                :disabled="applyingBitrate"
                @click="handleBitratePresetChange('Balanced')"
              >
                <Scale class="size-3.5" />
                <span class="text-[10px] font-medium">{{ t('actionbar.bitrateBalanced') }}</span>
              </Button>
              <Button
                variant="outline"
                size="sm"
                :class="[
                  'h-auto py-1.5 px-2 flex flex-col items-center gap-0.5',
                  selectedBitratePreset === 'Quality' && 'border-primary bg-primary/10'
                ]"
                :disabled="applyingBitrate"
                @click="handleBitratePresetChange('Quality')"
              >
                <Image class="size-3.5" />
                <span class="text-[10px] font-medium">{{ t('actionbar.bitrateQuality') }}</span>
              </Button>
            </div>
          </div>

        </div>

        <!-- Device Settings Section -->
        <Separator />

        <div class="space-y-3">
          <p v-if="videoParamWarningMessage" class="text-xs text-warning">
            {{ videoParamWarningMessage }}
          </p>

          <div class="flex items-center justify-between">
            <h5 class="text-xs font-medium text-muted-foreground">{{ t('actionbar.deviceSettings') }}</h5>
            <div class="flex items-center gap-1">
              <Button v-if="selectedDeviceInfo?.tuning_model" variant="ghost" size="icon-xs"
                :title="t('captureCard.title')" :aria-label="t('captureCard.title')"
                @click="settingsFor = selectedDeviceInfo; emit('update:open', false)">
                <Settings class="size-3.5" />
              </Button>
              <Button
                variant="ghost"
                size="icon-xs"
                :disabled="loadingDevices"
                @click="loadDevices"
              >
                <RefreshCw :class="['size-3.5', loadingDevices && 'animate-spin']" />
              </Button>
            </div>
          </div>

          <!-- Device Selection -->
          <div class="space-y-2">
            <Label class="text-xs text-muted-foreground">{{ t('actionbar.videoDevice') }}</Label>
            <Select
              :model-value="selectedDevice"
              @update:model-value="handleDeviceChange"
              :disabled="loadingDevices || devices.length === 0"
            >
              <SelectTrigger size="sm" class="w-full text-xs">
                <span v-if="selectedDeviceInfo" class="min-w-0 truncate">
                  {{ formatVideoDeviceLabel(selectedDeviceInfo) }}
                </span>
                <span v-else class="text-muted-foreground">
                  {{ loadingDevices ? t('common.loading') : t('actionbar.selectDevice') }}
                </span>
              </SelectTrigger>
              <SelectContent class="max-w-[min(360px,calc(100vw-2rem))]">
                <SelectItem
                  v-for="device in devices"
                  :key="device.path"
                  :value="device.path"
                  class="text-xs"
                >
                  <span class="block min-w-0 truncate" :title="formatVideoDeviceLabel(device)">
                    {{ formatVideoDeviceLabel(device) }}
                  </span>
                </SelectItem>
              </SelectContent>
            </Select>
          </div>

          <VideoInputFields
            v-if="selectedDeviceInfo"
            compact
            :device="selectedDeviceInfo"
            :formats="availableFormatOptions"
            :resolutions="availableResolutions"
            :fps-options="availableFps"
            :format="selectedFormat"
            :resolution="selectedResolution"
            :fps="selectedFps"
            :refreshing="refreshingInputStatus"
            @update:format="handleFormatChange"
            @update:resolution="handleResolutionChange"
            @update:fps="handleFpsChange"
            @refresh="refreshInputStatus"
          />

          <div v-if="edidCapable" class="space-y-2">
            <Label class="text-xs text-muted-foreground">{{ t('settingsUi.edid') }}</Label>
            <Select :model-value="selectedEdidPresetId" @update:model-value="handleEdidPresetChange">
              <SelectTrigger size="sm" class="w-full text-xs">
                <span class="min-w-0 truncate">
                  {{ selectedEdidPresetId === 'default' ? t('settingsUi.edidDefault') : selectedEdidPresetId === 'custom' ? t('settingsUi.edidCustom') : availableEdidPresets.find(p => p.id === selectedEdidPresetId)?.name }}
                </span>
              </SelectTrigger>
              <SelectContent class="max-w-[min(360px,calc(100vw-2rem))]">
                <SelectItem value="default" class="text-xs">{{ t('settingsUi.edidDefault') }}</SelectItem>
                <SelectItem v-for="preset in availableEdidPresets" :key="preset.id" :value="preset.id" class="text-xs">
                  {{ preset.name }}
                </SelectItem>
                <SelectItem value="custom" class="text-xs">{{ t('settingsUi.edidCustom') }}</SelectItem>
              </SelectContent>
            </Select>
            <Input
              v-if="selectedEdidPresetId === 'custom'"
              v-model="selectedEdid"
              :placeholder="t('settingsUi.edidPlaceholder')"
              class="font-mono text-[11px]"
              @input="isDirty = true"
            />
          </div>

          <!-- Apply Button -->
          <Button
            size="sm"
            class="w-full text-xs"
            :disabled="applying || !selectedDevice || (!isSourceFollowing && !selectedFormat)"
            @click="applyVideoConfig"
          >
            <Loader2 v-if="applying" class="size-3.5 mr-1.5 animate-spin" />
            <span>{{ applying ? t('actionbar.applying') : t('common.apply') }}</span>
          </Button>
          </div>
      </div>
    </PopoverContent>
  </Popover>
  <CaptureDeviceSettings v-model="settingsFor" />
</template>
