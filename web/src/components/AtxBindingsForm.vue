<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import type { ActiveLevel, AtxDevices, AtxDriverType } from '@/types/generated'
import { Input } from '@/components/ui/input'
import { Label } from '@/components/ui/label'
import { Separator } from '@/components/ui/separator'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'

export interface AtxBindingValue {
  enabled: boolean
  device: string
  pin: number
  active_level: ActiveLevel
}

/** ATX driver and button/LED bindings, as edited in the form. */
export interface AtxFormValue {
  driver: AtxDriverType
  device: string
  baud_rate: number
  power: AtxBindingValue
  reset: AtxBindingValue
  led: AtxBindingValue
  hdd: AtxBindingValue
}

const props = withDefaults(defineProps<{
  devices: AtxDevices
  /** Serial port used by the CH9329 HID cable; not selectable as a relay. */
  reservedSerial?: string
  windows?: boolean
  /** Prefix for element ids when several forms are on one page. */
  idPrefix?: string
}>(), { reservedSerial: '', windows: false, idPrefix: '' })

const model = defineModel<AtxFormValue>({ required: true })
const { t } = useI18n()

// reka-ui Select does not accept empty values.
const EMPTY_SELECT_VALUE = '__one-kvm-empty-select-value__'

const atxDriverOptions = computed(() => {
  const options = [
    { value: 'none' as AtxDriverType, label: t('settings.atxDriverNone') },
    { value: 'gpio' as AtxDriverType, label: t('settings.atxDriverGpio') },
    { value: 'usbrelay' as AtxDriverType, label: t('settings.atxDriverUsbRelay') },
    { value: 'serial' as AtxDriverType, label: t('settings.atxDriverSerial') },
  ]
  return props.windows
    ? options.filter((option) => ['none', 'serial'].includes(option.value))
    : options
})

function getAtxDevicesForDriver(driver: string): string[] {
  if (driver === 'gpio') return props.devices.gpio_chips
  if (driver === 'serial') return props.devices.serial_ports
  if (driver === 'usbrelay') return props.devices.usb_relays
  return []
}

function isAtxSerialDeviceReserved(device: string): boolean {
  return !!props.reservedSerial && device === props.reservedSerial
}

function formatAtxDeviceLabel(driver: string, device: string): string {
  if (driver === 'serial' && isAtxSerialDeviceReserved(device)) {
    return `${device} (CH9329 in use)`
  }
  return device
}
</script>

