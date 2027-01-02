<script setup lang="ts">
import { computed } from 'vue'
import { useI18n } from 'vue-i18n'
import { Check, Copy } from 'lucide-vue-next'
import { toast } from 'vue-sonner'
import { Button } from '@/components/ui/button'
import { ScrollArea } from '@/components/ui/scroll-area'
import { useClipboard } from '@/composables/useClipboard'
import type { parseEdid } from '@/lib/edid'

const props = defineProps<{ info: NonNullable<ReturnType<typeof parseEdid>> }>()
const { t } = useI18n()
const clipboard = useClipboard()
const lines = computed(() => props.info.hex.match(/.{32}/g)!.map(line => line.match(/../g)!.join(' ')).join('\n'))
async function copyHex() {
  if (await clipboard.copy(props.info.hex)) toast.success(t('settingsUi.copied'))
  else toast.error(t('settingsUi.copyFailed'))
}
</script>

<template>
  <section class="min-w-0 overflow-hidden rounded-md border border-input text-xs">
    <header class="flex items-center justify-between gap-2 border-b bg-muted/50 px-3 py-2">
      <h4 class="font-medium">{{ t('edid.details') }}</h4>
      <span class="flex items-center gap-1 text-muted-foreground">
        256 B <Check class="ml-1 size-3.5 text-success" />{{ t('edid.valid') }}
      </span>
    </header>
    <ScrollArea :key="info.hex" type="always" role="region" :aria-label="t('edid.details')"
      class="h-[clamp(10rem,calc(90dvh-30rem),13.5rem)] [&_[data-slot=scroll-area-viewport]>div]:!block">
      <div class="pl-3 pr-4 leading-5">
        <dl class="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-1 py-2.5 tabular-nums [&>dt]:text-muted-foreground">
          <dt>{{ t('edid.display') }}</dt>
          <dd class="wrap-anywhere">{{ info.monitor || '—' }} · {{ info.manufacturer }}</dd>
          <dt v-if="info.timing">{{ t('edid.timing') }}</dt>
          <dd v-if="info.timing">{{ info.timing }}</dd>
          <dt>{{ t('edid.audio') }}</dt>
          <dd>
            <p v-for="(audio, i) in info.audioFormats" :key="i">
              {{ audio.codec }} · {{ t('edid.channels', {n:audio.channels}) }}
              <template v-if="audio.khz.length"> · <span class="inline-block">{{ audio.khz.join(' / ') }} kHz</span></template>
              <template v-if="audio.bits.length"> · <span class="inline-block">{{ audio.bits.join(' / ') }} bit</span></template>
            </p>
            <span v-if="!info.audioFormats.length">{{ t('edid.unspecified') }}</span>
          </dd>
          <dt>HDR</dt>
          <dd>{{ info.hdrFormats.join(' · ') || t('edid.unspecified') }}</dd>
          <dt v-if="info.colors.length">{{ t('edid.color') }}</dt>
          <dd v-if="info.colors.length">{{ info.colors.join(' · ') }}</dd>
          <dt>{{ t('edid.version') }}</dt>
          <dd>EDID {{ info.version }}<template v-if="info.cta !== undefined"> · CTA-861 rev. {{ info.cta }}</template></dd>
        </dl>
        <div class="border-t py-2.5">
          <h5 class="mb-1 font-medium">{{ t('edid.resolutions') }}</h5>
          <dl class="grid grid-cols-[minmax(0,auto)_minmax(0,1fr)] gap-x-4 gap-y-1 tabular-nums">
            <template v-for="mode in info.resolutions" :key="mode.resolution">
              <dt class="text-muted-foreground">{{ mode.resolution.replace('×', ' × ') }}</dt>
              <dd>{{ mode.rates.join(' / ') }} Hz</dd>
            </template>
          </dl>
          <p v-if="info.unknownVics.length">VIC {{ info.unknownVics.join(', ') }}</p>
          <p v-if="!info.resolutions.length && !info.unknownVics.length">{{ t('edid.unspecified') }}</p>
        </div>
        <div class="border-t py-2.5">
          <div class="mb-1.5 flex items-center justify-between">
            <h5 class="font-medium">{{ t('edid.raw') }}</h5>
            <Button variant="ghost" size="xs" @click="copyHex"><Copy />{{ t('edid.copyHex') }}</Button>
          </div>
          <pre class="select-all whitespace-pre-wrap font-mono text-[11px] leading-5">{{ lines }}</pre>
        </div>
      </div>
    </ScrollArea>
  </section>
</template>
