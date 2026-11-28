/**
 * 前端统一 IPC 错误类。
 * Tauri v2 命令失败时可能 reject 裸字符串，也可能返回结构化 `{ code, message }` 对象。
 */
export class ApiError extends Error {
  /**
   * @param {string} message
   * @param {string} [code]
   * @param {unknown} [cause]
   */
  constructor(message, code = 'INTERNAL', cause = undefined) {
    super(message || '未知错误')
    this.name = 'ApiError'
    this.code = code
    if (cause !== undefined) this.cause = cause
  }
}

/**
 * 将任意 Tauri invoke 拒绝值规范化为 ApiError，保证 `.message` 与 `.code` 恒有定义。
 * @param {unknown} err
 * @returns {ApiError}
 */
export function normalizeIpcError(err) {
  if (err instanceof ApiError) return err
  if (err && typeof err === 'object') {
    const rec = /** @type {Record<string, unknown>} */ (err)
    if (typeof rec.message === 'string') {
      const code = typeof rec.code === 'string' && rec.code ? rec.code : 'INTERNAL'
      return new ApiError(rec.message, code, err)
    }
  }
  if (err instanceof Error) {
    return new ApiError(err.message, 'INTERNAL', err)
  }
  if (err == null || err === '') {
    return new ApiError('未知错误', 'INTERNAL', err)
  }
  return new ApiError(String(err), 'INTERNAL', err)
}
