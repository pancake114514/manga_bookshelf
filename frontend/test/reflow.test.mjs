import { computeReflowDelta, readTranslate } from '../src/reflow.js'

let passed = 0
let failed = 0

function check(desc, cond) {
  if (cond) {
    passed++
  } else {
    console.error(`FAIL: ${desc}`)
    failed++
  }
}

// 1. 稳态换行（如 5 列缩窄成 4 列，第 5 张卡从第一行末折到第二行首）
{
  const oldPos = { x: 768, y: 0 }
  const newPos = { x: 0, y: 290 }
  const r = computeReflowDelta(oldPos, newPos)
  check('wrap 5->4 dx', r.dx === 768)
  check('wrap 5->4 dy', r.dy === -290)
  check('wrap 5->4 moved', r.moved === true)
}

// 2. 在途重排中断（上一段动画还没走完又触发换行）：新动画必须从即时视觉位置接力
{
  const oldPos = { x: 300, y: 100 }
  const currentTransform = { x: -120, y: 40 } // 上一段尚未走完时，当前视觉位置为 (180, 140)
  const newPos = { x: 0, y: 380 }
  const r = computeReflowDelta(oldPos, newPos, currentTransform)
  check('mid-flight dx keeps current visual continuity', r.dx === 180)
  check('mid-flight dy keeps current visual continuity', r.dy === -240)
  check('mid-flight moved', r.moved === true)
}

// 3. 容器底部触发浏览器 scrollTop 自动钳位（变宽导致总高度减小，scrollTop 从 1000 被压到 500）
{
  const oldPos = { x: 0, y: 800 }
  const newPos = { x: 200, y: 600 }
  const r = computeReflowDelta(oldPos, newPos, { x: 0, y: 0 }, { x: 0, y: -500 })
  check('scroll clamp compensates dy', r.dy === -300)
  check('scroll clamp dx', r.dx === -200)
}

// 4. 亚像素 / 原地不动判定
{
  const r = computeReflowDelta({ x: 100, y: 200 }, { x: 100.4, y: 199.6 })
  check('sub-pixel noise ignored', r.moved === false)
}

// 5. readTranslate 解析各种 CSS transform 值
{
  const tNone = readTranslate('none')
  check('readTranslate none', tNone.x === 0 && tNone.y === 0)

  const t2d = readTranslate('matrix(1, 0, 0, 1, -48.5, 120)')
  check('readTranslate matrix()', t2d.x === -48.5 && t2d.y === 120)

  const t3d = readTranslate('matrix3d(1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 32, -16, 0, 1)')
  check('readTranslate matrix3d()', t3d.x === 32 && t3d.y === -16)

  const tEmpty = readTranslate('')
  check('readTranslate empty', tEmpty.x === 0 && tEmpty.y === 0)
}

console.log(`${passed} passed, ${failed} failed`)
if (failed) process.exit(1)
console.log('ALL PASS')
