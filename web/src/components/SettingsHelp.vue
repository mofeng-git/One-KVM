<script setup lang="ts">
import { ref, watch, onUnmounted } from 'vue'
import { onClickOutside, onKeyStroke } from '@vueuse/core'
import { useI18n } from 'vue-i18n'
import { activeSettingsHelp } from '@/lib/settings-help'
import { HelpCircle } from 'lucide-vue-next'
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '@/components/ui/tooltip'

defineProps<{ content: string }>()
const { t } = useI18n()
const trigger = ref<HTMLElement>()
const open = ref(false)
const pinned = ref(false)
const identity = Symbol('settings-help')
function close() {
  pinned.value = false
  open.value = false
  if (activeSettingsHelp.value === identity) activeSettingsHelp.value = null
}
function show(value: boolean) {
  if (value) {
    activeSettingsHelp.value = identity
    open.value = true
  } else if (!pinned.value) close()
}
function toggle() {
  if (pinned.value) close()
  else {
    pinned.value = true
    show(true)
  }
}
watch(activeSettingsHelp, (value) => {
  if (value !== identity) close()
})
onUnmounted(close)
onClickOutside(trigger, close)
onKeyStroke('Escape', close)
</script>

<template>
  <span ref="trigger" class="settings-help">
    <TooltipProvider :delay-duration="150">
      <Tooltip :open="open" @update:open="show">
        <TooltipTrigger as-child>
          <button
            type="button"
            :aria-label="t('settingsUi.help')"
            :aria-expanded="open"
            @click.stop="toggle"
          >
            <HelpCircle aria-hidden="true" />
          </button>
        </TooltipTrigger>
        <TooltipContent
          :show-arrow="false"
          side="bottom"
          align="start"
          class="settings-help-content"
        >
          {{ content }}
        </TooltipContent>
      </Tooltip>
    </TooltipProvider>
  </span>
</template>

<style>
.settings-help {
  display: inline-flex;
  align-items: center;
  flex-shrink: 0;
}
.settings-help button {
  display: grid;
  place-items: center;
  width: 24px;
  height: 24px;
  padding: 4px;
  border-radius: 5px;
  color: var(--muted-foreground);
  cursor: help;
}
.settings-help button:hover,
.settings-help button:focus-visible {
  background: var(--muted);
  color: var(--foreground);
}
.settings-help button:focus-visible {
  outline: 2px solid var(--ring);
  outline-offset: 2px;
}
.settings-help svg {
  width: 16px;
  height: 16px;
  stroke-width: 1.6;
}
[data-slot='tooltip-content'].settings-help-content {
  z-index: 80;
  max-width: min(290px, calc(100vw - 24px));
  padding: 11px 13px;
  font-size: 13px;
  line-height: 1.7;
  color: var(--popover-foreground);
  background: var(--popover);
  border: 1px solid var(--border);
  box-shadow: 0 4px 16px #00000013;
  border-radius: 7px;
  text-wrap: pretty;
}
.settings-help-content [data-slot='tooltip-arrow'] {
  display: none;
}
</style>
