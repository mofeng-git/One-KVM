<script setup lang="ts">
import { computed, onMounted, onUnmounted, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { toast } from 'vue-sonner'
import { Loader2, Monitor, RadioTower } from 'lucide-vue-next'
import { targetVideoDevice, useTargetsStore } from '@/stores/targets'
import { Button } from '@/components/ui/button'
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from '@/components/ui/select'

/** Switch between target computers. Renders nothing with a single target. */
const { t } = useI18n()
const targets = useTargetsStore()

let stopListening: (() => void) | null = null
onMounted(() => {
  stopListening = targets.listen()
  void targets.load().catch(() => {})
})
onUnmounted(() => stopListening?.())

const switching = computed(() => targets.switchingTo !== null)
const switchingName = computed(() =>
  targets.items.find(item => item.target.id === targets.switchingTo)?.target.name ?? '')

watch(() => targets.lastError, (error) => {
  if (error) toast.error(t('targets.switchFailed'), { description: error })
})

async function select(id: unknown) {
  if (typeof id !== 'string' || id === targets.activeId) return
  const name = targets.items.find(item => item.target.id === id)?.target.name ?? id
  try {
    const response = await targets.activate(id)
    toast.success(t('targets.switched', { name }))
    for (const warning of response?.warnings ?? []) toast.warning(warning)
  } catch {
    // request() already reported the error.
  }
}

async function wakeActive() {
  const id = targets.activeId
  if (!id) return
  try {
    const response = await targets.wake(id)
    toast.success(t('targets.wakeSent', { mac: response.mac_address }))
  } catch {
    // request() already reported the error.
  }
}
</script>

<template>
<div v-if="targets.multi" class="flex min-w-0 items-center gap-1">
  <Select :model-value="targets.activeId ?? undefined" :disabled="switching"
    @update:model-value="select">
    <SelectTrigger size="sm" class="h-8 max-w-[12rem] min-w-0 gap-1.5"
      :aria-label="t('targets.picker')"
      :title="switching ? t('targets.switching', { name: switchingName }) : t('targets.picker')">
      <Loader2 v-if="switching" class="size-4 shrink-0 animate-spin" />
      <Monitor v-else class="size-4 shrink-0" />
      <SelectValue class="truncate" />
    </SelectTrigger>
    <SelectContent>
      <SelectItem v-for="item in targets.items" :key="item.target.id" :value="item.target.id"
        :disabled="!targetVideoDevice(item)">
        {{ item.target.name }}
        <span v-if="!targetVideoDevice(item)" class="text-muted-foreground">({{ t('targets.videoUnset') }})</span>
      </SelectItem>
    </SelectContent>
  </Select>
  <Button v-if="targets.active?.target.wol.mac" variant="ghost" size="icon-sm"
    :aria-label="t('targets.wake')" :title="t('targets.wake')" @click="wakeActive">
    <RadioTower class="size-4" />
  </Button>
</div>
</template>