<template>
  <div class="settings-field-list flex items-center justify-between gap-3">
    <div class="settings-field flex min-w-0 flex-1 items-center gap-3">
      <Label :for="`${idPrefix}atx-driver`" class="shrink-0">{{ t('settings.atxDriver') }}</Label>
      <Select v-model="model.driver">
        <SelectTrigger :id="`${idPrefix}atx-driver`" class="w-full max-w-xs"
          ><SelectValue
        /></SelectTrigger>
        <SelectContent>
          <SelectItem
            v-for="option in atxDriverOptions"
            :key="option.value"
            :value="option.value"
            >{{ option.label }}</SelectItem
          >
        </SelectContent>
      </Select>
    </div>
  </div>

  <div
    v-if="['usbrelay', 'serial'].includes(model.driver)"
    class="settings-field-list grid gap-4 sm:grid-cols-2"
  >
    <div
      v-if="['usbrelay', 'serial'].includes(model.driver)"
      class="settings-field space-y-2"
    >
      <Label :for="`${idPrefix}atx-device`">{{ t('settings.atxDevice') }}</Label>
      <Select
        :model-value="model.device"
        @update:model-value="
          (value) =>
            (model.device = value === EMPTY_SELECT_VALUE ? '' : String(value))
        "
      >
        <SelectTrigger :id="`${idPrefix}atx-device`" class="w-full"
          ><SelectValue :placeholder="t('settings.selectDevice')"
        /></SelectTrigger>
        <SelectContent>
          <SelectItem :value="EMPTY_SELECT_VALUE">{{
            t('settings.selectDevice')
          }}</SelectItem>
          <SelectItem
            v-for="dev in getAtxDevicesForDriver(model.driver)"
            :key="dev"
            :value="dev"
            :disabled="
              model.driver === 'serial' && isAtxSerialDeviceReserved(dev)
            "
          >
            {{ formatAtxDeviceLabel(model.driver, dev) }}
          </SelectItem>
        </SelectContent>
      </Select>
    </div>
    <div v-if="model.driver === 'serial'" class="settings-field space-y-2">
      <Label :for="`${idPrefix}atx-baudrate`">{{ t('settings.baudRate') }}</Label>
      <Select
        :model-value="model.baud_rate"
        @update:model-value="(value) => (model.baud_rate = Number(value))"
      >
        <SelectTrigger :id="`${idPrefix}atx-baudrate`" class="w-full"
          ><SelectValue
        /></SelectTrigger>
        <SelectContent>
          <SelectItem
            v-for="baud in [9600, 19200, 38400, 57600, 115200]"
            :key="baud"
            :value="baud"
            >{{ baud }}</SelectItem
          >
        </SelectContent>
      </Select>
    </div>
  </div>

  <template v-if="model.driver === 'gpio'">
    <Separator />
    <div class="settings-compare-grid">
      <div class="settings-gpio-group space-y-4">
        <Label>{{ t('settings.atxPowerButton') }}</Label>
        <div class="settings-field-list grid gap-3 sm:grid-cols-3">
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}power-device`">{{ t('settings.atxGpioChip') }}</Label>
            <Select
              :model-value="model.power.device"
              @update:model-value="
                (value) =>
                  (model.power.device =
                    value === EMPTY_SELECT_VALUE ? '' : String(value))
              "
            >
              <SelectTrigger :id="`${idPrefix}power-device`" class="w-full"
                ><SelectValue :placeholder="t('settings.atxDriverNone')"
              /></SelectTrigger>
              <SelectContent>
                <SelectItem :value="EMPTY_SELECT_VALUE">{{
                  t('settings.atxDriverNone')
                }}</SelectItem>
                <SelectItem
                  v-for="dev in devices.gpio_chips"
                  :key="dev"
                  :value="dev"
                  >{{ dev }}</SelectItem
                >
              </SelectContent>
            </Select>
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}power-pin`">{{ t('settings.atxPin') }}</Label>
            <Input
              :id="`${idPrefix}power-pin`"
              type="number"
              v-model.number="model.power.pin"
              min="0"
              :disabled="!model.power.device"
            />
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}power-active-level`">{{ t('settings.atxActiveLevel') }}</Label>
            <Select
              v-model="model.power.active_level"
              :disabled="!model.power.device"
            >
              <SelectTrigger :id="`${idPrefix}power-active-level`" class="w-full"
                ><SelectValue
              /></SelectTrigger>
              <SelectContent
                ><SelectItem value="high">{{ t('settings.atxLevelHigh') }}</SelectItem
                ><SelectItem value="low">{{
                  t('settings.atxLevelLow')
                }}</SelectItem></SelectContent
              >
            </Select>
          </div>
        </div>
      </div>

      <div class="settings-gpio-group space-y-4">
        <Label>{{ t('settings.atxResetButton') }}</Label>
        <div class="settings-field-list grid gap-3 sm:grid-cols-3">
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}reset-device`">{{ t('settings.atxGpioChip') }}</Label>
            <Select
              :model-value="model.reset.device"
              @update:model-value="
                (value) =>
                  (model.reset.device =
                    value === EMPTY_SELECT_VALUE ? '' : String(value))
              "
            >
              <SelectTrigger :id="`${idPrefix}reset-device`" class="w-full"
                ><SelectValue :placeholder="t('settings.atxDriverNone')"
              /></SelectTrigger>
              <SelectContent>
                <SelectItem :value="EMPTY_SELECT_VALUE">{{
                  t('settings.atxDriverNone')
                }}</SelectItem>
                <SelectItem
                  v-for="dev in devices.gpio_chips"
                  :key="dev"
                  :value="dev"
                  >{{ dev }}</SelectItem
                >
              </SelectContent>
            </Select>
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}reset-pin`">{{ t('settings.atxPin') }}</Label>
            <Input
              :id="`${idPrefix}reset-pin`"
              type="number"
              v-model.number="model.reset.pin"
              min="0"
              :disabled="!model.reset.device"
            />
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}reset-active-level`">{{ t('settings.atxActiveLevel') }}</Label>
            <Select
              v-model="model.reset.active_level"
              :disabled="!model.reset.device"
            >
              <SelectTrigger :id="`${idPrefix}reset-active-level`" class="w-full"
                ><SelectValue
              /></SelectTrigger>
              <SelectContent
                ><SelectItem value="high">{{ t('settings.atxLevelHigh') }}</SelectItem
                ><SelectItem value="low">{{
                  t('settings.atxLevelLow')
                }}</SelectItem></SelectContent
              >
            </Select>
          </div>
        </div>
      </div>

      <div class="settings-gpio-group space-y-4">
        <Label>{{ t('settings.atxLedSensing') }}</Label>
        <div class="settings-field-list grid gap-3 sm:grid-cols-3">
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}led-device`">{{ t('settings.atxGpioChip') }}</Label>
            <Select
              :model-value="model.led.device"
              @update:model-value="
                (value) =>
                  (model.led.device =
                    value === EMPTY_SELECT_VALUE ? '' : String(value))
              "
            >
              <SelectTrigger :id="`${idPrefix}led-device`" class="w-full"
                ><SelectValue :placeholder="t('settings.atxDriverNone')"
              /></SelectTrigger>
              <SelectContent>
                <SelectItem :value="EMPTY_SELECT_VALUE">{{
                  t('settings.atxDriverNone')
                }}</SelectItem>
                <SelectItem
                  v-for="dev in devices.gpio_chips"
                  :key="dev"
                  :value="dev"
                  >{{ dev }}</SelectItem
                >
              </SelectContent>
            </Select>
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}led-pin`">{{ t('settings.atxPin') }}</Label>
            <Input
              :id="`${idPrefix}led-pin`"
              type="number"
              v-model.number="model.led.pin"
              min="0"
              :disabled="!model.led.device"
            />
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}led-active-level`">{{ t('settings.atxActiveLevel') }}</Label>
            <Select
              v-model="model.led.active_level"
              :disabled="!model.led.device"
            >
              <SelectTrigger :id="`${idPrefix}led-active-level`" class="w-full"
                ><SelectValue
              /></SelectTrigger>
              <SelectContent
                ><SelectItem value="high">{{ t('settings.atxLevelHigh') }}</SelectItem
                ><SelectItem value="low">{{
                  t('settings.atxLevelLow')
                }}</SelectItem></SelectContent
              >
            </Select>
          </div>
        </div>
      </div>

      <div class="settings-gpio-group space-y-4">
        <Label>{{ t('settings.atxHddSensing') }}</Label>
        <div class="settings-field-list grid gap-3 sm:grid-cols-3">
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}hdd-device`">{{ t('settings.atxGpioChip') }}</Label>
            <Select
              :model-value="model.hdd.device"
              @update:model-value="
                (value) =>
                  (model.hdd.device =
                    value === EMPTY_SELECT_VALUE ? '' : String(value))
              "
            >
              <SelectTrigger :id="`${idPrefix}hdd-device`" class="w-full"
                ><SelectValue :placeholder="t('settings.atxDriverNone')"
              /></SelectTrigger>
              <SelectContent>
                <SelectItem :value="EMPTY_SELECT_VALUE">{{
                  t('settings.atxDriverNone')
                }}</SelectItem>
                <SelectItem
                  v-for="dev in devices.gpio_chips"
                  :key="dev"
                  :value="dev"
                  >{{ dev }}</SelectItem
                >
              </SelectContent>
            </Select>
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}hdd-pin`">{{ t('settings.atxPin') }}</Label>
            <Input
              :id="`${idPrefix}hdd-pin`"
              type="number"
              v-model.number="model.hdd.pin"
              min="0"
              :disabled="!model.hdd.device"
            />
          </div>
          <div class="settings-field space-y-2">
            <Label :for="`${idPrefix}hdd-active-level`">{{ t('settings.atxActiveLevel') }}</Label>
            <Select
              v-model="model.hdd.active_level"
              :disabled="!model.hdd.device"
            >
              <SelectTrigger :id="`${idPrefix}hdd-active-level`" class="w-full"
                ><SelectValue
              /></SelectTrigger>
              <SelectContent
                ><SelectItem value="high">{{ t('settings.atxLevelHigh') }}</SelectItem
                ><SelectItem value="low">{{
                  t('settings.atxLevelLow')
                }}</SelectItem></SelectContent
              >
            </Select>
          </div>
        </div>
      </div>
    </div>
  </template>

  <template v-else-if="['usbrelay', 'serial'].includes(model.driver)">
    <Separator />
    <div class="settings-compare-grid">
      <div class="settings-gpio-group space-y-4">
        <Label>{{ t('settings.atxPowerButton') }}</Label>
        <div class="settings-field space-y-2">
          <Label :for="`${idPrefix}power-channel`">{{ t('settings.atxChannel') }}</Label>
          <Input
            :id="`${idPrefix}power-channel`"
            type="number"
            v-model.number="model.power.pin"
            min="1"
          />
        </div>
      </div>

      <div class="settings-gpio-group space-y-4">
        <Label>{{ t('settings.atxResetButton') }}</Label>
        <div class="settings-field space-y-2">
          <Label :for="`${idPrefix}reset-channel`">{{ t('settings.atxChannel') }}</Label>
          <Input
            :id="`${idPrefix}reset-channel`"
            type="number"
            v-model.number="model.reset.pin"
            min="1"
          />
        </div>
      </div>
    </div>
  </template>
</template>
