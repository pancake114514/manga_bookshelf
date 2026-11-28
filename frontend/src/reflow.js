/**
 * @typedef {{ x: number, y: number }} Point
 */

/**
 * 解析 CSS `transform` 字符串中的二维平移分量（支持 `matrix(...)` 与 `matrix3d(...)`）。
 * 浏览器未处于变换态或输入异常时返回 `{ x: 0, y: 0 }`。
 * @param {string | null | undefined} transformStr
 * @returns {Point}
 */
export function readTranslate(transformStr) {
  if (!transformStr || transformStr === 'none') return { x: 0, y: 0 }
  const m2 = transformStr.match(/^matrix\(([^)]+)\)$/)
  if (m2) {
    const nums = m2[1].split(',').map(s => Number(s.trim()))
    if (nums.length === 6 && Number.isFinite(nums[4]) && Number.isFinite(nums[5])) {
      return { x: nums[4], y: nums[5] }
    }
    return { x: 0, y: 0 }
  }
  const m3 = transformStr.match(/^matrix3d\(([^)]+)\)$/)
  if (m3) {
    const nums = m3[1].split(',').map(s => Number(s.trim()))
    if (nums.length === 16 && Number.isFinite(nums[12]) && Number.isFinite(nums[13])) {
      return { x: nums[12], y: nums[13] }
    }
  }
  return { x: 0, y: 0 }
}

/**
 * 计算 FLIP 重排位移增量：从「视觉旧位置（含在途动画偏移 + 滚动钳位差）」平滑过渡到「纯新布局位置」。
 * @param {Point} oldLayout 上一次测量得到的纯布局坐标（scroll-content 坐标系）
 * @param {Point} newLayout 本次测量得到的纯布局坐标（已剥离在途 transform）
 * @param {Point} [currentTransform] 本次读取前元素尚未归零的即时 transform 偏移
 * @param {Point} [scrollShift] 容器 `scrollLeft/scrollTop` 在前后两次测量间的变化（新 - 旧）
 * @returns {{ dx: number, dy: number, moved: boolean }}
 */
export function computeReflowDelta(
  oldLayout,
  newLayout,
  currentTransform = { x: 0, y: 0 },
  scrollShift = { x: 0, y: 0 },
) {
  const dx = oldLayout.x + currentTransform.x - newLayout.x + scrollShift.x
  const dy = oldLayout.y + currentTransform.y - newLayout.y + scrollShift.y
  return {
    dx,
    dy,
    moved: Math.abs(dx) > 1 || Math.abs(dy) > 1,
  }
}
