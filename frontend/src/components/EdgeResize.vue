<template>
  <!-- 无边框窗口的边缘缩放热区（仅桌面非最大化/非全屏模式渲染）。
       按下即调用 Tauri 原生缩放循环，由 OS 驱动
       （DPI、最小尺寸、平滑度与系统边框行为一致，避免 JS 手算坐标的竞态）。 -->
  <template v-if="!maximized && !fullscreen">
    <div v-for="e in EDGES" :key="e" :class="['edge', `edge-${e}`]"
         @mousedown.prevent="begin(e)" />
  </template>
</template>

<script setup>
import { win } from '../api'
import { maximized, fullscreen } from '../windowState'

const EDGES = ['n', 's', 'e', 'w', 'ne', 'nw', 'se', 'sw']
const DIRECTIONS = {
  n: 'North', s: 'South', e: 'East', w: 'West',
  ne: 'NorthEast', nw: 'NorthWest', se: 'SouthEast', sw: 'SouthWest',
}

function begin(dir) {
  win.startResize(DIRECTIONS[dir])
}
</script>

<style scoped>
.edge { position: fixed; z-index: 9999; }
/* 东/西/南/北窄边热区 4px，避免覆盖右侧 8px 滚动条；角区 6px 并避开右上角关闭按钮 */
.edge-n { top: 0; left: 8px; right: 140px; height: 4px; cursor: ns-resize; }
.edge-s { bottom: 0; left: 8px; right: 8px; height: 4px; cursor: ns-resize; }
.edge-e { right: 0; top: 44px; bottom: 8px; width: 4px; cursor: ew-resize; }
.edge-w { left: 0; top: 8px; bottom: 8px; width: 4px; cursor: ew-resize; }
.edge-ne { top: 0; right: 0; width: 5px; height: 5px; z-index: 50; cursor: nesw-resize; }
.edge-nw { top: 0; left: 0; width: 8px; height: 8px; cursor: nwse-resize; }
.edge-se { bottom: 0; right: 0; width: 8px; height: 8px; cursor: nwse-resize; }
.edge-sw { bottom: 0; left: 0; width: 8px; height: 8px; cursor: nesw-resize; }
</style>
