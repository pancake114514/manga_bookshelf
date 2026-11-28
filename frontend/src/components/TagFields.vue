<template>
  <template v-for="cat in cats" :key="cat">
    <div class="field-label">{{ catLabel(cat) }}</div>
    <n-dynamic-tags :value="props.tags[cat] || []" @update:value="vals => updateCat(cat, vals)" />
  </template>
  <template v-if="props.r18Mode !== 'hidden'">
    <div class="field-label r18-label">R-18</div>
    <n-button-group v-if="props.r18Mode === 'tri'" size="small">
      <n-button :type="props.tags.r18 === undefined ? 'primary' : 'default'"
                :secondary="props.tags.r18 !== undefined"
                @click="setR18(undefined)">不修改</n-button>
      <n-button :type="props.tags.r18 === true ? 'primary' : 'default'"
                :secondary="props.tags.r18 !== true"
                @click="setR18(true)">设为 R-18</n-button>
      <n-button :type="props.tags.r18 === false ? 'primary' : 'default'"
                :secondary="props.tags.r18 !== false"
                @click="setR18(false)">取消 R-18</n-button>
    </n-button-group>
    <n-switch v-else :value="props.tags.r18 === true"
              @update:value="v => emit('update:tags', { ...props.tags, r18: v })" />
  </template>
</template>

<script setup>
import { NDynamicTags, NSwitch, NButtonGroup, NButton } from 'naive-ui'
import { CATS, catLabel } from '../constants'

const props = defineProps({
  tags: { type: Object, default: () => ({}) },
  r18Mode: { type: String, default: 'bool' }, // 'bool' | 'tri' | 'hidden'
})
const emit = defineEmits(['update:tags'])
const cats = CATS

function updateCat(cat, vals) {
  emit('update:tags', { ...props.tags, [cat]: [...(vals || [])] })
}

function setR18(val) {
  const next = { ...props.tags }
  if (val === undefined) delete next.r18
  else next.r18 = val
  emit('update:tags', next)
}
</script>

<style scoped>
.field-label { font-size: 12px; font-weight: 700; opacity: .6; margin: 12px 0 6px; letter-spacing: 1px; }
.r18-label { color: var(--ms-accent-text); }
</style>
