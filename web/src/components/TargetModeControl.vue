<script setup lang="ts">
import { onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { Loader2 } from 'lucide-vue-next'
import { useTargetsStore } from '@/stores/targets'
import { Label } from '@/components/ui/label'
import { Switch } from '@/components/ui/switch'
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent,
  AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog'

/** Turns multi-computer mode on or off. */
const emit = defineEmits<{ (event: 'enabled', activeId: string | null): void }>()
const { t } = useI18n()
const targets = useTargetsStore()
const busy = ref(false)
const confirmDisable = ref(false)

onMounted(() => { void targets.load().catch(() => {}) })

async function apply(enabled: boolean) {
  busy.value = true
  try {
    await targets.setEnabled(enabled)
    if (enabled) emit('enabled', targets.activeId)
  } catch {
    // request() already reported the error.
  } finally {
    busy.value = false
  }
}

function toggle(enabled: boolean) {
  if (!enabled && targets.items.length > 1) {
    confirmDisable.value = true
    return
  }
  void apply(enabled)
}
</script>

<template>
<div class="settings-quick-control" data-quick-control="multi-target">
  <div class="min-w-0 space-y-0.5">
    <Label for="multi-target-enabled">{{ t('targets.mode') }}</Label>
    <p class="text-xs text-muted-foreground">{{ t('targets.modeDesc') }}</p>
  </div>
  <div class="flex items-center gap-2">
    <Loader2 v-if="busy" class="size-3.5 animate-spin text-muted-foreground" />
    <Switch id="multi-target-enabled" :model-value="targets.enabled"
      :disabled="busy || !targets.loaded" @update:model-value="toggle" />
  </div>
</div>

<AlertDialog :open="confirmDisable">
  <AlertDialogContent>
    <AlertDialogHeader>
      <AlertDialogTitle>{{ t('targets.modeDisableTitle') }}</AlertDialogTitle>
      <AlertDialogDescription>
        {{ t('targets.modeDisableDesc', { name: targets.active?.target.name ?? '' }) }}
      </AlertDialogDescription>
    </AlertDialogHeader>
    <AlertDialogFooter>
      <AlertDialogCancel @click="confirmDisable = false">{{ t('common.cancel') }}</AlertDialogCancel>
      <AlertDialogAction
        class="bg-destructive text-destructive-foreground hover:bg-destructive/90"
        @click="confirmDisable = false; apply(false)">
        {{ t('targets.modeDisableAction') }}
      </AlertDialogAction>
    </AlertDialogFooter>
  </AlertDialogContent>
</AlertDialog>
</template>
